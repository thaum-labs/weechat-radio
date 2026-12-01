//! SPDX-License-Identifier: Apache-2.0
//! Email-only TX. Frames go to KISS directly. They never enter the chat air queue.

use super::gateway::{self, SendPath};
use super::hub;
use super::lease::{self, RadioPorts};
use super::pick::{self, Candidate, PickState};
use super::proto::{self, Incoming, MailMeta, MailOp, MailWire};
use super::store::{GetProgress, MailRow, MailStore, WaitHeader};
use super::MailCmd;
use crate::config::Config;
use crate::error::{Error, Result};
use crate::modes::Mode;
use crate::presets::{Preset, Rung};
use crate::proto::IdentityKeys;
use crate::status::SharedStatus;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{broadcast, mpsc};

/// Start at the preset ladder and only step more robust. Never a faster rung.
pub fn mail_rung(preset: Preset, retries: u32) -> Rung {
    let start = preset.ladder_start();
    let idx = (start + retries as usize).min(preset.ladder_end());
    Rung::from_index(idx)
}

/// The rung a gateway keys its reply on. A have-report or an acceptance
/// is a few dozen bytes, and the sender can't go on without hearing it, so
/// on vhf-fast it goes on QPSK 1/2 (about 6 dB more robust than QAM16, the
/// same frame time). QA #365 rc13: the Pi's three `have 42/49` reports on
/// QAM16 went unheard at the handheld (about 6 dB there), each lost report
/// cost a retry, and the retries stepped the resend down to RDM-1200S.
/// Every receiver decodes every mode, so older senders hear it too.
fn reply_rung(preset: Preset, op: MailOp) -> Rung {
    let start = mail_rung(preset, 0);
    if matches!(op, MailOp::ChunkAck | MailOp::CompleteAck) && start == Rung::OfdmQam16Half {
        Rung::OfdmQpskHalf
    } else {
        start
    }
}

/// The message the airtime hint and the sender both split. Chunk boundaries
/// follow this body and header, not a stand-in of the same length.
pub struct AirtimeMail<'a> {
    pub from: &'a str,
    pub to: &'a str,
    pub subject: &'a str,
    pub body: &'a str,
    pub gateway: &'a str,
    pub ack: bool,
}

/// A mail body bigger than this on vhf-fast is a big mail (QA #365, files
/// up to 512 KB): it goes in normal 2.6 s QAM16 frames of up to 1 KB, about
/// twice the bytes per second of 1 s short frames, in blocks of about two
/// minutes, each followed by [`MailOp::BurstEnd`] and the gateway's report.
/// Smaller mail and other presets go exactly as before.
pub const BIG_MAIL_BODY: usize = 16 * 1024;
/// Longest block of a big mail, keyed in one go.
const BLOCK_SECS: f64 = 120.0;
/// Frames handed to the modem ahead of the one on the air while a big
/// mail is fed frame by frame (for progress and Cancel).
const FEED_AHEAD: u64 = 3;
/// Between two blocks: the lease's quiet wait and the mode change.
const LEASE_SETUP_SECS: f64 = 3.0;
/// Row detail while the radio rests between two blocks: `resting:<secs>`.
pub const RESTING: &str = "resting:";
/// A gateway drops a part-received mail after this long with no new chunk.
pub const PARTIAL_MAIL_TTL: Duration = Duration::from_secs(30 * 60);

/// A big mail: vhf-fast and a body over [`BIG_MAIL_BODY`].
pub fn is_big_mail(preset: Preset, body_len: usize) -> bool {
    preset == Preset::VhfFast && body_len > BIG_MAIL_BODY
}

/// The widest frame this rung keys for a mail. A big mail fills normal
/// QAM16 frames; a retry on a slower rung slices its chunks as before.
fn rung_mtu(rung: Rung, big: bool) -> usize {
    if big && rung == Rung::OfdmQam16Half {
        proto::MAX_CHUNK
    } else {
        rung.mail_mtu() as usize
    }
}

fn plan_limit(preset: Preset, body_len: usize) -> usize {
    if is_big_mail(preset, body_len) {
        return proto::MAX_CHUNK;
    }
    (Rung::from_index(preset.ladder_start()).mail_mtu() as usize).min(crate::proto::MAX_BODY)
}

/// Chunks in one block of a big mail: about [`BLOCK_SECS`] of frames.
pub fn block_chunks(preset: Preset) -> usize {
    let frame = mail_rung(preset, 0).frame_secs(proto::MAX_CHUNK);
    ((BLOCK_SECS / frame.max(0.1)) as usize).clamp(8, proto::MAIL_BLOCK_CHUNKS)
}

/// Chunk at the preset's ladder-start payload. A later retry uses a slower
/// rung for the modem, and may slice a frame, but it does not re-split the
/// body. Re-splitting on that smaller payload stamped the byte length as the
/// chunk total.
pub(super) fn plan_mail_wires(preset: Preset, id: &str, mail: &AirtimeMail<'_>) -> Vec<MailWire> {
    plan_mail_wires_sealed(preset, id, mail, None)
}

/// [`plan_mail_wires`], sealed for the gateway whose key is given.
pub(super) fn plan_mail_wires_sealed(
    preset: Preset,
    id: &str,
    mail: &AirtimeMail<'_>,
    sealer: Option<(&crate::proto::seal::SealKeys, &[u8; 32])>,
) -> Vec<MailWire> {
    let mut meta = MailMeta {
        from: mail.from.to_string(),
        to: mail.to.to_string(),
        subject: mail.subject.to_string(),
        dest: mail.gateway.to_string(),
        via: mail.gateway.to_string(),
        ack: mail.ack,
        ..MailMeta::default()
    };
    if let Some((ours, theirs)) = sealer {
        if let Some(body) = super::seal::seal(ours, theirs, &mut meta, mail.body, id) {
            return proto::chunk_to_limit(id, &meta, &body, plan_limit(preset, body.len()));
        }
    }
    proto::chunk_to_limit(id, &meta, mail.body, plan_limit(preset, mail.body.len()))
}

pub fn mail_airtime_secs(
    preset: Preset,
    mail: &AirtimeMail<'_>,
    turnaround_ms: u32,
) -> (f64, usize) {
    // A real mail id is 64 hex chars, and the first chunk carries the header.
    let id = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let wires = plan_mail_wires(preset, id, mail);
    let mtu = plan_limit(preset, mail.body.len());
    let mut lens = Vec::new();
    for w in &wires {
        if let Ok(parts) = proto::frames_for_mtu(&proto::encode_chunk(w), mtu) {
            lens.extend(parts.into_iter().map(|p| p.len()));
        }
    }
    // The hint's burst count is the chunk count the send log prints. Airtime
    // still uses every keyed frame, including a header that had to be sliced.
    let n = wires.len().max(1);
    let mut secs = hint_airtime_secs(preset, lens, turnaround_ms);
    if is_big_mail(preset, mail.body.len()) {
        secs += n.div_ceil(block_chunks(preset)) as f64 * block_gap_secs(preset, turnaround_ms);
    }
    (secs, n)
}

/// Rests a mail adds by `[rf] duty`: one between each two blocks of a big
/// mail (QA #365). Other mail goes in one block and never rests.
pub fn rest_total_secs(preset: Preset, mail: &AirtimeMail<'_>, rest_secs: u32) -> f64 {
    if rest_secs == 0 || !is_big_mail(preset, mail.body.len()) {
        return 0.0;
    }
    let id = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let n = plan_mail_wires(preset, id, mail).len().max(1);
    let blocks = n.div_ceil(block_chunks(preset));
    (blocks.saturating_sub(1) * rest_secs as usize) as f64
}

/// What each block of a big mail adds: its end marker, the gateway's quiet
/// gap, hub-free reply setup and report frame, and the next lease.
fn block_gap_secs(preset: Preset, turnaround_ms: u32) -> f64 {
    let short = mail_rung(preset, 0).frame_secs(0) + f64::from(turnaround_ms) / 1000.0;
    short + gateway::quiet_gap_secs(short) + gateway::REPLY_SETUP_SECS + short + LEASE_SETUP_SECS
}

/// Airtime for the compose hint and progress bar: modem73's real frame
/// times on the first rung, plus the VOX lead and turnaround per frame. The
/// radio's own TNC keeps the byte-rate estimate.
fn hint_airtime_secs(
    preset: Preset,
    frame_lens: impl IntoIterator<Item = usize>,
    turnaround_ms: u32,
) -> f64 {
    if preset.is_radio_tnc() {
        return keyed_airtime_secs(preset, frame_lens, turnaround_ms);
    }
    let rung = mail_rung(preset, 0);
    let per_frame = match preset {
        Preset::VoxSafe => preset.overhead_ms() + turnaround_ms,
        _ => turnaround_ms,
    } as f64
        / 1000.0;
    let mut total = 0.0;
    let mut n = 0usize;
    for len in frame_lens {
        total += rung.frame_secs(len) + per_frame;
        n += 1;
    }
    if n == 0 {
        total = rung.frame_secs(0) + per_frame;
    }
    total
}

/// What the estimate counts: `frames` chunks, keyed in `bursts` keyings
/// (one per ~2 min block of a big mail, else one), with `rest_secs` of
/// `[rf] duty` rest between blocks already inside `secs`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AirtimeEstimate {
    pub secs: f64,
    pub rest_secs: f64,
    pub frames: usize,
    pub bursts: usize,
}

pub fn airtime_estimate(
    preset: Preset,
    mail: &AirtimeMail<'_>,
    turnaround_ms: u32,
    rest_secs: u32,
) -> AirtimeEstimate {
    let (secs, frames) = mail_airtime_secs(preset, mail, turnaround_ms);
    let rest = rest_total_secs(preset, mail, rest_secs);
    let bursts = if is_big_mail(preset, mail.body.len()) {
        frames.div_ceil(block_chunks(preset)).max(1)
    } else {
        1
    };
    AirtimeEstimate {
        secs: secs + rest,
        rest_secs: rest,
        frames,
        bursts,
    }
}

/// `49 frames in 2 bursts, incl. 20 s rest` (QA #365 rc12: "49 bursts" for
/// 49 frames read as one keying each, and whole minutes hid the rest).
pub fn burst_label(est: &AirtimeEstimate) -> String {
    let frames = if est.frames == 1 {
        "1 frame".to_string()
    } else {
        format!("{} frames", est.frames)
    };
    let bursts = if est.bursts == 1 {
        "in one burst".to_string()
    } else {
        format!("in {} bursts", est.bursts)
    };
    let rest = if est.rest_secs > 0.0 {
        format!(", incl. {} s rest", est.rest_secs.round() as u64)
    } else {
        String::new()
    };
    format!("{frames} {bursts}{rest}")
}

/// Airtime of the frames actually keyed, including preset overhead.
/// vhf-fast counts modem73's real frame times (QA #365: its 2400 bps guess
/// was 12% fast for short frames and 30% slow for normal ones).
pub fn keyed_airtime_secs(
    preset: Preset,
    frame_lens: impl IntoIterator<Item = usize>,
    turnaround_ms: u32,
) -> f64 {
    if preset == Preset::VhfFast {
        return hint_airtime_secs(preset, frame_lens, turnaround_ms);
    }
    let mut bytes = 0usize;
    let mut n = 0usize;
    for len in frame_lens {
        bytes += len;
        n += 1;
    }
    let n = n.max(1);
    let bps = preset.bitrate_bps().max(1) as f64;
    let tx = (bytes as f64) * 8.0 / bps;
    tx + n as f64 * (preset.overhead_ms() + turnaround_ms) as f64 / 1000.0
}

/// `4.2 s`, `45 s`, `3 min 10 s` (seconds to the nearest 5 above 90 s, so
/// a duty rest shows; QA #365 rc12).
pub fn humanize_airtime(secs: f64) -> String {
    if secs < 10.0 {
        format!("{secs:.1} s")
    } else if secs <= 90.0 {
        format!("{} s", secs.round() as u64)
    } else {
        let total = ((secs / 5.0).round() * 5.0) as u64;
        let (min, sec) = (total / 60, total % 60);
        if sec == 0 {
            format!("{min} min")
        } else {
            format!("{min} min {sec} s")
        }
    }
}

pub fn airtime_hint(
    mail: &AirtimeMail<'_>,
    preset: Preset,
    hub_only: bool,
    turnaround_ms: u32,
    rest_secs: u32,
) -> String {
    let bytes = mail.body.len();
    if hub_only {
        format!("{bytes} B · hub only")
    } else {
        let est = airtime_estimate(preset, mail, turnaround_ms, rest_secs);
        let warn = if est.secs >= 20.0 || bytes >= 1500 {
            " · not Sent until the gateway accepts it"
        } else {
            ""
        };
        format!(
            "{bytes} B · ~{} on {} ({}){warn}",
            humanize_airtime(est.secs),
            preset.as_str(),
            burst_label(&est)
        )
    }
}

pub fn confirm_air_line(est: &AirtimeEstimate, preset: &str) -> String {
    format!(
        "About {} on the air ({} @ {preset}). Not Sent until the gateway accepts it. Retries can take longer.",
        humanize_airtime(est.secs),
        burst_label(est)
    )
}

/// Chunk indexes still waiting for a gateway ack. Empty `got` means none yet.
pub fn missing_chunk_idxs(total: u32, got: &str) -> Vec<u16> {
    let have: std::collections::HashSet<u16> = got
        .split(',')
        .filter_map(|s| s.parse::<u16>().ok())
        .collect();
    (0..total as u16).filter(|i| !have.contains(i)).collect()
}

struct TxCtx {
    store: Arc<MailStore>,
    cfg: Arc<Mutex<Config>>,
    snap: Arc<SharedStatus>,
    keys: IdentityKeys,
    ports: Arc<dyn Fn() -> RadioPorts + Send + Sync>,
    cmd_tx: mpsc::Sender<MailCmd>,
    tel: broadcast::Sender<crate::telemetry::TelemetryEvent>,
    /// True while `burst` holds the radio. Sampled when a frame arrives.
    keying: Arc<AtomicBool>,
    waits: Mutex<HashMap<String, u64>>,
    checks: Mutex<u64>,
    quiet: Mutex<u64>,
    gets: Mutex<u64>,
    /// Mail id → when it first held for another station's mail.
    holds: Mutex<HashMap<String, std::time::Instant>>,
    /// Mail gateway Auto: the current ask's generation and nonce, the
    /// replies heard so far, and what waits for the ask to finish.
    asks: Mutex<u64>,
    ask_nonce: Mutex<String>,
    heard_gw: Mutex<Vec<Candidate>>,
    after_ask: Mutex<Vec<MailCmd>>,
    /// Unix seconds of the last ask that tried to key.
    ask_tried: Mutex<i64>,
    /// Mail id → gateways it has already failed on.
    tried: Mutex<HashMap<String, Vec<String>>>,
    /// Mail ids that already started a new ask after running out of gateways.
    reasked: Mutex<std::collections::HashSet<String>>,
    /// The gateway the last Check mail or Get went to: its answer has no
    /// sender callsign on it.
    ctl_gw: Mutex<String>,
    /// Big mail: chunks the gateway held when the last block keyed. A
    /// report with more moves on to the next block without using a retry.
    block_base: Mutex<HashMap<String, u32>>,
    /// This station's key pair for sealed mail (from its identity key).
    seal: crate::proto::seal::SealKeys,
    /// Gateway side: stations whose Auto ask carried their key. Our reply
    /// carries ours, so they can seal mail to us.
    wants_key: Mutex<std::collections::HashSet<String>>,
}

