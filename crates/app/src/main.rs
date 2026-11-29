mod app;
mod chat;
mod images;
mod login;
mod rich;
mod tasks;
mod theme;

fn main() -> iced::Result {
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
        .window_size((1200.0, 760.0))
        .run()
}
