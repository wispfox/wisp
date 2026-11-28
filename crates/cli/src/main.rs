use anyhow::{bail, Context, Result};
use qrcode::render::unicode::Dense1x2;
use qrcode::QrCode;
use tokio::io::{AsyncBufReadExt, BufReader};
use wispcord_core::auth::remote::{self, RemoteAuthEvent};
use wispcord_core::auth::storage;
use wispcord_core::gateway::{self, Event, GatewayHandle};
use wispcord_core::http::{Http, MessagesAnchor};
use wispcord_core::model::{ChannelKind, Id, Message, User};
use wispcord_core::store::Store;
use wispcord_core::{Error, Token};

const HELP: &str = "\
commands:
  /servers           list servers
  /channels <n>      list channels in server n
  /dms               list direct messages
  /open <n>          open channel n from the last list and show recent messages
  /more              load older messages in the open channel
  /reconnect         drop the connection and resume it (for testing)
  /help              show this
  /quit              exit
anything else is sent as a message to the open channel";

/// Messages fetched when opening a channel or scrolling back.
const PAGE_SIZE: u8 = 50;
/// Messages printed when opening a channel.
const SHOWN_ON_OPEN: usize = 25;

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

struct App {
    store: Store,
    http: Http,
    gateway: GatewayHandle,
    /// Channel ids from the last numbered list.
    listed: Vec<Id>,
    open: Option<Id>,
    seen_ready: bool,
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

    let (gateway, mut events) = gateway::spawn(token);
    let mut app = App {
        store: Store::new(),
        http,
        gateway,
        listed: Vec::new(),
        open: None,
        seen_ready: false,
    };
    let mut stdin = BufReader::new(tokio::io::stdin()).lines();