struct Assembler {
    slices: HashMap<String, Vec<Option<String>>>,
    /// op+mail id → index → wire. One mail is one bucket. The header total is not a key.
    buckets: HashMap<String, HashMap<u16, MailWire>>,
    /// op+mail id → when a chunk new to that bucket last arrived.
    fresh: HashMap<String, std::time::Instant>,
    from: HashMap<String, String>,
    to: HashMap<String, String>,
    /// Complete messages waiting out the quiet gap before the gateway keys.
    ready: Vec<(MailMeta, String, MailOp)>,
    /// Quiet gaps that ended while a frame was still being received.
    quiet_defers: u8,
    /// Mail id → sender callsign: a chunk arrived for mail the hub already
    /// accepted. The gateway repeats its acceptance once the channel is quiet.
    reack: HashMap<String, String>,
    /// When the last mail frame arrived, and the spacing before it.
    last_rx: Option<std::time::Instant>,
    rx_spacing: f64,
    /// Weakest SNR of the frames since the last finished message. A gateway
    /// ask can span several frames on a slow preset.
    run_snr: Option<f32>,
    /// Buckets whose sender keyed [`MailOp::BurstEnd`] after its last chunk:
    /// no tail to wait for, report now.
    ended: std::collections::HashSet<String>,
}

impl Assembler {
    fn new() -> Self {
        Self {
            slices: HashMap::new(),
            buckets: HashMap::new(),
            fresh: HashMap::new(),
            from: HashMap::new(),
            to: HashMap::new(),
            ready: Vec::new(),
            quiet_defers: 0,
            reack: HashMap::new(),
            last_rx: None,
            rx_spacing: 0.0,
            run_snr: None,
            ended: std::collections::HashSet::new(),
        }
    }

    /// Forget mail that stopped arriving [`PARTIAL_MAIL_TTL`] ago: a big
    /// mail cancelled or cut off mid-send does not stay in memory.
    fn prune(&mut self) {
        let stale: Vec<String> = self
            .fresh
            .iter()
            .filter(|(_, t)| t.elapsed() > PARTIAL_MAIL_TTL)
            .map(|(k, _)| k.clone())
            .collect();
        for key in stale {
            tracing::info!("mail {key} dropped: nothing new for 30 min");
            self.buckets.remove(&key);
            self.fresh.remove(&key);
            self.ended.remove(&key);
        }
    }

    /// A gap longer than the quiet cap is a new burst, not frame spacing.
    fn note_frame(&mut self, now: std::time::Instant) {
        if let Some(prev) = self.last_rx {
            let gap = now.saturating_duration_since(prev).as_secs_f64();
            self.rx_spacing = if gap < gateway::MAX_QUIET_GAP_SECS {
                gap
            } else {
                0.0
            };
        }
        self.last_rx = Some(now);
    }

    /// The longest time any incomplete mail's sender may still be keying the
    /// rest of its burst. `frame_secs` stands in for spacing not yet heard.
    fn tail_wait_secs(&self, frame_secs: f64) -> f64 {
        let spacing = if self.rx_spacing > 0.0 {
            self.rx_spacing
        } else {
            frame_secs
        };
        self.buckets
            .iter()
            .filter(|(key, _)| key.starts_with("Data:") || key.starts_with("VoxData:"))
            .filter(|(key, _)| !self.ended.contains(*key))
            .filter_map(|(key, slot)| {
                let count = slot.values().map(|w| w.count).min()?;
                let highest = *slot.keys().filter(|i| **i < count).max()?;
                // Counted from the last chunk new here. A repeat the gateway
                // holds already (a probe) does not start the wait again, or a
                // burst cut short by a clash keeps it waiting for chunks that
                // never come while the sender gives up.
                let since = self.fresh.get(key)?.elapsed().as_secs_f64();
                Some(gateway::tail_wait_secs(count, highest, spacing) - since)
            })
            .fold(0.0, f64::max)
    }
}

pub(super) fn spawn(
    store: Arc<MailStore>,
    cfg: Arc<Mutex<Config>>,
    snap: Arc<SharedStatus>,
    keys: IdentityKeys,
    ports: Arc<dyn Fn() -> RadioPorts + Send + Sync>,
    cmd_tx: mpsc::Sender<MailCmd>,
    rx: mpsc::Receiver<MailCmd>,
    tel: broadcast::Sender<crate::telemetry::TelemetryEvent>,
    keying: Arc<AtomicBool>,
) {
    let ctx = TxCtx {
        store,
        cfg,
        snap,
        seal: crate::proto::seal::SealKeys::from_identity(&keys),
        wants_key: Mutex::new(std::collections::HashSet::new()),
        keys,
        ports,
        cmd_tx,
        tel,
        keying,
        waits: Mutex::new(HashMap::new()),
        checks: Mutex::new(0),
        quiet: Mutex::new(0),
        gets: Mutex::new(0),
        holds: Mutex::new(HashMap::new()),
        asks: Mutex::new(0),
        ask_nonce: Mutex::new(String::new()),
        heard_gw: Mutex::new(Vec::new()),
        ctl_gw: Mutex::new(String::new()),
        block_base: Mutex::new(HashMap::new()),
        after_ask: Mutex::new(Vec::new()),
        ask_tried: Mutex::new(0),
        tried: Mutex::new(HashMap::new()),
        reasked: Mutex::new(std::collections::HashSet::new()),
    };
    tokio::spawn(run(rx, ctx));
}

async fn run(mut rx: mpsc::Receiver<MailCmd>, ctx: TxCtx) {
    let mut asm = Assembler::new();
    let mut tick = tokio::time::interval(Duration::from_secs(30));
    loop {
        tokio::select! {
            cmd = rx.recv() => {
                let Some(cmd) = cmd else { return };
                dispatch(&ctx, &mut asm, cmd).await;
            }
            _ = tick.tick() => {
                dispatch(&ctx, &mut asm, MailCmd::SyncHub).await;
            }
        }
    }
}

async fn dispatch(ctx: &TxCtx, asm: &mut Assembler, cmd: MailCmd) {
    match cmd {
        MailCmd::Send { id } => {
            if let Err(e) = send_one(ctx, &id).await {
                tracing::warn!("mail send {id}: {e}");
            }
        }
        MailCmd::CheckList => {
            ctx.store.set_notice("");
            let gen = {
                let mut n = ctx.checks.lock();
                *n = n.wrapping_add(1);
                *n
            };
            if !route_or_defer(ctx, MailCmd::CheckList) {
                return;
            }
            tracing::info!("mail check asked");
            // QA v0.1.113: the wait starts once the request is on air, not
            // when asked, so the start-up hold does not eat into it.
            if let Err(e) = send_control(ctx, MailOp::ListReq, MailMeta::default(), "").await {
                ctx.store.set_notice(&e.to_string());
                tracing::info!("mail check failed: {e}");
                return;
            }
            let tx = ctx.cmd_tx.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(45)).await;
                let _ = tx.send(MailCmd::CheckQuiet { gen }).await;
            });
        }
        MailCmd::CheckQuiet { gen } => {
            if *ctx.checks.lock() != gen {
                return;
            }
            if ctx.store.notice().is_empty() {
                ctx.store.set_notice("No reply from the gateway.");
                tracing::info!("mail check: no reply from the gateway");
                note_gateway_silent(ctx);
            }
        }
        MailCmd::CheckGet { ids } => {
            let rf = ctx.cfg.lock().mode == Mode::RadioPlus;
            if rf && !route_or_defer(ctx, MailCmd::CheckGet { ids: ids.clone() }) {
                return;
            }
            if rf {
                let subject = ids
                    .first()
                    .and_then(|id| ctx.store.waiting().ok()?.into_iter().find(|w| &w.id == id))
                    .map(|w| w.subject)
                    .unwrap_or_default();
                ctx.store.set_get_progress(GetProgress {
                    state: "asking".into(),
                    subject,
                    asked: ids.join(","),
                    ..GetProgress::default()
                });
                tracing::info!("mail get asked {} via the gateway", ids.join(","));
            }
            let meta = MailMeta {
                ids,
                ..MailMeta::default()
            };
            match send_control(ctx, MailOp::GetReq, meta, "").await {
                Ok(()) if rf => arm_get_quiet(ctx),
                Ok(()) => {}
                Err(e) if rf => fail_get(ctx, &e.to_string()),
                Err(_) => {}
            }
        }
        MailCmd::GetQuiet { gen } => {
            if *ctx.gets.lock() != gen || !ctx.store.get_progress().active() {
                return;
            }
            fail_get(ctx, "No reply from the gateway.");
            note_gateway_silent(ctx);
        }
        MailCmd::Inbound {
            incoming,
            during_burst,
            snr,
        } => on_incoming(ctx, asm, incoming, during_burst, snr).await,
        MailCmd::SyncHub => {
            auto_tick(ctx).await;
            let _ = sync_hub(ctx).await;
        }
        MailCmd::Ask => start_ask(ctx).await,
        MailCmd::GatewayBeacon { call } => on_gateway_beacon(ctx, &call).await,
        MailCmd::AskDone { gen } => finish_ask(ctx, gen),
        MailCmd::GwReplyDue { to, nonce, snr } => {
            if let Err(e) = send_gw_reply(ctx, &to, &nonce, snr).await {
                tracing::warn!("mail gateway reply to {to}: {e}");
            }
        }
        MailCmd::AckWait { id, gen } => {
            if let Err(e) = on_ack_wait(ctx, &id, gen).await {
                tracing::warn!("mail ack wait {id}: {e}");
            }
        }
        MailCmd::TxStuck { id, gen } => on_tx_stuck(ctx, &id, gen),
        MailCmd::NextBlock { id } => {
            if let Err(e) = next_block(ctx, &id).await {
                tracing::warn!("mail next block {id}: {e}");
            }
        }
        MailCmd::Quiet { gen } => on_quiet(ctx, asm, gen).await,
    }
}

/// A Get gives up after this long with nothing heard from the gateway. The
/// answer to a Get takes about a minute on RDM-600S, so the timer restarts
/// on every chunk.
const GET_SILENT: Duration = Duration::from_secs(90);

fn arm_get_quiet(ctx: &TxCtx) {
    let gen = {
        let mut n = ctx.gets.lock();
        *n = n.wrapping_add(1);
        *n
    };
    let tx = ctx.cmd_tx.clone();
    tokio::spawn(async move {
        tokio::time::sleep(GET_SILENT).await;
        let _ = tx.send(MailCmd::GetQuiet { gen }).await;
    });
}

fn fail_get(ctx: &TxCtx, why: &str) {
    let mut p = ctx.store.get_progress();
    p.state = "failed".into();
    p.detail = why.to_string();
    ctx.store.set_get_progress(p);
    tracing::info!("mail get failed: {why}");
}

async fn send_one(ctx: &TxCtx, id: &str) -> Result<()> {
    let Some(row) = ctx.store.get(id)? else {
        return Ok(());
    };
    let cfg = ctx.cfg.lock().clone();
    match gateway::local_send_path(cfg.mode) {
        SendPath::Blocked => Err(Error::config(
            "Email needs an internet hop. Radio-only cannot reach the mail gateway.",
        )),
        SendPath::Hub => hub_send(ctx, &row).await,
        SendPath::Rf => {
            if gateway::is_finished(&row.state) {
                return Ok(());
            }
            match route(ctx) {
                Route::Gateway(gw) => {
                    let gw = untried_gateway(ctx, id, gw);
                    match gw {
                        Some(gw) => rf_send(ctx, &row, &gw).await,
                        None => {
                            let text = out_of_gateways_text(ctx, id);
                            fail_mail(ctx, id, &text);
                            Ok(())
                        }
                    }
                }
                Route::Locate => {
                    let _ = ctx.store.set_state(id, "outbox", "locating");
                    defer_to_ask(ctx, MailCmd::Send { id: id.to_string() });
                    Ok(())
                }
                Route::Missing(why) => {
                    fail_mail(ctx, id, why);
                    Err(Error::config(why))
                }
            }
        }
    }
}

/// Map flag only. Callsigns, never the internet address.
fn note_mail(ctx: &TxCtx, origin: &str, dest: &str) {
    let origin = origin.trim().to_ascii_uppercase();
    if !crate::proto::is_plausible_callsign(&origin) {
        return;
    }
    let dest_cs = dest.trim().to_ascii_uppercase();
    let dest = if crate::proto::is_plausible_callsign(&dest_cs) && dest_cs != origin {
        Some(dest_cs)
    } else {
        None
    };
    let _ = ctx.tel.send(crate::telemetry::TelemetryEvent {
        ts: chrono::Utc::now().timestamp().max(0) as u64,
        kind: "mail".into(),
        origin: Some(origin),
        dest,
        hops: None,
        snr: None,
        msgid: None,
        band: None,
    });
}

async fn hub_send(ctx: &TxCtx, row: &MailRow) -> Result<()> {
    let cfg = ctx.cfg.lock().clone();
    if !ctx.snap.lock().hub_ok {
        // Failed, not left Queued: the Email tab offers Retry.
        let err = "The hub is down. Retry when it is back.";
        ctx.store.set_outcome(&row.id, "outbox", "failed", err)?;
        return Err(Error::Net(err.into()));
    }
    let base = hub::http_base_from_hub(&cfg.hub.url);
    let copy = ctx.store.copy(&cfg.callsign)?;
    let bcc = if copy.enabled && copy.confirmed {
        Some(copy.address)
    } else {
        None
    };
    let body = hub::send_body(
        &row.from_addr,
        &row.to_addr,
        &row.subject,
        &row.body,
        bcc.as_deref(),
        &row.id,
    );
    let v =
        match hub::signed_post(&base, "/api/v1/mail/send", &ctx.keys, &cfg.callsign, &body).await {
            Ok(v) => v,
            Err(e) => {
                let err = gateway::hub_send_error(&e.to_string());
                ctx.store.set_outcome(&row.id, "outbox", "failed", &err)?;
                tracing::info!("mail failed {}: {err}", row.id);
                return Err(e);
            }
        };
    if gateway::resend_accepted(v.get("ok").and_then(|x| x.as_bool()).unwrap_or(false)) {
        ctx.store.set_outcome(&row.id, "sent", "sent", "")?;
        tracing::info!("mail accepted {}", row.id);
        note_mail(ctx, &cfg.callsign, "");
        Ok(())
    } else {
        let err = "Hub did not accept the message.";
        ctx.store.set_outcome(&row.id, "outbox", "failed", err)?;
        tracing::info!("mail failed {}: {err}", row.id);
        Err(Error::Net(err.into()))
    }
}

