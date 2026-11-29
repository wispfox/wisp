//! Letting the user solve a captcha Discord asks for.
//!
//! Discord answers some requests (like the QR login ticket exchange) with a
//! 400 and a captcha [`Challenge`] instead of a result. The user has to solve
//! it themselves; Wisp never solves or skips captchas. hCaptcha only runs
//! in a web page, so [`Page`] serves a one-off page on 127.0.0.1 that the
//! frontend opens in the user's browser. Solving it there hands a
//! [`Solution`] back, and the request is sent again with it.
//!
//! The page is reachable only from this machine, under a random secret path,
//! and only accepts one answer posted by itself (checked with the `Origin`
//! header). Its Content-Security-Policy only allows hCaptcha's scripts.

use std::sync::Arc;
use std::time::Duration;

use rand::RngCore;
use reqwest::RequestBuilder;
use serde::Deserialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;
use tokio::time::{timeout, Instant};

use crate::{Error, Result};

/// How long the page waits for an answer before giving up.
const PAGE_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// A single connection that doesn't finish its request in time is dropped,
/// so a stuck client can't block the page.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_HEAD: usize = 16 * 1024;
/// hCaptcha response tokens are a few kilobytes at most.
const MAX_BODY: usize = 16 * 1024;
/// Connections handled at the same time. A browser needs two or three.
const MAX_CONNECTIONS: usize = 16;

/// What Discord sent along with "captcha required".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Challenge {
    /// Usually `hcaptcha`. Other services can't be shown yet.
    pub service: String,
    pub sitekey: String,
    pub rqdata: Option<String>,
    pub rqtoken: Option<String>,
    pub session_id: Option<String>,
}

/// The user's answer, ready to retry the request with.
#[derive(Clone, PartialEq, Eq)]
pub struct Solution {
    key: String,
    rqtoken: Option<String>,
    session_id: Option<String>,
}

impl std::fmt::Debug for Solution {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Solution(<redacted>)")
    }
}

impl Challenge {
    /// Reads a challenge out of an error response body, if it has one.
    pub(crate) fn from_body(body: &str) -> Option<Self> {
        #[derive(Deserialize)]
        struct Raw {
            captcha_sitekey: Option<String>,
            captcha_service: Option<String>,
            captcha_rqdata: Option<String>,
            captcha_rqtoken: Option<String>,
            captcha_session_id: Option<String>,
        }
        let raw: Raw = serde_json::from_str(body).ok()?;
        Some(Self {
            sitekey: raw.captcha_sitekey?,
            service: raw.captcha_service.unwrap_or_else(|| "hcaptcha".to_owned()),
            rqdata: raw.captcha_rqdata,
            rqtoken: raw.captcha_rqtoken,
            session_id: raw.captcha_session_id,
        })
    }

    fn is_supported(&self) -> bool {
        self.service == "hcaptcha"
            && !self.sitekey.is_empty()
            && self
                .sitekey
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    }

    fn solved_with(&self, key: String) -> Solution {
        Solution {
            key,
            rqtoken: self.rqtoken.clone(),
            session_id: self.session_id.clone(),
        }
    }
}

impl Solution {
    /// Adds the headers Discord expects on the retried request.
    pub(crate) fn apply(&self, request: RequestBuilder) -> RequestBuilder {
        let mut request = request.header("X-Captcha-Key", &self.key);
        if let Some(rqtoken) = &self.rqtoken {
            request = request.header("X-Captcha-Rqtoken", rqtoken);
        }
        if let Some(session_id) = &self.session_id {
            request = request.header("X-Captcha-Session-Id", session_id);
        }
        request
    }
}

/// A local page showing one captcha.
pub struct Page {
    listener: TcpListener,
    site: Arc<Site>,
    challenge: Challenge,
}

/// What every connection to the page needs, shared between the tasks that
/// handle them.
struct Site {
    secret: String,
    origin: String,
    html: String,
    nonce: String,
}

