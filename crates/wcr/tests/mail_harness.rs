//! Radio-plus mail over a timed modem73: a sender (1) and an internet-radio
//! gateway (2) that hear each other, on hf-poor, with a mock hub that accepts
//! the gateway's post the way Resend would.
//!
//! The mock modem behaves like upstream modem73: `tx_frame_count` stays 0,
//! frames take real airtime from a serial queue, the transmit mode is global,
//! and a station cannot hear while it keys.

#[path = "common/watchdog.rs"]
mod common_watchdog;
use common_watchdog::{watchdog, TEST_LIMIT};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use wcr::config::Config;
use wcr::modes::Mode;
use wcr::sim::{LinkDrop, TimedLog, TimedOpts};

const SENDER: &str = "M7SND";
const GATEWAY: &str = "G4GW";

fn scratch(name: &str) -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let p = std::env::temp_dir().join(format!("wcr-mail-{name}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

/// Reserved ports are free again until the nodes bind them, and the mock
/// modems and hub of a pair starting alongside can be given one. A node whose
/// status port is taken runs without it, and its mail never shows as started.
/// Pairs start one at a time.
fn setup_lock() -> &'static tokio::sync::Mutex<()> {
    static LOCK: std::sync::LazyLock<tokio::sync::Mutex<()>> =
        std::sync::LazyLock::new(|| tokio::sync::Mutex::new(()));
    &LOCK
}

async fn reserve_ports(n: usize) -> Vec<u16> {
    let mut held = Vec::with_capacity(n);
    for _ in 0..n {
        held.push(tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap());
    }
    let ports = held
        .iter()
        .map(|l| l.local_addr().unwrap().port())
        .collect();
    drop(held);
    ports
}

/// Waits for a node's status port. Fails early with the node's own error if it
/// stopped (an IRC port taken by another test's connection), and after `secs`
/// if it never listened (status port taken, or a slow runner).
async fn wait_listening(
    port: u16,
    node: &mut tokio::task::JoinHandle<wcr::error::Result<()>>,
    secs: u64,
) -> Result<(), String> {
    let addr = format!("127.0.0.1:{port}");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(secs);
    while tokio::time::Instant::now() < deadline {
        if TcpStream::connect(&addr).await.is_ok() {
            return Ok(());
        }
        if node.is_finished() {
            return Err(match node.await {
                Ok(Ok(())) => format!("node for {addr} stopped before listening"),
                Ok(Err(e)) => format!("node for {addr} failed to start: {e}"),
                Err(e) => format!("node for {addr} panicked: {e}"),
            });
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    Err(format!("timed out after {secs} s waiting for {addr}"))
}

/// Every station answers `/mail/tab` and its modem reports an audio level,
/// so the KISS link is open before the first compose. Waiting for mail
/// alone once let macOS CI compose into "Radio is not running." (#271).
async fn wait_mail_and_radio(status: &[u16]) {
    // Room for a slow runner: msrv CI once gave up at 30 s (#170).
    let deadline = Instant::now() + Duration::from_secs(120);
    while Instant::now() < deadline {
        let mut ok = true;
        for p in status {
            let r = reqwest::get(format!("http://127.0.0.1:{p}/mail/tab")).await;
            ok &= r.is_ok_and(|r| r.status().is_success());
            let label = match reqwest::get(format!("http://127.0.0.1:{p}/status")).await {
                Ok(r) => r
                    .json::<serde_json::Value>()
                    .await
                    .ok()
                    .and_then(|v| {
                        v.get("audio_label")
                            .and_then(|x| x.as_str())
                            .map(str::to_string)
                    })
                    .unwrap_or_default(),
                Err(_) => String::new(),
            };
            ok &= matches!(label.as_str(), "low" | "good" | "hot");
        }
        if ok {
            return;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    panic!("mail or radio never started");
}

#[allow(clippy::too_many_arguments)]
fn station_cfg(
    callsign: &str,
    home: &Path,
    mode: Mode,
    kiss: u16,
    ctrl: u16,
    irc: u16,
    status: u16,
    hub: &str,
) -> Config {
    let mut cfg = Config {
        callsign: callsign.into(),
        grid: "IO91WM".into(),
        mode,
        hub: wcr::config::HubConfig {
            url: hub.into(),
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
    cfg.status.bind = format!("127.0.0.1:{status}");
    cfg.modem.host = "127.0.0.1".into();
    cfg.modem.kiss_port = kiss;
    cfg.modem.control_port = ctrl;
    cfg.modem.preset = "hf-poor".into();
    cfg.rf.turnaround_ms = 0;
    cfg.rf.retry_jitter = false;
    cfg.rf.frequency_khz = 7_074;
    cfg.gateway.third_party = "allow".into();
    if mode == Mode::RadioPlus {
        cfg.mail.gateway = GATEWAY.into();
    }
    cfg.normalize();
    cfg
}

/// Accepts every `/api/v1/mail/send` after `delay` (the hub's own post to
/// Resend) and keeps the JSON bodies.
async fn mock_hub(posts: Arc<Mutex<Vec<serde_json::Value>>>, delay: Duration) -> u16 {
    use axum::routing::post;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let app = axum::Router::new().route(
        "/api/v1/mail/send",
        post(move |body: axum::body::Bytes| {
            let posts = posts.clone();
            async move {
                tokio::time::sleep(delay).await;
                if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&body) {
                    posts.lock().unwrap().push(v);
                }
                axum::Json(serde_json::json!({ "ok": true, "id": "re_harness" }))
            }
        }),
    );
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    port
}

/// `(op, idx, count)` of a whole WCRM chunk frame.
fn chunk_of(frame: &[u8]) -> Option<(u8, u16, u16)> {
    let s = std::str::from_utf8(frame).ok()?;
    let mut it = s.strip_prefix("WCRM\t")?.split('\t');
    let op = it.next()?.parse().ok()?;
    let _id = it.next()?;
    let idx = it.next()?.parse().ok()?;
    let count = it.next()?.parse().ok()?;
    Some((op, idx, count))
}

fn is_mail(frame: &[u8]) -> bool {
    frame.starts_with(b"WCRM\t") || frame.starts_with(b"WCRP\t")
}

/// `MailOp::Data` and `MailOp::VoxData` on the wire.
fn is_data_op(op: u8) -> bool {
    op == 0 || op == 5
}

struct Pair {
    log: TimedLog,
    posts: Arc<Mutex<Vec<serde_json::Value>>>,
    status: [u16; 2],
    irc: [u16; 2],
    nodes: Vec<tokio::task::JoinHandle<wcr::error::Result<()>>>,
}

impl Pair {
    async fn start(opts: TimedOpts, drop_rx: LinkDrop) -> Self {
        Self::start_with(opts, drop_rx, Duration::ZERO).await
    }

    async fn start_with(opts: TimedOpts, drop_rx: LinkDrop, hub_delay: Duration) -> Self {
        Self::start_tweaked(opts, drop_rx, hub_delay, |_, _| {}).await
    }

    /// `tweak` adjusts station `i`'s config (0 the sender, 1 the gateway).
    ///
    /// Reserved ports are free again until the nodes bind them, so another
    /// test's connection can take one in between. A start that fails is
    /// thrown away and tried again on fresh ports.
    async fn start_tweaked(
        opts: TimedOpts,
        drop_rx: LinkDrop,
        hub_delay: Duration,
        tweak: impl Fn(usize, &mut Config),
    ) -> Self {
        const ATTEMPTS: usize = 3;
        let mut errors = Vec::new();
        for attempt in 1..=ATTEMPTS {
            match Self::try_start(opts, drop_rx.clone(), hub_delay, &tweak).await {
                Ok(pair) => {
                    pair.wait_mail().await;
                    return pair;
                }
                Err(e) => {
                    eprintln!("pair start attempt {attempt}/{ATTEMPTS} failed: {e}");
                    errors.push(e);
                }
            }
        }
        panic!("pair never started: {}", errors.join("; "));
    }

    async fn try_start(
        opts: TimedOpts,
        drop_rx: LinkDrop,
        hub_delay: Duration,
        tweak: &impl Fn(usize, &mut Config),
    ) -> Result<Self, String> {
        let _setup = setup_lock().lock().await;
        let air = wcr::sim::SharedAir::new(0.0);
        let log: TimedLog = Arc::new(Mutex::new(Vec::new()));
        let posts = Arc::new(Mutex::new(Vec::new()));
        let hub = mock_hub(posts.clone(), hub_delay).await;
        let hub_url = format!("ws://127.0.0.1:{hub}/ws");
        let ports = reserve_ports(4).await;
        let mut nodes = Vec::new();
        for (i, (call, mode)) in [(SENDER, Mode::RadioPlus), (GATEWAY, Mode::InternetRadio)]
            .into_iter()
            .enumerate()
        {
            let me = i as u64 + 1;
            let other = 3 - me;
            let (kiss, ctrl) = wcr::sim::mock_modem73_timed(
                air.clone(),
                me,
                [other].into_iter().collect(),
                Some(drop_rx.clone()),
                opts,
                log.clone(),
            )
            .await
            .unwrap();
            let home = scratch(call);
            let mut cfg = station_cfg(
                call,
                &home,
                mode,
                kiss,
                ctrl,
                ports[i * 2],
                ports[i * 2 + 1],
                &hub_url,
            );
            tweak(i, &mut cfg);
            nodes.push(tokio::spawn(async move {
                wcr::node::run_node(cfg, false).await
            }));
        }
        // 60 s: a loaded msrv runner can take well over 20 s to start a node.
        for (i, p) in [ports[1], ports[3]].into_iter().enumerate() {
            if let Err(e) = wait_listening(p, &mut nodes[i], 60).await {
                for n in &nodes {
                    n.abort();
                }
                return Err(e);
            }
        }
        Ok(Self {
            log,
            posts,
            status: [ports[1], ports[3]],
            irc: [ports[0], ports[2]],
            nodes,
        })
    }

    async fn wait_mail(&self) {
        wait_mail_and_radio(&self.status).await;
    }

    async fn compose(&self, body: &str) -> String {
        let v: serde_json::Value = reqwest::Client::new()
            .post(format!("http://127.0.0.1:{}/mail/compose", self.status[0]))
            .json(&serde_json::json!({
                "to": "operator@example.com",
                "subject": "long report",
                "body": body,
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        v.get("id").and_then(|x| x.as_str()).unwrap().to_string()
    }

    async fn row(&self, id: &str) -> Option<serde_json::Value> {
        for folder in ["outbox", "sent"] {
            let rows: Vec<serde_json::Value> = reqwest::get(format!(
                "http://127.0.0.1:{}/mail/list?folder={folder}",
                self.status[0]
            ))
            .await
            .ok()?
            .json()
            .await
            .ok()?;
            if let Some(r) = rows
                .into_iter()
                .find(|r| r.get("id").and_then(|x| x.as_str()) == Some(id))
            {
                return Some(r);
            }
        }
        None
    }

    async fn wait_state(&self, id: &str, want: &str, secs: u64) -> Option<serde_json::Value> {
        let deadline = Instant::now() + Duration::from_secs(secs);
        let mut last = None;
        while Instant::now() < deadline {
            last = self.row(id).await;
            let state = last
                .as_ref()
                .and_then(|r| r.get("state").and_then(|x| x.as_str()))
                .unwrap_or("");
            if state == want || state == "failed" {
                return last;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        last
    }

    fn trace(&self, t0: Instant) -> String {
        let mut out = String::new();
        for k in self.log.lock().unwrap().iter() {
            let what = match chunk_of(&k.payload) {
                Some((op, idx, count)) => format!("WCRM op{op} {}/{count}", idx + 1),
                None if k.payload.starts_with(b"WCRP\t") => "WCRP slice".to_string(),
                None => format!("chat {} B", k.payload.len()),
            };
            out.push_str(&format!(
                "{:7.1}s st{} {what} csma={} cap={}{}\n",
                k.at.saturating_duration_since(t0).as_secs_f64(),
                k.station,
                k.csma,
                k.cap,
                if k.dropped { " DROPPED" } else { "" }
            ));
        }
        out
    }

    fn stop(self) {
        for n in self.nodes {
            n.abort();
        }
    }
}

fn long_body() -> String {
    let para = "Field report from the hill: power steady, antenna up, band noisy but usable.\n\
                Next sked at the top of the hour on the usual channel.\n\n";
    let mut body = para.repeat(3900 / para.len() + 1);
    body.truncate(3900);
    body.trim().to_string()
}

/// The final chunk of a 3.9 KB mail is lost once on the way to the gateway.
/// The sender must key only that chunk again, the gateway must post the whole
/// body once, and the outbox row must reach Sent. Every mail frame keys inside
/// the mail lease: carrier sense off, and never after chat's config is back.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn long_mail_recovers_a_lost_final_chunk() {
    let _hang = watchdog(TEST_LIMIT);
    let lost = Arc::new(AtomicU64::new(0));
    let lost_c = lost.clone();
    let drop_rx: LinkDrop = Arc::new(move |from, to, frame| {
        let Some((op, idx, count)) = chunk_of(frame) else {
            return false;
        };
        let last = from == 1 && to == 2 && is_data_op(op) && count > 1 && idx + 1 == count;
        last && lost_c.fetch_add(1, Ordering::SeqCst) == 0
    });
    let pair = Pair::start(
        TimedOpts {
            frame_ms: 2_000,
            count_tx: false,
            collide: false,
            csma_stuck_ms: 0,
            rung_airtime: false,
            noise_pct: 0,
            rx_after_decode: false,
        },
        drop_rx,
    )
    .await;
    let body = long_body();
    let t0 = Instant::now();
    let id = pair.compose(&body).await;
    let row = pair.wait_state(&id, "sent", 220).await;
    let trace = pair.trace(t0);
    eprintln!("{trace}");
    let row = row.expect("outbox row");
    let state = row.get("state").and_then(|x| x.as_str()).unwrap_or("");
    let posts = pair.posts.lock().unwrap().clone();
    let log = pair.log.lock().unwrap().clone();
    pair.stop();

    assert!(
        lost.load(Ordering::SeqCst) >= 1,
        "the final chunk was never keyed"
    );
    assert_eq!(state, "sent", "row {row}\n{trace}");
    assert_eq!(posts.len(), 1, "gateway posts: {posts:?}");
    assert_eq!(
        posts[0].get("body").and_then(|x| x.as_str()),
        Some(body.as_str())
    );

    let sender: Vec<_> = log
        .iter()
        .filter(|k| k.station == 1 && is_mail(&k.payload))
        .collect();
    for k in &sender {
        assert!(!k.dropped, "mail frame dropped by the modem\n{trace}");
        assert!(!k.csma, "mail frame keyed after the lease ended\n{trace}");
    }
    let count = sender
        .iter()
        .find_map(|k| {
            chunk_of(&k.payload)
                .filter(|c| is_data_op(c.0))
                .map(|c| c.2)
        })
        .expect("a data chunk");
    let mut keyed = vec![0u32; count as usize];
    for k in &sender {
        if let Some((op, idx, _)) = chunk_of(&k.payload) {
            if is_data_op(op) {
                keyed[idx as usize] += 1;
            }
        }
    }
    let last = count as usize - 1;
    assert_eq!(keyed[last], 2, "final chunk keys: {keyed:?}\n{trace}");
    assert!(
        keyed[1..last].iter().all(|n| *n == 1),
        "only the lost chunk is keyed again: {keyed:?}\n{trace}"
    );
}

/// Chunks 8, 31 and 48 of 48 are lost once each, on a modem that does count
/// transmitted frames. The gateway's have-report lands while the sender may
/// still hold the radio; the resend must key exactly the three it lacks, not
/// a set planned from older progress.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_resend_keys_only_what_the_latest_report_lacks() {
    let _hang = watchdog(TEST_LIMIT);
    let lost = Arc::new(Mutex::new(std::collections::HashSet::new()));
    let lost_c = lost.clone();
    let drop_rx: LinkDrop = Arc::new(move |from, to, frame| {
        let Some((op, idx, count)) = chunk_of(frame) else {
            return false;
        };
        let target = idx == 7 || idx == 30 || idx + 1 == count;
        from == 1
            && to == 2
            && is_data_op(op)
            && count > 1
            && target
            && lost_c.lock().unwrap().insert(idx)
    });
    let pair = Pair::start(
        TimedOpts {
            frame_ms: 2_000,
            count_tx: true,
            collide: false,
            csma_stuck_ms: 0,
            rung_airtime: false,
            noise_pct: 0,
            rx_after_decode: false,
        },
        drop_rx,
    )
    .await;
    let body = long_body();
    let t0 = Instant::now();
    let id = pair.compose(&body).await;
    let row = pair.wait_state(&id, "sent", 220).await;
    let trace = pair.trace(t0);
    eprintln!("{trace}");
    let row = row.expect("outbox row");
    let state = row.get("state").and_then(|x| x.as_str()).unwrap_or("");
    let posts = pair.posts.lock().unwrap().clone();
    let log = pair.log.lock().unwrap().clone();
    pair.stop();

    assert_eq!(
        lost.lock().unwrap().len(),
        3,
        "the lost chunks were never keyed"
    );
    assert_eq!(state, "sent", "row {row}\n{trace}");
    assert_eq!(posts.len(), 1, "gateway posts: {posts:?}");
    assert_eq!(
        posts[0].get("body").and_then(|x| x.as_str()),
        Some(body.as_str())
    );
    let sender: Vec<_> = log
        .iter()
        .filter(|k| k.station == 1 && is_mail(&k.payload))
        .collect();
    for k in &sender {
        assert!(!k.dropped, "mail frame dropped by the modem\n{trace}");
        assert!(!k.csma, "mail frame keyed after the lease ended\n{trace}");
    }
    let mut keyed = std::collections::BTreeMap::<u16, u32>::new();
    for k in &sender {
        if let Some((op, idx, _)) = chunk_of(&k.payload) {
            if is_data_op(op) {
                *keyed.entry(idx).or_default() += 1;
            }
        }
    }
    let again: Vec<u16> = keyed
        .iter()
        .filter(|(_, n)| **n > 1)
        .map(|(i, _)| *i)
        .collect();
    assert_eq!(again, vec![7, 30, 47], "keys per chunk: {keyed:?}\n{trace}");
    assert!(
        keyed.values().all(|n| *n <= 2),
        "keys per chunk: {keyed:?}\n{trace}"
    );
}

/// The gateway posts the mail and keys the acceptance, and that one frame is
/// lost. The sender must not key the whole mail again: one probe chunk, the
/// gateway repeats the acceptance it already has, and the row reaches Sent.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lost_acceptance_is_answered_by_one_probe() {
    let _hang = watchdog(TEST_LIMIT);
    let lost = Arc::new(AtomicU64::new(0));
    let lost_c = lost.clone();
    let drop_rx: LinkDrop = Arc::new(move |from, to, frame| {
        let Some((op, _, _)) = chunk_of(frame) else {
            return false;
        };
        from == 2 && to == 1 && op == 7 && lost_c.fetch_add(1, Ordering::SeqCst) == 0
    });
    let pair = Pair::start(
        TimedOpts {
            frame_ms: 400,
            count_tx: false,
            collide: false,
            csma_stuck_ms: 0,
            rung_airtime: false,
            noise_pct: 0,
            rx_after_decode: false,
        },
        drop_rx,
    )
    .await;
    // Compose trims the body, and the gateway posts what it reassembled.
    let body = "Field report, power steady, next sked on the hour. "
        .repeat(12)
        .trim_end()
        .to_string();
    let t0 = Instant::now();
    let id = pair.compose(&body).await;
    let row = pair.wait_state(&id, "sent", 180).await;
    let trace = pair.trace(t0);
    eprintln!("{trace}");
    let row = row.expect("outbox row");
    let state = row.get("state").and_then(|x| x.as_str()).unwrap_or("");
    let posts = pair.posts.lock().unwrap().clone();
    let log = pair.log.lock().unwrap().clone();
    pair.stop();

    assert!(
        lost.load(Ordering::SeqCst) >= 1,
        "the acceptance was never keyed"
    );
    assert_eq!(state, "sent", "row {row}\n{trace}");
    assert_eq!(posts.len(), 1, "gateway posts: {posts:?}");
    assert_eq!(
        posts[0].get("body").and_then(|x| x.as_str()),
        Some(body.as_str())
    );
    let mut keyed = std::collections::BTreeMap::<u16, u32>::new();
    let mut acks = 0u32;
    // The first chunk names the sender, so it is the probe. It is wider
    // than a frame and goes as slices.
    let mut slices = 0u32;
    for k in log.iter().filter(|k| is_mail(&k.payload)) {
        assert!(!k.dropped, "mail frame dropped by the modem\n{trace}");
        if k.station == 2 && chunk_of(&k.payload).is_some_and(|c| c.0 == 7) {
            acks += 1;
        }
        if k.station == 1 {
            if k.payload.starts_with(b"WCRP\t") {
                slices += 1;
            }
            if let Some((op, idx, _)) = chunk_of(&k.payload) {
                if is_data_op(op) {
                    *keyed.entry(idx).or_default() += 1;
                }
            }
        }
    }
    assert!(
        keyed.len() > 4,
        "the mail was too short to prove the probe: {keyed:?}"
    );
    assert!(
        keyed.values().all(|n| *n == 1) && slices == 4,
        "a lost acceptance must cost one probe chunk, not the whole mail: {keyed:?}, {slices} slices\n{trace}"
    );
    assert!(
        acks >= 2,
        "gateway keyed the acceptance {acks} times\n{trace}"
    );
}

/// The live v0.1.89 big mail, at real hf-poor airtime: 4 s frames, a slower
/// frame on a retry rung, and a hub that takes 2 s to accept the post. Nothing
/// is lost on the air. The gateway's acceptance used to land after the
/// sender's retry had already keyed, so the sender never heard it and keyed
/// the whole mail again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_long_mail_at_real_airtime_is_accepted_on_the_first_pass() {
    let _hang = watchdog(TEST_LIMIT);
    let drop_rx: LinkDrop = Arc::new(|_, _, _| false);
    let pair = Pair::start_with(
        TimedOpts {
            frame_ms: 4_000,
            count_tx: false,
            collide: false,
            csma_stuck_ms: 0,
            rung_airtime: true,
            noise_pct: 0,
            rx_after_decode: false,
        },
        drop_rx,
        Duration::from_secs(2),
    )
    .await;
    let mut body = long_body();
    body.truncate(800);
    let body = body.trim().to_string();
    let t0 = Instant::now();
    let id = pair.compose(&body).await;
    let row = pair.wait_state(&id, "sent", 240).await;
    let trace = pair.trace(t0);
    eprintln!("{trace}");
    let row = row.expect("outbox row");
    let state = row.get("state").and_then(|x| x.as_str()).unwrap_or("");
    let posts = pair.posts.lock().unwrap().clone();
    let log = pair.log.lock().unwrap().clone();
    pair.stop();

    assert_eq!(state, "sent", "row {row}\n{trace}");
    assert_eq!(posts.len(), 1, "gateway posts: {posts:?}");
    let mut keyed = std::collections::BTreeMap::<u16, u32>::new();
    for k in log.iter().filter(|k| k.station == 1 && is_mail(&k.payload)) {
        assert!(!k.dropped, "mail frame dropped by the modem\n{trace}");
        if let Some((op, idx, _)) = chunk_of(&k.payload) {
            if is_data_op(op) {
                *keyed.entry(idx).or_default() += 1;
            }
        }
    }
    assert!(
        keyed.len() > 4,
        "the mail was too short to show a resend: {keyed:?}"
    );
    assert!(
        keyed.values().all(|n| *n == 1),
        "the sender keyed over the acceptance and sent the mail again: {keyed:?}\n{trace}"
    );
}

/// macOS CI on #50: the sender's first beacon after start keyed the moment
/// the gateway keyed its acceptance, so the sender never heard it and sent the
/// whole mail again. Its first beacon now waits after its own mail, as later
/// ones do. Here the first beacon (no jitter, a minute after start) is due
/// between the end of the burst and the gateway's reply.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_first_beacon_waits_for_the_reply_to_our_mail() {
    let _hang = watchdog(TEST_LIMIT);
    let drop_rx: LinkDrop = Arc::new(|_, _, _| false);
    let pair = Pair::start_tweaked(
        TimedOpts {
            frame_ms: 4_000,
            count_tx: false,
            collide: false,
            csma_stuck_ms: 0,
            rung_airtime: true,
            noise_pct: 0,
            rx_after_decode: false,
        },
        drop_rx,
        Duration::from_secs(2),
        |i, cfg| {
            if i == 0 {
                cfg.rf.beacon_jitter_s = 0;
            }
        },
    )
    .await;
    // The burst takes about 48 s and the reply comes about 10 s after it.
    tokio::time::sleep(Duration::from_secs(6)).await;
    let mut body = long_body();
    body.truncate(800);
    let body = body.trim().to_string();
    let t0 = Instant::now();
    let id = pair.compose(&body).await;
    let row = pair.wait_state(&id, "sent", 240).await;
    let trace = pair.trace(t0);
    eprintln!("{trace}");
    let log = pair.log.lock().unwrap().clone();
    pair.stop();

    let row = row.expect("outbox row");
    let state = row.get("state").and_then(|x| x.as_str()).unwrap_or("");
    assert_eq!(state, "sent", "row {row}\n{trace}");
    let reply = log
        .iter()
        .find(|k| {
            k.station == 2 && chunk_of(&k.payload).is_some_and(|(op, _, _)| op == 6 || op == 7)
        })
        .map(|k| k.at + k.len)
        .expect("the gateway replied");
    let keyed_before: Vec<_> = log
        .iter()
        .filter(|k| k.station == 1 && k.at >= t0 && k.at < reply && !is_mail(&k.payload))
        .map(|k| (k.at - t0).as_secs_f64())
        .collect();
    assert!(
        keyed_before.is_empty(),
        "the sender keyed chat at {keyed_before:?} s before the gateway's reply ended\n{trace}"
    );
}

/// A status page's `beacon_note`: `pending` while a beacon is on its way
/// from the air queue to the modem.
async fn beacon_note(port: u16) -> String {
    let Ok(resp) = reqwest::get(format!("http://127.0.0.1:{port}/status")).await else {
        return String::new();
    };
    resp.json::<serde_json::Value>()
        .await
        .ok()
        .and_then(|v| v.get("beacon_note")?.as_str().map(str::to_string))
        .unwrap_or_default()
}

/// Has station `i` heard the other one yet?
async fn heard_someone(port: u16) -> bool {
    let Ok(resp) = reqwest::get(format!("http://127.0.0.1:{port}/status")).await else {
        return false;
    };
    resp.json::<serde_json::Value>()
        .await
        .ok()
        .and_then(|v| v.get("heard")?.as_array().map(|h| !h.is_empty()))
        .unwrap_or(false)
}

/// Wait until station `i`'s next beacon has just been handed to the air
/// queue. The countdown reads `pending` from the handover until the beacon
/// reaches the modem, so a beacon found already pending may be at the modem
/// before the test goes on (msrv CI: the gateway's first beacon was written
/// just before the burst started and keyed between the chunks, which the
/// beacon loop cannot take back). The countdown is seen first, then the
/// handover. The station has heard the other one by then, so with
/// [`beacon_held_a_while`] the beacon waits out carrier sense on the air
/// queue, where the mail can take it back. A warm-up beacon goes a minute
/// after the one before, so the wait is usually one or two of them. The
/// first deadline is for hearing the other station (msrv CI once gave up at
/// 240 s). The two stations' warm-up beacons can collide, and then the
/// station may first hear the other one after its third warm-up beacon
/// (ubuntu CI on fa9c996, #194). Its next beacon is the idle one, up to
/// `BEACON_IDLE_S` plus the jitter and the defer cap later, so once it has
/// heard the other one the deadline moves out to cover that gap.
async fn wait_beacon_pending(pair: &Pair, i: usize) {
    let mut deadline = Instant::now() + Duration::from_secs(360);
    let mut counting_down = false;
    loop {
        let note = beacon_note(pair.status[i]).await;
        if note == "pending" && counting_down {
            return;
        }
        if !counting_down && note != "pending" && heard_someone(pair.status[i]).await {
            counting_down = true;
            let next_beacon = u64::from(wcr::relay::BEACON_IDLE_S) + 120;
            deadline = Instant::now() + Duration::from_secs(next_beacon);
        }
        assert!(
            Instant::now() < deadline,
            "station {}'s beacon never went (heard the other station: {counting_down})",
            i + 1
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// The stuck modem reads `busy`, which the air queue's own carrier sense
/// takes as idle, so a beacon taken off the queue goes to the modem on the
/// first p-persistence roll it wins: within a second one time in five, and
/// a beacon at the modem cannot be taken back. With the channel counted as
/// busy for ten minutes after anything heard, a frame taken off the queue
/// waits out the whole defer cap, 20 s, so the beacon is still on the air
/// queue when the mail starts and can be taken back. Six seconds was not
/// enough: the gateway first decodes the mail about 8 s in, its probe's
/// airtime, and on main CI for v0.1.98 (Windows and msrv) the beacon had
/// reached the modem 2 s before that, where nothing can take it back. Mail
/// frames key with carrier sense off and do not wait out this cap.
fn beacon_held_a_while(cfg: &mut Config) {
    cfg.rf.beacon_jitter_s = 0;
    cfg.rf.quiet_ms = 600_000;
    cfg.rf.max_defer_ms = 20_000;
}

/// When `station` keyed a beacon at or after `t0`.
fn beacons_from(log: &[wcr::sim::TimedKey], station: u64, t0: Instant) -> Vec<Instant> {
    log.iter()
        .filter(|k| {
            k.station == station
                && k.at >= t0
                && wcr::proto::Envelope::decode(&k.payload)
                    .is_ok_and(|e| e.kind == wcr::proto::MsgType::Beacon)
        })
        .map(|k| k.at)
        .collect()
}

/// When the gateway's acceptance of the mail ended.
fn acceptance_end(log: &[wcr::sim::TimedKey]) -> Option<Instant> {
    log.iter()
        .find(|k| k.station == 2 && chunk_of(&k.payload).is_some_and(|(op, _, _)| op == 7))
        .map(|k| k.at + k.len)
}

/// A chat frame taken off the air queue waits out carrier sense, which the
/// station's own mail burst keeps busy once it keys, for up to 15 s. It then
/// set chat's modem config, carrier sense on, just before it went, and the
/// rest of the burst keyed under it: two chunks every 38 s on a stuck modem.
/// Here a warm-up beacon of the sender's (no jitter, a minute apart) has just
/// been handed to the air queue when the mail starts. The beacon is taken
/// back while it waits, the burst keeps carrier sense off, and the beacon
/// goes only after the gateway's acceptance.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_beacon_on_its_way_when_a_mail_starts_waits_for_the_acceptance() {
    let _hang = watchdog(TEST_LIMIT);
    let drop_rx: LinkDrop = Arc::new(|_, _, _| false);
    let pair = Pair::start_tweaked(
        TimedOpts {
            frame_ms: 4_000,
            count_tx: false,
            collide: false,
            csma_stuck_ms: 30_000,
            rung_airtime: true,
            noise_pct: 99,
            rx_after_decode: false,
        },
        drop_rx,
        Duration::from_secs(2),
        |i, cfg| {
            if i == 0 {
                beacon_held_a_while(cfg);
            }
        },
    )
    .await;
    // The countdown reads pending from when the beacon is handed to the air
    // queue until it reaches the modem.
    wait_beacon_pending(&pair, 0).await;
    let t0 = Instant::now();
    let mut body = long_body();
    body.truncate(800);
    let body = body.trim().to_string();
    let id = pair.compose(&body).await;
    let row = pair.wait_state(&id, "sent", 300).await;
    let trace = pair.trace(t0);
    eprintln!("{trace}");
    let log = pair.log.lock().unwrap().clone();
    pair.stop();

    let row = row.expect("outbox row");
    let state = row.get("state").and_then(|x| x.as_str()).unwrap_or("");
    assert_eq!(state, "sent", "row {row}\n{trace}");
    let accepted = acceptance_end(&log).unwrap_or_else(|| panic!("no acceptance\n{trace}"));
    for k in log
        .iter()
        .filter(|k| k.station == 1 && k.at < accepted && is_mail(&k.payload))
    {
        assert!(!k.csma, "a mail frame keyed with carrier sense on\n{trace}");
    }
    let first_chunk = log
        .iter()
        .find(|k| k.station == 1 && is_mail(&k.payload))
        .map(|k| k.at)
        .expect("the sender keyed its mail");
    let beacons = beacons_from(&log, 1, t0);
    assert!(
        !beacons.iter().any(|b| *b < accepted),
        "the sender's beacon keyed {:?} after the first chunk, before the acceptance\n{trace}",
        beacons
            .iter()
            .filter(|b| **b < accepted)
            .map(|b| b.saturating_duration_since(first_chunk))
            .collect::<Vec<_>>()
    );
}

/// QA v0.1.97: the gateway keyed its first beacon between chunks 2 and 3 of
/// a short mail, 64 s after start. The beacon had been taken off the air
/// queue just before the first chunk decoded and was waiting out carrier
/// sense, where the beacon loop could not take it back. Here a warm-up
/// beacon of the gateway's (no jitter, a minute apart) has just been handed
/// to the air queue when the sender's burst starts. The gateway keys no beacon from
/// the first chunk until its acceptance, and the mail is accepted first
/// time.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_gateway_takes_its_beacon_back_when_mail_chunks_arrive() {
    let _hang = watchdog(TEST_LIMIT);
    let drop_rx: LinkDrop = Arc::new(|_, _, _| false);
    let pair = Pair::start_tweaked(
        TimedOpts {
            frame_ms: 4_000,
            count_tx: false,
            collide: true,
            csma_stuck_ms: 30_000,
            rung_airtime: true,
            noise_pct: 99,
            rx_after_decode: false,
        },
        drop_rx,
        Duration::from_secs(2),
        |i, cfg| {
            if i == 1 {
                beacon_held_a_while(cfg);
            }
        },
    )
    .await;
    wait_beacon_pending(&pair, 1).await;
    let t0 = Instant::now();
    let mut body = long_body();
    body.truncate(800);
    let body = body.trim().to_string();
    let id = pair.compose(&body).await;
    let row = pair.wait_state(&id, "sent", 300).await;
    let trace = pair.trace(t0);
    eprintln!("{trace}");
    let log = pair.log.lock().unwrap().clone();
    let posts = pair.posts.lock().unwrap().clone();
    pair.stop();

    let row = row.expect("outbox row");
    let state = row.get("state").and_then(|x| x.as_str()).unwrap_or("");
    assert_eq!(state, "sent", "row {row}\n{trace}");
    assert_eq!(posts.len(), 1, "gateway posts: {posts:?}\n{trace}");
    let first_chunk = log
        .iter()
        .find(|k| k.station == 1 && is_mail(&k.payload))
        .map(|k| k.at)
        .expect("the sender keyed its mail");
    let accepted = acceptance_end(&log).unwrap_or_else(|| panic!("no acceptance\n{trace}"));
    let between: Vec<f64> = beacons_from(&log, 2, first_chunk)
        .into_iter()
        .filter(|b| *b < accepted)
        .map(|b| (b - t0).as_secs_f64())
        .collect();
    assert!(
        between.is_empty(),
        "the gateway keyed a beacon at {between:?} s, between the first chunk and its acceptance\n{trace}"
    );
    let retries = row.get("retries").and_then(|x| x.as_u64()).unwrap_or(0);
    assert_eq!(
        retries, 0,
        "the mail was not accepted first time: row {row}\n{trace}"
    );
}

/// QA's v0.1.92 big mail: about 3.9 KB (56 chunks) from a radio-plus sender to
/// the gateway at real hf-poor airtime, with modem carrier sense stuck busy
/// (it holds a frame up to 30 s, then keys anyway), as in QA's simulator.
/// The mail must go out in one burst and reach Sent without a full resend.
/// QA v0.1.94: the gateway beaconed 27 s into the burst. Neither station
/// beacons from the first chunk until the gateway's acceptance.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_big_mail_with_stuck_carrier_sense_goes_in_one_burst() {
    let _hang = watchdog(TEST_LIMIT);
    let drop_rx: LinkDrop = Arc::new(|_, _, _| false);
    let pair = Pair::start_with(
        TimedOpts {
            frame_ms: 4_000,
            count_tx: true,
            collide: true,
            csma_stuck_ms: 30_000,
            rung_airtime: true,
            noise_pct: 0,
            rx_after_decode: false,
        },
        drop_rx,
        Duration::from_secs(2),
    )
    .await;
    let body = long_body();
    let t0 = Instant::now();
    let id = pair.compose(&body).await;
    let row = pair.wait_state(&id, "sent", 900).await;
    let trace = pair.trace(t0);
    eprintln!("{trace}");
    let row = row.expect("outbox row");
    let state = row.get("state").and_then(|x| x.as_str()).unwrap_or("");
    let posts = pair.posts.lock().unwrap().clone();
    let log = pair.log.lock().unwrap().clone();
    pair.stop();
    assert_eq!(state, "sent", "row {row}\n{trace}");
    assert_eq!(posts.len(), 1, "gateway posts: {posts:?}");
    let burst = log
        .iter()
        .find(|k| k.station == 1 && is_mail(&k.payload))
        .map(|k| k.at)
        .expect("the burst");
    let accepted = log
        .iter()
        .find(|k| k.station == 2 && chunk_of(&k.payload).is_some_and(|(op, _, _)| op == 7))
        .map(|k| k.at + k.len)
        .expect("the gateway's acceptance");
    let beacons: Vec<String> = log
        .iter()
        .filter(|k| k.at >= burst && k.at < accepted)
        .filter(|k| {
            wcr::proto::Envelope::decode(&k.payload)
                .is_ok_and(|e| e.kind == wcr::proto::MsgType::Beacon)
        })
        .map(|k| format!("station {} at {:.0}s", k.station, (k.at - t0).as_secs_f64()))
        .collect();
    assert!(
        beacons.is_empty(),
        "beacons between the first chunk and the acceptance: {beacons:?}\n{trace}"
    );
}

/// An IRC client on `port` as `nick` that keeps every line it reads.
async fn irc(port: u16, nick: &str) -> (Arc<Mutex<Vec<String>>>, tokio::net::tcp::OwnedWriteHalf) {
    let stream = TcpStream::connect(format!("127.0.0.1:{port}"))
        .await
        .unwrap();
    let (r, mut w) = stream.into_split();
    w.write_all(format!("NICK {nick}\r\nUSER {nick} 0 * :wcr mail\r\n").as_bytes())
        .await
        .unwrap();
    let lines = Arc::new(Mutex::new(Vec::new()));
    let sink = lines.clone();
    tokio::spawn(async move {
        let mut reader = tokio::io::BufReader::new(r);
        let mut line = String::new();
        while reader.read_line(&mut line).await.is_ok_and(|n| n > 0) {
            sink.lock().unwrap().push(line.trim_end().to_string());
            line.clear();
        }
    });
    (lines, w)
}

/// The gateway sends the sender a chat line, and the sender composes a big
/// mail the moment it shows. The sender's receipt for that line is keyed
/// while the mail lease starts. In v0.1.92 the receipt switched the modem to
/// its own config and, 5 s later, restored chat's with carrier sense on, so
/// the rest of the burst keyed at chat's rung and waited out the stuck
/// carrier sense: QA's six-minute stall in the middle of a 56-chunk mail.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_receipt_keyed_as_a_mail_starts_leaves_the_burst_alone() {
    let _hang = watchdog(TEST_LIMIT);
    let drop_rx: LinkDrop = Arc::new(|_, _, _| false);
    let pair = Pair::start_with(
        TimedOpts {
            frame_ms: 4_000,
            count_tx: false,
            collide: true,
            csma_stuck_ms: 30_000,
            rung_airtime: true,
            noise_pct: 0,
            rx_after_decode: false,
        },
        drop_rx,
        Duration::from_secs(2),
    )
    .await;
    let (sender_lines, _sender_w) = irc(pair.irc[0], SENDER).await;
    let (_gw_lines, mut gw_w) = irc(pair.irc[1], GATEWAY).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let t0 = Instant::now();
    gw_w.write_all(format!("PRIVMSG {SENDER} :before-the-mail\r\n").as_bytes())
        .await
        .unwrap();
    // Sent just after start, the line waits until the gateway hears the
    // sender's first beacon, at most the start-up hold. Each copy then waits
    // out the stuck carrier sense, and one keyed while the sender keys a
    // warm-up beacon is lost: room for all three copies.
    let deadline =
        Instant::now() + Duration::from_secs(u64::from(wcr::relay::STARTUP_HOLD_S) + 240);
    while !sender_lines
        .lock()
        .unwrap()
        .iter()
        .any(|l| l.contains("before-the-mail"))
    {
        assert!(
            Instant::now() < deadline,
            "the chat line never reached the sender\n{}",
            pair.trace(t0)
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let id = pair.compose(&long_body()).await;
    let row = pair.wait_state(&id, "sent", 900).await;
    let trace = pair.trace(t0);
    eprintln!("{trace}");
    let row = row.expect("outbox row");
    let state = row.get("state").and_then(|x| x.as_str()).unwrap_or("");
    let posts = pair.posts.lock().unwrap().clone();
    let log = pair.log.lock().unwrap().clone();
    pair.stop();
    for k in log.iter().filter(|k| k.station == 1 && is_mail(&k.payload)) {
        assert!(!k.csma, "a mail frame keyed with carrier sense on\n{trace}");
    }
    assert_eq!(state, "sent", "row {row}\n{trace}");
    assert_eq!(posts.len(), 1, "gateway posts: {posts:?}");
}

/// QA v0.1.95: the 56-chunk mail composed 48 s after start, on a clean
/// channel at real hf-poor airtime with carrier sense stuck. Both stations'
/// warm-up beacons fall due during the burst. The mail must reach Sent with
/// one post, and no chunk keyed more than twice.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_big_mail_started_just_after_start_reaches_the_gateway() {
    let _hang = watchdog(TEST_LIMIT);
    let drop_rx: LinkDrop = Arc::new(|_, _, _| false);
    let started = Instant::now();
    let pair = Pair::start_with(
        TimedOpts {
            frame_ms: 4_000,
            count_tx: false,
            collide: true,
            csma_stuck_ms: 30_000,
            rung_airtime: true,
            noise_pct: 0,
            rx_after_decode: false,
        },
        drop_rx,
        Duration::from_secs(2),
    )
    .await;
    tokio::time::sleep_until((started + Duration::from_secs(48)).into()).await;
    let t0 = Instant::now();
    let id = pair.compose(&long_body()).await;
    let row = pair.wait_state(&id, "sent", 900).await;
    let trace = pair.trace(t0);
    eprintln!("{trace}");
    let row = row.expect("outbox row");
    let state = row.get("state").and_then(|x| x.as_str()).unwrap_or("");
    let posts = pair.posts.lock().unwrap().clone();
    let log = pair.log.lock().unwrap().clone();
    pair.stop();
    assert_eq!(state, "sent", "row {row}\n{trace}");
    assert_eq!(posts.len(), 1, "gateway posts: {posts:?}");
    let mut keyed = std::collections::BTreeMap::<u16, u32>::new();
    for k in log.iter().filter(|k| k.station == 1) {
        if let Some((_, idx, _)) = chunk_of(&k.payload).filter(|c| is_data_op(c.0)) {
            *keyed.entry(idx).or_default() += 1;
        }
    }
    assert!(
        keyed.values().all(|n| *n <= 2),
        "the mail was sent again: {keyed:?}\n{trace}"
    );
}

/// A gateway that missed the first chunk, the only one that names the
/// sender, kept every other chunk but could not address a report, so each
/// probe went unanswered and the mail failed. A slice of the first chunk to
/// the gateway is lost once here, at real hf-poor airtime with carrier sense
/// stuck.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_gateway_that_missed_the_first_chunk_still_gets_the_mail() {
    let _hang = watchdog(TEST_LIMIT);
    let lost = Arc::new(AtomicU64::new(0));
    let lost_c = lost.clone();
    let drop_rx: LinkDrop = Arc::new(move |from, to, frame| {
        // The first chunk carries the sender's address and goes as two
        // slices; the burst opens with them.
        let first = from == 1 && to == 2 && frame.starts_with(b"WCRP\t");
        first && lost_c.fetch_add(1, Ordering::SeqCst) == 0
    });
    let pair = Pair::start_with(
        TimedOpts {
            frame_ms: 4_000,
            count_tx: false,
            collide: true,
            csma_stuck_ms: 30_000,
            rung_airtime: true,
            noise_pct: 0,
            rx_after_decode: false,
        },
        drop_rx,
        Duration::from_secs(2),
    )
    .await;
    let t0 = Instant::now();
    let id = pair.compose(&long_body()).await;
    let row = pair.wait_state(&id, "sent", 900).await;
    let trace = pair.trace(t0);
    eprintln!("{trace}");
    let row = row.expect("outbox row");
    let state = row.get("state").and_then(|x| x.as_str()).unwrap_or("");
    let posts = pair.posts.lock().unwrap().clone();
    let log = pair.log.lock().unwrap().clone();
    pair.stop();
    assert!(
        lost.load(Ordering::SeqCst) >= 1,
        "the first chunk never keyed"
    );
    assert_eq!(state, "sent", "row {row}\n{trace}");
    assert_eq!(posts.len(), 1, "gateway posts: {posts:?}");
    let mut keyed = std::collections::BTreeMap::<u16, u32>::new();
    for k in log.iter().filter(|k| k.station == 1) {
        if let Some((_, idx, _)) = chunk_of(&k.payload).filter(|c| is_data_op(c.0)) {
            *keyed.entry(idx).or_default() += 1;
        }
    }
    // The first chunk goes as slices, so it is not counted here.
    assert!(
        keyed.values().all(|n| *n == 1),
        "only the lost first chunk goes again: {keyed:?}\n{trace}"
    );
}

const SENDER_TWO: &str = "M7TWO";

/// Two Radio+ senders (stations 1 and 3) and the gateway (2), all in earshot
/// of each other, with the same mock hub.
struct Trio {
    log: TimedLog,
    posts: Arc<Mutex<Vec<serde_json::Value>>>,
    /// Status ports of station 1, the gateway and station 3.
    status: [u16; 3],
    nodes: Vec<tokio::task::JoinHandle<wcr::error::Result<()>>>,
}

impl Trio {
    async fn start(opts: TimedOpts, hub_delay: Duration) -> Self {
        const ATTEMPTS: usize = 3;
        let mut errors = Vec::new();
        for attempt in 1..=ATTEMPTS {
            match Self::try_start(opts, hub_delay).await {
                Ok(trio) => {
                    trio.wait_mail().await;
                    return trio;
                }
                Err(e) => {
                    eprintln!("trio start attempt {attempt}/{ATTEMPTS} failed: {e}");
                    errors.push(e);
                }
            }
        }
        panic!("trio never started: {}", errors.join("; "));
    }

    async fn try_start(opts: TimedOpts, hub_delay: Duration) -> Result<Self, String> {
        let _setup = setup_lock().lock().await;
        let air = wcr::sim::SharedAir::new(0.0);
        let log: TimedLog = Arc::new(Mutex::new(Vec::new()));
        let posts = Arc::new(Mutex::new(Vec::new()));
        let hub = mock_hub(posts.clone(), hub_delay).await;
        let hub_url = format!("ws://127.0.0.1:{hub}/ws");
        let ports = reserve_ports(6).await;
        let drop_rx: LinkDrop = Arc::new(|_, _, _| false);
        let mut nodes = Vec::new();
        let stations = [
            (SENDER, Mode::RadioPlus),
            (GATEWAY, Mode::InternetRadio),
            (SENDER_TWO, Mode::RadioPlus),
        ];
        for (i, (call, mode)) in stations.into_iter().enumerate() {
            let me = i as u64 + 1;
            let hear = (1..=3u64).filter(|s| *s != me).collect();
            let (kiss, ctrl) = wcr::sim::mock_modem73_timed(
                air.clone(),
                me,
                hear,
                Some(drop_rx.clone()),
                opts,
                log.clone(),
            )
            .await
            .unwrap();
            let home = scratch(call);
            let cfg = station_cfg(
                call,
                &home,
                mode,
                kiss,
                ctrl,
                ports[i * 2],
                ports[i * 2 + 1],
                &hub_url,
            );
            nodes.push(tokio::spawn(async move {
                wcr::node::run_node(cfg, false).await
            }));
        }
        let status = [ports[1], ports[3], ports[5]];
        for (i, p) in status.into_iter().enumerate() {
            if let Err(e) = wait_listening(p, &mut nodes[i], 60).await {
                for n in &nodes {
                    n.abort();
                }
                return Err(e);
            }
        }
        Ok(Self {
            log,
            posts,
            status,
            nodes,
        })
    }

    async fn wait_mail(&self) {
        wait_mail_and_radio(&self.status).await;
    }

    /// `i` is 0 for station 1 and 2 for station 3.
    async fn compose(&self, i: usize, subject: &str, body: &str) -> String {
        let v: serde_json::Value = reqwest::Client::new()
            .post(format!("http://127.0.0.1:{}/mail/compose", self.status[i]))
            .json(&serde_json::json!({
                "to": "operator@example.com",
                "subject": subject,
                "body": body,
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        v.get("id").and_then(|x| x.as_str()).unwrap().to_string()
    }

    async fn state(&self, i: usize, id: &str) -> String {
        for folder in ["outbox", "sent"] {
            let Ok(r) = reqwest::get(format!(
                "http://127.0.0.1:{}/mail/list?folder={folder}",
                self.status[i]
            ))
            .await
            else {
                continue;
            };
            let rows: Vec<serde_json::Value> = r.json().await.unwrap_or_default();
            if let Some(row) = rows
                .iter()
                .find(|r| r.get("id").and_then(|x| x.as_str()) == Some(id))
            {
                return row
                    .get("state")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string();
            }
        }
        String::new()
    }

    fn stop(self) {
        for n in self.nodes {
            n.abort();
        }
    }
}

fn is_done(state: &str) -> bool {
    state == "sent" || state == "failed"
}

/// Two stations send a mail through the same gateway, the second a few
/// seconds after the first, at real hf-poor airtime with collisions on. The
/// gateway must keep the two mails apart, post each body once, and both
/// outbox rows must reach Sent.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_senders_a_few_seconds_apart_both_get_through() {
    let _hang = watchdog(TEST_LIMIT);
    let trio = Trio::start(
        TimedOpts {
            frame_ms: 4_000,
            count_tx: false,
            collide: true,
            csma_stuck_ms: 0,
            rung_airtime: true,
            noise_pct: 0,
            rx_after_decode: false,
        },
        Duration::from_secs(2),
    )
    .await;
    let mut report = long_body();
    report.truncate(800);
    let one = report.trim().to_string();
    let two = "Second station here: all quiet, battery at 80 percent, back on at six. "
        .repeat(10)
        .trim_end()
        .to_string();
    let t0 = Instant::now();
    let id_one = trio.compose(0, "from one", &one).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    let id_two = trio.compose(2, "from two", &two).await;

    let deadline = Instant::now() + Duration::from_secs(900);
    let (mut s1, mut s2) = (String::new(), String::new());
    while Instant::now() < deadline {
        s1 = trio.state(0, &id_one).await;
        s2 = trio.state(2, &id_two).await;
        if is_done(&s1) && is_done(&s2) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let mut trace = String::new();
    for k in trio.log.lock().unwrap().iter() {
        let what = match chunk_of(&k.payload) {
            Some((op, idx, count)) => format!("WCRM op{op} {}/{count}", idx + 1),
            None if k.payload.starts_with(b"WCRP\t") => "WCRP slice".to_string(),
            None => format!("chat {} B", k.payload.len()),
        };
        trace.push_str(&format!(
            "{:7.1}s st{} {what}\n",
            k.at.saturating_duration_since(t0).as_secs_f64(),
            k.station,
        ));
    }
    eprintln!("{trace}");
    eprintln!(
        "station 1 {s1}, station 3 {s2} after {:.0} s",
        t0.elapsed().as_secs_f64()
    );
    let posts = trio.posts.lock().unwrap().clone();
    trio.stop();

    assert_eq!(s1, "sent", "station 1's mail\n{trace}");
    assert_eq!(s2, "sent", "station 3's mail\n{trace}");
    let bodies: Vec<&str> = posts
        .iter()
        .filter_map(|p| p.get("body").and_then(|x| x.as_str()))
        .collect();
    assert_eq!(bodies.len(), 2, "gateway posts: {posts:?}");
    assert!(
        bodies.contains(&one.as_str()),
        "station 1's body: {posts:?}"
    );
    assert!(
        bodies.contains(&two.as_str()),
        "station 3's body: {posts:?}"
    );
}

// ---------- Mail gateway Auto (#274, #275) ----------

const GATEWAY_TWO: &str = "G4TWO";

/// One post the mock hub took: who posted it and the JSON body.
type Posts = Arc<Mutex<Vec<(String, serde_json::Value)>>>;

/// The hub as Auto needs it: Resend posts (every one recorded, so a double
/// post shows), an empty inbox for Check mail, and the real slot board for
/// gateway asks.
async fn auto_hub(posts: Posts) -> u16 {
    use axum::http::HeaderMap;
    use axum::routing::post;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let board = wcr::mail::pick::AskBoard::new();
    let app = axum::Router::new()
        .route(
            "/api/v1/mail/send",
            post(move |h: HeaderMap, body: axum::body::Bytes| {
                let posts = posts.clone();
                async move {
                    let who = h
                        .get("x-wcr-callsign")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_string();
                    if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&body) {
                        posts.lock().unwrap().push((who, v));
                    }
                    axum::Json(serde_json::json!({ "ok": true, "id": "re_harness" }))
                }
            }),
        )
        .route(
            "/api/v1/mail/inbox",
            post(|| async { axum::Json(serde_json::json!({ "ok": true, "headers": [] })) }),
        )
        .route(
            wcr::mail::GATEWAY_ASK_PATH,
            post(move |h: HeaderMap, body: axum::body::Bytes| {
                let board = board.clone();
                async move {
                    let v: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
                    let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
                    let report = wcr::mail::pick::Report {
                        gateway: h
                            .get("x-wcr-callsign")
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or("")
                            .to_string(),
                        snr: v.get("snr").and_then(|x| x.as_f64()).map(|x| x as f32),
                        grid: s("grid"),
                    };
                    let preset = wcr::presets::Preset::parse(&s("preset"))
                        .unwrap_or(wcr::presets::Preset::HfPoor);
                    let slot = board
                        .report(&s("for"), &s("n"), &s("g"), preset, report)
                        .await;
                    axum::Json(serde_json::json!({ "ok": true, "slot": slot }))
                }
            }),
        );
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    port
}

/// A Radio+ sender on Auto (no gateway typed) and two internet-radio
/// gateways. All hear each other. G4GW sits nearer the sender, so with equal
/// links (the mock modem reports no SNR) it ranks first.
struct AutoGroup {
    log: TimedLog,
    posts: Posts,
    status: [u16; 3],
    nodes: Vec<tokio::task::JoinHandle<wcr::error::Result<()>>>,
}

impl AutoGroup {
    async fn start(opts: TimedOpts, drop_rx: LinkDrop, tweak: impl Fn(usize, &mut Config)) -> Self {
        let mut errors = Vec::new();
        for attempt in 1..=3 {
            match Self::try_start(opts, drop_rx.clone(), &tweak).await {
                Ok(g) => {
                    g.wait_mail().await;
                    return g;
                }
                Err(e) => {
                    eprintln!("auto group start attempt {attempt}/3 failed: {e}");
                    errors.push(e);
                }
            }
        }
        panic!("auto group never started: {}", errors.join("; "));
    }

    async fn try_start(
        opts: TimedOpts,
        drop_rx: LinkDrop,
        tweak: &impl Fn(usize, &mut Config),
    ) -> Result<Self, String> {
        let _setup = setup_lock().lock().await;
        let air = wcr::sim::SharedAir::new(0.0);
        let log: TimedLog = Arc::new(Mutex::new(Vec::new()));
        let posts: Posts = Arc::new(Mutex::new(Vec::new()));
        let hub = auto_hub(posts.clone()).await;
        let hub_url = format!("ws://127.0.0.1:{hub}/ws");
        let ports = reserve_ports(6).await;
        let mut nodes = Vec::new();
        let stations = [
            (SENDER, Mode::RadioPlus, "IO91WM"),
            (GATEWAY, Mode::InternetRadio, "IO91WN"),
            (GATEWAY_TWO, Mode::InternetRadio, "IO93AA"),
        ];
        for (i, (call, mode, grid)) in stations.into_iter().enumerate() {
            let me = i as u64 + 1;
            let hear = (1..=3u64).filter(|s| *s != me).collect();
            let (kiss, ctrl) = wcr::sim::mock_modem73_timed(
                air.clone(),
                me,
                hear,
                Some(drop_rx.clone()),
                opts,
                log.clone(),
            )
            .await
            .unwrap();
            let home = scratch(call);
            let mut cfg = station_cfg(
                call,
                &home,
                mode,
                kiss,
                ctrl,
                ports[i * 2],
                ports[i * 2 + 1],
                &hub_url,
            );
            cfg.grid = grid.into();
            cfg.mail.gateway.clear();
            cfg.mail.auto = None;
            tweak(i, &mut cfg);
            nodes.push(tokio::spawn(async move {
                wcr::node::run_node(cfg, false).await
            }));
        }
        let status = [ports[1], ports[3], ports[5]];
        for (i, p) in status.into_iter().enumerate() {
            if let Err(e) = wait_listening(p, &mut nodes[i], 60).await {
                for n in &nodes {
                    n.abort();
                }
                return Err(e);
            }
        }
        Ok(Self {
            log,
            posts,
            status,
            nodes,
        })
    }

    async fn wait_mail(&self) {
        wait_mail_and_radio(&self.status).await;
    }

    async fn tab(&self) -> serde_json::Value {
        reqwest::get(format!("http://127.0.0.1:{}/mail/tab", self.status[0]))
            .await
            .unwrap()
            .json()
            .await
            .unwrap_or_default()
    }

    /// The sender's Auto pick, once an ask has finished.
    async fn wait_pick(&self, secs: u64) -> serde_json::Value {
        let deadline = Instant::now() + Duration::from_secs(secs);
        let mut tab = serde_json::Value::Null;
        while Instant::now() < deadline {
            tab = self.tab().await;
            let state = tab["pick"]["state"].as_str().unwrap_or("");
            if state == "picked" || state == "none_heard" {
                return tab;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        tab
    }

    /// The sender's Auto pick once a gateway is picked. The sender's first
    /// ask goes about a minute after start, when the gateways' first beacons
    /// are due as well. A mail burst keys with the busy test off once the
    /// channel is quiet, so a beacon that starts in that short gap walks over
    /// the ask and no gateway hears it (main CI, 2026-11-30). Auto asks again
    /// by itself; wait for that only when the trace shows the ask collided.
    async fn wait_picked(&self, secs: u64) -> serde_json::Value {
        let mut tab = self.wait_pick(secs).await;
        if tab["pick"]["state"] != "none_heard" || !self.ask_collided() {
            return tab;
        }
        eprintln!(
            "the gateway ask collided with a neighbour's frame; waiting for Auto to ask again"
        );
        let deadline = Instant::now() + Duration::from_secs(300);
        while Instant::now() < deadline {
            tab = self.tab().await;
            if tab["pick"]["state"] == "picked" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        tab
    }

    /// Another station was keying while the sender keyed its gateway ask.
    fn ask_collided(&self) -> bool {
        let asks = self.frames_of(OP_GW_ASK);
        let log = self.log.lock().unwrap();
        asks.iter().filter(|a| a.0 == 1).any(|&(_, start, end)| {
            log.iter()
                .any(|k| k.station != 1 && !k.dropped && k.at < end && k.at + k.len > start)
        })
    }

    async fn compose(&self, body: &str) -> String {
        let v: serde_json::Value = reqwest::Client::new()
            .post(format!("http://127.0.0.1:{}/mail/compose", self.status[0]))
            .json(&serde_json::json!({
                "to": "operator@example.com",
                "subject": "auto",
                "body": body,
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        v.get("id")
            .and_then(|x| x.as_str())
            .unwrap_or_else(|| panic!("compose: {v}"))
            .to_string()
    }

    async fn row(&self, id: &str) -> serde_json::Value {
        for folder in ["outbox", "sent"] {
            let rows: Vec<serde_json::Value> = reqwest::get(format!(
                "http://127.0.0.1:{}/mail/list?folder={folder}",
                self.status[0]
            ))
            .await
            .unwrap()
            .json()
            .await
            .unwrap_or_default();
            if let Some(r) = rows.into_iter().find(|r| r["id"] == id) {
                return r;
            }
        }
        serde_json::Value::Null
    }

    async fn wait_done(&self, id: &str, secs: u64) -> serde_json::Value {
        let deadline = Instant::now() + Duration::from_secs(secs);
        let mut row = serde_json::Value::Null;
        while Instant::now() < deadline {
            row = self.row(id).await;
            if is_done(row["state"].as_str().unwrap_or("")) {
                return row;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        row
    }

    fn trace(&self, t0: Instant) -> String {
        let mut out = String::new();
        for k in self.log.lock().unwrap().iter() {
            let what = match chunk_of(&k.payload) {
                Some((op, idx, count)) => format!("WCRM op{op} {}/{count}", idx + 1),
                None if k.payload.starts_with(b"WCRP\t") => "WCRP slice".to_string(),
                None => format!("chat {} B", k.payload.len()),
            };
            out.push_str(&format!(
                "{:7.1}s st{} {what}{}\n",
                k.at.saturating_duration_since(t0).as_secs_f64(),
                k.station,
                if k.dropped { " DROPPED" } else { "" }
            ));
        }
        out
    }

    /// `(station, start, end)` of every frame with mail op `op`.
    fn frames_of(&self, op: u8) -> Vec<(u64, Instant, Instant)> {
        self.log
            .lock()
            .unwrap()
            .iter()
            .filter(|k| chunk_of(&k.payload).is_some_and(|(o, _, _)| o == op))
            .map(|k| (k.station, k.at, k.at + k.len))
            .collect()
    }

    fn stop(self) {
        for n in self.nodes {
            n.abort();
        }
    }
}

fn auto_opts() -> TimedOpts {
    TimedOpts {
        frame_ms: 1_500,
        count_tx: false,
        collide: true,
        csma_stuck_ms: 0,
        rung_airtime: false,
        noise_pct: 0,
        rx_after_decode: false,
    }
}

fn hear_all() -> LinkDrop {
    Arc::new(|_, _, _| false)
}

/// `MailOp::GwAsk`, `MailOp::GwReply` and `MailOp::ListHdr` on the wire.
const OP_GW_ASK: u8 = 8;
const OP_GW_REPLY: u8 = 9;
const OP_LIST_HDR: u8 = 2;

/// Two gateways hear the ask. The hub gives them slots so their replies do
/// not overlap, the sender picks one, the mail goes to that one only and is
/// posted once, and the outbox row names the gateway used.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn auto_picks_one_gateway_and_the_mail_is_posted_once() {
    let _hang = watchdog(TEST_LIMIT);
    let g = AutoGroup::start(auto_opts(), hear_all(), |_, _| {}).await;
    let t0 = Instant::now();
    let tab = g.wait_picked(180).await;
    let trace = g.trace(t0);
    assert_eq!(tab["pick"]["state"], "picked", "{tab}\n{trace}");
    let list: Vec<&str> = tab["pick"]["list"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["call"].as_str())
        .collect();
    assert_eq!(
        list,
        [GATEWAY, GATEWAY_TWO],
        "both replied, nearer first on a tie\n{trace}"
    );
    assert!(
        tab["gateway_line"].as_str().unwrap_or("").contains(GATEWAY),
        "{tab}"
    );

    // The replies keyed in turn: no two gateways on the air at once.
    let replies = g.frames_of(OP_GW_REPLY);
    assert!(replies.len() >= 2, "{trace}");
    for a in &replies {
        for b in &replies {
            if a.0 != b.0 {
                assert!(a.2 <= b.1 || b.2 <= a.1, "replies overlap\n{trace}");
            }
        }
    }

    let id = g.compose("Auto picked a gateway for this one.").await;
    let row = g.wait_done(&id, 300).await;
    let trace = g.trace(t0);
    let posts = g.posts.lock().unwrap().clone();
    g.stop();
    assert_eq!(row["state"], "sent", "{row}\n{trace}");
    assert_eq!(row["via"][0]["gateway"], GATEWAY, "{row}");
    assert_eq!(row["via"].as_array().map(Vec::len), Some(1), "{row}");
    assert_eq!(posts.len(), 1, "posted once: {posts:?}\n{trace}");
    assert_eq!(posts[0].0, GATEWAY);
}

/// With encryption on, the sender's Auto ask carries its key and the
/// gateway's reply carries the gateway's. The mail then goes sealed: no To,
/// Subject or text on the air, and the gateway posts it whole and plain.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn auto_with_encryption_the_mail_goes_sealed_over_the_air() {
    let _hang = watchdog(TEST_LIMIT);
    let g = AutoGroup::start(auto_opts(), hear_all(), |i, cfg| {
        if i == 0 {
            cfg.encryption.warning_accepted = true;
            cfg.encryption.default_on = true;
        }
    })
    .await;
    let t0 = Instant::now();
    let tab = g.wait_picked(180).await;
    assert_eq!(tab["pick"]["state"], "picked", "{tab}\n{}", g.trace(t0));
    let text = "Secret field day plans: meet at the water tower at nine.";
    let id = g.compose(text).await;
    let row = g.wait_done(&id, 300).await;
    let trace = g.trace(t0);
    let posts = g.posts.lock().unwrap().clone();
    let leaked = g.log.lock().unwrap().iter().any(|k| {
        let p = String::from_utf8_lossy(&k.payload);
        p.contains("water tower") || p.contains("operator@example.com")
    });
    g.stop();
    assert_eq!(row["state"], "sent", "{row}\n{trace}");
    assert_eq!(row["sealed"], true, "{row}");
    assert!(
        !leaked,
        "mail text or To went on the air in the clear\n{trace}"
    );
    assert_eq!(posts.len(), 1, "posted once: {posts:?}\n{trace}");
    let posted = posts[0].1.to_string();
    assert!(posted.contains("water tower"), "{posted}");
    assert!(posted.contains("operator@example.com"), "{posted}");
}

/// With encryption on, Check mail sends our key and the gateway's list
/// answer comes back sealed, and still reads as the list.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn auto_check_mail_with_encryption_comes_back_sealed() {
    let _hang = watchdog(TEST_LIMIT);
    let g = AutoGroup::start(auto_opts(), hear_all(), |i, cfg| {
        if i == 0 {
            cfg.encryption.warning_accepted = true;
            cfg.encryption.default_on = true;
        }
    })
    .await;
    let t0 = Instant::now();
    let tab = g.wait_picked(180).await;
    assert_eq!(tab["pick"]["state"], "picked", "{tab}\n{}", g.trace(t0));
    reqwest::Client::new()
        .post(format!("http://127.0.0.1:{}/mail/check", g.status[0]))
        .send()
        .await
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(120);
    let mut notice = String::new();
    while Instant::now() < deadline {
        notice = g.tab().await["notice"].as_str().unwrap_or("").to_string();
        if !notice.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let trace = g.trace(t0);
    let sealed_list = g.log.lock().unwrap().iter().any(|k| {
        chunk_of(&k.payload).is_some_and(|(op, _, _)| op == OP_LIST_HDR)
            && String::from_utf8_lossy(&k.payload).contains("\"e\":true")
    });
    g.stop();
    assert_eq!(notice, "no new mail", "{trace}");
    assert!(sealed_list, "the list answer was not sealed\n{trace}");
}

/// Check mail goes to the picked gateway only: one list reply on the air.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn auto_check_mail_is_answered_by_one_gateway() {
    let _hang = watchdog(TEST_LIMIT);
    let g = AutoGroup::start(auto_opts(), hear_all(), |_, _| {}).await;
    let t0 = Instant::now();
    let tab = g.wait_picked(180).await;
    assert_eq!(tab["pick"]["state"], "picked", "{tab}\n{}", g.trace(t0));
    reqwest::Client::new()
        .post(format!("http://127.0.0.1:{}/mail/check", g.status[0]))
        .send()
        .await
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(120);
    let mut notice = String::new();
    while Instant::now() < deadline {
        notice = g.tab().await["notice"].as_str().unwrap_or("").to_string();
        if !notice.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    // Room for a stray second reply to show up.
    tokio::time::sleep(Duration::from_secs(10)).await;
    let trace = g.trace(t0);
    let lists = g.frames_of(OP_LIST_HDR);
    g.stop();
    assert_eq!(notice, "no new mail", "{trace}");
    let who: std::collections::HashSet<u64> = lists.iter().map(|l| l.0).collect();
    assert_eq!(
        who,
        [2u64].into_iter().collect(),
        "one responder, G4GW\n{trace}"
    );
}

/// The picked gateway stops hearing the sender's mail. After its tries the
/// mail moves to the next gateway heard, is posted once, and the row shows
/// both gateways in the order they were used.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn auto_falls_back_to_the_next_gateway() {
    let _hang = watchdog(TEST_LIMIT);
    // Station 2 (G4GW) never hears station 1's mail chunks.
    let drop_rx: LinkDrop = Arc::new(|from, to, frame: &[u8]| {
        from == 1
            && to == 2
            && (frame.starts_with(b"WCRP\t")
                || chunk_of(frame).is_some_and(|(op, _, _)| is_data_op(op)))
    });
    let g = AutoGroup::start(auto_opts(), drop_rx, |i, cfg| {
        if i == 0 {
            cfg.rf.max_retries = 1;
        }
    })
    .await;
    let t0 = Instant::now();
    let tab = g.wait_picked(180).await;
    assert_eq!(tab["pick"]["state"], "picked", "{tab}\n{}", g.trace(t0));
    let id = g.compose("The first gateway cannot hear this one.").await;
    let row = g.wait_done(&id, 600).await;
    let trace = g.trace(t0);
    let posts = g.posts.lock().unwrap().clone();
    g.stop();
    assert_eq!(row["state"], "sent", "{row}\n{trace}");
    let via: Vec<&str> = row["via"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v["gateway"].as_str())
        .collect();
    assert_eq!(via, [GATEWAY, GATEWAY_TWO], "{row}");
    assert_eq!(posts.len(), 1, "{posts:?}");
    assert_eq!(posts[0].0, GATEWAY_TWO);
}

/// Nobody hears the sender: the mail fails with "No mail gateway heard".
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn auto_with_no_gateway_heard_says_so() {
    let _hang = watchdog(TEST_LIMIT);
    let deaf: LinkDrop = Arc::new(|from, _, _| from == 1);
    let g = AutoGroup::start(auto_opts(), deaf, |_, _| {}).await;
    let t0 = Instant::now();
    let tab = g.wait_pick(180).await;
    assert_eq!(tab["pick"]["state"], "none_heard", "{tab}\n{}", g.trace(t0));
    assert_eq!(tab["gateway_line"], "No mail gateway heard");
    let id = g.compose("Nobody will hear this.").await;
    let row = g.wait_done(&id, 300).await;
    let trace = g.trace(t0);
    let posts = g.posts.lock().unwrap().len();
    g.stop();
    assert_eq!(row["state"], "failed", "{row}\n{trace}");
    assert!(
        row["detail"]
            .as_str()
            .unwrap_or("")
            .starts_with("No mail gateway heard"),
        "{row}"
    );
    assert_eq!(posts, 0);
}

/// Nobody hears the first ask, then the gateways come in range. Auto asks
/// again by itself (no restart, no mail sent) and MAIL GW turns to the
/// gateway: before, "No mail gateway heard" stayed until the app restarted.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn auto_asks_again_after_hearing_no_gateway() {
    let _hang = watchdog(TEST_LIMIT);
    let deaf = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let drop_rx: LinkDrop = {
        let deaf = deaf.clone();
        Arc::new(move |from, _, _| from == 1 && deaf.load(std::sync::atomic::Ordering::Relaxed))
    };
    let g = AutoGroup::start(auto_opts(), drop_rx, |_, _| {}).await;
    let t0 = Instant::now();
    let tab = g.wait_pick(180).await;
    assert_eq!(tab["pick"]["state"], "none_heard", "{tab}\n{}", g.trace(t0));
    deaf.store(false, std::sync::atomic::Ordering::Relaxed);
    // The first re-ask is due 2 minutes after the miss (sooner when a
    // gateway beacon is heard); allow the ask and its replies on top.
    let deadline = Instant::now() + Duration::from_secs(300);
    let mut tab = serde_json::Value::Null;
    while Instant::now() < deadline {
        tab = g.tab().await;
        if tab["pick"]["state"] == "picked" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let trace = g.trace(t0);
    g.stop();
    assert_eq!(tab["pick"]["state"], "picked", "{tab}\n{trace}");
    assert!(
        tab["gateway_line"]
            .as_str()
            .unwrap_or("")
            .starts_with("Auto: "),
        "{tab}"
    );
}

/// A mail carrying a file goes through the gateway untouched: the file
/// rides in the mail text, so the gateway posts the same body and the hub
/// can take the file out for Resend.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_mail_with_a_file_reaches_the_hub_whole() {
    let _hang = watchdog(TEST_LIMIT);
    let drop_rx: LinkDrop = Arc::new(|_, _, _| false);
    // Files go with mail over the radio on vhf-fast only.
    let pair = Pair::start_tweaked(
        TimedOpts {
            frame_ms: 2_000,
            count_tx: false,
            collide: false,
            csma_stuck_ms: 0,
            rung_airtime: false,
            noise_pct: 0,
            rx_after_decode: false,
        },
        drop_rx,
        Duration::ZERO,
        |_, cfg| {
            cfg.modem.preset = "vhf-fast".into();
            cfg.rf.frequency_khz = 145_500;
        },
    )
    .await;
    let file = wcr::mail::attach::Attachment {
        name: "log.csv".into(),
        data: (0..1200u32).map(|i| (i % 251) as u8).collect(),
    };
    let body = wcr::mail::attach::join("The log from the hill.", &file);
    let id = pair.compose(&body).await;
    let row = pair.wait_state(&id, "sent", 220).await;
    let posts = pair.posts.lock().unwrap().clone();
    pair.stop();
    assert!(row.is_some(), "the mail never reached Sent");
    assert_eq!(posts.len(), 1, "gateway posts: {posts:?}");
    let posted = posts[0].get("body").and_then(|x| x.as_str()).unwrap_or("");
    let (text, got) = wcr::mail::attach::split(posted);
    assert_eq!(text, "The log from the hill.");
    assert_eq!(got, vec![file]);
}

/// QA #365: a mail with a big file on vhf-fast goes in normal 1 KB QAM16
/// frames, block by block, each block answered by the gateway's report.
/// The send's `keyed` count climbs chunk by chunk (never 0 straight to all),
/// no frame is wider than modem73's normal frame, and the hub gets the
/// file whole, once.
async fn big_mail_goes_through(file_kb: usize, limit_secs: u64) {
    big_mail_over(file_kb, limit_secs, Arc::new(|_, _, _| false), 3, "base").await;
}

/// [`big_mail_goes_through`] over a link that drops what `drop_rx` says;
/// `resent` data frames may go twice.
/// `duty` is `[rf] duty`: a handheld must rest between blocks (the row
/// says `resting:N` meanwhile), a base never does (QA #365 rc11).
async fn big_mail_over(
    file_kb: usize,
    limit_secs: u64,
    drop_rx: LinkDrop,
    resent: u64,
    duty: &'static str,
) -> Vec<wcr::sim::TimedKey> {
    let pair = Pair::start_tweaked(
        TimedOpts {
            frame_ms: 60,
            count_tx: false,
            collide: false,
            csma_stuck_ms: 0,
            rung_airtime: false,
            noise_pct: 0,
            rx_after_decode: false,
        },
        drop_rx,
        Duration::ZERO,
        move |_, cfg| {
            cfg.modem.preset = "vhf-fast".into();
            cfg.rf.frequency_khz = 145_500;
            cfg.rf.duty = duty.into();
        },
    )
    .await;
    let mut seed = 0x2545_f491_u32;
    let data: Vec<u8> = (0..file_kb * 1024)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as u8
        })
        .collect();
    let file = wcr::mail::attach::Attachment {
        name: "survey.bin".into(),
        data,
    };
    let body = wcr::mail::attach::join("The survey data.", &file);
    let t0 = Instant::now();
    let id = pair.compose(&body).await;
    let deadline = Instant::now() + Duration::from_secs(limit_secs);
    let mut seen = Vec::new();
    let mut rested = false;
    let mut row = None;
    while Instant::now() < deadline {
        let v: Option<serde_json::Value> = async {
            reqwest::get(format!(
                "http://127.0.0.1:{}/mail/open?id={id}",
                pair.status[0]
            ))
            .await
            .ok()?
            .json()
            .await
            .ok()
        }
        .await;
        if let Some(v) = v {
            let keyed = v.get("keyed").and_then(|k| k.as_u64()).unwrap_or(0);
            if seen.last() != Some(&keyed) {
                seen.push(keyed);
            }
            rested |= v
                .get("detail")
                .and_then(|d| d.as_str())
                .is_some_and(|d| d.starts_with("resting:"));
            let state = v.get("state").and_then(|s| s.as_str()).unwrap_or("");
            if state == "sent" || state == "failed" {
                row = Some(v);
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    let posts = pair.posts.lock().unwrap().clone();
    let log = pair.log.lock().unwrap().clone();
    let took = t0.elapsed();
    pair.stop();
    let row = row.unwrap_or_else(|| panic!("{file_kb} KB mail never finished; keyed {seen:?}"));
    let chunks = row.get("chunks").and_then(|c| c.as_u64()).unwrap_or(0);
    assert_eq!(
        row.get("state").and_then(|s| s.as_str()),
        Some("sent"),
        "{file_kb} KB: {row}"
    );
    assert_eq!(
        posts.len(),
        1,
        "{file_kb} KB: gateway posts {}",
        posts.len()
    );
    let posted = posts[0].get("body").and_then(|x| x.as_str()).unwrap_or("");
    let (text, got) = wcr::mail::attach::split(posted);
    assert_eq!(text, "The survey data.");
    assert!(
        got == vec![file],
        "{file_kb} KB: the file did not arrive whole"
    );
    let mine: Vec<_> = log
        .iter()
        .filter(|k| k.station == 1 && is_mail(&k.payload))
        .collect();
    assert!(mine.iter().all(|k| !k.dropped && k.payload.len() <= 1024));
    assert!(
        mine.iter().any(|k| k.payload.len() > 512),
        "{file_kb} KB: no normal-size frames"
    );
    // The bar steps: several distinct keyed counts on the way up.
    let between = seen.iter().filter(|&&k| k > 0 && k < chunks).count();
    assert!(
        between >= 3,
        "{file_kb} KB: keyed went {seen:?} of {chunks}"
    );
    let data_frames = mine
        .iter()
        .filter(|k| chunk_of(&k.payload).is_some_and(|(op, _, _)| is_data_op(op)))
        .count() as u64;
    // Only what the gateway lacked goes again.
    assert!(
        data_frames <= chunks + resent,
        "{file_kb} KB: {data_frames} data frames for {chunks} chunks"
    );
    assert_eq!(
        rested,
        duty != "base",
        "{file_kb} KB on {duty}: rested {rested}"
    );
    eprintln!(
        "{file_kb} KB on {duty}: {chunks} chunks, {data_frames} data frames, {:.0} s",
        took.as_secs_f64()
    );
    log
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_32_kb_file_goes_by_mail_on_vhf_fast() {
    let _hang = watchdog(TEST_LIMIT);
    big_mail_goes_through(32, 300).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_128_kb_file_goes_by_mail_on_vhf_fast() {
    let _hang = watchdog(TEST_LIMIT);
    big_mail_goes_through(128, 600).await;
}

/// Chunks lost in the middle of blocks are keyed again at the start of the
/// next block, and only those.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_big_mail_resends_only_the_chunks_a_block_lost() {
    let _hang = watchdog(TEST_LIMIT);
    let lost = Arc::new(Mutex::new(std::collections::HashSet::new()));
    let lost_c = lost.clone();
    let drop_rx: LinkDrop = Arc::new(move |from, to, frame| {
        let Some((op, idx, _)) = chunk_of(frame) else {
            return false;
        };
        from == 1
            && to == 2
            && is_data_op(op)
            && idx % 25 == 3
            && lost_c.lock().unwrap().insert(idx)
    });
    // 64 KB: about 96 chunks over three blocks, four of them lost once.
    big_mail_over(64, 600, drop_rx, 6, "base").await;
    assert!(lost.lock().unwrap().len() >= 3);
}

/// QA #365 rc13 item 3: the gateway's first two reports never reach the
/// sender (as at the handheld, ~6 dB). The sender probes, hears the third
/// report, and the chunks the block lost go again whole on the first rung,
/// not cut into RDM-1200S slices (rc13: ~15 s per chunk).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn lost_reports_do_not_slow_the_resend() {
    let _hang = watchdog(TEST_LIMIT);
    let lost = Arc::new(Mutex::new(std::collections::HashSet::new()));
    let lost_c = lost.clone();
    let reports = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let reports_c = reports.clone();
    let drop_rx: LinkDrop = Arc::new(move |from, to, frame| {
        let Some((op, idx, _)) = chunk_of(frame) else {
            return false;
        };
        if from == 2 && to == 1 && op == 6 {
            // MailOp::ChunkAck: the first two go unheard.
            return reports_c.fetch_add(1, std::sync::atomic::Ordering::SeqCst) < 2;
        }
        from == 1
            && to == 2
            && is_data_op(op)
            && (10..14).contains(&idx)
            && lost_c.lock().unwrap().insert(idx)
    });
    let log = big_mail_over(32, 900, drop_rx, 6, "base").await;
    assert!(
        reports.load(std::sync::atomic::Ordering::SeqCst) >= 3,
        "the gateway reported {} times",
        reports.load(std::sync::atomic::Ordering::SeqCst)
    );
    for idx in 10..14u16 {
        let whole = log
            .iter()
            .filter(|k| k.station == 1)
            .filter(|k| chunk_of(&k.payload).is_some_and(|(op, i, _)| is_data_op(op) && i == idx))
            .count();
        assert!(
            whole >= 2,
            "chunk {idx} went whole {whole} time(s): the resend was sliced"
        );
    }
}

/// QA #365 rc11: on a handheld (the default) the radio rests between the
/// blocks of a big mail, and the row says so while it does.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_handheld_rests_between_blocks_of_a_big_mail() {
    let _hang = watchdog(TEST_LIMIT);
    big_mail_over(64, 600, Arc::new(|_, _, _| false), 3, "handheld").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_512_kb_file_goes_by_mail_on_vhf_fast() {
    let _hang = watchdog(TEST_LIMIT);
    big_mail_goes_through(512, 1500).await;
}

/// QA #365: Cancel stops a big mail mid-block. The row turns Failed with
/// the reason, and the radio stops keying its chunks within a few frames.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancel_stops_a_big_mail_mid_block() {
    let _hang = watchdog(TEST_LIMIT);
    let pair = Pair::start_tweaked(
        TimedOpts {
            frame_ms: 300,
            count_tx: false,
            collide: false,
            csma_stuck_ms: 0,
            rung_airtime: false,
            noise_pct: 0,
            rx_after_decode: false,
        },
        Arc::new(|_, _, _| false),
        Duration::ZERO,
        |_, cfg| {
            cfg.modem.preset = "vhf-fast".into();
            cfg.rf.frequency_khz = 145_500;
        },
    )
    .await;
    let file = wcr::mail::attach::Attachment {
        name: "big.bin".into(),
        data: (0..64 * 1024u32).map(|i| (i * 7 % 253) as u8).collect(),
    };
    let id = pair
        .compose(&wcr::mail::attach::join("Too big after all.", &file))
        .await;
    let open = format!("http://127.0.0.1:{}/mail/open?id={id}", pair.status[0]);
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        let v: serde_json::Value = reqwest::get(&open).await.unwrap().json().await.unwrap();
        if v.get("keyed").and_then(|k| k.as_u64()).unwrap_or(0) >= 5 {
            break;
        }
        assert!(Instant::now() < deadline, "never started keying: {v}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let v: serde_json::Value = reqwest::Client::new()
        .post(format!("http://127.0.0.1:{}/mail/cancel", pair.status[0]))
        .json(&serde_json::json!({ "id": id }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(v.get("ok").and_then(|o| o.as_bool()), Some(true), "{v}");
    let cancelled_at = Instant::now();
    tokio::time::sleep(Duration::from_secs(8)).await;
    let row: serde_json::Value = reqwest::get(&open).await.unwrap().json().await.unwrap();
    let log = pair.log.lock().unwrap().clone();
    let posts = pair.posts.lock().unwrap().len();
    pair.stop();
    assert_eq!(
        row.get("state").and_then(|s| s.as_str()),
        Some("failed"),
        "{row}"
    );
    assert!(row
        .get("detail")
        .and_then(|s| s.as_str())
        .unwrap_or("")
        .starts_with("Cancelled"));
    assert_eq!(posts, 0);
    // Frames already handed to the modem may still key; nothing after that.
    let late = log
        .iter()
        .filter(|k| k.station == 1 && is_mail(&k.payload))
        .filter(|k| k.handed > cancelled_at + Duration::from_millis(300))
        .count();
    assert_eq!(
        late, 0,
        "{late} mail frames handed to the modem after Cancel"
    );
}