async fn rf_send(ctx: &TxCtx, row: &MailRow, gateway_cs: &str) -> Result<()> {
    let cfg = ctx.cfg.lock().clone();
    let gateway_cs = gateway_cs.trim().to_ascii_uppercase();
    if gateway_cs.is_empty() {
        return Err(Error::config(gateway::NO_GATEWAY_SET));
    }
    let preset = Preset::parse(&cfg.modem.preset).unwrap_or(Preset::HfPoor);
    let vox = cfg.modem.is_vox();
    let rung = mail_rung(preset, row.retries);
    let big = is_big_mail(preset, row.body.len());
    let mtu = rung_mtu(rung, big);
    let frame_secs = keyed_airtime_secs(preset, std::iter::once(mtu), cfg.rf.turnaround_ms);
    if let Some(wait) = busy_hold(ctx, &row.id, frame_secs) {
        hold_send(ctx, &row.id, wait);
        return Ok(());
    }
    let planned = AirtimeMail {
        from: &row.from_addr,
        to: &row.to_addr,
        subject: &row.subject,
        body: &row.body,
        gateway: &gateway_cs,
        // Same flag `compose` hashed into the id. PTT does not change it.
        ack: row.ack,
    };
    // A sealed mail needs the gateway's key: Auto's reply or a Check mail
    // answer brings it. Never sent in the clear instead.
    let gw_key = if ctx.store.is_sealed(&row.id) {
        match ctx.store.gateway_key(&gateway_cs) {
            Some(k) => Some(k),
            None => {
                fail_mail(
                    ctx,
                    &row.id,
                    &super::seal::words::no_gateway_key(&gateway_cs),
                );
                return Ok(());
            }
        }
    } else {
        None
    };
    let wires_all = plan_mail_wires_sealed(
        preset,
        &row.id,
        &planned,
        gw_key.as_ref().map(|k| (&ctx.seal, k)),
    );
    let total = wires_all.len().max(1) as u32;
    if row.chunks == 0 {
        ctx.store.set_chunks(&row.id, total)?;
    }
    let total = if row.chunks == 0 { total } else { row.chunks };
    let missing: std::collections::HashSet<u16> =
        missing_chunk_idxs(total, &row.got).into_iter().collect();
    let probe = gateway::probe_only(row.retries, !row.got.trim().is_empty(), missing.len());
    // A big mail keys one block of its missing chunks per lease, lowest first.
    let block = if big {
        block_chunks(preset)
    } else {
        usize::MAX
    };
    let mut chunks = Vec::new();
    for w in wires_all
        .iter()
        .filter(|w| missing.contains(&w.idx))
        .take(block)
    {
        chunks.push((w.idx, proto::frames_for_mtu(&proto::encode_chunk(w), mtu)?));
    }
    if probe {
        // The first chunk is the only one that names this station. A gateway
        // that missed it holds the rest but cannot address a report, so the
        // probe is the first chunk. With it, the gateway answers with its
        // acceptance or what it still lacks.
        chunks.retain(|(idx, _)| *idx == 0);
        chunks.truncate(1);
    }
    if chunks.is_empty() {
        return Ok(());
    }
    let widest = chunks
        .iter()
        .flat_map(|(_, f)| f.iter().map(Vec::len))
        .max()
        .unwrap_or(0);
    if widest > mtu {
        return Err(Error::protocol("mail frame wider than the rung"));
    }
    let planned_secs = keyed_airtime_secs(
        preset,
        chunks.iter().flat_map(|(_, f)| f.iter().map(Vec::len)),
        cfg.rf.turnaround_ms,
    );
    let cap = gateway::mail_attempt_cap(cfg.rf.max_retries);
    let started = std::time::Instant::now();
    // A have-report can land while the lease waits for the channel. Key only
    // what the gateway still lacks at that moment, not what it lacked when
    // this try was scheduled.
    let id = row.id.clone();
    let plan = move || {
        let Some(now) = ctx.store.get(&id).ok().flatten() else {
            return KeyPlan::default();
        };
        if gateway::is_finished(&now.state) {
            return KeyPlan::default();
        }
        // Checked again here, after the lease waited for the channel: a
        // burst that started meanwhile is only heard once its first frame
        // has decoded.
        if let Some(wait) = busy_hold(ctx, &id, frame_secs) {
            return KeyPlan {
                held: Some(wait),
                ..KeyPlan::default()
            };
        }
        let still: std::collections::HashSet<u16> =
            missing_chunk_idxs(total, &now.got).into_iter().collect();
        let mut keyed = KeyPlan::default();
        for (idx, frames) in chunks.iter().filter(|(i, _)| still.contains(i)) {
            keyed.chunks.push(*idx);
            keyed.frames.extend(frames.iter().cloned());
            keyed.frame_chunk.extend(frames.iter().map(|_| *idx));
        }
        // A big mail ends each block with "report now", so the gateway does
        // not wait for chunks this block never had.
        if big && !keyed.frames.is_empty() {
            keyed
                .frames
                .push(burst_end_frame(&id, keyed.chunks.last().copied(), total));
            keyed.frame_chunk.push(u16::MAX);
        }
        // On air only once this try really keys: a held or empty try stays
        // Queued, and the `air` hop gets this try's time.
        if !keyed.frames.is_empty() {
            let _ = ctx.store.set_state(&id, "outbox", "tx");
            arm_tx_stuck(ctx, &id, gateway::tx_stuck_after_secs(planned_secs));
        }
        keyed
    };
    let have_before = missing_chunk_idxs(total, "").len() as u32 - missing.len() as u32;
    let keyed = match burst(
        ctx,
        &plan,
        preset,
        rung,
        vox,
        cfg.modem.vox_lead_ms,
        cfg.modem.vox_tail_ms,
        big.then_some(row.id.as_str()),
    )
    .await
    {
        Ok(keyed) => keyed,
        Err(_) if ctx.store.cancel_requested(&row.id) => {
            silence_wait(ctx, &row.id);
            return Ok(());
        }
        Err(e) => {
            tracing::warn!("mail key {} failed: {e}", row.id);
            if let Some(text) = gateway::radio_down_text(&e.to_string()) {
                fail_mail(ctx, &row.id, text);
                return Err(e);
            }
            let n = ctx
                .store
                .bump_retry(&row.id)
                .unwrap_or(row.retries.saturating_add(1));
            if n >= cap {
                give_up(ctx, &row.id, gateway::NO_GATEWAY_ACK);
            } else {
                silence_wait(ctx, &row.id);
                let tx = ctx.cmd_tx.clone();
                let id = row.id.clone();
                let wait = Duration::from_secs(gateway::ack_backoff_secs(n));
                tokio::spawn(async move {
                    tokio::time::sleep(wait).await;
                    let _ = tx.send(MailCmd::Send { id }).await;
                });
                tracing::info!("mail retry {} {}", row.id, gateway::mail_try_label(n, cap));
            }
            return Err(e);
        }
    };
    if let Some(wait) = keyed.held {
        // Nothing keyed: back to Queued, and the stuck-at-tx timer is off.
        silence_wait(ctx, &row.id);
        ctx.store.set_state(&row.id, "outbox", "queued")?;
        hold_send(ctx, &row.id, wait);
        return Ok(());
    }
    if keyed.chunks.is_empty() {
        let state = ctx.store.get(&row.id)?.map(|r| r.state).unwrap_or_default();
        if gateway::is_finished(&state) {
            return Ok(());
        }
        tracing::info!(
            "mail {} has nothing left to key; waiting on the gateway",
            row.id
        );
        let wait = gateway::ack_backoff_secs(row.retries) as f64 + frame_secs;
        arm_wait(ctx, &row.id, Duration::from_secs_f64(wait));
        return Ok(());
    }
    note_mail(ctx, &cfg.callsign, &gateway_cs);
    // The outbox row and the timeline name the gateway actually keyed to.
    let _ = ctx.store.note_via(&row.id, &gateway_cs);
    // The burst has drained: the Email tab says Waiting for gateway.
    let _ = ctx.store.note_keyed(&row.id);
    if probe {
        tracing::info!(
            "mail keyed {} to {gateway_cs} (probe chunk {}/{total}, {})",
            row.id,
            keyed.chunks.first().map(|i| i + 1).unwrap_or(1),
            gateway::mail_try_label(row.retries, cap)
        );
    } else if big {
        tracing::info!(
            "mail keyed {} to {gateway_cs} (block of {} chunks from {}, {} of {total} at the gateway before, {})",
            row.id,
            keyed.chunks.len(),
            keyed.chunks.first().map(|i| i + 1).unwrap_or(1),
            have_before,
            gateway::mail_try_label(row.retries, cap)
        );
    } else {
        tracing::info!(
            "mail keyed {} to {gateway_cs} ({} chunks, {})",
            row.id,
            keyed.chunks.len(),
            gateway::mail_try_label(row.retries, cap)
        );
    }
    if big {
        ctx.block_base.lock().insert(row.id.clone(), have_before);
    }
    let airtime = keyed_airtime_secs(
        preset,
        keyed.frames.iter().map(Vec::len),
        cfg.rf.turnaround_ms,
    );
    let spent = started.elapsed().as_secs_f64();
    let wait = gateway::retry_after_secs(airtime, spent, row.retries, frame_secs);
    arm_wait(ctx, &row.id, Duration::from_secs_f64(wait.max(1.0)));
    Ok(())
}

/// Another station is keying mail: wait out its burst and the gateway's
/// reply rather than key over them. Waiting here, not in the lease, keeps
/// the mail task free to take the gateway's reports meanwhile.
fn busy_hold(ctx: &TxCtx, id: &str, frame_secs: f64) -> Option<f64> {
    let mut holds = ctx.holds.lock();
    let held_for = holds
        .get(id)
        .map(|t| t.elapsed().as_secs_f64())
        .unwrap_or(0.0);
    let since = ctx.store.since_other_mail().map(|d| d.as_secs_f64());
    let left = gateway::busy_hold_left(since, held_for, frame_secs);
    if left.is_some() {
        holds
            .entry(id.to_string())
            .or_insert_with(std::time::Instant::now);
    } else {
        holds.remove(id);
    }
    left
}

fn hold_send(ctx: &TxCtx, id: &str, wait: f64) {
    tracing::info!("mail {id} held {wait:.0} s: another station is sending mail");
    let tx = ctx.cmd_tx.clone();
    let id = id.to_string();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs_f64(wait)).await;
        let _ = tx.send(MailCmd::Send { id }).await;
    });
}

fn silence_wait(ctx: &TxCtx, id: &str) {
    let mut waits = ctx.waits.lock();
    let n = waits.get(id).copied().unwrap_or(0).wrapping_add(1);
    waits.insert(id.to_string(), n);
}

fn arm_tx_stuck(ctx: &TxCtx, id: &str, after_secs: u64) {
    let gen = {
        let mut waits = ctx.waits.lock();
        let n = waits.get(id).copied().unwrap_or(0).wrapping_add(1);
        waits.insert(id.to_string(), n);
        n
    };
    let tx = ctx.cmd_tx.clone();
    let id = id.to_string();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(after_secs)).await;
        let _ = tx.send(MailCmd::TxStuck { id, gen }).await;
    });
}

fn on_tx_stuck(ctx: &TxCtx, id: &str, gen: u64) {
    if ctx.waits.lock().get(id).copied() != Some(gen) {
        return;
    }
    let Ok(Some(row)) = ctx.store.get(id) else {
        return;
    };
    if let Some(error) = gateway::tx_stuck_error(&row.state) {
        fail_mail(ctx, id, error);
    }
}

fn arm_wait(ctx: &TxCtx, id: &str, after: Duration) {
    let gen = {
        let mut waits = ctx.waits.lock();
        let n = waits.get(id).copied().unwrap_or(0).wrapping_add(1);
        waits.insert(id.to_string(), n);
        n
    };
    let tx = ctx.cmd_tx.clone();
    let id = id.to_string();
    tokio::spawn(async move {
        tokio::time::sleep(after).await;
        let _ = tx.send(MailCmd::AckWait { id, gen }).await;
    });
}

fn fail_mail(ctx: &TxCtx, id: &str, error: &str) {
    silence_wait(ctx, id);
    let _ = ctx.store.set_outcome(id, "outbox", "failed", error);
    tracing::info!("mail failed {id}: {error}");
}

fn accept_mail(ctx: &TxCtx, id: &str) {
    silence_wait(ctx, id);
    ctx.tried.lock().remove(id);
    ctx.store.with_pick(|p| p.note_ok());
    let _ = ctx.store.set_outcome(id, "sent", "sent", "");
    tracing::info!("mail accepted {id}");
}

async fn on_ack_wait(ctx: &TxCtx, id: &str, gen: u64) -> Result<()> {
    if ctx.waits.lock().get(id).copied() != Some(gen) {
        return Ok(());
    }
    let Some(row) = ctx.store.get(id)? else {
        return Ok(());
    };
    let cap = gateway::mail_attempt_cap(ctx.cfg.lock().rf.max_retries);
    match gateway::on_ack_timeout(&row.state, row.retries, cap) {
        None => Ok(()),
        Some(gateway::AckTimeout::GiveUp { error }) => {
            give_up(ctx, id, error);
            Ok(())
        }
        Some(gateway::AckTimeout::Retry) => {
            let n = ctx
                .store
                .bump_retry(id)
                .unwrap_or(row.retries.saturating_add(1));
            tracing::info!("mail retry {id} {}", gateway::mail_try_label(n, cap));
            let Some(row) = ctx.store.get(id)? else {
                return Ok(());
            };
            // A retry keys to the gateway the last try used.
            let used = ctx.store.via(id)?.pop().map(|v| v.gateway);
            match used.or_else(|| match route(ctx) {
                Route::Gateway(g) => Some(g),
                _ => None,
            }) {
                Some(gw) => rf_send(ctx, &row, &gw).await,
                None => {
                    give_up(ctx, id, gateway::NO_GATEWAY_ACK);
                    Ok(())
                }
            }
        }
    }
}

/// The next block of a big mail, to the gateway the last block went to.
async fn next_block(ctx: &TxCtx, id: &str) -> Result<()> {
    let Some(row) = ctx.store.get(id)? else {
        return Ok(());
    };
    if row.detail.starts_with(RESTING) {
        ctx.store.set_detail(id, "")?;
    }
    if gateway::is_finished(&row.state) || row.folder != "outbox" {
        return Ok(());
    }
    match ctx.store.via(id)?.pop().map(|v| v.gateway) {
        Some(gw) => rf_send(ctx, &row, &gw).await,
        None => send_one(ctx, id).await,
    }
}