impl Page {
    /// Starts serving the captcha. Show [`Page::url`] to the user, then
    /// [`Page::wait`] for the answer.
    pub async fn open(challenge: &Challenge) -> Result<Self> {
        if !challenge.is_supported() {
            return Err(Error::Captcha(format!(
                "Discord asked for a {} captcha, which can't be shown yet",
                challenge.service
            )));
        }
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .map_err(|e| Error::Captcha(format!("couldn't start the captcha page: {e}")))?;
        let port = listener
            .local_addr()
            .map_err(|e| Error::Captcha(format!("couldn't start the captcha page: {e}")))?
            .port();
        let secret = random_hex();
        let nonce = random_hex();
        Ok(Self {
            listener,
            site: Arc::new(Site {
                origin: format!("http://127.0.0.1:{port}"),
                html: page_html(challenge, &nonce),
                nonce,
                secret,
            }),
            challenge: challenge.clone(),
        })
    }

    pub fn url(&self) -> String {
        format!("{}/{}/", self.site.origin, self.site.secret)
    }

    /// Serves the page until the captcha is solved. Returns `None` after 10
    /// minutes without an answer.
    ///
    /// Each connection gets its own task: browsers often open a spare
    /// connection and send nothing on it, and handling them one at a time let
    /// that stall the real request for the whole request timeout (#10).
    pub async fn wait(self) -> Option<Solution> {
        let deadline = Instant::now() + PAGE_TIMEOUT;
        let mut connections = JoinSet::new();
        loop {
            tokio::select! {
                accepted = tokio::time::timeout_at(deadline, self.listener.accept()) => {
                    let Ok(Ok((stream, _))) = accepted else {
                        return None;
                    };
                    // A local program opening connections in a loop can't
                    // pile up tasks.
                    if connections.len() >= MAX_CONNECTIONS {
                        continue;
                    }
                    let site = Arc::clone(&self.site);
                    connections.spawn(async move {
                        let handled = timeout(REQUEST_TIMEOUT, site.handle(stream)).await;
                        if handled.is_err() {
                            tracing::debug!("captcha page request timed out");
                        }
                        handled.ok().flatten()
                    });
                }
                Some(done) = connections.join_next() => {
                    if let Ok(Some(key)) = done {
                        return Some(self.challenge.solved_with(key));
                    }
                }
            }
        }
    }
}

