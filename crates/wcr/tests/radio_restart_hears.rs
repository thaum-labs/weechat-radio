//! A station whose radio restarts (a preset change restarts modem73, and so
//! does `wcr restart`) hears the air again straight away, even when nothing
//! else wakes it: no IRC client, no hub, no LAN.
//!
//! Android, 2026-11-28: the phone switched to vhf-fast at start, which
//! restarts modem73. It went on keying its mail gateway asks, modem73 decoded
//! the gateway's reply, but the station never saw it ("No mail gateway
//! heard", nothing on the heard list) until a LAN frame happened to wake it.

#[path = "common/watchdog.rs"]
mod common_watchdog;
use common_watchdog::{watchdog, TEST_LIMIT};
use std::path::PathBuf;
use std::time::Duration;
use wcr::config::Config;
use wcr::modes::Mode;

fn scratch() -> PathBuf {
    let p = std::env::temp_dir().join(format!("wcr-restart-hears-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

async fn free_port() -> u16 {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    l.local_addr().unwrap().port()
}

async fn status(port: u16) -> Option<serde_json::Value> {
    reqwest::get(format!("http://127.0.0.1:{port}/status"))
        .await
        .ok()?
        .json()
        .await
        .ok()
}

async fn traffic(port: u16) -> String {
    match reqwest::get(format!("http://127.0.0.1:{port}/traffic")).await {
        Ok(r) => r.text().await.unwrap_or_default(),
        Err(_) => String::new(),
    }
}

/// Wait until `/status` says the radio is up after `starts` starts.
async fn wait_radio_up(port: u16, starts: u64) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while tokio::time::Instant::now() < deadline {
        if let Some(v) = status(port).await {
            let n = v["radio_starts"].as_u64().unwrap_or(0);
            let down = v["modem_down"].as_str().unwrap_or("x");
            if n >= starts && down.is_empty() {
                return;
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the radio never came up (start {starts})");
}

/// A gateway's reply to a mail gateway ask, as it goes on the air.
fn gateway_reply(nonce: &str) -> Vec<u8> {
    format!("WCRM\t9\t{nonce}\t0\t1\t{{\"f\":\"G4GWY\",\"d\":\"M7TJF/M\"}}\ts=9.0 g=IO81UF")
        .into_bytes()
}

/// Put `frame` on the air and wait up to 5 s for the station's traffic log
/// to show it.
async fn heard(air: &wcr::sim::SharedAir, port: u16, frame: Vec<u8>, id: &str) -> bool {
    air.send(frame);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        if traffic(port).await.contains(&id[..8]) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    false
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_station_hears_the_air_again_after_its_radio_restarts() {
    let _hang = watchdog(TEST_LIMIT);
    let home = scratch();
    let air = wcr::sim::SharedAir::new(0.0);
    let (kiss, ctrl) = wcr::sim::mock_modem73_free(air.clone()).await.unwrap();
    let (irc, http) = (free_port().await, free_port().await);
    let mut cfg = Config {
        callsign: "M7TJF/M".into(),
        grid: "IO81UF".into(),
        mode: Mode::Radio,
        hub: wcr::config::HubConfig {
            url: String::new(),
            ..Default::default()
        },
        telemetry: wcr::config::TelemetryConfig {
            url: String::new(),
            ..Default::default()
        },
        lan: wcr::config::LanConfig {
            discovery: false,
            ..Default::default()
        },
        modem: wcr::config::ModemConfig {
            manage: false,
            ptt: "none".into(),
            ..Default::default()
        },
        store: wcr::config::StoreConfig {
            path: home.join("store.db"),
            identity_key: home.join("identity.key"),
            ..Default::default()
        },
        ..Default::default()
    };
    cfg.irc.bind = format!("127.0.0.1:{irc}");
    cfg.status.bind = format!("127.0.0.1:{http}");
    cfg.modem.host = "127.0.0.1".into();
    cfg.modem.kiss_port = kiss;
    cfg.modem.control_port = ctrl;
    cfg.modem.preset = "vhf-fm".into();
    cfg.rf.startup_hold_s = 0;
    cfg.normalize();
    let node = tokio::spawn(async move { wcr::node::run_node(cfg, false).await });
    wait_radio_up(http, 1).await;

    // The rig works: a reply on the air reaches the station.
    assert!(
        heard(
            &air,
            http,
            gateway_reply("aaaa111100000001"),
            "aaaa111100000001"
        )
        .await,
        "the station did not hear the air before any restart: {}",
        traffic(http).await
    );

    // Restart the radio, as a preset change does.
    let r = reqwest::Client::new()
        .post(format!("http://127.0.0.1:{http}/radio/restart"))
        .header(wcr::node::RADIO_RESTART_HEADER, "1")
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success(), "restart refused: {}", r.status());
    wait_radio_up(http, 2).await;
    tokio::time::sleep(Duration::from_millis(300)).await;

    let ok = heard(
        &air,
        http,
        gateway_reply("bbbb222200000002"),
        "bbbb222200000002",
    )
    .await;
    node.abort();
    assert!(
        ok,
        "after the radio restarted the station heard nothing on the air: {}",
        traffic(http).await
    );
}