async fn send_control(ctx: &TxCtx, op: MailOp, mut meta: MailMeta, payload: &str) -> Result<()> {
    let cfg = ctx.cfg.lock().clone();
    if cfg.mode != Mode::RadioPlus {
        return sync_hub(ctx).await;
    }
    let gateway_cs = match route(ctx) {
        Route::Gateway(g) => g,
        Route::Locate => return Err(Error::config(pick::NO_GATEWAY_HEARD)),
        Route::Missing(why) => return Err(Error::config(why)),
    };
    meta.dest = gateway_cs.clone();
    *ctx.ctl_gw.lock() = gateway_cs.clone();
    meta.via = gateway_cs;
    meta.from = cfg.callsign.clone();
    // With encryption switched on, Check mail and Get send our key: the
    // gateway answers sealed, with its own key on the answer.
    if cfg.encryption.warning_accepted && matches!(op, MailOp::ListReq | MailOp::GetReq) {
        super::seal::offer_key(&ctx.seal, &mut meta);
    }
    let payload = if matches!(op, MailOp::ListReq | MailOp::GetReq) {
        pull_auth(ctx, &meta.ids)
    } else {
        payload.to_string()
    };
    let id = proto::compute_mail_id(&meta.from, &meta.to, &meta.subject, &payload, false);
    let preset = Preset::parse(&cfg.modem.preset).unwrap_or(Preset::HfPoor);
    let rung = mail_rung(preset, 0);
    let mtu = rung.mail_mtu() as usize;
    let mut wires = proto::chunk_to_limit(&id, &meta, &payload, mtu.min(crate::proto::MAX_BODY));
    for w in &mut wires {
        w.op = op;
    }
    let mut frames = Vec::new();
    for w in &wires {
        frames.extend(proto::frames_for_mtu(&proto::encode_chunk(w), mtu)?);
    }
    burst(
        ctx,
        &KeyPlan::fixed(frames),
        preset,
        rung,
        cfg.modem.is_vox(),
        cfg.modem.vox_lead_ms,
        cfg.modem.vox_tail_ms,
        None,
    )
    .await
    .map(|_| ())
}

/// Clears the lease flags when a burst ends, however it ends. The status
/// copy lets a restart wait for the lease (#280).
struct ClearKeying(Arc<AtomicBool>, Arc<SharedStatus>);

impl Drop for ClearKeying {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
        self.1.lock().mail_lease = false;
    }
}

/// What one lease keys: the chunk indexes and their frames, in air order.
#[derive(Default)]
struct KeyPlan {
    chunks: Vec<u16>,
    frames: Vec<Vec<u8>>,
    /// The chunk each frame carries (`u16::MAX` for a block's end marker).
    frame_chunk: Vec<u16>,
    /// Keyed nothing: another station is sending mail. Try again after this
    /// many seconds.
    held: Option<f64>,
}

impl KeyPlan {
    fn fixed(frames: Vec<Vec<u8>>) -> impl Fn() -> KeyPlan + Send + Sync {
        move || KeyPlan {
            chunks: Vec::new(),
            frames: frames.clone(),
            frame_chunk: Vec::new(),
            held: None,
        }
    }
}