    loop {
        tokio::select! {
            event = events.recv() => match event {
                Some(event) => on_event(&mut app, event)?,
                None => break,
            },
            line = stdin.next_line() => {
                let Some(line) = line? else { break };
                if !handle_input(&mut app, line.trim()).await? {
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

fn on_event(app: &mut App, event: Event) -> Result<()> {
    let is_open = |channel_id: &str| app.open.as_deref() == Some(channel_id);

    // Grab what we need about a deleted message before the store forgets it.
    let deleted_author = match &event {
        Event::MessageDelete(delete) if is_open(&delete.channel_id) => Some(
            app.store
                .messages(&delete.channel_id)
                .find(|m| m.id == delete.id)
                .map(|m| m.author.display_name().to_owned()),
        ),
        _ => None,
    };

    app.store.apply(&event);

    match event {
        Event::Ready(_) => {
            if app.seen_ready {
                println!("Reconnected with a new session.");
            } else {
                println!(
                    "Ready: {} servers, {} DMs. Type /help for commands.",
                    app.store.guilds().count(),
                    app.store.dms().len()
                );
                print_servers(&app.store);
            }
            app.seen_ready = true;
            if app
                .open
                .as_deref()
                .is_some_and(|id| app.store.channel(id).is_none())
            {
                println!("The open channel is gone.");
                app.open = None;
            }
        }
        Event::Resumed => println!("Reconnected."),
        Event::Reconnecting {
            attempt,
            delay,
            reason,
        } => println!(
            "Connection lost ({reason}). Reconnecting in {:.1}s (attempt {attempt})...",
            delay.as_secs_f64()
        ),
        Event::MessageCreate(message) => {
            if is_open(&message.channel_id) {
                print_message(&message);
            } else if message.guild_id.is_none() {
                let channel = app
                    .store
                    .channel(&message.channel_id)
                    .map(|c| c.label())
                    .unwrap_or_else(|| message.channel_id.clone());
                println!(
                    "(new DM from {} in {channel})",
                    message.author.display_name()
                );
            }
        }
        Event::MessageUpdate(update) if is_open(&update.channel_id) && update.content.is_some() => {
            if let Some(message) = app
                .store
                .messages(&update.channel_id)
                .find(|m| m.id == update.id)
            {
                println!(
                    "(edited) {}: {}",
                    message.author.display_name(),
                    message.content
                );
            }
        }
        Event::MessageDelete(_) => {
            if let Some(author) = deleted_author {
                match author {
                    Some(author) => println!("(a message from {author} was deleted)"),
                    None => println!("(a message was deleted)"),
                }
            }
        }
        Event::Closed(err) => bail!("gateway disconnected: {err}"),
        _ => {}
    }
    Ok(())
}

/// Returns `false` when the user wants to quit.
async fn handle_input(app: &mut App, line: &str) -> Result<bool> {
    let (command, arg) = line.split_once(' ').unwrap_or((line, ""));
    match command {
        "" => {}
        "/quit" | "/exit" => return Ok(false),
        "/help" => println!("{HELP}"),
        "/servers" => print_servers(&app.store),
        "/channels" => {
            let guild_id = pick(arg, app.store.guilds().count())
                .and_then(|i| app.store.guilds().nth(i))
                .map(|g| g.id.clone());
            match guild_id {
                Some(id) => list_guild_channels(app, &id),
                None => println!("usage: /channels <server number>"),
            }
        }
        "/dms" => list_dms(app),
        "/open" => match pick(arg, app.listed.len()) {
            Some(i) => {
                let id = app.listed[i].clone();
                open_channel(app, &id).await;
            }
            None => println!("usage: /open <channel number from the last list>"),
        },
        "/more" => load_older(app).await,
        "/reconnect" => {
            if !app.gateway.reconnect() {
                println!("the gateway isn't running");
            }
        }
        _ if line.starts_with('/') => println!("unknown command, try /help"),
        _ => match app.open.clone() {
            Some(channel_id) if !app.store.can_send(&channel_id) => {
                println!("you can't send messages in this channel");
            }
            Some(channel_id) => {
                if let Err(err) = app.http.send_message(&channel_id, line).await {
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

fn print_servers(store: &Store) {
    for (i, guild) in store.guilds().enumerate() {
        let note = if guild.unavailable {
            " (unavailable)"
        } else {
            ""
        };
        println!("{:>3}. {}{note}", i + 1, guild.name);
    }
}

fn list_guild_channels(app: &mut App, guild_id: &str) {
    let mut listed = Vec::new();
    let channels = app.store.guild_channels(guild_id);
    for (i, channel) in channels.iter().enumerate() {
        match channel.kind {
            ChannelKind::Category => {
                // Only show a category if something in it is visible.
                let has_visible = channels[i + 1..]
                    .iter()
                    .take_while(|c| c.kind != ChannelKind::Category)
                    .any(|c| app.store.can_view(&c.id));
                if has_visible {
                    println!("  {}", channel.label().to_uppercase());
                }
            }
            _ if !app.store.can_view(&channel.id) => {}
            ChannelKind::GuildVoice | ChannelKind::Stage => {
                listed.push(channel.id.clone());
                let members = voice_member_names(&app.store, &channel.id);
                let who = if members.is_empty() {
                    String::new()
                } else {
                    format!(": {}", members.join(", "))
                };
                println!("{:>3}. [voice] {}{who}", listed.len(), channel.label());
            }
            kind if kind.is_text() => {
                listed.push(channel.id.clone());
                let note = if app.store.can_send(&channel.id) {
                    ""
                } else {
                    " (read only)"
                };
                println!("{:>3}. #{}{note}", listed.len(), channel.label());
            }
            _ => {}
        }
    }
    if listed.is_empty() {
        println!("(no channels you can see)");
    }
    app.listed = listed;
}

fn list_dms(app: &mut App) {
    let dms: Vec<(Id, String)> = app
        .store
        .dms()
        .iter()
        .map(|c| (c.id.clone(), c.label()))
        .collect();
    for (i, (_, label)) in dms.iter().enumerate() {
        println!("{:>3}. {label}", i + 1);
    }
    if dms.is_empty() {
        println!("(no DMs)");
    }
    app.listed = dms.into_iter().map(|(id, _)| id).collect();
}

fn voice_member_names(store: &Store, channel_id: &str) -> Vec<String> {
    store
        .voice_members(channel_id)
        .iter()
        .map(|state| {
            let user = state
                .member
                .as_ref()
                .and_then(|m| m.user.as_ref())
                .or_else(|| store.user(&state.user_id));
            let name = user.map_or_else(|| state.user_id.clone(), |u| u.display_name().to_owned());
            let muted = if state.self_deaf || state.deaf {
                " (deafened)"
            } else if state.self_mute || state.mute {
                " (muted)"
            } else {
                ""
            };
            format!("{name}{muted}")
        })
        .collect()
}

async fn open_channel(app: &mut App, channel_id: &str) {
    let Some(channel) = app.store.channel(channel_id) else {
        println!("that channel is gone");
        return;
    };
    let label = channel.label();
    if matches!(channel.kind, ChannelKind::GuildVoice | ChannelKind::Stage) {
        let members = voice_member_names(&app.store, channel_id);
        println!("--- [voice] {label} ---");
        if members.is_empty() {
            println!("(nobody is here)");
        } else {
            println!("in the call: {}", members.join(", "));
        }
        println!("(joining voice isn't supported yet)");
        return;
    }

    println!("--- {label} ---");
    match app
        .http
        .messages(channel_id, MessagesAnchor::Latest, PAGE_SIZE)
        .await
    {
        Ok(history) => app.store.insert_history(channel_id, history),
        Err(err) => println!("couldn't load messages: {err}"),
    }
    let messages: Vec<&Message> = app.store.messages(channel_id).collect();
    let skip = messages.len().saturating_sub(SHOWN_ON_OPEN);
    messages[skip..].iter().for_each(|m| print_message(m));
    if !app.store.can_send(channel_id) {
        println!("(you can read this channel but not send messages)");
    }
    app.open = Some(channel_id.to_owned());
}

async fn load_older(app: &mut App) {
    let Some(channel_id) = app.open.clone() else {
        println!("no channel open, use /open first");
        return;
    };
    let Some(oldest) = app.store.oldest_message_id(&channel_id).map(str::to_owned) else {
        println!("(no older messages)");
        return;
    };
    let history = match app
        .http
        .messages(&channel_id, MessagesAnchor::Before(&oldest), PAGE_SIZE)
        .await
    {
        Ok(history) => history,
        Err(err) => {
            println!("couldn't load messages: {err}");
            return;
        }
    };
    if history.is_empty() {
        println!("(no older messages)");
        return;
    }
    println!("--- {} older messages ---", history.len());
    history.iter().rev().for_each(print_message);
    println!("--- end of older messages ---");
    app.store.insert_history(&channel_id, history);
}

fn print_message(message: &Message) {
    // Timestamps are UTC ISO 8601; HH:MM sits at bytes 11..16.
    let time = message.timestamp.get(11..16).unwrap_or("--:--");
    let edited = if message.edited_timestamp.is_some() {
        " (edited)"
    } else {
        ""
    };
    println!(
        "[{time}] {}: {}{edited}",
        message.author.display_name(),
        message.content
    );
    for attachment in &message.attachments {
        println!("        [{}] {}", attachment.filename, attachment.url);
    }
    if !message.reactions.is_empty() {
        let reactions: Vec<String> = message
            .reactions
            .iter()
            .map(|r| {
                let mine = if r.me { "*" } else { "" };
                format!("{} {}{mine}", r.emoji.label(), r.count)
            })
            .collect();
        println!("        reactions: {}", reactions.join(", "));
    }
}
