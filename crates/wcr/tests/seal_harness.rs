//! Sealed (encrypted) direct chats between two stations that hear each other:
//! the keys swap over the air on first contact, the line never goes as plain
//! text, and a changed key is noticed and recovered from.

#[path = "common/watchdog.rs"]
mod common_watchdog;
use common_watchdog::{watchdog, TEST_LIMIT};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
use tokio::net::tcp::OwnedWriteHalf;
use tokio::net::TcpStream;
use wcr::config::Config;
use wcr::modes::Mode;
use wcr::proto::{Envelope, MsgType};
use wcr::sim::LinkDrop;

const A: &str = "G4AAA";
const B: &str = "M0BBB";

fn suite_lock() -> &'static tokio::sync::Mutex<()> {
    static LOCK: std::sync::LazyLock<tokio::sync::Mutex<()>> =
        std::sync::LazyLock::new(|| tokio::sync::Mutex::new(()));
    &LOCK
}

fn scratch(name: &str) -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let p = std::env::temp_dir().join(format!("wcr-seal-{name}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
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

async fn wait_tcp(port: u16, secs: u64) {
    let addr = format!("127.0.0.1:{port}");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(secs);
    while tokio::time::Instant::now() < deadline {
        if TcpStream::connect(&addr).await.is_ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    panic!("timed out waiting for {addr}");
}

fn radio_cfg(callsign: &str, home: &Path, kiss: u16, ctrl: u16, irc: u16, status: u16) -> Config {
    let mut cfg = Config {
        callsign: callsign.into(),
        grid: "IO91WM".into(),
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
            files_dir: home.join("files"),
            ..Default::default()
        },
        ..Default::default()
    };
    cfg.irc.bind = format!("127.0.0.1:{irc}");
    cfg.status.bind = format!("127.0.0.1:{status}");
    cfg.modem.host = "127.0.0.1".into();
    cfg.modem.kiss_port = kiss;
    cfg.modem.control_port = ctrl;
    cfg.modem.preset = "vhf-fm".into();
    cfg.rf.turnaround_ms = 0;
    cfg.rf.slot_ms = 40;
    cfg.rf.quiet_ms = 40;
    cfg.rf.ack_dither_ms = 0;
    cfg.rf.retry_jitter = false;
    cfg.rf.beacon_jitter_s = 0;
    cfg.rf.startup_hold_s = 0;
    cfg.rf.emergency_dup_ms = 60_000;
    cfg.rf.frequency_khz = 144_950;
    cfg.normalize();
    cfg
}

async fn wait_radio(ports: &[u16]) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while tokio::time::Instant::now() < deadline {
        let mut ok = true;
        for p in ports {
            let label = match reqwest::get(format!("http://127.0.0.1:{p}/status")).await {
                Ok(r) => r
                    .json::<serde_json::Value>()
                    .await
                    .ok()
                    .and_then(|v| v.get("audio_label")?.as_str().map(str::to_string))
                    .unwrap_or_default(),
                Err(_) => String::new(),
            };
            ok &= matches!(label.as_str(), "low" | "good" | "hot");
        }
        if ok {
            return;
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    panic!("radio modems never reported a level");
}

struct Client {
    lines: Arc<Mutex<Vec<String>>>,
    w: OwnedWriteHalf,
}

impl Client {
    async fn connect(port: u16, nick: &str) -> Self {
        let stream = TcpStream::connect(format!("127.0.0.1:{port}"))
            .await
            .unwrap();
        let (r, mut w) = stream.into_split();
        let burst = format!(
            "CAP LS\r\nNICK {nick}\r\nUSER {nick} 0 * :wcr seal\r\nCAP REQ :message-tags echo-message server-time msgid\r\nCAP END\r\n"
        );
        w.write_all(burst.as_bytes()).await.unwrap();
        let lines = Arc::new(Mutex::new(Vec::new()));
        let sink = lines.clone();
        tokio::spawn(async move {
            let mut reader = tokio::io::BufReader::new(r);
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line).await {
                    Ok(0) | Err(_) => break,
                    Ok(_) => sink.lock().unwrap().push(line.trim_end().to_string()),
                }
            }
        });
        Self { lines, w }
    }

    async fn send(&mut self, line: &str) {
        self.w
            .write_all(format!("{line}\r\n").as_bytes())
            .await
            .unwrap();
    }

    fn lines(&self) -> Vec<String> {
        self.lines.lock().unwrap().clone()
    }

    async fn wait_for(&self, secs: u64, pred: impl Fn(&[String]) -> bool) -> bool {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(secs);
        while tokio::time::Instant::now() < deadline {
            if pred(&self.lines()) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        pred(&self.lines())
    }
}

/// Msgid of the first mark A's own line got (the line typed into the chat).
fn own_line_id(lines: &[String]) -> Option<String> {
    lines
        .iter()
        .find(|l| l.contains(" TAGMSG ") && l.contains("+radio/delivery="))
        .and_then(|l| {
            l.strip_prefix('@')?
                .split(' ')
                .next()?
                .split(';')
                .find_map(|t| t.strip_prefix("msgid=").map(str::to_string))
        })
}

fn delivered(lines: &[String], id: &str) -> bool {
    lines
        .iter()
        .any(|l| l.contains("+radio/delivery=delivered") && l.contains(id))
}

struct Pair {
    nodes: Vec<tokio::task::JoinHandle<wcr::error::Result<()>>>,
    clients: Vec<Client>,
    homes: Vec<PathBuf>,
    tx: Arc<Mutex<Vec<(u64, Envelope)>>>,
}

impl Pair {
    /// Start two stations; `drop` sees `(from, to, envelope)` and returns
    /// true to lose that copy, and `tweak` is applied to both configs.
    async fn start_tweaked(
        drop: impl Fn(u64, u64, &Envelope) -> bool + Send + Sync + 'static,
        tweak: impl Fn(&mut Config),
    ) -> Self {
        Self::start_tweaked_seeded(drop, tweak, |_| {}).await
    }

    /// [`Pair::start_tweaked`] with `seed` run on the two homes before the
    /// stations start.
    async fn start_tweaked_seeded(
        drop: impl Fn(u64, u64, &Envelope) -> bool + Send + Sync + 'static,
        tweak: impl Fn(&mut Config),
        seed: impl Fn(&[PathBuf]),
    ) -> Self {
        let air = wcr::sim::SharedAir::new(0.0);
        let tx = Arc::new(Mutex::new(Vec::new()));
        {
            let mut rx = air.subscribe_linked();
            let tx = tx.clone();
            tokio::spawn(async move {
                while let Ok((from, frame)) = rx.recv().await {
                    if let Ok(env) = Envelope::decode(&frame) {
                        tx.lock().unwrap().push((from, env));
                    }
                }
            });
        }
        let drop: LinkDrop = Arc::new(move |from, to, frame| {
            Envelope::decode(frame).is_ok_and(|env| drop(from, to, &env))
        });
        let mut prep = Vec::new();
        for (i, call) in [A, B].into_iter().enumerate() {
            let st = i as u64 + 1;
            let hear: HashSet<u64> = [3 - st].into_iter().collect();
            let home = scratch(call);
            let (kiss, ctrl) =
                wcr::sim::mock_modem73_chain_free(air.clone(), st, hear, drop.clone())
                    .await
                    .unwrap();
            prep.push((call, home, kiss, ctrl));
        }
        let seed_homes: Vec<PathBuf> = prep.iter().map(|p| p.1.clone()).collect();
        seed(&seed_homes);
        let ports = reserve_ports(4).await;
        let mut nodes = Vec::new();
        let mut homes = Vec::new();
        for (i, (call, home, kiss, ctrl)) in prep.into_iter().enumerate() {
            let mut cfg = radio_cfg(call, &home, kiss, ctrl, ports[i * 2], ports[i * 2 + 1]);
            tweak(&mut cfg);
            homes.push(home);
            nodes.push(tokio::spawn(async move {
                wcr::node::run_node(cfg, false).await
            }));
        }
        wait_tcp(ports[0], 20).await;
        wait_tcp(ports[2], 20).await;
        wait_radio(&[ports[1], ports[3]]).await;
        let clients = vec![
            Client::connect(ports[0], A).await,
            Client::connect(ports[2], B).await,
        ];
        tokio::time::sleep(Duration::from_millis(400)).await;
        Self {
            nodes,
            clients,
            homes,
            tx,
        }
    }

    fn trace(&self) -> String {
        let mut out = String::new();
        for (from, env) in self.tx.lock().unwrap().iter() {
            let what = match env.kind {
                MsgType::Ack => format!(
                    "ack-of {}",
                    env.acked_id().map(|i| i.hex()).unwrap_or_default()
                ),
                MsgType::Beacon => continue,
                _ => env.body_text(),
            };
            out.push_str(&format!(
                "\n  tx {from} {:?} {} {}>{} {what}",
                env.kind,
                env.msg_id.hex(),
                env.origin,
                env.dest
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

fn sealed_on(cfg: &mut Config) {
    cfg.encryption.warning_accepted = true;
    cfg.encryption.default_on = true;
}

/// Plain text that went on the air in any frame A or B keyed.
fn on_air(pair: &Pair, text: &str) -> bool {
    pair.tx
        .lock()
        .unwrap()
        .iter()
        .any(|(_, env)| env.body.windows(text.len()).any(|w| w == text.as_bytes()))
}

fn keyed(pair: &Pair, kind: MsgType) -> usize {
    pair.tx
        .lock()
        .unwrap()
        .iter()
        .filter(|(_, env)| env.kind == kind)
        .count()
}

/// Put a key for `peer` into `home`'s store before the station starts, as
/// if it had swapped keys with an older install of that station.
fn seed_key(home: &Path, peer: &str) {
    let store = wcr::store::Store::open(&home.join("store.db"), 72, 10_000).unwrap();
    let other = wcr::proto::seal::SealKeys::from_identity(&wcr::proto::IdentityKeys::generate());
    store.set_peer_key(peer, &other.public()).unwrap();
}

const SECRET: &str = "meet at the club hut at seven";

/// First contact: A has no key for B. The line waits while the keys swap
/// over the air, then goes sealed. B shows it with a padlock, A gets [ok],
/// and the words never went on the air.
#[tokio::test]
async fn keys_swap_on_first_contact_and_the_line_goes_sealed() {
    let _hang = watchdog(TEST_LIMIT);
    let _suite = suite_lock().lock().await;
    let mut pair = Pair::start_tweaked(|_, _, _| false, sealed_on).await;
    pair.clients[0]
        .send(&format!("PRIVMSG {B} :{SECRET}"))
        .await;
    let got = pair.clients[1]
        .wait_for(120, |lines| {
            lines
                .iter()
                .any(|l| l.contains("PRIVMSG") && l.contains(&format!("\u{1f512} {SECRET}")))
        })
        .await;
    let ok = pair.clients[0]
        .wait_for(60, |lines| {
            own_line_id(lines).is_some_and(|id| delivered(lines, &id))
        })
        .await;
    let trace = pair.trace();
    let a_lines = pair.clients[0].lines().join("\n");
    let leaked = on_air(&pair, "club hut");
    let keys = keyed(&pair, MsgType::Key);
    let homes = pair.homes.clone();
    pair.stop();
    assert!(got, "B never showed the sealed line{trace}");
    assert!(ok, "A's line never reached [ok]\n{a_lines}{trace}");
    assert!(!leaked, "the text went on the air in the clear{trace}");
    assert!(keys >= 2, "expected an ask and an answer{trace}");
    assert!(
        a_lines.contains("Swapping encryption keys with M0BBB"),
        "{a_lines}"
    );
    assert!(a_lines.contains("Keys swapped with M0BBB"), "{a_lines}");
    // Both stations kept the other's key.
    let a_store = wcr::store::Store::open(&homes[0].join("store.db"), 72, 10_000).unwrap();
    let b_store = wcr::store::Store::open(&homes[1].join("store.db"), 72, 10_000).unwrap();
    assert!(a_store.peer_key(B).unwrap().is_some());
    assert!(b_store.peer_key(A).unwrap().is_some());
}

/// A's own store still has a key for B from an older install of B. A seals
/// with it, B cannot open the line, sends its key instead of a receipt, and
/// A, seeing the key changed, sends the line again with the new key.
#[tokio::test]
async fn a_line_sealed_with_an_old_key_goes_again_with_the_new_one() {
    let _hang = watchdog(TEST_LIMIT);
    let _suite = suite_lock().lock().await;
    let mut pair = Pair::start_tweaked_seeded(
        |_, _, _| false,
        sealed_on,
        |homes| {
            seed_key(&homes[0], B);
        },
    )
    .await;
    pair.clients[0]
        .send(&format!("PRIVMSG {B} :{SECRET}"))
        .await;
    let got = pair.clients[1]
        .wait_for(180, |lines| {
            lines
                .iter()
                .any(|l| l.contains("PRIVMSG") && l.contains(&format!("\u{1f512} {SECRET}")))
        })
        .await;
    let changed = pair.clients[0]
        .wait_for(30, |lines| {
            lines
                .iter()
                .any(|l| l.contains("M0BBB's encryption key changed"))
        })
        .await;
    let trace = pair.trace();
    let a_lines = pair.clients[0].lines().join("\n");
    let b_lines = pair.clients[1].lines().join("\n");
    let leaked = on_air(&pair, "club hut");
    pair.stop();
    assert!(got, "B never showed the line\n{b_lines}{trace}");
    assert!(changed, "A never said B's key changed\n{a_lines}{trace}");
    assert!(a_lines.contains("again with the new key"), "{a_lines}");
    assert!(b_lines.contains("could not be opened"), "{b_lines}");
    assert!(!leaked, "the text went on the air in the clear{trace}");
}

fn warning_accepted(cfg: &mut Config) {
    cfg.encryption.warning_accepted = true;
}

/// Turning the padlock on swaps keys at once, before anything is typed
/// (Tobias 2026-12-07): the chat says it is locked until the keys are
/// swapped, then that they are, with B's key code.
#[tokio::test]
async fn the_padlock_swaps_keys_before_anything_is_typed() {
    let _hang = watchdog(TEST_LIMIT);
    let _suite = suite_lock().lock().await;
    let mut pair = Pair::start_tweaked(|_, _, _| false, warning_accepted).await;
    pair.clients[0].send(&format!("RADIO encrypt {B} on")).await;
    let locked = pair.clients[0]
        .wait_for(10, |lines| {
            lines
                .iter()
                .any(|l| l.contains("locked until your keys are swapped"))
        })
        .await;
    let swapped = pair.clients[0]
        .wait_for(120, |lines| {
            lines
                .iter()
                .any(|l| l.contains("Keys swapped with M0BBB, key code"))
        })
        .await;
    let trace = pair.trace();
    let a_lines = pair.clients[0].lines().join("\n");
    let keys = keyed(&pair, MsgType::Key);
    let homes = pair.homes.clone();
    pair.stop();
    assert!(locked, "A never said the chat is locked\n{a_lines}{trace}");
    assert!(swapped, "A never said the keys swapped\n{a_lines}{trace}");
    assert!(keys >= 2, "expected an ask and an answer{trace}");
    let b_store = wcr::store::Store::open(&homes[1].join("store.db"), 72, 10_000).unwrap();
    assert!(b_store.peer_key(A).unwrap().is_some());
}

/// With the padlock off on that chat, the line goes as plain text with no
/// key swap, even though the station default is on.
#[tokio::test]
async fn the_padlock_off_sends_plain_text() {
    let _hang = watchdog(TEST_LIMIT);
    let _suite = suite_lock().lock().await;
    let mut pair = Pair::start_tweaked(|_, _, _| false, sealed_on).await;
    pair.clients[0]
        .send(&format!("RADIO encrypt {B} off"))
        .await;
    let off = pair.clients[0]
        .wait_for(10, |lines| {
            lines.iter().any(|l| l.contains("encrypt M0BBB off"))
        })
        .await;
    pair.clients[0]
        .send(&format!("PRIVMSG {B} :{SECRET}"))
        .await;
    let got = pair.clients[1]
        .wait_for(60, |lines| {
            lines
                .iter()
                .any(|l| l.contains("PRIVMSG") && l.ends_with(&format!(":{SECRET}")))
        })
        .await;
    let trace = pair.trace();
    let keys = keyed(&pair, MsgType::Key);
    pair.stop();
    assert!(off, "the padlock command was not answered");
    assert!(got, "B never got the plain line{trace}");
    assert_eq!(keys, 0, "no key swap for a plain line{trace}");
}

/// A file in an encrypted chat goes sealed piece by piece once the keys are
/// swapped, and arrives with the exact bytes.
#[tokio::test]
async fn a_file_in_an_encrypted_chat_goes_sealed() {
    let _hang = watchdog(TEST_LIMIT);
    let _suite = suite_lock().lock().await;
    let mut pair = Pair::start_tweaked(|_, _, _| false, sealed_on).await;
    // Before any swap the file is refused with a hint.
    let src = scratch("src").join("notes.txt");
    let body: Vec<u8> = "grid IO91WM, antenna up 10 m, see you on 145.500\n"
        .repeat(30)
        .into_bytes();
    std::fs::write(&src, &body).unwrap();
    pair.clients[0]
        .send(&format!("RADIO file {B} {}", src.display()))
        .await;
    let refused = pair.clients[0]
        .wait_for(10, |lines| {
            lines
                .iter()
                .any(|l| l.contains("send M0BBB a message first"))
        })
        .await;
    pair.clients[0].send(&format!("PRIVMSG {B} :hello")).await;
    let swapped = pair.clients[1]
        .wait_for(120, |lines| {
            lines.iter().any(|l| l.contains("\u{1f512} hello"))
        })
        .await;
    pair.clients[0]
        .send(&format!("RADIO file {B} {}", src.display()))
        .await;
    let got = pair.clients[1]
        .wait_for(240, |lines| lines.iter().any(|l| l.contains("saved to")))
        .await;
    let saved = pair.homes[1].join("files").join(A).join("notes.txt");
    let trace = pair.trace();
    let leaked = on_air(&pair, "antenna up");
    pair.stop();
    assert!(refused, "the file was not refused before the swap{trace}");
    assert!(swapped, "the message never arrived{trace}");
    assert!(got, "B never saved the file{trace}");
    assert_eq!(std::fs::read(&saved).ok(), Some(body), "saved bytes differ");
    assert!(!leaked, "file text went on the air in the clear{trace}");
}

/// Only A has encryption on. B never accepted the warning: its station still
/// answers the key ask and opens A's line, says once that B's own replies go
/// plain, and B's reply goes on the air as plain text.
#[tokio::test]
async fn the_receiver_without_encryption_is_told_its_replies_go_plain() {
    let _hang = watchdog(TEST_LIMIT);
    let _suite = suite_lock().lock().await;
    let mut pair = Pair::start_tweaked(
        |_, _, _| false,
        |cfg: &mut Config| {
            if cfg.callsign.eq_ignore_ascii_case(A) {
                sealed_on(cfg);
            }
        },
    )
    .await;
    pair.clients[0]
        .send(&format!("PRIVMSG {B} :{SECRET}"))
        .await;
    let told = pair.clients[1]
        .wait_for(120, |lines| {
            lines
                .iter()
                .any(|l| l.contains(&format!("\u{1f512} {SECRET}")))
                && lines
                    .iter()
                    .any(|l| l.contains("Your replies still go unencrypted"))
        })
        .await;
    pair.clients[1]
        .send(&format!("PRIVMSG {A} :plain reply here"))
        .await;
    let back = pair.clients[0]
        .wait_for(120, |lines| {
            lines.iter().any(|l| l.contains("plain reply here"))
        })
        .await;
    let trace = pair.trace();
    let b_lines = pair.clients[1].lines().join("\n");
    let reply_plain = on_air(&pair, "plain reply here");
    let leaked = on_air(&pair, "club hut");
    pair.stop();
    assert!(
        told,
        "B never got the line and the plain-replies note\n{b_lines}{trace}"
    );
    assert!(back, "B's reply never reached A{trace}");
    assert!(
        reply_plain,
        "B's reply should go plain: B never switched encryption on{trace}"
    );
    assert!(
        !leaked,
        "A's sealed text went on the air in the clear{trace}"
    );
    assert_eq!(
        b_lines.matches("Your replies still go unencrypted").count(),
        1,
        "the note shows once\n{b_lines}"
    );
}
