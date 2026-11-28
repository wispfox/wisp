use anyhow::{bail, Context, Result};
use qrcode::render::unicode::Dense1x2;
use qrcode::QrCode;
use tokio::io::{AsyncBufReadExt, BufReader};
use wispcord_core::auth::remote::{self, RemoteAuthEvent};
use wispcord_core::auth::storage;
use wispcord_core::gateway::{self, Event};
use wispcord_core::http::Http;
use wispcord_core::model::{Channel, Guild, Message, Ready, User};
use wispcord_core::{Error, Token};

const HELP: &str = "\
commands:
  /servers           list servers
  /channels <n>      list text channels in server n
  /dms               list direct messages
  /open <n>          open channel n from the last list and show recent messages
  /help              show this
  /quit              exit
anything else is sent as a message to the open channel";

struct Options {
    use_token: bool,
    light_terminal: bool,
    logout: bool,
}

impl Options {
    fn parse() -> Result<Self> {
        let mut options = Self {
            use_token: false,
            light_terminal: false,
            logout: false,
        };
        for arg in std::env::args().skip(1) {
            match arg.as_str() {
                "--token" => options.use_token = true,
                "--light-terminal" => options.light_terminal = true,
                "--logout" => options.logout = true,
                "-h" | "--help" => {
                    println!(
                        "usage: wispcord-cli [--token] [--light-terminal] [--logout]\n\n\
                         The login is saved in the OS credential store and reused.\n\n  \
                         --token           paste a token instead of scanning a QR code\n  \
                         --light-terminal  draw the QR code for a light background\n  \
                         --logout          forget the saved login and exit"
                    );
                    std::process::exit(0);
                }
                other => bail!("unknown argument: {other} (try --help)"),
            }
        }
        Ok(options)
    }
}

#[derive(Default)]
struct State {
    guilds: Vec<Guild>,
    dms: Vec<Channel>,
    listed: Vec<Channel>,
    open: Option<Channel>,
}

impl State {
    fn channel_name(&self, channel_id: &str) -> String {
        self.guilds
            .iter()
            .flat_map(|g| &g.channels)
            .chain(&self.dms)
            .find(|c| c.id == channel_id)
            .map(|c| c.label())
            .unwrap_or_else(|| channel_id.to_owned())
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("WISPCORD_LOG")
                .unwrap_or_else(|_| "warn".into()),
        )
        .with_writer(std::io::stderr)
        .init();

    let options = Options::parse()?;
    if options.logout {
        storage::clear().context("removing the saved login failed")?;
        println!("Saved login removed.");
        return Ok(());
    }

    let (token, http, me) = login(&options).await?;
    println!("Logged in as {} ({})", me.display_name(), me.username);
    println!("Connecting to the gateway...");

    let mut events = gateway::spawn(token);
    let mut stdin = BufReader::new(tokio::io::stdin()).lines();
    let mut state = State::default();

    loop {
        tokio::select! {
            event = events.recv() => match event {
                Some(Event::Ready(ready)) => on_ready(&mut state, *ready),
                Some(Event::MessageCreate(message)) => on_message(&state, &message),
                Some(Event::Closed(err)) => bail!("gateway disconnected: {err}"),
                None => break,
            },
            line = stdin.next_line() => {
                let Some(line) = line? else { break };
                if !handle_input(&mut state, &http, line.trim()).await? {
                    break;
                }
            }
        }
    }
    Ok(())
}

/// Reuses the saved token when it still works, otherwise logs in and saves
/// the new one.
async fn login(options: &Options) -> Result<(Token, Http, User)> {
    if !options.use_token {
        match storage::load() {
            Ok(Some(token)) => {
                let http = Http::new(&token)?;
                match http.current_user().await {
                    Ok(me) => return Ok((token, http, me)),
                    Err(Error::InvalidToken) => {
                        println!("The saved login has expired, logging in again.");
                        let _ = storage::clear();
                    }
                    Err(err) => return Err(err).context("checking the saved login failed"),
                }
            }
            Ok(None) => {}
            Err(err) => eprintln!("warning: couldn't read the saved login: {err}"),
        }
    }

    let token = if options.use_token {
        let token = Token::new(rpassword::prompt_password(
            "Paste token (input is hidden): ",
        )?);
        if token.is_empty() {
            bail!("no token given");
        }
        token
    } else {
        qr_login(options.light_terminal).await?
    };

    let http = Http::new(&token)?;
    let me = http
        .current_user()
        .await
        .context("checking the token failed")?;
    if let Err(err) = storage::save(&token) {
        eprintln!("warning: couldn't save the login, you'll have to log in again next time: {err}");
    }
    Ok((token, http, me))
}

