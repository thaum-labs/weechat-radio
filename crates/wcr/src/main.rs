//! SPDX-License-Identifier: Apache-2.0

use clap::Parser;
use tracing_subscriber::EnvFilter;
use wcr::cli::{Cli, Command, HubAdmin, ServiceAction, WebAction};
use wcr::config::Config;
use wcr::error::Result;

#[cfg(not(target_os = "macos"))]
#[tokio::main]
async fn main() {
    init_tracing();
    if let Err(e) = real_main(Cli::parse()).await {
        exit_with(e);
    }
}

/// macOS: IOBluetooth delivers the radio's data to the main thread's run
/// loop, so the main thread serves that loop and the station runs on a
/// worker thread (QA #237). `wcr gui` keeps the main thread for its window,
/// whose event loop serves the run loop itself.
#[cfg(target_os = "macos")]
fn main() {
    init_tracing();
    let cli = Cli::parse();
    let gui = matches!(cli.cmd, Command::Gui { .. });
    let run = move || {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .map_err(wcr::Error::from)
            .and_then(|rt| rt.block_on(real_main(cli)))
    };
    let result = if gui {
        run()
    } else {
        wcr::main_loop::run_with_main_loop(run)
    };
    if let Err(e) = result {
        exit_with(e);
    }
}

fn init_tracing() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_target(false)
        .try_init();
}

fn exit_with(e: wcr::Error) -> ! {
    eprintln!("{} {e}", wcr::ui_style::err().apply_to("ERR"));
    std::process::exit(1);
}

async fn real_main(cli: Cli) -> Result<()> {
    wcr::restart::remember_install_exe();
    let cfg_path = cli.config.clone().unwrap_or_else(Config::default_path);
    // Commands that change a setting save it to this file, not the default.
    Config::set_active_path(&cfg_path);
    match cli.cmd {
        Command::Setup => {
            wcr::setup::run_wizard(&cfg_path)?;
        }
        Command::Node => {
            let mut cfg = load_cfg(&cfg_path)?;
            carry_over_tx_level(&mut cfg, &cfg_path);
            tokio::select! {
                r = wcr::node::run_node(cfg, false) => r?,
                _ = stop_signal() => {
                    // Exiting here skips the drop that ends modem73.
                    wcr::modem::supervise::stop_managed();
                    // Close the radio's Bluetooth audio channel cleanly, so
                    // the next start does not find it half open (QA #402).
                    wcr::btaudio::shutdown(std::time::Duration::from_secs(3));
                }
            }
        }
        Command::Tui => {
            let cfg = load_cfg(&cfg_path)?;
            wcr::tui::run(&cfg).await?;
        }
        Command::Hub { bind, admin } => {
            if let Some(HubAdmin::Admin { cmd }) = admin {
                match cmd {
                    wcr::cli::AdminCmd::Callsign { cmd } => match cmd {
                        wcr::cli::CallsignAdmin::Release { call } => {
                            let db = wcr::telemetry::TelemetryDb::open(&data_telemetry())?;
                            db.release_callsign(&call)?;
                            println!("released {call}");
                        }
                        wcr::cli::CallsignAdmin::Reassign { call, pubkey_hex } => {
                            let db = wcr::telemetry::TelemetryDb::open(&data_telemetry())?;
                            db.release_callsign(&call)?;
                            let pk = hex::decode(&pubkey_hex)
                                .map_err(|e| wcr::Error::Msg(e.to_string()))?;
                            if pk.len() != 32 {
                                return Err(wcr::Error::Msg(
                                    "public key must be 32 bytes hex".into(),
                                ));
                            }
                            let mut a = [0u8; 32];
                            a.copy_from_slice(&pk);
                            db.bind_callsign(&call, &a)?;
                            println!("reassigned {call}");
                        }
                    },
                }
                return Ok(());
            }
            let store = std::sync::Arc::new(wcr::store::Store::open(
                &wcr::config::default_data_dir().join("hub.db"),
                72,
                50_000,
            )?);
            let tel = std::sync::Arc::new(wcr::telemetry::TelemetryDb::open(&data_telemetry())?);
            let keys = wcr::proto::load_or_create(&Config::key_path())?;
            wcr::net::run_hub(&bind, store, tel, keys).await?;
        }
        Command::Service { action } => {
            wcr::ui_style::panel("WEECHAT RADIO", "SERVICE");
            match action {
                ServiceAction::Install => println!("{}", wcr::service::install()?),
                ServiceAction::Uninstall => println!("{}", wcr::service::uninstall()?),
                ServiceAction::Status => println!("{}", wcr::service::status()?),
            }
        }
        Command::Update { rc, test_rollback } => {
            wcr::ui_style::panel("WEECHAT RADIO", "UPDATE");
            println!(
                "{}",
                wcr::update_cli::update(&cfg_path, rc, test_rollback).await?
            );
        }
        Command::Status => {
            wcr::ui_style::panel("WEECHAT RADIO", "STATUS");
            println!("{}", wcr::update_cli::status(&cfg_path).await?);
        }
        Command::Restart => {
            wcr::ui_style::panel("WEECHAT RADIO", "RESTART");
            println!("{}", wcr::update_cli::restart(&cfg_path).await?);
        }
        Command::Help { topic } => {
            print!("{}", wcr::help::render(topic.as_deref()));
            if !wcr::help::topic_found(topic.as_deref()) {
                std::process::exit(1);
            }
        }
        Command::Gui { ui_layout } => {
            #[cfg(feature = "desktop")]
            {
                if let Some(layout) = &ui_layout {
                    wcr::gui::set_layout_override(layout);
                }
                wcr::gui::run()?;
            }
            // The Linux release `wcr` is headless (it must start on a Pi
            // without GTK), so it hands over to `wcr-gui` next to it.
            #[cfg(not(feature = "desktop"))]
            {
                let gui = std::env::current_exe()
                    .map(|p| p.with_file_name(format!("wcr-gui{}", std::env::consts::EXE_SUFFIX)))
                    .ok()
                    .filter(|p| p.is_file());
                let Some(gui) = gui else {
                    return Err(wcr::Error::Msg(
                        "this build has no desktop GUI and no wcr-gui next to it; install the official release or build with --features desktop"
                            .into(),
                    ));
                };
                let mut cmd = std::process::Command::new(&gui);
                cmd.arg("-c").arg(&cfg_path);
                if let Some(layout) = &ui_layout {
                    cmd.arg("--ui-layout").arg(layout);
                }
                let status = cmd.status()?;
                if !status.success() {
                    std::process::exit(status.code().unwrap_or(1));
                }
            }
        }
        Command::Weechat { configure } => {
            wcr::ui_style::panel("WEECHAT RADIO", "WEECHAT");
            wcr::weechat_app::run(configure, &cfg_path)?;
        }
        Command::Web { action, page_only } => match action {
            None if page_only => {
                // Beside the desktop app: stop with it (its pipe to our
                // stdin closes when it ends), or on Ctrl-C.
                let stop = async {
                    tokio::select! {
                        _ = stop_signal() => {}
                        _ = stdin_closed() => {}
                    }
                };
                wcr::web::run(&cfg_path, true, stop).await?
            }
            None => wcr::web::run(&cfg_path, false, stop_signal()).await?,
            Some(WebAction::Password) => wcr::web::set_password(&cfg_path)?,
            Some(WebAction::Install) => wcr::web::install(&cfg_path)?,
        },
        Command::Webui { host, no_open, qr } => {
            wcr::webui::run(&cfg_path, wcr::webui::Opts { host, no_open, qr }).await?;
        }
        Command::Tnc { action } => {
            wcr::ui_style::panel("WEECHAT RADIO", "TNC");
            wcr::tnc::cli::run(action, &cfg_path)?;
        }
        Command::E2e { kind } => match kind {
            wcr::cli::E2eCmd::Lan {
                timeout,
                port,
                hub_port,
            } => {
                wcr::e2e::run_lan(timeout, port, hub_port).await?;
            }
            wcr::cli::E2eCmd::Radio { timeout } => {
                wcr::e2e::run_radio(timeout).await?;
            }
        },
    }
    Ok(())
}