/// Borrow the modem and key `plan()`. The plan is taken after the channel
/// is idle and chat has drained, so a resend keys only what is still missing
/// at that moment. An empty plan keys nothing and leaves the mode alone.
/// `feed`, a big mail's id, hands frames to the modem a few at a time so
/// the send bar moves frame by frame and Cancel stops it (QA #365).
#[allow(clippy::too_many_arguments)]
async fn burst(
    ctx: &TxCtx,
    plan: &(dyn Fn() -> KeyPlan + Send + Sync),
    preset: Preset,
    rung: Rung,
    vox: bool,
    lead_ms: u32,
    tail_ms: u32,
    feed: Option<&str>,
) -> Result<KeyPlan> {
    ctx.keying.store(true, Ordering::Release);
    ctx.snap.lock().mail_lease = true;
    let _clear = ClearKeying(Arc::clone(&ctx.keying), Arc::clone(&ctx.snap));
    let ports = (ctx.ports)();
    let Some(kiss) = ports.kiss.clone() else {
        return Err(Error::Modem("Radio is not running.".into()));
    };
    let (turnaround_ms, chat_defer) = {
        let rf = &ctx.cfg.lock().rf;
        (
            rf.turnaround_ms,
            Duration::from_millis(u64::from(rf.max_defer_ms)) + Duration::from_secs(5),
        )
    };
    let mut held = false;
    let mut snapshot = None;
    let mut mode_set = false;
    let mut burst_on = false;
    let mut before = 0u64;
    let mut fed_out = false;
    let mut keyed = KeyPlan::default();
    let result = async {
        for step in lease::lease_sequence() {
            match *step {
                "wait_idle" => {
                    if !lease::wait_idle(&ports, Duration::from_secs(45)).await {
                        return Err(Error::Modem("Chat is still using the radio.".into()));
                    }
                }
                "wait_clear" => {
                    lease::wait_clear(&ports, lease::WAIT_CLEAR_CAP).await;
                    lease::wait_quiet(&ports, lease::quiet_before_key(), lease::WAIT_CLEAR_CAP)
                        .await;
                }
                "pause" => {
                    if let Some(air) = &ports.air {
                        air.hold_for_mail();
                        held = true;
                    }
                    lease::wait_ack_done(&ports, Duration::from_secs(20)).await;
                    lease::wait_chat_handed(&ports, chat_defer).await;
                }
                "drain_before" => {
                    if let Some(c) = &ports.control {
                        before = lease::wait_tx_stable(c, Duration::from_secs(20)).await;
                    }
                }
                "snapshot" => {
                    snapshot = Some(lease::restore_config(preset));
                    keyed = plan();
                    if keyed.frames.is_empty() {
                        return Ok(());
                    }
                }
                "set_mail_config" => {
                    if let Some(c) = &ports.control {
                        mode_set = true;
                        tracing::info!(
                            "mail burst: busy test off for {} frame(s), back on after",
                            keyed.frames.len()
                        );
                        c.set_config(lease::mail_tx_config(preset, rung)).await?;
                        // The whole block in one keying, VOX included (QA #365).
                        c.burst_begin().await;
                        burst_on = true;
                    }
                }
                "vox_lead" => {
                    if vox && lead_ms > 0 {
                        tokio::time::sleep(Duration::from_millis(u64::from(lead_ms))).await;
                    }
                }
                "send_frames" => match (feed, &ports.control) {
                    (Some(id), Some(c)) => {
                        fed_out =
                            feed_frames(ctx, &kiss, c, &keyed, id, preset, turnaround_ms).await?;
                    }
                    _ => {
                        for frame in &keyed.frames {
                            kiss.send(frame).await?;
                        }
                    }
                },
                "drain_after" => {
                    if fed_out {
                        // Every frame was seen leave the modem.
                    } else if let Some(c) = &ports.control {
                        let target = lease::drain_target_after(before, keyed.frames.len() as u64);
                        let airtime = keyed_airtime_secs(
                            preset,
                            keyed.frames.iter().map(Vec::len),
                            turnaround_ms,
                        );
                        lease::wait_drained(c, target, Duration::from_secs_f64(airtime)).await;
                    }
                    if vox && tail_ms > 0 {
                        tokio::time::sleep(Duration::from_millis(u64::from(tail_ms))).await;
                    }
                }
                "restore_snapshot" => {
                    if let (Some(c), Some(snap)) = (&ports.control, snapshot.clone()) {
                        let _ = c.set_config(snap).await;
                        mode_set = false;
                    }
                    if let (Some(c), true) = (&ports.control, burst_on) {
                        c.burst_end().await;
                        burst_on = false;
                    }
                }
                "resume" => {
                    if let Some(air) = &ports.air {
                        air.release_mail();
                        held = false;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
    .await;
    if mode_set {
        if let (Some(c), Some(snap)) = (&ports.control, snapshot) {
            let _ = c.set_config(snap).await;
        }
    }
    if let (Some(c), true) = (&ports.control, burst_on) {
        c.burst_end().await;
    }
    if held {
        if let Some(air) = &ports.air {
            air.release_mail();
        }
    }
    result.map(|()| keyed)
}

/// The marker after a block of a big mail: chunk `last` of `total` was the
/// last one keyed. The gateway reports at once instead of waiting out the
/// time the rest of the mail would take.
fn burst_end_frame(id: &str, last: Option<u16>, total: u32) -> Vec<u8> {
    proto::encode_chunk(&MailWire {
        op: MailOp::BurstEnd,
        mail_id: id.to_string(),
        idx: last.unwrap_or(0),
        count: total.min(u32::from(u16::MAX)) as u16,
        meta: MailMeta::default(),
        payload: String::new(),
    })
}

/// Hand a big mail's frames to the modem [`FEED_AHEAD`] ahead of the one on
/// the air, noting each chunk as it goes out and stopping on Cancel. True
/// when every frame was seen leave the modem; false when this modem73 does
/// not report its queue (then the rest went in one go, as before).
async fn feed_frames(
    ctx: &TxCtx,
    kiss: &crate::modem::KissClient,
    control: &crate::modem::ControlClient,
    plan: &KeyPlan,
    id: &str,
    preset: Preset,
    turnaround_ms: u32,
) -> Result<bool> {
    let total = plan.frames.len() as u64;
    let note = |from: u64, to: u64| {
        for i in from..to {
            match plan.frame_chunk.get(i as usize) {
                Some(&c) if c != u16::MAX => ctx.store.note_chunk_keyed(id, c),
                _ => {}
            }
        }
    };
    let frame = keyed_airtime_secs(preset, std::iter::once(proto::MAX_CHUNK), turnaround_ms);
    let stall = Duration::from_secs_f64((frame * 4.0).max(30.0));
    let mut sent = 0u64;
    let mut done = 0u64;
    let mut moved = std::time::Instant::now();
    loop {
        if ctx.store.cancel_requested(id) {
            // Frames already handed to modem73 would key for up to half a
            // minute more (QA #365 rc12): drop them; the one on the air ends.
            let dropped = control.clear_tx_queue().await.unwrap_or(0);
            tracing::info!(
                "mail {id} cancelled after {done} of {total} frames, {dropped} dropped at the modem"
            );
            return Err(Error::Msg("cancelled".into()));
        }
        let st = control.get_status().await.ok();
        let Some(queue) = st.as_ref().and_then(|s| s.tx_queue) else {
            for f in &plan.frames[sent as usize..] {
                kiss.send(f).await?;
            }
            note(0, total);
            return Ok(false);
        };
        let on_air = st
            .as_ref()
            .is_some_and(|s| s.ptt_on || s.channel_state.trim().eq_ignore_ascii_case("tx"));
        let now_done = sent.saturating_sub(queue + u64::from(on_air)).max(done);
        if now_done > done {
            note(done, now_done);
            done = now_done;
            moved = std::time::Instant::now();
        }
        if done >= total {
            return Ok(true);
        }
        if moved.elapsed() > stall {
            tracing::warn!(
                "mail {id}: modem stopped taking frames ({done} of {total}); handing over the rest"
            );
            for f in &plan.frames[sent as usize..] {
                kiss.send(f).await?;
            }
            note(done, total);
            return Ok(false);
        }
        while sent < total && sent - done <= FEED_AHEAD {
            kiss.send(&plan.frames[sent as usize]).await?;
            sent += 1;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

async fn on_incoming(
    ctx: &TxCtx,
    asm: &mut Assembler,
    incoming: Incoming,
    during_burst: bool,
    snr: Option<f32>,
) {
    let gateway = ctx.cfg.lock().mode == Mode::InternetRadio;
    asm.prune();
    if let Some(s) = snr {
        asm.run_snr = Some(asm.run_snr.map_or(s, |r| r.min(s)));
    }
    if gateway {
        asm.note_frame(std::time::Instant::now());
    }
    let wire = match incoming {
        Incoming::Wire(w) => Some(w),
        Incoming::Slice {
            group,
            part,
            parts,
            data,
        } => finish_slice(asm, &group, part, parts, data),
    };
    let Some(wire) = wire else {
        // A slice of a chunk still on the air. Keying now would deafen the
        // gateway to the rest of the burst.
        if gateway {
            arm_quiet(ctx, asm);
        }
        return;
    };
    if wire.op == MailOp::BurstEnd {
        // The sender's block is over: report on this mail once quiet.
        for op in ["Data", "VoxData"] {
            let key = format!("{op}:{}", wire.mail_id);
            if asm.buckets.contains_key(&key) {
                asm.ended.insert(key);
            }
        }
        if gateway {
            arm_quiet(ctx, asm);
        }
        return;
    }
    remember_party(asm, &wire);
    log_chunk(ctx, asm, &wire);
    let gateway_reply = gateway
        && matches!(
            wire.op,
            MailOp::Data | MailOp::VoxData | MailOp::ListReq | MailOp::GetReq
        );
    if gateway_reply && matches!(wire.op, MailOp::Data | MailOp::VoxData) {
        if let Some(origin) = accepted_origin(ctx, &wire.mail_id) {
            tracing::info!(
                "mail chunk {} {}/{} ignored: already accepted",
                wire.mail_id,
                wire.idx + 1,
                wire.count
            );
            let key = format!("{:?}:{}", wire.op, wire.mail_id);
            asm.buckets.remove(&key);
            asm.fresh.remove(&key);
            asm.reack.insert(wire.mail_id, origin);
            arm_quiet(ctx, asm);
            return;
        }
    }
    let get_chunk = !gateway_reply
        && matches!(wire.op, MailOp::Data | MailOp::VoxData)
        && ctx.store.get_progress().active();
    let chunk_key = format!("{:?}:{}", wire.op, wire.mail_id);
    let chunk_total = wire.count;
    let absorbed = absorb(asm, wire);
    if get_chunk && proto::chunk_acceptable(0, chunk_total) {
        let got = match &absorbed {
            Absorb::Ready(..) => chunk_total,
            _ => asm
                .buckets
                .get(&chunk_key)
                .map(|b| b.len() as u16)
                .unwrap_or(0),
        };
        if ctx.store.note_get_chunks(got, chunk_total) {
            tracing::info!("mail get chunk {got}/{chunk_total}");
        }
        let gw = ctx.ctl_gw.lock().clone();
        gateway_spoke(ctx, &gw, None, snr, true);
        arm_get_quiet(ctx);
    }
    match absorbed {
        Absorb::Rejected {
            mail_id,
            idx,
            count,
        } => {
            tracing::warn!("mail drop chunk {mail_id} {idx}/{count} (bad total)");
            if gateway_reply {
                arm_quiet(ctx, asm);
            }
        }
        Absorb::Pending => {
            if gateway_reply {
                arm_quiet(ctx, asm);
            }
        }
        Absorb::Ready(meta, body, op) => {
            let snr = asm.run_snr.take();
            if gateway_reply {
                push_ready(asm, (meta, body, op));
                arm_quiet(ctx, asm);
            } else if let Err(e) = apply_mail(ctx, meta, body, op, during_burst, snr).await {
                tracing::warn!("mail inbound: {e}");
            }
        }
    }
}

/// Sender of a mail this gateway already handed to the hub, which Resend
/// accepted. Any chunk of it, from any try, is answered with that acceptance.
fn accepted_origin(ctx: &TxCtx, mail_id: &str) -> Option<String> {
    let row = ctx.store.get(mail_id).ok().flatten()?;
    if row.folder != "relay" || row.state != "sent" {
        return None;
    }
    proto::callsign_from_wcr(&row.from_addr)
}

enum Absorb {
    Rejected {
        mail_id: String,
        idx: u16,
        count: u16,
    },
    Pending,
    Ready(MailMeta, String, MailOp),
}

fn absorb(asm: &mut Assembler, wire: MailWire) -> Absorb {
    if !proto::chunk_acceptable(wire.idx, wire.count) {
        return Absorb::Rejected {
            mail_id: wire.mail_id,
            idx: wire.idx,
            count: wire.count,
        };
    }
    let mail_id = wire.mail_id.clone();
    let key = format!("{:?}:{}", wire.op, wire.mail_id);
    let slot = asm.buckets.entry(key.clone()).or_default();
    if !slot.contains_key(&wire.idx) {
        asm.fresh.insert(key.clone(), std::time::Instant::now());
    }
    // A chunk after the end marker: the sender is keying again.
    asm.ended.remove(&key);
    match proto::put_chunk(slot, wire) {
        proto::ChunkPut::Rejected => Absorb::Rejected {
            mail_id,
            idx: 0,
            count: 0,
        },
        proto::ChunkPut::Pending => Absorb::Pending,
        proto::ChunkPut::Ready(parts) => match proto::assemble_chunks(parts) {
            Ok((mut meta, body, op)) => {
                if meta.ids.is_empty() {
                    meta.ids.push(mail_id);
                }
                Absorb::Ready(meta, body, op)
            }
            Err(e) => {
                tracing::warn!("mail assemble {mail_id}: {e}");
                Absorb::Pending
            }
        },
    }
}

fn push_ready(asm: &mut Assembler, item: (MailMeta, String, MailOp)) {
    let id = item.0.ids.first().cloned();
    if let Some(id) = id {
        if asm
            .ready
            .iter()
            .any(|(meta, _, op)| *op == item.2 && meta.ids.first() == Some(&id))
        {
            return;
        }
    }
    asm.ready.push(item);
}

fn arm_quiet(ctx: &TxCtx, asm: &Assembler) {
    let gen = {
        let mut n = ctx.quiet.lock();
        *n = n.wrapping_add(1);
        *n
    };
    let cfg = ctx.cfg.lock().clone();
    let preset = Preset::parse(&cfg.modem.preset).unwrap_or(Preset::HfPoor);
    let mtu = Rung::from_index(preset.ladder_start()).mail_mtu() as usize;
    let frame = keyed_airtime_secs(preset, std::iter::once(mtu), cfg.rf.turnaround_ms);
    // A sender held up mid-burst must not have its next chunks keyed over.
    let gap = gateway::quiet_gap_heard_secs(frame, asm.rx_spacing) + asm.tail_wait_secs(frame);
    let gap = Duration::from_secs_f64(gap);
    let tx = ctx.cmd_tx.clone();
    tokio::spawn(async move {
        tokio::time::sleep(gap).await;
        let _ = tx.send(MailCmd::Quiet { gen }).await;
    });
}

async fn on_quiet(ctx: &TxCtx, asm: &mut Assembler, gen: u64) {
    if *ctx.quiet.lock() != gen {
        return;
    }
    if gateway::quiet_defers(lease::channel_receiving(&(ctx.ports)()), asm.quiet_defers) {
        asm.quiet_defers += 1;
        arm_quiet(ctx, asm);
        return;
    }
    asm.quiet_defers = 0;
    let ready = std::mem::take(&mut asm.ready);
    let mut completed = std::collections::HashSet::new();
    for (meta, body, op) in ready {
        if let Some(id) = meta.ids.first() {
            completed.insert(id.clone());
        }
        if let Err(e) = apply_mail(ctx, meta, body, op, false, None).await {
            tracing::warn!("mail inbound: {e}");
        }
    }
    if ctx.cfg.lock().mode != Mode::InternetRadio {
        return;
    }
    for (mail_id, origin) in std::mem::take(&mut asm.reack) {
        if completed.contains(&mail_id) {
            continue;
        }
        tracing::info!("mail {mail_id} already accepted; repeating the ack");
        if let Err(e) = send_complete(ctx, &origin, &mail_id, "ok").await {
            tracing::warn!("mail ack {mail_id}: {e}");
        }
    }
    for key in &completed {
        asm.ended.remove(&format!("Data:{key}"));
        asm.ended.remove(&format!("VoxData:{key}"));
    }
    for report in pending_have_reports(asm, &completed) {
        let payload = proto::have_report(report.count, &report.indexes);
        let meta = MailMeta {
            dest: report.origin,
            ids: vec![report.mail_id.clone()],
            ..MailMeta::default()
        };
        if let Err(e) = reply_wire(ctx, MailOp::ChunkAck, meta, &payload).await {
            tracing::warn!("mail have {}: {e}", report.mail_id);
        } else {
            tracing::info!(
                "mail have {} {}/{}",
                report.mail_id,
                report.indexes.len(),
                report.count
            );
        }
    }
}

struct HaveReport {
    mail_id: String,
    origin: String,
    count: u16,
    indexes: Vec<u16>,
}

/// Incomplete Data/VoxData mails. The count is the smallest total stored,
/// which is the chunk count when a byte-length label also arrived. A finished
/// set has already left the bucket.
fn pending_have_reports(
    asm: &Assembler,
    completed: &std::collections::HashSet<String>,
) -> Vec<HaveReport> {
    let mut out = Vec::new();
    for (key, slot) in &asm.buckets {
        let Some((op_name, mail_id)) = key.split_once(':') else {
            continue;
        };
        if op_name != "Data" && op_name != "VoxData" {
            continue;
        }
        if completed.contains(mail_id) {
            continue;
        }
        let Some(count) = slot.values().map(|w| w.count).min() else {
            continue;
        };
        let mut indexes: Vec<u16> = slot.keys().copied().filter(|i| *i < count).collect();
        indexes.sort_unstable();
        if indexes.is_empty() || indexes.len() >= usize::from(count) {
            continue;
        }
        let Some(from) = asm.from.get(mail_id) else {
            continue;
        };
        let Some(origin) = proto::callsign_from_wcr(from) else {
            continue;
        };
        out.push(HaveReport {
            mail_id: mail_id.to_string(),
            origin,
            count,
            indexes,
        });
    }
    out
}

fn finish_slice(
    asm: &mut Assembler,
    group: &str,
    part: u16,
    parts: u16,
    data: String,
) -> Option<MailWire> {
    if parts == 0 || part >= parts {
        return None;
    }
    let buf = asm
        .slices
        .entry(group.to_string())
        .or_insert_with(|| vec![None; parts as usize]);
    if buf.len() != parts as usize {
        *buf = vec![None; parts as usize];
    }
    buf[part as usize] = Some(data);
    if buf.iter().any(|s| s.is_none()) {
        return None;
    }
    let pairs: Vec<(u16, String)> = buf
        .iter()
        .enumerate()
        .filter_map(|(i, s)| s.clone().map(|d| (i as u16, d)))
        .collect();
    asm.slices.remove(group);
    let bytes = proto::join_slices(&pairs).ok()?;
    proto::decode_chunk(&bytes).ok()
}

fn remember_party(asm: &mut Assembler, wire: &MailWire) {
    if !wire.meta.from.is_empty() {
        asm.from
            .insert(wire.mail_id.clone(), wire.meta.from.clone());
    }
    if !wire.meta.to.is_empty() {
        asm.to.insert(wire.mail_id.clone(), wire.meta.to.clone());
    }
}

fn log_chunk(ctx: &TxCtx, asm: &Assembler, wire: &MailWire) {
    if !matches!(wire.op, MailOp::Data | MailOp::VoxData) {
        return;
    }
    let cfg = ctx.cfg.lock().clone();
    if cfg.mode != Mode::InternetRadio {
        return;
    }
    let Some(from) = asm.from.get(&wire.mail_id) else {
        tracing::info!(
            "mail received chunk {} {}/{}, sender not known until chunk 1 arrives",
            wire.mail_id,
            wire.idx + 1,
            wire.count
        );
        return;
    };
    let to = asm.to.get(&wire.mail_id).map(String::as_str).unwrap_or("");
    if proto::validate_internet_addr(to).is_err() {
        return;
    }
    let Some(origin) = proto::callsign_from_wcr(from) else {
        return;
    };
    if origin.eq_ignore_ascii_case(&cfg.callsign) {
        return;
    }
    tracing::info!(
        "mail received chunk {} {}/{} from {origin}",
        wire.mail_id,
        wire.idx + 1,
        wire.count
    );
    // The gateway's pages show the mail coming in, chunk by chunk.
    let slot = asm.buckets.get(&format!("{:?}:{}", wire.op, wire.mail_id));
    let held = slot.map(|b| b.len()).unwrap_or(0)
        + usize::from(!slot.is_some_and(|b| b.contains_key(&wire.idx)));
    ctx.store.set_relay_rx(Some(super::store::RelayRx {
        from: origin,
        mail_id: wire.mail_id.clone(),
        have: held as u32,
        total: u32::from(wire.count),
        at: chrono::Utc::now().timestamp(),
    }));
}

async fn apply_mail(
    ctx: &TxCtx,
    mut meta: MailMeta,
    mut body: String,
    op: MailOp,
    during_burst: bool,
    snr: Option<f32>,
) -> Result<()> {
    let cfg = ctx.cfg.lock().clone();
    let us = cfg.callsign.to_ascii_uppercase();
    if !meta.dest.is_empty() && !meta.dest.eq_ignore_ascii_case(&us) {
        return Ok(());
    }
    // A gateway's answer to Check mail or Get carries its key.
    if matches!(op, MailOp::ListHdr | MailOp::Data) && cfg.mode != Mode::InternetRadio {
        let gw = ctx.ctl_gw.lock().clone();
        learn_gateway_key(ctx, &gw, &meta);
    }
    if meta.e {
        match super::seal::open(&ctx.seal, &mut meta, &body) {
            Some(plain) => {
                body = plain;
                if op == MailOp::Data && cfg.mode != Mode::InternetRadio {
                    let id =
                        proto::compute_mail_id(&meta.from, &meta.to, &meta.subject, &body, false);
                    let _ = ctx.store.set_sealed(&id, true);
                }
            }
            None => {
                tracing::info!("mail: a sealed {op:?} did not open");
                let origin = proto::callsign_from_wcr(&meta.from);
                if let (true, Some(origin), Some(id)) = (
                    cfg.mode == Mode::InternetRadio && matches!(op, MailOp::Data | MailOp::VoxData),
                    origin,
                    meta.ids.first(),
                ) {
                    send_complete(ctx, &origin, id, super::seal::words::NOT_OPENED).await?;
                }
                return Ok(());
            }
        }
    }
    match op {
        MailOp::CompleteAck => {
            if let Some(id) = meta.ids.first() {
                mail_gateway_spoke(ctx, id, snr);
                if let Some(err) = gateway::failure_text(&body) {
                    fail_mail(ctx, id, &err);
                } else {
                    accept_mail(ctx, id);
                    note_mail(ctx, &cfg.callsign, "");
                }
            }
            Ok(())
        }
        MailOp::ChunkAck => {
            let Some(id) = meta.ids.first().cloned() else {
                return Ok(());
            };
            mail_gateway_spoke(ctx, &id, snr);
            let indexes = if let Some((count, bits)) = proto::parse_have_bitmap(&body) {
                let Some(row) = ctx.store.get(&id)? else {
                    return Ok(());
                };
                if row.chunks != 0 && row.chunks != u32::from(count) {
                    tracing::info!(
                        "mail gateway ack {id} ignored bitmap for {count} (row {})",
                        row.chunks
                    );
                    return Ok(());
                }
                tracing::info!("mail gateway ack {id} has {}/{} chunks", bits.len(), count);
                bits
            } else if let Ok(idx) = body.trim().parse::<u16>() {
                tracing::info!("mail gateway ack {id} chunk {idx}");
                vec![idx]
            } else {
                return Ok(());
            };
            let (have, total) = ctx.store.note_chunks(&id, &indexes)?.unwrap_or((0, 0));
            let Some(row) = ctx.store.get(&id)? else {
                return Ok(());
            };
            if row.state == "sent" || row.state == "failed" {
                return Ok(());
            }
            // The gateway has more than it had: the link works, so the next
            // keying goes back to the fast rung (QA #365 rc13: lost reports
            // used up retries, and 7 missing chunks went on RDM-1200S at
            // ~15 s each instead of QAM16 at ~3 s).
            let base = ctx.block_base.lock().get(&id).copied();
            if total > 0 && have >= total {
                ctx.store.set_outcome(&id, "outbox", "gateway", "")?;
                ctx.block_base.lock().remove(&id);
                tracing::info!("mail at gateway {id}");
                arm_wait(ctx, &id, Duration::from_secs(45));
            } else if let Some(base) = base.filter(|b| !during_burst && have > *b) {
                // A big mail's block got through (some or all of it): the
                // next block goes now, without using up a retry.
                tracing::info!(
                    "mail {id}: gateway has {have}/{total} (+{}), next block",
                    have - base
                );
                ctx.block_base.lock().remove(&id);
                silence_wait(ctx, &id);
                // The radio rests before the next block, by `[rf] duty`
                // (QA #365 rc11: an uncooled handheld heat-faded).
                let rest = ctx.cfg.lock().rf.rest_secs();
                if rest > 0 {
                    tracing::info!("mail {id}: resting the radio {rest} s before the next block");
                    let _ = ctx.store.set_detail(&id, &format!("{RESTING}{rest}"));
                }
                let tx = ctx.cmd_tx.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_secs(1 + u64::from(rest))).await;
                    let _ = tx.send(MailCmd::NextBlock { id }).await;
                });
            } else if !indexes.is_empty()
                && gateway::progress_ack_retries(during_burst, have, total)
            {
                arm_wait(
                    ctx,
                    &id,
                    Duration::from_secs(gateway::ack_backoff_secs(row.retries)),
                );
            }
            Ok(())
        }
        MailOp::HubSync => Ok(()),
        MailOp::ListHdr => {
            let rows: Vec<WaitHeader> = serde_json::from_str(&body).unwrap_or_default();
            {
                let mut n = ctx.checks.lock();
                *n = n.wrapping_add(1);
            }
            ctx.store.with_pick(|p| p.note_ok());
            let gw = ctx.ctl_gw.lock().clone();
            gateway_spoke(ctx, &gw, None, snr, true);
            let notice = gateway::check_notice(rows.len());
            ctx.store.set_notice(notice);
            if notice.is_empty() {
                tracing::info!("mail check: {} waiting", rows.len());
            } else {
                tracing::info!("mail check: {notice}");
            }
            ctx.store.replace_waiting(&rows)
        }
        MailOp::ListReq if cfg.mode == Mode::InternetRadio => answer_list(ctx, &meta, &body).await,
        MailOp::GetReq if cfg.mode == Mode::InternetRadio => answer_get(ctx, &meta, &body).await,
        MailOp::GwAsk if cfg.mode == Mode::InternetRadio => {
            heard_gw_ask(ctx, &meta, &body, snr);
            Ok(())
        }
        MailOp::GwReply => {
            heard_gw_reply(ctx, &meta, &body, snr);
            Ok(())
        }
        MailOp::Data | MailOp::VoxData => deliver(ctx, meta, body, op).await,
        _ => Ok(()),
    }
}

async fn deliver(ctx: &TxCtx, meta: MailMeta, body: String, op: MailOp) -> Result<()> {
    let cfg = ctx.cfg.lock().clone();
    let from_call = proto::callsign_from_wcr(&meta.from);
    let internet_to = proto::validate_internet_addr(&meta.to).is_ok();
    let gateway_hop = cfg.mode == Mode::InternetRadio
        && internet_to
        && from_call.as_deref() != Some(cfg.callsign.as_str());
    if gateway_hop && gateway::gateway_may_post(cfg.mode, cfg.gateway.third_party_allow()) {
        let mail_id = proto::compute_mail_id(&meta.from, &meta.to, &meta.subject, &body, meta.ack);
        tracing::info!(
            "mail received {mail_id} from {} to {} ({} B)",
            meta.from,
            meta.to,
            body.len()
        );
        if let Some(prev) = ctx.store.get(&mail_id)? {
            if prev.folder == "relay" && prev.state == "sent" {
                tracing::info!("mail {mail_id} already accepted; repeating the ack");
                if let Some(origin) = from_call {
                    send_complete(ctx, &origin, &mail_id, "ok").await?;
                }
                return Ok(());
            }
        }
        let base = hub::http_base_from_hub(&cfg.hub.url);
        // Relayed mail is not ours. The hub adds the sender's copy-to, if any.
        let payload = hub::send_body(&meta.from, &meta.to, &meta.subject, &body, None, &mail_id);
        let posted = hub::signed_post(
            &base,
            "/api/v1/mail/send",
            &ctx.keys,
            &cfg.callsign,
            &payload,
        )
        .await;
        let accepted = gateway::resend_accepted(
            posted
                .as_ref()
                .ok()
                .and_then(|v| v.get("ok").and_then(|x| x.as_bool()))
                .unwrap_or(false),
        );
        if accepted {
            let resend_id = posted
                .as_ref()
                .ok()
                .and_then(|v| v.get("id").and_then(|x| x.as_str()))
                .unwrap_or("");
            tracing::info!("mail posted {mail_id} to hub resend {resend_id}");
            let _ = ctx.store.insert(&MailRow {
                id: mail_id.clone(),
                folder: "relay".into(),
                from_addr: meta.from.clone(),
                to_addr: meta.to.clone(),
                subject: meta.subject.clone(),
                body: body.clone(),
                ts: chrono::Utc::now().timestamp(),
                state: "sent".into(),
                unread: false,
                ack: meta.ack,
                retries: 0,
                detail: String::new(),
                chunks: 0,
                got: String::new(),
                delivery: String::new(),
            });
            if let Some(origin) = from_call.as_deref() {
                note_mail(ctx, origin, &cfg.callsign);
            }
            if let Some(origin) = from_call {
                send_complete(ctx, &origin, &mail_id, "ok").await?;
            }
        } else {
            let err = posted
                .err()
                .map(|e| e.to_string())
                .unwrap_or_else(|| "Hub did not accept the message.".into());
            tracing::info!("mail rejected {mail_id}: {err}");
            if let Some(origin) = from_call {
                let payload = format!("fail {err}");
                send_complete(ctx, &origin, &mail_id, &payload).await?;
            }
        }
        return Ok(());
    }
    let id = proto::compute_mail_id(
        &meta.from,
        &meta.to,
        &meta.subject,
        &body,
        meta.ack || op.wants_ack(),
    );
    let row = MailRow {
        id,
        folder: "inbox".into(),
        from_addr: meta.from,
        to_addr: meta.to,
        subject: meta.subject,
        body,
        ts: arrived_at(meta.ts),
        state: INBOX_STATE.into(),
        unread: true,
        ack: meta.ack,
        retries: 0,
        detail: String::new(),
        chunks: 0,
        got: String::new(),
        delivery: String::new(),
    };
    ctx.store.insert(&row)?;
    // The mail fetched by Get is in, so its waiting header goes.
    let _ = ctx.store.clear_waiting_for(&row.from_addr, &row.subject);
    let mut get = ctx.store.get_progress();
    if get.active() {
        get.state = "fetched".into();
        get.got = get.total;
        get.mail_id = row.id.clone();
        tracing::info!(
            "mail fetched {} from {} (inbox row {})",
            get.asked,
            row.from_addr,
            row.id
        );
        ctx.store.set_get_progress(get);
    }
    let us = cfg.callsign.to_ascii_uppercase();
    if let Some(from_cs) = proto::callsign_from_wcr(&row.from_addr) {
        note_mail(ctx, &from_cs, &us);
    } else {
        note_mail(ctx, &us, "");
    }
    Ok(())
}

async fn answer_list(ctx: &TxCtx, req: &MailMeta, auth: &str) -> Result<()> {
    let who = requester(req);
    let headers = match fetch_for(ctx, &who, auth, &[]).await {
        Ok(rows) => rows,
        Err(e) => {
            tracing::warn!("mail list {who}: {e}");
            Vec::new()
        }
    };
    let payload = serde_json::to_string(&headers).unwrap_or_else(|_| "[]".into());
    let mut meta = MailMeta {
        dest: who,
        ..MailMeta::default()
    };
    let payload = seal_answer(ctx, req, &mut meta, &payload);
    reply_wire(ctx, MailOp::ListHdr, meta, &payload).await
}

async fn answer_get(ctx: &TxCtx, req: &MailMeta, auth: &str) -> Result<()> {
    let cfg = ctx.cfg.lock().clone();
    let base = hub::http_base_from_hub(&cfg.hub.url);
    let who = requester(req);
    let body = proto::gateway_pull_body(&who, &req.ids, auth);
    let v = hub::signed_post(&base, "/api/v1/mail/fetch", &ctx.keys, &cfg.callsign, &body).await?;
    let messages = v
        .get("messages")
        .and_then(|m| m.as_array())
        .cloned()
        .unwrap_or_default();
    for msg in messages {
        let from = msg
            .get("from")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let to = msg
            .get("to")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let subject = msg
            .get("subject")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let body = msg
            .get("body")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let mut meta = MailMeta {
            from,
            to,
            subject,
            dest: who.clone(),
            ack: false,
            ts: msg.get("ts").and_then(|x| x.as_i64()).unwrap_or(0),
            ..MailMeta::default()
        };
        let id = proto::compute_mail_id(&meta.from, &meta.to, &meta.subject, &body, false);
        let body = seal_answer(ctx, req, &mut meta, &body);
        reply_chunks(ctx, MailOp::Data, &id, &meta, &body).await?;
    }
    Ok(())
}

/// State of fetched inbound mail. Not "sent": that painted [ok] in the Inbox.
const INBOX_STATE: &str = "received";

/// The Inbox time: when the mail reached the hub, or now from an older hub.
fn arrived_at(hub_ts: i64) -> i64 {
    if hub_ts > 0 {
        hub_ts
    } else {
        chrono::Utc::now().timestamp()
    }
}

fn requester(req: &MailMeta) -> String {
    let from = req.from.trim();
    if from.contains('@') {
        proto::callsign_from_wcr(from).unwrap_or_else(|| from.to_ascii_uppercase())
    } else {
        from.to_ascii_uppercase()
    }
}

/// Signed by the station whose inbox is being pulled. The gateway only forwards it.
fn pull_auth(ctx: &TxCtx, ids: &[String]) -> String {
    let call = ctx.cfg.lock().callsign.clone();
    let ts = chrono::Utc::now().timestamp();
    proto::pull_auth(&ctx.keys, &call, ts, ids).to_string()
}

async fn fetch_for(ctx: &TxCtx, who: &str, auth: &str, ids: &[String]) -> Result<Vec<WaitHeader>> {
    let cfg = ctx.cfg.lock().clone();
    let base = hub::http_base_from_hub(&cfg.hub.url);
    let body = proto::gateway_pull_body(who, ids, auth);
    let v = hub::signed_post(&base, "/api/v1/mail/inbox", &ctx.keys, &cfg.callsign, &body).await?;
    let rows = v
        .get("headers")
        .and_then(|h| serde_json::from_value::<Vec<WaitHeader>>(h.clone()).ok())
        .unwrap_or_default();
    Ok(rows)
}

async fn fetch_headers(ctx: &TxCtx) -> Result<Vec<WaitHeader>> {
    let cfg = ctx.cfg.lock().clone();
    let base = hub::http_base_from_hub(&cfg.hub.url);
    let v = hub::signed_post(
        &base,
        "/api/v1/mail/inbox",
        &ctx.keys,
        &cfg.callsign,
        &serde_json::json!({}),
    )
    .await?;
    let rows = v
        .get("headers")
        .and_then(|h| serde_json::from_value::<Vec<WaitHeader>>(h.clone()).ok())
        .unwrap_or_default();
    Ok(rows)
}

async fn sync_hub(ctx: &TxCtx) -> Result<()> {
    let cfg = ctx.cfg.lock().clone();
    if !matches!(cfg.mode, Mode::Internet | Mode::InternetRadio) || !ctx.snap.lock().hub_ok {
        return Ok(());
    }
    let headers = fetch_headers(ctx).await?;
    if headers.is_empty() {
        return Ok(());
    }
    let ids: Vec<String> = headers.iter().map(|h| h.id.clone()).collect();
    let base = hub::http_base_from_hub(&cfg.hub.url);
    let v = hub::signed_post(
        &base,
        "/api/v1/mail/fetch",
        &ctx.keys,
        &cfg.callsign,
        &serde_json::json!({ "ids": ids }),
    )
    .await?;
    let messages = v
        .get("messages")
        .and_then(|m| m.as_array())
        .cloned()
        .unwrap_or_default();
    for msg in messages {
        let from = msg.get("from").and_then(|x| x.as_str()).unwrap_or("");
        let to = msg.get("to").and_then(|x| x.as_str()).unwrap_or("");
        let subject = msg.get("subject").and_then(|x| x.as_str()).unwrap_or("");
        let body = msg.get("body").and_then(|x| x.as_str()).unwrap_or("");
        let id = msg
            .get("id")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let id = if id.is_empty() {
            proto::compute_mail_id(from, to, subject, body, false)
        } else {
            id
        };
        if ctx.store.get(&id)?.is_some() {
            continue;
        }
        ctx.store.insert(&MailRow {
            id,
            folder: "inbox".into(),
            from_addr: from.into(),
            to_addr: to.into(),
            subject: subject.into(),
            body: body.into(),
            ts: arrived_at(msg.get("ts").and_then(|x| x.as_i64()).unwrap_or(0)),
            state: INBOX_STATE.into(),
            unread: true,
            ack: false,
            retries: 0,
            detail: String::new(),
            chunks: 0,
            got: String::new(),
            delivery: String::new(),
        })?;
    }
    Ok(())
}

async fn send_complete(ctx: &TxCtx, origin: &str, mail_id: &str, payload: &str) -> Result<()> {
    let ack = MailMeta {
        dest: origin.to_string(),
        ids: vec![mail_id.to_string()],
        ack: true,
        ..MailMeta::default()
    };
    reply_wire(ctx, MailOp::CompleteAck, ack, payload).await?;
    tracing::info!("mail ack keyed {mail_id} to {origin}");
    Ok(())
}

async fn reply_wire(ctx: &TxCtx, op: MailOp, meta: MailMeta, payload: &str) -> Result<()> {
    let id = if let Some(id) = meta.ids.first() {
        id.clone()
    } else {
        proto::compute_mail_id(&meta.from, &meta.to, &meta.subject, payload, meta.ack)
    };
    reply_chunks(ctx, op, &id, &meta, payload).await
}

async fn reply_chunks(
    ctx: &TxCtx,
    op: MailOp,
    id: &str,
    meta: &MailMeta,
    payload: &str,
) -> Result<()> {
    let cfg = ctx.cfg.lock().clone();
    let preset = Preset::parse(&cfg.modem.preset).unwrap_or(Preset::HfPoor);
    let rung = reply_rung(preset, op);
    let mtu = rung.mail_mtu() as usize;
    // The wire id is the mail id. Leaving it out of the JSON keeps a
    // CompleteAck inside one hf-poor frame. The receiver copies it back.
    let mut on_air = meta.clone();
    on_air.ids.clear();
    on_air.ack = false;
    let mut wires = proto::chunk_to_limit(id, &on_air, payload, mtu.min(crate::proto::MAX_BODY));
    for w in &mut wires {
        w.op = op;
    }
    let mut frames = Vec::new();
    for w in &wires {
        frames.extend(proto::frames_for_mtu(&proto::encode_chunk(w), mtu)?);
    }
    burst(
        ctx,
        &KeyPlan::fixed(frames),
        preset,
        rung,
        cfg.modem.is_vox(),
        cfg.modem.vox_lead_ms,
        cfg.modem.vox_tail_ms,
        None,
    )
    .await
    .map(|_| ())
}

/// Where Radio+ mail and Check mail go.
enum Route {
    /// A pinned gateway, or Auto's current pick.
    Gateway(String),
    /// Auto has no usable pick: ask first.
    Locate,
    /// Neither Auto nor a callsign: the reason to show.
    Missing(&'static str),
}

/// The dial and preset a pick is tied to.
fn band_now(ctx: &TxCtx) -> (String, u32) {
    let preset = ctx.cfg.lock().modem.preset.clone();
    let khz = ctx.snap.lock().freq_khz;
    (preset, khz)
}

fn route(ctx: &TxCtx) -> Route {
    let (pinned, auto) = {
        let cfg = ctx.cfg.lock();
        (cfg.mail.pinned(), cfg.mail.auto())
    };
    if !pinned.is_empty() {
        return Route::Gateway(pinned);
    }
    if !auto {
        return Route::Missing(gateway::NO_GATEWAY_SET);
    }
    let (preset, khz) = band_now(ctx);
    let now = chrono::Utc::now().timestamp();
    let p = ctx.store.pick();
    match (p.stale(now, &preset, khz), p.current_call()) {
        (None, Some(call)) => Route::Gateway(call.to_string()),
        _ => Route::Locate,
    }
}

/// True when `cmd` can go now. Otherwise it waits for an ask (started here
/// when none is running), or the reason is shown and false returned.
fn route_or_defer(ctx: &TxCtx, cmd: MailCmd) -> bool {
    if ctx.cfg.lock().mode != Mode::RadioPlus {
        return true;
    }
    match route(ctx) {
        Route::Gateway(_) => true,
        Route::Locate => {
            if matches!(cmd, MailCmd::CheckGet { .. }) {
                let mut p = ctx.store.get_progress();
                p.state = "asking".into();
                p.detail = "Finding a mail gateway first…".into();
                ctx.store.set_get_progress(p);
            }
            defer_to_ask(ctx, cmd);
            false
        }
        Route::Missing(why) => {
            match cmd {
                MailCmd::CheckGet { .. } => fail_get(ctx, why),
                _ => ctx.store.set_notice(why),
            }
            false
        }
    }
}

/// Hold `cmd` until the gateway ask has finished. Starts one if none runs.
fn defer_to_ask(ctx: &TxCtx, cmd: MailCmd) {
    ctx.after_ask.lock().push(cmd);
    if ctx.store.pick().state != PickState::Asking {
        let tx = ctx.cmd_tx.clone();
        tokio::spawn(async move {
            let _ = tx.send(MailCmd::Ask).await;
        });
    }
}

/// Every 30 s, and once at start: Auto asks by itself when it has not asked
/// in this run, the band or preset changed, the pick is an hour old
/// (Tobias 2026-11-07: search hourly), or the last ask heard nobody and
/// its back-off is over.
async fn auto_tick(ctx: &TxCtx) {
    show_pick(ctx);
    let (radio_plus, auto, pinned) = {
        let cfg = ctx.cfg.lock();
        (
            cfg.mode == Mode::RadioPlus,
            cfg.mail.auto(),
            cfg.mail.pinned(),
        )
    };
    if !radio_plus || !auto || !pinned.is_empty() {
        return;
    }
    let now = chrono::Utc::now().timestamp();
    if now - *ctx.ask_tried.lock() < pick::ASK_RETRY_SECS {
        return;
    }
    let (preset, khz) = band_now(ctx);
    let p = ctx.store.pick();
    let why = match p.stale(now, &preset, khz) {
        Some(
            w @ ("not asked yet"
            | "the preset changed"
            | "the band changed"
            | "the pick is an hour old"),
        ) => Some(w),
        _ if p.retry_due(now) => Some("no gateway was heard last time"),
        _ => None,
    };
    if let Some(why) = why {
        tracing::info!("mail gateway auto: asking, {why}");
        // A timed ask: the next gateway beacon may start one again.
        ctx.store.with_pick(|p| p.beacon_spent = false);
        start_ask(ctx).await;
    }
}

/// A gateway's beacon proves one is on the channel, but only that we hear
/// it. With no gateway picked, ask now: the ask measures both directions.
async fn on_gateway_beacon(ctx: &TxCtx, call: &str) {
    let (radio_plus, auto, pinned) = {
        let cfg = ctx.cfg.lock();
        (
            cfg.mode == Mode::RadioPlus,
            cfg.mail.auto(),
            cfg.mail.pinned(),
        )
    };
    if !radio_plus || !auto || !pinned.is_empty() {
        return;
    }
    if !ctx.store.pick().beacon_may_ask() {
        return;
    }
    let now = chrono::Utc::now().timestamp();
    if now - *ctx.ask_tried.lock() < pick::ASK_RETRY_SECS {
        return;
    }
    tracing::info!("mail gateway auto: asking, heard gateway {call} beacon");
    ctx.store.with_pick(|p| p.beacon_spent = true);
    start_ask(ctx).await;
}

/// A gateway acked our mail `id`: the gateway is the one that mail went to.
fn mail_gateway_spoke(ctx: &TxCtx, id: &str, snr: Option<f32>) {
    if let Some(v) = ctx.store.via(id).ok().and_then(|mut v| v.pop()) {
        gateway_spoke(ctx, &v.gateway, None, snr, true);
    }
}

/// Auto heard `call` answer us outside an ask. MAIL GW follows real traffic:
/// it no longer says no gateway while one is acking our mail. `up` is the
/// SNR the gateway heard us at, when the frame says; `down` is ours of it.
fn gateway_spoke(ctx: &TxCtx, call: &str, up: Option<f32>, down: Option<f32>, proven: bool) {
    let call = call.trim().to_ascii_uppercase();
    if call.is_empty() {
        return;
    }
    {
        let cfg = ctx.cfg.lock();
        if cfg.mode != Mode::RadioPlus || !cfg.mail.auto() || !cfg.mail.pinned().is_empty() {
            return;
        }
    }
    let c = Candidate {
        call: call.clone(),
        up,
        down,
        grid: String::new(),
        km: None,
    };
    if ctx.store.pick().state == PickState::Asking {
        // Counts as heard in the ask that is running.
        let mut heard = ctx.heard_gw.lock();
        if !heard.iter().any(|h| h.call.eq_ignore_ascii_case(&call)) {
            heard.push(c);
        }
        return;
    }
    let (preset, khz) = band_now(ctx);
    let now = chrono::Utc::now().timestamp();
    if ctx
        .store
        .with_pick(|p| p.heard(c, proven, now, &preset, khz))
    {
        tracing::info!(
            "mail gateway auto: heard {call} answer us, now {}",
            ctx.store.pick().summary()
        );
        show_pick(ctx);
    }
}

fn my_grid(ctx: &TxCtx) -> String {
    let live = ctx.snap.lock().grid.clone();
    if live.trim().is_empty() {
        ctx.cfg.lock().grid.clone()
    } else {
        live
    }
}

fn show_pick(ctx: &TxCtx) {
    let cfg = ctx.cfg.lock().clone();
    let line = super::gateway_line(&cfg, &ctx.store.pick());
    ctx.snap.lock().mail_gateway = line;
}

/// Key a signed gateway ask and listen for the replies.
async fn start_ask(ctx: &TxCtx) {
    if ctx.store.pick().state == PickState::Asking {
        return;
    }
    *ctx.ask_tried.lock() = chrono::Utc::now().timestamp();
    let cfg = ctx.cfg.lock().clone();
    let gen = {
        let mut n = ctx.asks.lock();
        *n = n.wrapping_add(1);
        *n
    };
    let nonce = format!("{:016x}", rand::random::<u64>());
    *ctx.ask_nonce.lock() = nonce.clone();
    ctx.heard_gw.lock().clear();
    let prev = ctx.store.with_pick(|p| {
        let prev = p.state;
        p.state = PickState::Asking;
        prev
    });
    show_pick(ctx);
    let ts = chrono::Utc::now().timestamp();
    let call = cfg.callsign.to_ascii_uppercase();
    let grid = crate::grid::position(&my_grid(ctx)).unwrap_or_default();
    let payload = pick::signed_ask(&ctx.keys, &call, ts, &nonce, &grid);
    let body = serde_json::to_string(&payload).unwrap_or_default();
    let mut meta = MailMeta {
        from: call,
        ..MailMeta::default()
    };
    if cfg.encryption.warning_accepted {
        super::seal::offer_key(&ctx.seal, &mut meta);
    }
    let preset = Preset::parse(&cfg.modem.preset).unwrap_or(Preset::HfPoor);
    let rung = mail_rung(preset, 0);
    let mtu = rung.mail_mtu() as usize;
    let mut frames = Vec::new();
    for mut w in proto::chunk_to_limit(&nonce, &meta, &body, mtu.min(crate::proto::MAX_BODY)) {
        w.op = MailOp::GwAsk;
        match proto::frames_for_mtu(&proto::encode_chunk(&w), mtu) {
            Ok(f) => frames.extend(f),
            Err(e) => tracing::warn!("mail gateway ask: {e}"),
        }
    }
    let keyed = burst(
        ctx,
        &KeyPlan::fixed(frames),
        preset,
        rung,
        cfg.modem.is_vox(),
        cfg.modem.vox_lead_ms,
        cfg.modem.vox_tail_ms,
        None,
    )
    .await;
    if let Err(e) = keyed {
        tracing::info!("mail gateway ask not keyed: {e}");
        ctx.store.with_pick(|p| {
            p.state = if prev == PickState::Asking {
                PickState::Idle
            } else {
                prev
            }
        });
        show_pick(ctx);
        let why = e.to_string();
        for cmd in std::mem::take(&mut *ctx.after_ask.lock()) {
            refuse_after_ask(ctx, cmd, &why);
        }
        return;
    }
    let listen = pick::listen_secs(preset);
    tracing::info!(
        "mail gateway ask {nonce} keyed on {}, listening {listen:.0} s",
        preset.as_str()
    );
    let tx = ctx.cmd_tx.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs_f64(listen)).await;
        let _ = tx.send(MailCmd::AskDone { gen }).await;
    });
}

/// The listening time is over: rank what was heard and let waiting mail go.
fn finish_ask(ctx: &TxCtx, gen: u64) {
    if *ctx.asks.lock() != gen {
        return;
    }
    let heard = std::mem::take(&mut *ctx.heard_gw.lock());
    let list = pick::rank(heard, &my_grid(ctx));
    let (preset, khz) = band_now(ctx);
    let now = chrono::Utc::now().timestamp();
    for (i, c) in list.iter().enumerate() {
        tracing::info!(
            "mail gateway heard #{} {} up {} down {} link {} {}",
            i + 1,
            c.call,
            snr_text(c.up),
            snr_text(c.down),
            snr_text(c.link()),
            c.km.map(|k| format!("{k:.0} km")).unwrap_or_default()
        );
    }
    ctx.store.with_pick(|p| p.settle(list, now, &preset, khz));
    show_pick(ctx);
    let found = ctx.store.pick().current_call().map(str::to_string);
    tracing::info!(
        "mail gateway auto: {}",
        found.as_deref().unwrap_or(pick::NO_GATEWAY_HEARD)
    );
    let waiting = std::mem::take(&mut *ctx.after_ask.lock());
    if found.is_some() {
        let tx = ctx.cmd_tx.clone();
        tokio::spawn(async move {
            for cmd in waiting {
                let _ = tx.send(cmd).await;
            }
        });
    } else {
        for cmd in waiting {
            refuse_after_ask(ctx, cmd, gateway::NONE_HEARD_TEXT);
        }
    }
}

fn snr_text(v: Option<f32>) -> String {
    v.map(|x| format!("{x:.1} dB"))
        .unwrap_or_else(|| "?".into())
}

/// A command that waited for an ask that found nobody (or never keyed).
fn refuse_after_ask(ctx: &TxCtx, cmd: MailCmd, why: &str) {
    match cmd {
        MailCmd::Send { id } => fail_mail(ctx, &id, why),
        MailCmd::CheckGet { .. } => fail_get(ctx, why),
        MailCmd::CheckList => ctx.store.set_notice(why),
        _ => {}
    }
}

/// Check mail heard nothing back. Twice in a row moves Auto to the next
/// gateway, or asks again before the next use when the list is used up.
fn note_gateway_silent(ctx: &TxCtx) {
    if !ctx.cfg.lock().mail.pinned().is_empty() {
        return;
    }
    ctx.store.with_pick(|p| {
        if p.state == PickState::Picked && p.note_fail() && p.next_after(&[]).is_none() {
            p.asked_at = 0;
        }
    });
    show_pick(ctx);
}

/// The gateway Auto would key this mail to, skipping ones it already
/// failed on. `None` when every gateway heard has been tried.
fn untried_gateway(ctx: &TxCtx, id: &str, gw: String) -> Option<String> {
    let tried = ctx.tried.lock().get(id).cloned().unwrap_or_default();
    if !tried.iter().any(|t| t.eq_ignore_ascii_case(&gw)) {
        return Some(gw);
    }
    if !ctx.cfg.lock().mail.pinned().is_empty() {
        return Some(gw);
    }
    let next = ctx.store.with_pick(|p| p.next_after(&tried));
    show_pick(ctx);
    next
}

fn out_of_gateways_text(ctx: &TxCtx, id: &str) -> String {
    let tried = ctx.tried.lock().get(id).cloned().unwrap_or_default();
    format!(
        "{} Tried {}; no other mail gateway heard.",
        gateway::NO_GATEWAY_ACK,
        tried.join(", ")
    )
}

/// The mail ran out of tries on its gateway. With Auto, move it to the next
/// gateway heard, or ask again once. Otherwise it stays Failed.
fn give_up(ctx: &TxCtx, id: &str, error: &str) {
    fail_mail(ctx, id, error);
    let (radio_plus, pinned, auto) = {
        let cfg = ctx.cfg.lock();
        (
            cfg.mode == Mode::RadioPlus,
            cfg.mail.pinned(),
            cfg.mail.auto(),
        )
    };
    if error != gateway::NO_GATEWAY_ACK || !radio_plus || !pinned.is_empty() || !auto {
        return;
    }
    let Some(used) = ctx.store.via(id).ok().and_then(|mut v| v.pop()) else {
        return;
    };
    let tried = {
        let mut t = ctx.tried.lock();
        let list = t.entry(id.to_string()).or_default();
        if !list.contains(&used.gateway) {
            list.push(used.gateway.clone());
        }
        list.clone()
    };
    let next = ctx.store.with_pick(|p| {
        let _ = p.note_fail();
        p.next_after(&tried)
    });
    show_pick(ctx);
    let again = |ctx: &TxCtx| -> bool { ctx.store.reset_for_gateway(id).unwrap_or(false) };
    if let Some(next) = next {
        if again(ctx) {
            tracing::info!(
                "mail {id}: {} did not answer, trying {next} next",
                used.gateway
            );
            let tx = ctx.cmd_tx.clone();
            let id = id.to_string();
            tokio::spawn(async move {
                let _ = tx.send(MailCmd::Send { id }).await;
            });
        }
        return;
    }
    if ctx.reasked.lock().insert(id.to_string()) && again(ctx) {
        tracing::info!("mail {id}: no other gateway on the list, asking which gateways hear us");
        ctx.store.with_pick(|p| p.asked_at = 0);
        let _ = ctx.store.set_state(id, "outbox", "locating");
        defer_to_ask(ctx, MailCmd::Send { id: id.to_string() });
        return;
    }
    let text = out_of_gateways_text(ctx, id);
    let _ = ctx.store.set_outcome(id, "outbox", "failed", &text);
}

/// A gateway heard a Radio+ station's ask: report it to the hub with the SNR
/// heard, and key a reply in the slot the hub gives back.
fn heard_gw_ask(ctx: &TxCtx, meta: &MailMeta, body: &str, snr: Option<f32>) {
    let Some(nonce) = meta.ids.first().cloned() else {
        return;
    };
    let asker = meta.from.trim().to_ascii_uppercase();
    if !crate::proto::is_plausible_callsign(&asker) {
        return;
    }
    let Ok(ask) = serde_json::from_str::<pick::AskPayload>(body) else {
        tracing::info!("mail gateway ask from {asker} does not parse");
        return;
    };
    let cfg = ctx.cfg.lock().clone();
    let base = hub::http_base_from_hub(&cfg.hub.url);
    if base.is_empty() {
        return;
    }
    let my = crate::grid::position(&my_grid(ctx)).unwrap_or_default();
    if !meta.k.is_empty() {
        ctx.wants_key.lock().insert(asker.clone());
    }
    let report = pick::ask_report(&asker, &nonce, &ask, snr, &my, &cfg.modem.preset);
    tracing::info!(
        "mail gateway ask {nonce} heard from {asker} at {}",
        snr_text(snr)
    );
    let keys = ctx.keys.clone();
    let call = cfg.callsign.clone();
    let tx = ctx.cmd_tx.clone();
    tokio::spawn(async move {
        let v = match hub::signed_post(&base, hub::GATEWAY_ASK_PATH, &keys, &call, &report).await {
            Ok(v) => v,
            Err(e) => {
                tracing::info!("mail gateway ask {nonce}: hub said {e}");
                return;
            }
        };
        let Some(slot) = v.get("slot").filter(|s| !s.is_null()) else {
            tracing::info!("mail gateway ask {nonce}: no reply slot for this gateway");
            return;
        };
        let idx = slot.get("idx").and_then(|x| x.as_u64()).unwrap_or(0);
        let delay = slot
            .get("delay_secs")
            .and_then(|x| x.as_f64())
            .unwrap_or(0.0)
            .clamp(0.0, 600.0);
        tracing::info!(
            "mail gateway ask {nonce}: reply slot {} in {delay:.1} s",
            idx + 1
        );
        tokio::time::sleep(Duration::from_secs_f64(delay)).await;
        let _ = tx
            .send(MailCmd::GwReplyDue {
                to: asker,
                nonce,
                snr,
            })
            .await;
    });
}

async fn send_gw_reply(ctx: &TxCtx, to: &str, nonce: &str, snr: Option<f32>) -> Result<()> {
    let cfg = ctx.cfg.lock().clone();
    let mut meta = MailMeta {
        from: cfg.callsign.to_ascii_uppercase(),
        dest: to.to_string(),
        ..MailMeta::default()
    };
    if ctx.wants_key.lock().remove(&to.to_ascii_uppercase()) {
        super::seal::offer_key(&ctx.seal, &mut meta);
    }
    let payload = pick::reply_payload(
        snr,
        &crate::grid::position(&my_grid(ctx)).unwrap_or_default(),
    );
    let preset = Preset::parse(&cfg.modem.preset).unwrap_or(Preset::HfPoor);
    let frames = pick::reply_frames(nonce, &meta, &payload, preset);
    burst(
        ctx,
        &KeyPlan::fixed(frames),
        preset,
        mail_rung(preset, 0),
        cfg.modem.is_vox(),
        cfg.modem.vox_lead_ms,
        cfg.modem.vox_tail_ms,
        None,
    )
    .await?;
    tracing::info!("mail gateway reply keyed to {to} ({payload})");
    Ok(())
}

/// A gateway answered our ask. Kept with the SNR we heard it at.
fn heard_gw_reply(ctx: &TxCtx, meta: &MailMeta, body: &str, snr: Option<f32>) {
    let Some(nonce) = meta.ids.first() else {
        return;
    };
    if *nonce != *ctx.ask_nonce.lock() {
        return;
    }
    let call = meta.from.trim().to_ascii_uppercase();
    if !crate::proto::is_plausible_callsign(&call) {
        return;
    }
    learn_gateway_key(ctx, &call, meta);
    let (up, grid) = pick::parse_reply(body);
    if ctx.store.pick().state != PickState::Asking {
        // The reply came after we stopped listening (the gateway waited for
        // a quiet channel). It still proves we hear each other.
        tracing::info!("mail gateway reply from {call} came after the ask ended");
        gateway_spoke(ctx, &call, up, snr, false);
        return;
    }
    tracing::info!(
        "mail gateway reply from {call}: it heard us at {}, we hear it at {}",
        snr_text(up),
        snr_text(snr)
    );
    ctx.heard_gw.lock().push(Candidate {
        call,
        up,
        down: snr,
        grid,
        km: None,
    });
}

/// Keep the key a mail gateway sent us (on its Auto reply or an answer).
fn learn_gateway_key(ctx: &TxCtx, call: &str, meta: &MailMeta) {
    if meta.k.is_empty() || !crate::proto::is_plausible_callsign(call) {
        return;
    }
    if let Some(key) = crate::proto::seal::key_from_text(&meta.k) {
        if ctx.seal.pair_key(&key).is_some() && ctx.store.gateway_key(call) != Some(key) {
            tracing::info!("mail gateway {call}: encryption key kept");
            let _ = ctx.store.set_gateway_key(call, &key);
        }
    }
}

/// Gateway side: a request that carried the station's key is answered
/// sealed for it, with our key on the answer. Otherwise as before.
fn seal_answer(ctx: &TxCtx, req: &MailMeta, meta: &mut MailMeta, payload: &str) -> String {
    let Some(theirs) = crate::proto::seal::key_from_text(&req.k) else {
        return payload.to_string();
    };
    let seed = proto::compute_mail_id(&meta.from, &meta.to, &meta.subject, payload, false);
    super::seal::seal(&ctx.seal, &theirs, meta, payload, &seed)
        .unwrap_or_else(|| payload.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wire(idx: u16, count: u16) -> MailWire {
        MailWire {
            op: MailOp::VoxData,
            mail_id: "abc".into(),
            idx,
            count,
            meta: MailMeta::default(),
            payload: String::new(),
        }
    }

    #[test]
    fn have_report_uses_the_smaller_total_for_one_mail() {
        let mut asm = Assembler::new();
        let mut slot = HashMap::new();
        slot.insert(0u16, wire(0, 48));
        slot.insert(2u16, wire(2, 3900));
        asm.buckets.insert("VoxData:abc".into(), slot);
        asm.from
            .insert("abc".into(), "M7TJF@mail.weechatradio.com".into());
        let reports = pending_have_reports(&asm, &std::collections::HashSet::new());
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].origin, "M7TJF");
        assert_eq!(reports[0].count, 48);
        assert_eq!(reports[0].indexes, vec![0, 2]);
        let done = std::collections::HashSet::from(["abc".to_string()]);
        assert!(pending_have_reports(&asm, &done).is_empty());
    }

    /// QA #365 rc13: a gateway's reports on vhf-fast go on QPSK so a
    /// weaker sender still hears them; data and other presets unchanged.
    #[test]
    fn gateway_reports_go_on_the_robust_rung_on_vhf_fast() {
        assert_eq!(
            reply_rung(Preset::VhfFast, MailOp::ChunkAck),
            Rung::OfdmQpskHalf
        );
        assert_eq!(
            reply_rung(Preset::VhfFast, MailOp::CompleteAck),
            Rung::OfdmQpskHalf
        );
        assert_eq!(
            reply_rung(Preset::VhfFast, MailOp::ListHdr),
            Rung::OfdmQam16Half
        );
        assert_eq!(
            reply_rung(Preset::VhfFm, MailOp::ChunkAck),
            mail_rung(Preset::VhfFm, 0)
        );
        assert_eq!(
            reply_rung(Preset::HfPoor, MailOp::ChunkAck),
            mail_rung(Preset::HfPoor, 0)
        );
        // A have report for 49 chunks fits one QPSK frame.
        let report = proto::have_report(49, &(0..42).collect::<Vec<u16>>());
        assert!(
            report.len() + 120 < Rung::OfdmQpskHalf.mail_mtu() as usize,
            "{report}"
        );
    }

    /// QA #365 rc13 item 3: why the 7 missing chunks came ~15 s apart. Two
    /// lost reports made it try 3, which is RDM-1200S on vhf-fast: a 1 KB
    /// chunk is cut into 7 slices of ~1.9 s. The burst was one keying.
    #[test]
    fn try_three_on_vhf_fast_slices_a_chunk_into_seven_frames() {
        let rung = mail_rung(Preset::VhfFast, 2);
        assert_eq!(rung, Rung::Rdm1200S);
        let chunk = "x".repeat(proto::MAX_CHUNK - 40);
        let frames = proto::frames_for_mtu(chunk.as_bytes(), rung_mtu(rung, true)).unwrap();
        let secs: f64 = frames.iter().map(|f| rung.frame_secs(f.len())).sum();
        assert!(
            frames.len() >= 6 && (11.0..16.0).contains(&secs),
            "{} frames, {secs:.1} s",
            frames.len()
        );
        assert_eq!(mail_rung(Preset::VhfFast, 0), Rung::OfdmQam16Half);
    }

    #[test]
    fn the_quiet_gap_follows_the_frame_spacing_heard() {
        let mut asm = Assembler::new();
        let t0 = std::time::Instant::now();
        asm.note_frame(t0);
        assert_eq!(asm.rx_spacing, 0.0);
        asm.note_frame(t0 + Duration::from_millis(7_500));
        assert!((asm.rx_spacing - 7.5).abs() < 0.01);
        let gap = gateway::quiet_gap_heard_secs(4.0, asm.rx_spacing);
        assert!(gap > 7.5, "gap {gap} must outlast one RDM-300S chunk");
        asm.note_frame(t0 + Duration::from_secs(120));
        assert_eq!(asm.rx_spacing, 0.0, "a new burst is not frame spacing");
    }

    fn spaced_body(n: usize) -> String {
        let word = "hello mail ";
        let mut body = word.repeat(n / word.len());
        body.push_str(&"x".repeat(n - body.len()));
        body
    }

    fn sample_mail(body: &str) -> AirtimeMail<'_> {
        AirtimeMail {
            from: "M7TJF@mail.weechatradio.com",
            to: "operator@example.com",
            subject: "subject",
            body,
            gateway: "GATEWAY",
            ack: true,
        }
    }

    /// QA #365: the airtime shown for a big file is honest. Each chunk is
    /// one 2.6 s QAM16 normal frame, plus a few seconds per two-minute block
    /// for the gateway's report. 512 KB is about half an hour.
    #[test]
    fn big_mail_airtime_at_32_128_and_512_kb() {
        let mut last = 0.0;
        for kb in [32usize, 128, 512] {
            let file = crate::mail::attach::Attachment {
                name: "f.bin".into(),
                data: vec![0x5a; kb * 1024],
            };
            let body = crate::mail::attach::join("data", &file);
            let mail = sample_mail(&body);
            let (secs, chunks) = mail_airtime_secs(Preset::VhfFast, &mail, 0);
            let frame = Rung::OfdmQam16Half.frame_secs(proto::MAX_CHUNK);
            let floor = chunks as f64 * frame;
            let blocks = chunks.div_ceil(block_chunks(Preset::VhfFast)) as f64;
            assert!(
                secs > floor && secs < floor + blocks * 20.0,
                "{kb} KB: {secs:.0} s"
            );
            assert!(secs > last);
            last = secs;
            let id = "ab".repeat(32);
            for w in plan_mail_wires(Preset::VhfFast, &id, &mail) {
                assert!(proto::encode_chunk(&w).len() <= proto::MAX_CHUNK);
            }
            if kb == 512 {
                assert!(
                    (25.0 * 60.0..45.0 * 60.0).contains(&secs),
                    "{:.1} min",
                    secs / 60.0
                );
            }
        }
        // Small mail and other presets plan exactly as before.
        assert!(!is_big_mail(Preset::VhfFast, BIG_MAIL_BODY));
        assert!(!is_big_mail(Preset::VhfFm, 600 * 1024));
    }

    /// A part-received mail is forgotten after 30 min with nothing new.
    #[test]
    fn a_gateway_forgets_a_mail_that_stopped_arriving() {
        let mut asm = Assembler::new();
        let old = std::time::Instant::now().checked_sub(PARTIAL_MAIL_TTL + Duration::from_secs(1));
        let Some(old) = old else {
            return;
        };
        asm.buckets.insert("Data:a".into(), HashMap::new());
        asm.fresh.insert("Data:a".into(), old);
        asm.ended.insert("Data:a".into());
        asm.buckets.insert("Data:b".into(), HashMap::new());
        asm.fresh.insert("Data:b".into(), std::time::Instant::now());
        asm.prune();
        assert!(!asm.buckets.contains_key("Data:a") && !asm.ended.contains("Data:a"));
        assert!(asm.buckets.contains_key("Data:b"));
    }

    /// vhf-fast cuts mail to fit modem73's ~1 s short QAM16 frame, so a
    /// 1 KB mail is about twice as fast as on vhf-fm.
    #[test]
    fn vhf_fast_mail_fits_short_frames() {
        let body = spaced_body(1024);
        let mail = sample_mail(&body);
        let id = "ab".repeat(32);
        for w in plan_mail_wires(Preset::VhfFast, &id, &mail) {
            for f in
                proto::frames_for_mtu(&proto::encode_chunk(&w), plan_limit(Preset::VhfFast, 1024))
                    .unwrap()
            {
                assert!(f.len() <= 254, "{}", f.len());
            }
        }
        let (fast, _) = mail_airtime_secs(Preset::VhfFast, &mail, 250);
        let (fm, _) = mail_airtime_secs(Preset::VhfFm, &mail, 250);
        assert!(fast < fm * 0.6, "vhf-fast {fast:.1}s vs vhf-fm {fm:.1}s");
        // Every other preset still cuts mail at its rung's payload.
        assert_eq!(plan_limit(Preset::VhfFm, 1024), 300);
        assert_eq!(plan_limit(Preset::HfPoor, 1024), 170);
    }

    #[test]
    fn a_retry_plans_the_same_chunk_count_as_the_first_send() {
        let body = spaced_body(3900);
        let mail = sample_mail(&body);
        let id = "ab".repeat(32);
        let first = plan_mail_wires(Preset::HfPoor, &id, &mail);
        let total = first.len() as u32;
        assert!(total > 1 && total < 200, "ladder-start plan was {total}");
        assert!(first.iter().all(|w| u32::from(w.count) == total));
        let again = plan_mail_wires(Preset::HfPoor, &id, &mail);
        assert_eq!(again.len() as u32, total);
        let (_, hinted) = mail_airtime_secs(Preset::HfPoor, &mail, 250);
        assert_eq!(hinted, first.len());
        let trap = mail_rung(Preset::HfPoor, 2).payload_bytes() as usize;
        assert!(trap < plan_limit(Preset::HfPoor, 1024));
        let meta = MailMeta {
            from: mail.from.into(),
            to: mail.to.into(),
            subject: mail.subject.into(),
            dest: mail.gateway.into(),
            via: mail.gateway.into(),
            ack: mail.ack,
            ..MailMeta::default()
        };
        let bad = proto::chunk_to_limit(&id, &meta, &body, trap);
        assert!(
            bad.len() as u32 > total,
            "slower rung would re-split {total} into {}",
            bad.len()
        );
        let missing = missing_chunk_idxs(total, "0,7,14");
        let resend: Vec<_> = first.iter().filter(|w| missing.contains(&w.idx)).collect();
        assert!(resend.iter().all(|w| u32::from(w.count) == total));
        assert!(!resend
            .iter()
            .any(|w| w.idx == 0 || w.idx == 7 || w.idx == 14));
    }

    #[test]
    fn absorb_completes_when_a_resend_uses_the_byte_length() {
        let body = spaced_body(3900);
        let mail = sample_mail(&body);
        let id = proto::compute_mail_id(mail.from, mail.to, mail.subject, &body, mail.ack);
        let wires = plan_mail_wires(Preset::HfPoor, &id, &mail);
        let mut asm = Assembler::new();
        let missing: Vec<u16> = wires.iter().map(|w| w.idx).filter(|i| i % 7 == 0).collect();
        assert!(!missing.is_empty());
        for w in wires.iter().filter(|w| !missing.contains(&w.idx)) {
            assert!(
                matches!(absorb(&mut asm, w.clone()), Absorb::Pending),
                "partial set must not complete"
            );
        }
        let mut last = Absorb::Pending;
        for idx in &missing {
            let mut w = wires[*idx as usize].clone();
            w.count = body.len() as u16;
            last = absorb(&mut asm, w);
        }
        match last {
            Absorb::Ready(_, text, op) => {
                assert_eq!(op, MailOp::VoxData);
                assert_eq!(text, body);
            }
            Absorb::Pending => panic!("resend did not complete the mail"),
            Absorb::Rejected { idx, count, .. } => {
                panic!("resend rejected {idx}/{count}")
            }
        }
    }
}