async fn qr_login(light_terminal: bool) -> Result<Token> {
    println!("Generating a login key...");
    let token = remote::login(|event| match event {
        RemoteAuthEvent::QrCode { url } => {
            println!("\nScan this with the Discord mobile app (Settings > Scan QR Code):\n");
            println!("{}", render_qr(&url, light_terminal));
            println!("{url}\n");
        }
        RemoteAuthEvent::Scanned(user) => {
            println!(
                "Scanned by {}. Confirm the login on your phone.",
                user.username
            );
        }
    })
    .await?;
    Ok(token)
}

fn render_qr(url: &str, light_terminal: bool) -> String {
    let Ok(code) = QrCode::new(url.as_bytes()) else {
        return "(couldn't draw the QR code, open the link below on your phone instead)".into();
    };
    // Block characters are drawn in the foreground colour, so on a dark
    // terminal the colours have to be swapped for the code to scan.
    let (dark, light) = if light_terminal {
        (Dense1x2::Dark, Dense1x2::Light)
    } else {
        (Dense1x2::Light, Dense1x2::Dark)
    };
    code.render::<Dense1x2>()
        .dark_color(dark)
        .light_color(light)
        .quiet_zone(true)
        .build()
}

fn on_ready(state: &mut State, ready: Ready) {
    state.guilds = ready.guilds;
    state.dms = ready.private_channels;
    println!(
        "Ready: {} servers, {} DMs. Type /help for commands.",
        state.guilds.len(),
        state.dms.len()
    );
    print_servers(state);
}

fn on_message(state: &State, message: &Message) {
    match &state.open {
        Some(open) if open.id == message.channel_id => print_message(message),
        _ if message.guild_id.is_none() => println!(
            "(new DM from {} in {})",
            message.author.display_name(),
            state.channel_name(&message.channel_id)
        ),
        _ => {}
    }
}

/// Returns `false` when the user wants to quit.
async fn handle_input(state: &mut State, http: &Http, line: &str) -> Result<bool> {
    let (command, arg) = line.split_once(' ').unwrap_or((line, ""));
    match command {
        "" => {}
        "/quit" | "/exit" => return Ok(false),
        "/help" => println!("{HELP}"),
        "/servers" => print_servers(state),
        "/channels" => match pick(arg, state.guilds.len()) {
            Some(i) => {
                let mut channels: Vec<Channel> = state.guilds[i]
                    .channels
                    .iter()
                    .filter(|c| c.kind.is_text())
                    .cloned()
                    .collect();
                channels.sort_by_key(|c| c.position);
                list_channels(state, channels);
            }
            None => println!("usage: /channels <server number>"),
        },
        "/dms" => {
            let dms = state.dms.clone();
            list_channels(state, dms);
        }
        "/open" => match pick(arg, state.listed.len()) {
            Some(i) => {
                let channel = state.listed[i].clone();
                println!("--- {} ---", channel.label());
                match http.messages(&channel.id, 20).await {
                    Ok(messages) => messages.iter().rev().for_each(print_message),
                    Err(err) => println!("couldn't load messages: {err}"),
                }
                state.open = Some(channel);
            }
            None => println!("usage: /open <channel number from the last list>"),
        },
        _ if line.starts_with('/') => println!("unknown command, try /help"),
        _ => match &state.open {
            Some(channel) => {
                if let Err(err) = http.send_message(&channel.id, line).await {
                    println!("send failed: {err}");
                }
            }
            None => println!("no channel open, use /open first"),
        },
    }
    Ok(true)
}

/// Parses a 1-based list number into an index.
fn pick(arg: &str, len: usize) -> Option<usize> {
    let n: usize = arg.trim().parse().ok()?;
    (1..=len).contains(&n).then(|| n - 1)
}

fn print_servers(state: &State) {
    for (i, guild) in state.guilds.iter().enumerate() {
        println!("{:>3}. {}", i + 1, guild.name());
    }
}

fn list_channels(state: &mut State, channels: Vec<Channel>) {
    for (i, channel) in channels.iter().enumerate() {
        println!("{:>3}. {}", i + 1, channel.label());
    }
    if channels.is_empty() {
        println!("(nothing here)");
    }
    state.listed = channels;
}

fn print_message(message: &Message) {
    // Timestamps are UTC ISO 8601; HH:MM sits at bytes 11..16.
    let time = message.timestamp.get(11..16).unwrap_or("--:--");
    println!(
        "[{time}] {}: {}",
        message.author.display_name(),
        message.content
    );
    for attachment in &message.attachments {
        println!("        [{}] {}", attachment.filename, attachment.url);
    }
}