/// Resolves when stdin reaches its end (the process that started us ended).
async fn stdin_closed() {
    use tokio::io::AsyncReadExt;
    let mut stdin = tokio::io::stdin();
    let mut buf = [0u8; 64];
    while let Ok(n) = stdin.read(&mut buf).await {
        if n == 0 {
            return;
        }
    }
}

fn load_cfg(path: &std::path::Path) -> Result<Config> {
    if !path.exists() {
        return Err(wcr::Error::config(format!(
            "no config at {}. Run `wcr setup` first.",
            path.display()
        )));
    }
    Config::load(path)
}

/// #247: take a TX level modem73 kept from before wcr.toml saved one, once.
fn carry_over_tx_level(cfg: &mut Config, cfg_path: &std::path::Path) {
    let text = std::fs::read_to_string(cfg_path).unwrap_or_default();
    let Some(settings) =
        wcr::levels::modem73_settings_path().and_then(|p| std::fs::read_to_string(p).ok())
    else {
        return;
    };
    if let Some(db) = wcr::levels::carried_over_tx_level(&text, &settings) {
        cfg.modem.tx_level_db = db;
        match cfg.save(cfg_path) {
            Ok(()) => {
                eprintln!("TX level {db:+.1} dB carried over from modem73's settings into wcr.toml")
            }
            Err(e) => eprintln!("TX level {db:+.1} dB from modem73's settings, not saved: {e}"),
        }
    }
}

fn data_telemetry() -> std::path::PathBuf {
    wcr::config::default_data_dir().join("telemetry.db")
}

/// Ctrl-C, or SIGTERM from `kill` or a service manager.
async fn stop_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = term.recv() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}