impl Site {
    /// Answers one request. Returns the captcha key if this was the answer.
    async fn handle(&self, mut stream: TcpStream) -> Option<String> {
        let request = read_request(&mut stream).await?;
        let page = format!("/{}/", self.secret);
        let solved = format!("/{}/solved", self.secret);

        let (status, body, answer) = match (request.method.as_str(), request.path.as_str()) {
            ("GET", path) if path == page => ("200 OK", Some(self.html.as_str()), None),
            ("POST", path) if path == solved => {
                // Browsers always send Origin on POST from a page. Anything
                // else is another site or program trying to post an answer.
                if request.origin.as_deref() != Some(self.origin.as_str()) {
                    ("403 Forbidden", None, None)
                } else {
                    match String::from_utf8(request.body) {
                        Ok(key) if valid_key(&key) => ("200 OK", None, Some(key)),
                        _ => ("400 Bad Request", None, None),
                    }
                }
            }
            _ => ("404 Not Found", None, None),
        };
        let body = body.unwrap_or("");
        // `frame-ancestors` isn't covered by `default-src`; without it another
        // site could frame the page (it would still need the secret path).
        let csp = format!(
            "default-src 'none'; \
             frame-ancestors 'none'; \
             script-src 'nonce-{nonce}' https://hcaptcha.com https://*.hcaptcha.com; \
             frame-src https://hcaptcha.com https://*.hcaptcha.com; \
             style-src 'unsafe-inline' https://hcaptcha.com https://*.hcaptcha.com; \
             connect-src 'self' https://hcaptcha.com https://*.hcaptcha.com; \
             img-src data: https://hcaptcha.com https://*.hcaptcha.com",
            nonce = self.nonce
        );
        let response = format!(
            "HTTP/1.1 {status}\r\n\
             Content-Type: text/html; charset=utf-8\r\n\
             Content-Length: {}\r\n\
             Content-Security-Policy: {csp}\r\n\
             Referrer-Policy: no-referrer\r\n\
             Cache-Control: no-store\r\n\
             Connection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.write_all(response.as_bytes()).await;
        let _ = stream.shutdown().await;
        answer
    }
}

fn valid_key(key: &str) -> bool {
    !key.is_empty() && key.bytes().all(|b| b.is_ascii_graphic())
}

fn random_hex() -> String {
    let mut bytes = [0u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

struct Request {
    method: String,
    path: String,
    origin: Option<String>,
    body: Vec<u8>,
}

async fn read_request(stream: &mut TcpStream) -> Option<Request> {
    let mut buffer = Vec::with_capacity(1024);
    let head_end = loop {
        let mut chunk = [0u8; 2048];
        let read = stream.read(&mut chunk).await.ok()?;
        if read == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(end) = find(&buffer, b"\r\n\r\n") {
            break end;
        }
        if buffer.len() > MAX_HEAD {
            return None;
        }
    };

    let head = std::str::from_utf8(&buffer[..head_end]).ok()?;
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let method = first.next()?.to_owned();
    let path = first.next()?.to_owned();
    let mut origin = None;
    let mut length = 0usize;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match name.trim().to_ascii_lowercase().as_str() {
            "origin" => origin = Some(value.to_owned()),
            "content-length" => length = value.parse().ok()?,
            _ => {}
        }
    }
    if length > MAX_BODY {
        return None;
    }

    let mut body = buffer[head_end + 4..].to_vec();
    while body.len() < length {
        let mut chunk = [0u8; 2048];
        let read = stream.read(&mut chunk).await.ok()?;
        if read == 0 {
            return None;
        }
        body.extend_from_slice(&chunk[..read]);
    }
    body.truncate(length);
    Some(Request {
        method,
        path,
        origin,
        body,
    })
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Builds the page. Values from Discord go in as JSON with `<`, `>` and `&`
/// escaped, so they can't close the script tag or inject markup.
fn page_html(challenge: &Challenge, nonce: &str) -> String {
    let config = serde_json::json!({
        "sitekey": challenge.sitekey,
        "rqdata": challenge.rqdata,
    })
    .to_string()
    .replace('<', "\\u003c")
    .replace('>', "\\u003e")
    .replace('&', "\\u0026");
    PAGE_TEMPLATE
        .replace("{{CONFIG}}", &config)
        .replace("{{NONCE}}", nonce)
}

const PAGE_TEMPLATE: &str = r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Wisp captcha</title>
<style>
  body { margin: 0; height: 100vh; display: flex; align-items: center; justify-content: center;
         background: #313338; color: #dbdee1; font-family: system-ui, sans-serif; }
  main { text-align: center; max-width: 420px; padding: 24px; }
  h1 { font-size: 20px; color: #f2f3f5; }
  #captcha { display: inline-block; margin: 16px 0; }
  #status { color: #949ba4; }
</style>
</head>
<body>
<main>
  <h1>Discord wants a captcha</h1>
  <p>Solve it to finish logging in to Wisp.</p>
  <div id="captcha"></div>
  <p id="status">Loading the captcha...</p>
</main>
<script nonce="{{NONCE}}">
  const config = {{CONFIG}};
  const status = document.getElementById("status");
  function start() {
    const id = hcaptcha.render("captcha", {
      sitekey: config.sitekey,
      theme: "dark",
      callback: solved,
      "error-callback": (error) => { status.textContent = "The captcha couldn't load (" + error + ")."; },
    });
    if (config.rqdata) {
      hcaptcha.setData(id, { rqdata: config.rqdata });
    }
    status.textContent = "";
  }
  async function solved(token) {
    status.textContent = "Sending...";
    try {
      const response = await fetch("solved", { method: "POST", body: token });
      status.textContent = response.ok
        ? "Done. You can close this tab and go back to Wisp."
        : "Wisp didn't accept that answer. Try again.";
    } catch (error) {
      status.textContent = "Couldn't reach Wisp. Is it still running?";
    }
  }
  window.start = start;
</script>
<script nonce="{{NONCE}}" src="https://js.hcaptcha.com/1/api.js?render=explicit&onload=start&recaptchacompat=off" async defer></script>
</body>
</html>
"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn challenge() -> Challenge {
        Challenge {
            service: "hcaptcha".into(),
            sitekey: "a9b5fb07-92ff-493f-86fe-352a2803b3df".into(),
            rqdata: Some("rq</script><b>".into()),
            rqtoken: Some("token-1".into()),
            session_id: Some("session-1".into()),
        }
    }

    #[test]
    fn parses_discord_response() {
        let body = r#"{"captcha_key":["captcha-required"],"captcha_sitekey":"abc-123",
            "captcha_service":"hcaptcha","captcha_rqdata":"data","captcha_rqtoken":"tok"}"#;
        let parsed = Challenge::from_body(body).unwrap();
        assert_eq!(parsed.sitekey, "abc-123");
        assert_eq!(parsed.rqdata.as_deref(), Some("data"));
        assert_eq!(parsed.session_id, None);
        assert!(Challenge::from_body(r#"{"message":"nope"}"#).is_none());
        assert!(Challenge::from_body("<html>").is_none());
    }

    #[test]
    fn page_escapes_discord_values() {
        let html = page_html(&challenge(), "n0nce");
        assert!(!html.contains("</script><b>"));
        assert!(html.contains("rq\\u003c/script\\u003e\\u003cb\\u003e"));
        assert!(html.contains(r#"nonce="n0nce""#));
    }

    #[test]
    fn unsupported_challenges_are_rejected() {
        let mut other = challenge();
        other.service = "recaptcha".into();
        assert!(!other.is_supported());
        let mut weird = challenge();
        weird.sitekey = "x\"onload=alert(1)".into();
        assert!(!weird.is_supported());
    }

    #[test]
    fn solution_debug_is_redacted() {
        let solution = challenge().solved_with("P1_secret".into());
        assert!(!format!("{solution:?}").contains("P1_secret"));
    }

    async fn send(url_origin: &str, raw: String) -> String {
        let address = url_origin.trim_start_matches("http://");
        let mut stream = TcpStream::connect(address).await.unwrap();
        stream.write_all(raw.as_bytes()).await.unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).await.unwrap();
        response
    }

    #[tokio::test]
    async fn an_idle_connection_doesnt_stall_the_page() {
        let page = Page::open(&challenge()).await.unwrap();
        let origin = page.site.origin.clone();
        let secret = page.site.secret.clone();
        let _waiting = tokio::spawn(page.wait());

        // Like a browser's spare connection: opened first, never used (#10).
        let _idle = TcpStream::connect(origin.trim_start_matches("http://"))
            .await
            .unwrap();
        let get = tokio::time::timeout(
            Duration::from_secs(2),
            send(&origin, format!("GET /{secret}/ HTTP/1.1\r\n\r\n")),
        )
        .await
        .expect("answered while the idle connection is still open");
        assert!(get.starts_with("HTTP/1.1 200"));
        assert!(get.contains("frame-ancestors 'none'"));
    }

    #[tokio::test]
    async fn serves_page_and_accepts_one_answer() {
        let page = Page::open(&challenge()).await.unwrap();
        let origin = page.site.origin.clone();
        let secret = page.site.secret.clone();
        let waiting = tokio::spawn(page.wait());

        let get = send(
            &origin,
            format!("GET /{secret}/ HTTP/1.1\r\nHost: x\r\n\r\n"),
        )
        .await;
        assert!(get.starts_with("HTTP/1.1 200"));
        assert!(get.contains("a9b5fb07-92ff-493f-86fe-352a2803b3df"));
        assert!(get.contains("Content-Security-Policy: default-src 'none'"));

        let wrong_path = send(&origin, "GET /guess/ HTTP/1.1\r\n\r\n".into()).await;
        assert!(wrong_path.starts_with("HTTP/1.1 404"));

        let post = |origin_header: &str, body: &str| {
            format!(
                "POST /{secret}/solved HTTP/1.1\r\nOrigin: {origin_header}\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
        };
        let foreign = send(&origin, post("https://evil.example", "fake")).await;
        assert!(foreign.starts_with("HTTP/1.1 403"));
        let blank = send(&origin, post(&origin, "has space")).await;
        assert!(blank.starts_with("HTTP/1.1 400"));

        let ok = send(&origin, post(&origin, "P1_answer")).await;
        assert!(ok.starts_with("HTTP/1.1 200"));

        let solution = waiting.await.unwrap().expect("solved");
        assert_eq!(solution, challenge().solved_with("P1_answer".into()));
    }
}
