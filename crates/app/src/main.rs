mod app;
mod chat;
mod embed;
mod icons;
mod images;
mod login;
mod picker;
mod platform;
mod rich;
mod selectable;
mod settings;
mod suggest;
mod tasks;
mod theme;

fn main() -> iced::Result {
    platform::prepare_graphics();
    let _ = rustls::crypto::ring::default_provider().install_default();
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("WISP_LOG")
                .unwrap_or_else(|_| "warn".into()),
        )
        .with_writer(std::io::stderr)
        .init();

    iced::application(app::App::new, app::App::update, app::App::view)
        .title("Wisp")
        .theme(app::App::theme)
        .subscription(app::App::subscription)
        .font(theme::FONT_BYTES)
        .default_font(theme::FONT)
        .window_size((1200.0, 760.0))
        .run()
}
