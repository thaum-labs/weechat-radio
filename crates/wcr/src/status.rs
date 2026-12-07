//! SPDX-License-Identifier: Apache-2.0
//! Shared live status for TUI, WeeChat bar, telemetry, and HTTP endpoint.

use crate::modes::Mode;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatusSnapshot {
    pub callsign: String,
    /// Where this station is now: the GPS grid while it has a fix, otherwise
    /// the grid from setup.
    pub grid: String,
    /// GPS receiver state for the status panel. Empty when no GPS is set.
    #[serde(default)]
    pub gps: String,
    pub mode: Mode,
    pub channel: String,
    pub ptt: String,
    pub ptt_on: bool,
    /// The preset saved in wcr.toml (what the station will run).
    pub preset: String,
    /// The preset the running modem73 was started with (#365). Empty when
    /// this station did not start the modem73 it talks to. When it differs
    /// from `preset`, the change is waiting for a modem restart.
    #[serde(default)]
    pub preset_running: String,
    /// A modem restart to apply a changed preset or modem setting is due
    /// or under way.
    #[serde(default)]
    pub modem_restart_pending: bool,
    /// Why the automatic modem restart failed (#365 rc4). Empty when it did
    /// not fail; only then is the operator asked to stop and start.
    #[serde(default)]
    pub modem_restart_failed: String,
    /// Why modem73 is not running right now (QA #402), empty while it runs
    /// or when this station has no modem73 (hub only, a radio's own TNC).
    /// While set, nothing goes on the air: lines wait in the queue.
    #[serde(default)]
    pub modem_down: String,
    /// Stations that stopped answering our direct lines: their retries are
    /// paused until they are heard again (QA #402).
    #[serde(default)]
    pub quiet_peers: Vec<String>,
    /// Bluetooth audio links that opened but brought no audio from the
    /// radio, since the last one that did (QA #402). 0 while audio flows.
    #[serde(default)]
    pub bt_rx_stalls: u32,
    /// Times the radio link (modem73 or the radio's TNC) came up since the
    /// station started; `wcr restart` waits for it to move (QA #402).
    #[serde(default)]
    pub radio_starts: u32,
    pub frequency: String,
    pub snr: f32,
    /// Unix seconds of the decode `snr` comes from; 0 before the first.
    /// `snr` is the last frame heard, not a live reading (QA #365 rc11).
    #[serde(default)]
    pub snr_ts: u64,
    pub ber: f32,
    pub audio_label: String,
    #[serde(default = "crate::presets::default_audio_db")]
    pub audio_db: f32,
    /// Capture (radio → PC) level in dBFS.
    #[serde(default = "crate::presets::default_audio_db")]
    pub audio_in_db: f32,
    /// Playback (PC → radio) level in dBFS.
    #[serde(default = "crate::presets::default_audio_db")]
    pub audio_out_db: f32,
    /// True while wcr's own capture meter (audio_meter.rs) has the sound
    /// card open. On Linux modem73 usually holds the card, so this stays
    /// false and the level has to come from modem73 (QA #220).
    #[serde(skip)]
    pub local_in_meter: bool,
    /// The radio is on Bluetooth audio: IN and OUT come from the audio wcr's
    /// bridge passes between the radio and modem73, not from a sound card.
    #[serde(skip)]
    pub bt_meters: bool,
    pub queue_out: u64,
    pub queue_hold: u64,
    pub hub_ok: bool,
    pub hub_banner: String,
    /// Radio+ mail gateway in use: Auto's pick (`Auto: TF101, link 6 dB`),
    /// `No mail gateway heard`, or the pinned callsign. Empty off Radio+.
    #[serde(default)]
    pub mail_gateway: String,
    pub lan_peers: usize,
    pub update_available: Option<String>,
    pub clock_warn: bool,
    /// Current TX robustness rung (e.g. `RDM-300S`).
    #[serde(default)]
    pub tx_rung: String,
    /// Last ARQ retry count shown in the bar.
    #[serde(default)]
    pub retries: u32,
    /// Channel occupancy 0–100 from modem73 CSMA, when available.
    #[serde(default)]
    pub occupancy_pct: u8,
    /// Frames waiting in the RF air queue.
    #[serde(default)]
    pub queue_air: usize,
    /// True while this station's own mail burst holds the radio (a mail
    /// lease). A restart after an update waits for it to end (#280).
    #[serde(default)]
    pub mail_lease: bool,
    /// True while the air-queue pacer is waiting for a clear channel.
    #[serde(default)]
    pub deferred: bool,
    /// Radio TNC link (Bluetooth/serial KISS), e.g. `VR-N76 linked`. Empty with modem73.
    #[serde(default)]
    pub tnc: String,
    /// True while the KISS link to the radio is up.
    #[serde(default)]
    pub tnc_ok: bool,
    /// Bluetooth audio: bytes read from the radio's audio channel since the
    /// station started. Rises ~11 KB/s while linked, even on a quiet channel.
    #[serde(default)]
    pub bt_rx_bytes: u64,
    /// Bluetooth audio messages from the radio, by frame type.
    #[serde(default)]
    pub bt_rx_frames: BtRxFrames,
    /// Bluetooth audio messages whose SBC audio did not decode whole.
    #[serde(default)]
    pub sbc_decode_errors: u64,
    /// Version of the managed modem73 binary, e.g. `2.4.2`. Empty when unknown.
    #[serde(default)]
    pub modem73: String,
    /// Dial frequency in kHz (0 = unknown).
    #[serde(default)]
    pub freq_khz: u32,
    /// Amateur / licence-free band name (`2m`, `40m`, `PMR446`, …).
    #[serde(default)]
    pub band: String,
    /// `manual`, `rig`, or `none`.
    #[serde(default)]
    pub freq_source: String,
    /// Stations heard recently, with band tags for nicklists.
    #[serde(default)]
    pub heard: Vec<HeardBrief>,
    /// Synced channel default priorities (`#net` → `priority`).
    #[serde(default)]
    pub group_prios: Vec<GroupPrioBrief>,
    /// TUI activity panel (mirrors `[ui] activity_panel`).
    #[serde(default = "default_activity_panel")]
    pub activity_panel: bool,
    /// SNR next to radio lines in chat (mirrors `[ui] show_snr`).
    #[serde(default = "default_activity_panel")]
    pub show_snr: bool,
    /// Running `wcr` build version (from Cargo package version).
    #[serde(default = "default_version")]
    pub version: String,
    /// Unix time the next identity beacon will try to key. 0 = none.
    #[serde(default)]
    pub beacon_due: u32,
    /// Full wait for this beacon cycle (seconds).
    #[serde(default)]
    pub beacon_span: u32,
    /// `vox`, `off`, or empty while a beacon is scheduled. `busy`: due, held
    /// while frames decode on a busy channel. `exchange`: due, waiting for a
    /// line's receipt or a mail's acceptance. `pending`: handed over, not yet
    /// at the modem.
    #[serde(default)]
    pub beacon_note: String,
    /// Unix time of the next relay or ARQ retry hold. 0 = none.
    #[serde(default)]
    pub hold_due: u32,
    /// Full hold when `hold_due` last changed (seconds).
    #[serde(default)]
    pub hold_span: u32,
    /// `relay` or `retry`.
    #[serde(default)]
    pub hold_kind: String,
    /// Public map draws a tower. True only in internet-radio while the switch is on.
    #[serde(default)]
    pub tower: bool,
    /// What an internet-radio gateway keys for other stations (#272):
    /// `chat-and-mail` or `mail-only`. Empty off internet-radio.
    #[serde(default)]
    pub gateway_mode: String,
    /// `[rf] file_send` (QA #365): `auto`, `burst` or `pieces`.
    #[serde(default)]
    pub file_send: String,
    /// `[rf] duty` (QA #365): `handheld`, `mobile` or `base`.
    #[serde(default)]
    pub duty: String,
    /// `[modem] experimental_bt_vhf_fast` (QA #392): offer vhf-fast on a
    /// Bluetooth audio radio. Only matters when `ptt` is `bluetooth`.
    #[serde(default)]
    pub bt_vhf_fast: bool,
    /// `[encryption] warning_accepted`: the user accepted the legal warning.
    #[serde(default)]
    pub encrypt_accepted: bool,
    /// `[encryption] default_on`: new direct chats and mail start sealed.
    #[serde(default)]
    pub encrypt_default: bool,
    /// Direct chats whose padlock the user set, by callsign. A chat not
    /// listed follows `encrypt_default`.
    #[serde(default)]
    pub encrypt_chats: std::collections::BTreeMap<String, bool>,
    /// Key swaps under way, failed or just proven, by callsign: the apps
    /// lock that direct chat while one is listed (2026-12-07).
    #[serde(default)]
    pub encrypt_swaps: std::collections::BTreeMap<String, crate::sealing::SwapView>,
    /// Frames this process has relayed for another station (not our own sends).
    /// Repeats of the same message each count.
    #[serde(default)]
    pub relayed: u64,
    /// Distinct message ids included in `relayed` this process.
    #[serde(default)]
    pub relayed_unique: u64,
    /// Process id of the station serving this status, so the desktop app can
    /// stop exactly this station and its modem73 (#235). 0 from older nodes.
    #[serde(default)]
    pub pid: u32,
    /// Highest capture sample in the last half second, dBFS (#241). `None`
    /// when modem73 does not report it (older modem73, Windows).
    #[serde(default)]
    pub audio_in_peak_db: Option<f32>,
    /// Capture samples at full scale in the last half second, % (#241).
    #[serde(default)]
    pub audio_in_clip_pct: Option<f32>,
    /// Samples at full scale in the radio's Bluetooth audio, %, counted
    /// before wcr's RX gain (#243). `None` when not on Bluetooth audio.
    #[serde(default)]
    pub bt_rx_clip_pct: Option<f32>,
    /// The receive level in a word (`good`, `low`, `high`, `clipping`,
    /// `noisy`), empty when nothing measures it. See [`crate::levels`].
    #[serde(default)]
    pub audio_in_word: String,
    /// What to do about the receive level, in plain words.
    #[serde(default)]
    pub audio_in_hint: String,
    /// modem73's busy test: `sync`, `level`, or empty (no modem73).
    #[serde(default)]
    pub csma_mode: String,
    /// The level test's threshold, dBFS, when `csma_mode` is `level`.
    #[serde(default)]
    pub csma_threshold_db: Option<f32>,
    /// The RX gain wcr can set on this station, if any (#241).
    #[serde(default)]
    pub rx_gain: Option<RxGain>,
    /// Why there is no RX gain here, when `rx_gain` is `None`.
    #[serde(default)]
    pub rx_gain_note: String,
    /// Transmit level, dB (-40 to 0, -26 on Windows; #241, #243).
    #[serde(default)]
    pub tx_level_db: f32,
    /// Lowest TX level this build's modem73 takes, dB (#243).
    #[serde(default = "tx_level_min")]
    pub tx_level_min_db: f32,
}

/// An RX gain wcr can set: the sound card's mixer (`mixer`) or its own gain
/// on Bluetooth audio (`bluetooth`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RxGain {
    pub kind: String,
    pub db: f32,
    pub min_db: f32,
    pub max_db: f32,
    /// One step, dB: the RX slider snaps to it (#243). The Digirig's `Mic`
    /// moves 1.49 dB; Bluetooth gain 0.5 dB.
    #[serde(default = "half_db")]
    pub step_db: f32,
    /// The mixer control (`Mic`), empty for Bluetooth.
    #[serde(default)]
    pub control: String,
    /// The card's automatic gain, if it has one.
    #[serde(default)]
    pub agc: Option<bool>,
}

fn tx_level_min() -> f32 {
    crate::levels::TX_LEVEL_MIN_DB
}

fn half_db() -> f32 {
    0.5
}

impl RxGain {
    pub fn from_mixer(g: &crate::mixer::CaptureGain) -> Self {
        Self {
            kind: "mixer".into(),
            db: g.db,
            min_db: g.min_db,
            max_db: g.max_db,
            step_db: g.step_db,
            control: g.control.clone(),
            agc: g.agc,
        }
    }

    pub fn bluetooth(db: f32) -> Self {
        Self {
            kind: "bluetooth".into(),
            db,
            min_db: crate::levels::BT_RX_MIN_DB,
            max_db: crate::levels::BT_RX_MAX_DB,
            step_db: 0.5,
            control: String::new(),
            agc: None,
        }
    }

    fn control(&self) -> crate::levels::RxControl {
        let at_min = self.db <= self.min_db + 0.5;
        let at_max = self.db >= self.max_db - 0.5;
        if self.kind == "bluetooth" {
            crate::levels::RxControl::Bluetooth {
                at_min,
                at_max,
                boosted: self.db > 0.0,
            }
        } else {
            crate::levels::RxControl::Mixer { at_min, at_max }
        }
    }
}

fn default_version() -> String {
    crate::update::current_version().to_string()
}

fn default_activity_panel() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct GroupPrioBrief {
    pub channel: String,
    pub priority: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct HeardBrief {
    pub callsign: String,
    #[serde(default)]
    pub band: String,
    #[serde(default)]
    pub freq_khz: u32,
    #[serde(default)]
    pub medium: String,
    #[serde(default)]
    pub last_heard: u32,
    #[serde(default)]
    pub snr: Option<f32>,
    #[serde(default)]
    pub gateway: bool,
    #[serde(default)]
    pub channels: Vec<String>,
    #[serde(default)]
    pub welfare: String,
    /// The grid this station last sent over the air, if any.
    #[serde(default)]
    pub grid: String,
    /// The mode it runs, when it sent a grid (`radio`, `radio-plus`, …).
    #[serde(default)]
    pub mode: String,
}

impl HeardBrief {
    pub fn band_tag(&self) -> &str {
        if !self.band.is_empty() {
            &self.band
        } else if self.medium == "inet" || self.medium == "lan" || self.callsign.starts_with('~') {
            "inet"
        } else {
            "?"
        }
    }
}

impl StatusSnapshot {
    /// Whether a direct line to `peer` goes sealed (the padlock is closed).
    pub fn sealed_for(&self, peer: &str) -> bool {
        self.encrypt_accepted
            && self
                .encrypt_chats
                .get(&peer.to_ascii_uppercase())
                .copied()
                .unwrap_or(self.encrypt_default)
    }

    /// What the preset line says while a changed preset is not yet live
    /// (#365 rc4): "restarting modem…" while the station restarts modem73
    /// itself, "stop and start to apply" only when that restart failed.
    /// None when the preset shown is the preset running.
    pub fn preset_pending_note(&self) -> Option<String> {
        if !self.modem_down.is_empty() {
            return Some(format!("modem not running: {}", self.modem_down));
        }
        if !self.modem_restart_failed.is_empty() {
            return Some("modem restart failed: stop and start to apply".into());
        }
        let differs = !self.preset_running.is_empty() && self.preset_running != self.preset;
        (differs || self.modem_restart_pending).then(|| "restarting modem…".into())
    }

    /// The preset modem73 really runs: the one it was started (or last set)
    /// with, else the saved one when the station has not said.
    pub fn preset_live(&self) -> &str {
        if self.preset_running.is_empty() {
            &self.preset
        } else {
            &self.preset_running
        }
    }

    /// The preset for `/status`: the one really running, and while a change
    /// waits, the one it is moving to (#365 rc4).
    pub fn preset_status(&self) -> String {
        let live = self.preset_live();
        let to = &self.preset;
        match self.preset_pending_note() {
            None => live.to_string(),
            Some(note) if live == to || !self.modem_down.is_empty() => format!("{live} ({note})"),
            Some(_) if !self.modem_restart_failed.is_empty() => {
                format!("{live} (modem restart failed: stop and start to apply {to})")
            }
            Some(_) => format!("{live} (restarting modem for {to}…)"),
        }
    }

    /// One warning line for the app and the terminal UI, most urgent first:
    /// the modem is down, a station stopped answering, or many lines wait
    /// (QA #402). None when all is well.
    pub fn send_warning(&self) -> Option<String> {
        if !self.modem_down.is_empty() {
            return Some(format!(
                "Modem not running ({}). Lines wait in the queue and go once it is back.",
                self.modem_down
            ));
        }
        if !self.quiet_peers.is_empty() {
            return Some(format!(
                "{} not answering, retries paused until heard again.",
                self.quiet_peers.join(", ")
            ));
        }
        if self.queue_out >= QUEUE_OUT_WARN {
            return Some(format!(
                "{} lines waiting to go out. Check the other station is on the air.",
                self.queue_out
            ));
        }
        None
    }

    /// True when the radio's own KISS TNC does the modem work (no modem73).
    /// `tnc` alone does not say so: with Bluetooth audio it names the radio
    /// link while modem73 is the modem (QA #284).
    pub fn builtin_tnc(&self) -> bool {
        self.ptt.eq_ignore_ascii_case("tnc")
    }

    /// modem73 runs over the radio's Bluetooth audio (VR-N76 and friends).
    pub fn bt_audio(&self) -> bool {
        self.ptt.eq_ignore_ascii_case("bluetooth")
    }

    /// The presets the desktop picker offers on this link. A Bluetooth audio
    /// radio gets only the ones that survive it, plus `vhf-fast` on the
    /// experimental setting (QA #392).
    pub fn offered_presets(&self) -> Vec<crate::presets::Preset> {
        use crate::presets::Preset;
        Preset::all()
            .into_iter()
            .filter(|&p| {
                !self.bt_audio()
                    || crate::btaudio::preset_allowed(p)
                    || (p == Preset::VhfFast && self.bt_vhf_fast)
            })
            .collect()
    }

    /// The picker's name for preset `p`: `vhf-fast` over Bluetooth audio is
    /// tagged experimental (QA #392).
    pub fn preset_label(&self, p: crate::presets::Preset) -> String {
        if p == crate::presets::Preset::VhfFast && self.bt_audio() {
            format!("{} (experimental)", p.as_str())
        } else {
            p.as_str().to_string()
        }
    }

    /// The RX GAIN and TX LVL sliders apply: a radio station whose modem
    /// is modem73 (sound card or Bluetooth audio).
    pub fn shows_level_sliders(&self) -> bool {
        self.mode != Mode::Internet && !self.builtin_tnc() && !self.modem73.is_empty()
    }

    pub fn set_freq(&mut self, khz: u32, source: &str) {
        self.freq_khz = khz;
        self.band = crate::band::band_for_khz(khz).unwrap_or("").into();
        self.freq_source = if khz == 0 {
            "none".into()
        } else {
            source.into()
        };
        self.frequency = if khz == 0 {
            String::new()
        } else {
            format!("{} MHz", crate::band::fmt_mhz(khz))
        };
    }

    pub fn apply_modem_audio(&mut self, st: &crate::modem::control::ModemStatus) {
        let with_bt;
        let st = if self.bt_meters {
            let mut copy = st.clone();
            crate::btaudio::fill_levels(&mut copy);
            with_bt = copy;
            &with_bt
        } else {
            st
        };
        if !st.audio_connected {
            self.audio_in_db = crate::presets::AUDIO_FLOOR_DB;
            self.audio_out_db = crate::presets::AUDIO_FLOOR_DB;
            self.audio_db = crate::presets::AUDIO_FLOOR_DB;
            self.audio_label = "no audio".into();
            return;
        }
        if let Some(db) = st.audio_in_db {
            self.audio_in_db = db.max(crate::presets::AUDIO_FLOOR_DB);
        } else if cfg!(windows) && !st.channel_state.eq_ignore_ascii_case("rx") {
            // Older Windows modem73 builds report no live capture level
            // (wcr's own second capture glitched MFSK). Fall toward empty so
            // the last decode does not leave IN stuck. Since #364 modem73
            // reports `audio_in_db` from its own capture stream.
            self.audio_in_db = crate::presets::decay_audio_db(self.audio_in_db);
        }
        if let Some(db) = st.audio_out_db {
            self.audio_out_db = db;
        } else if st.ptt_on || st.channel_state.eq_ignore_ascii_case("tx") {
            self.audio_out_db = crate::presets::AUDIO_TX_NOMINAL_DB;
        } else if !cfg!(windows) {
            // Windows owns OUT via the WASAPI endpoint peak (no second stream).
            self.audio_out_db = crate::presets::decay_audio_db(self.audio_out_db);
        }
        self.audio_db = self.audio_in_db;
        // While we send, the input is our own transmission (or nothing):
        // the word, the hint, the clip % and the label keep the last idle
        // judgement (QA #243: they went empty, and the label judged our own
        // TX as "low").
        let sending = st.ptt_on || st.channel_state.eq_ignore_ascii_case("tx");
        if sending && !self.audio_in_word.is_empty() {
            return;
        }
        self.audio_in_peak_db = st.audio_in_peak_db;
        self.audio_in_clip_pct = match (st.audio_in_clip_pct, self.bt_rx_clip_pct) {
            // Bluetooth: clipping inside the radio is counted before wcr's
            // RX gain, so a lowered gain cannot hide it (#243).
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
        // The words need a live level: without one IN only moves on a
        // decode, so an idle station would always read "low".
        let live = st.audio_in_db.is_some() || self.local_in_meter;
        if !live {
            self.audio_in_word.clear();
            self.audio_in_hint.clear();
        } else if !sending {
            self.judge_input();
        }
        // Nothing measures the capture live (old modem73, and wcr's meter
        // could not open the card): say so instead of showing -80 dB as "low"
        // (#364: Windows read "low" while capture worked).
        self.audio_label = if !live {
            "—".into()
        } else {
            label_for(&self.audio_in_word, self.audio_in_db).into()
        };
    }

    /// Sets `audio_in_word` and `audio_in_hint` from the levels now.
    pub fn judge_input(&mut self) {
        let input = crate::levels::Input {
            rms_db: self.audio_in_db,
            peak_db: self.audio_in_peak_db,
            clip_pct: self.audio_in_clip_pct,
        };
        let busy = crate::levels::Busy {
            level_threshold_db: if self.csma_mode == "level" {
                self.csma_threshold_db
            } else {
                None
            },
        };
        let control = self
            .rx_gain
            .as_ref()
            .map(|g| g.control())
            .unwrap_or_default();
        let (word, hint) = crate::levels::judge(input, busy, control);
        self.audio_in_word = word.as_str().into();
        self.audio_in_hint = hint;
    }

    pub fn prio_for_channel(&self, channel: &str) -> &str {
        let key = channel.trim_start_matches('#').to_ascii_lowercase();
        self.group_prios
            .iter()
            .find(|g| g.channel.trim_start_matches('#').eq_ignore_ascii_case(&key))
            .map(|g| g.priority.as_str())
            .unwrap_or("routine")
    }

    pub fn set_hold_due(&mut self, due: u32, kind: &str, now: u32) {
        if due == 0 {
            self.hold_due = 0;
            self.hold_span = 0;
            self.hold_kind.clear();
            return;
        }
        if self.hold_due != due {
            self.hold_span = due.saturating_sub(now).max(1);
            self.hold_due = due;
            self.hold_kind = kind.to_string();
        }
    }

    pub fn has_live_countdown(&self) -> bool {
        self.beacon_due > 0 || self.hold_due > 0
    }

    pub fn beacon_lane(&self, now: f64) -> DueLane {
        match self.beacon_note.as_str() {
            "vox" => DueLane::idle("off · vox"),
            "off" => DueLane::idle("off"),
            _ if self.beacon_due == 0 => DueLane::idle("—"),
            "pending" => DueLane::live("pending".into(), 0.0),
            "exchange" => DueLane::live("after exchange".into(), 0.0),
            "busy" => DueLane::live(
                format!("busy {}", countdown_label(self.beacon_due, now)),
                remaining_frac(self.beacon_due, self.beacon_span, now),
            ),
            _ => DueLane::live(
                countdown_label(self.beacon_due, now),
                remaining_frac(self.beacon_due, self.beacon_span, now),
            ),
        }
    }

    pub fn hold_lane(&self, now: f64) -> DueLane {
        if self.hold_due == 0 {
            return DueLane::idle("—");
        }
        let kind = if self.hold_kind.is_empty() {
            "hold"
        } else {
            self.hold_kind.as_str()
        };
        DueLane::live(
            format!("{kind} {}", countdown_label(self.hold_due, now)),
            remaining_frac(self.hold_due, self.hold_span, now),
        )
    }

    /// The beacon lane in plain words for the desktop inspector: what the
    /// countdown is to, and the clock (empty when nothing is counting).
    pub fn beacon_words(&self, now: f64) -> (&'static str, String) {
        match self.beacon_note.as_str() {
            "vox" => ("Beacon off on VOX", String::new()),
            "off" => ("Beacon off", String::new()),
            _ if self.beacon_due == 0 => ("No beacon due", String::new()),
            "pending" => ("Beacon due now", String::new()),
            "exchange" => ("Beacon after this exchange", String::new()),
            "busy" => (
                "Beacon waits, channel busy",
                countdown_label(self.beacon_due, now),
            ),
            _ => ("Next beacon in", countdown_label(self.beacon_due, now)),
        }
    }

    /// The hold lane in plain words for the desktop inspector.
    pub fn hold_words(&self, now: f64) -> (&'static str, String) {
        if self.hold_due == 0 {
            return ("No relay or retry waiting", String::new());
        }
        let title = match self.hold_kind.as_str() {
            "relay" => "Relay starts in",
            "retry" => "Retry in",
            _ => "Hold ends in",
        };
        (title, countdown_label(self.hold_due, now))
    }
}

/// One countdown row (beacon or hold) for GUI / TUI.
#[derive(Debug, Clone, PartialEq)]
pub struct DueLane {
    pub label: String,
    pub frac: f32,
    pub live: bool,
}

impl DueLane {
    fn idle(label: &str) -> Self {
        Self {
            label: label.into(),
            frac: 0.0,
            live: false,
        }
    }

    fn live(label: String, frac: f32) -> Self {
        Self {
            label,
            frac,
            live: true,
        }
    }
}

pub fn unix_now_f64() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

pub fn remaining_secs_f(due: u32, now: f64) -> f64 {
    if due == 0 {
        0.0
    } else {
        (due as f64 - now).max(0.0)
    }
}

pub fn remaining_frac(due: u32, span: u32, now: f64) -> f32 {
    if due == 0 || span == 0 {
        return 0.0;
    }
    (remaining_secs_f(due, now) / span as f64).clamp(0.0, 1.0) as f32
}

pub fn fmt_mmss(secs: u32) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

pub fn countdown_label(due: u32, now: f64) -> String {
    let rem = remaining_secs_f(due, now);
    if rem < 0.5 {
        "now".into()
    } else {
        fmt_mmss(rem.ceil() as u32)
    }
}

impl Default for StatusSnapshot {
    fn default() -> Self {
        Self {
            callsign: String::new(),
            grid: String::new(),
            gps: String::new(),
            mode: Mode::InternetRadio,
            channel: "idle".into(),
            ptt: "none".into(),
            ptt_on: false,
            preset: "vhf-fm".into(),
            preset_running: String::new(),
            modem_restart_pending: false,
            modem_restart_failed: String::new(),
            modem_down: String::new(),
            quiet_peers: Vec::new(),
            bt_rx_stalls: 0,
            radio_starts: 0,
            frequency: String::new(),
            snr: 0.0,
            snr_ts: 0,
            ber: 0.0,
            audio_label: "—".into(),
            audio_db: crate::presets::AUDIO_FLOOR_DB,
            audio_in_db: crate::presets::AUDIO_FLOOR_DB,
            audio_out_db: crate::presets::AUDIO_FLOOR_DB,
            local_in_meter: false,
            bt_meters: false,
            queue_out: 0,
            queue_hold: 0,
            hub_ok: false,
            hub_banner: String::new(),
            mail_gateway: String::new(),
            lan_peers: 0,
            update_available: None,
            clock_warn: false,
            tx_rung: String::new(),
            retries: 0,
            occupancy_pct: 0,
            queue_air: 0,
            mail_lease: false,
            deferred: false,
            tnc: String::new(),
            tnc_ok: false,
            bt_rx_bytes: 0,
            bt_rx_frames: BtRxFrames::default(),
            sbc_decode_errors: 0,
            modem73: String::new(),
            freq_khz: 0,
            band: String::new(),
            freq_source: "none".into(),
            heard: Vec::new(),
            group_prios: Vec::new(),
            activity_panel: true,
            show_snr: true,
            version: default_version(),
            beacon_due: 0,
            beacon_span: 0,
            beacon_note: String::new(),
            hold_due: 0,
            hold_span: 0,
            hold_kind: String::new(),
            tower: false,
            gateway_mode: String::new(),
            file_send: String::new(),
            duty: String::new(),
            bt_vhf_fast: false,
            encrypt_accepted: false,
            encrypt_default: false,
            encrypt_chats: std::collections::BTreeMap::new(),
            encrypt_swaps: std::collections::BTreeMap::new(),
            relayed: 0,
            relayed_unique: 0,
            pid: std::process::id(),
            audio_in_peak_db: None,
            audio_in_clip_pct: None,
            bt_rx_clip_pct: None,
            audio_in_word: String::new(),
            audio_in_hint: String::new(),
            csma_mode: String::new(),
            csma_threshold_db: None,
            rx_gain: None,
            rx_gain_note: String::new(),
            tx_level_db: 0.0,
            tx_level_min_db: crate::levels::TX_LEVEL_MIN_DB,
        }
    }
}

/// `group_prios` as shown on `/radio status`: `#net=routine,#ops=emergency`.
pub fn group_prio_summary(prios: &[GroupPrioBrief]) -> String {
    if prios.is_empty() {
        return "—".into();
    }
    prios
        .iter()
        .map(|g| format!("{}={}", g.channel.trim_start_matches('#'), g.priority))
        .collect::<Vec<_>>()
        .join(",")
}

/// Bluetooth audio messages received from the radio, by frame type (QA #237):
/// 0x00 / 0x03 are received audio, 0x01 end of audio, 0x02 ack, 0x09 the
/// radio's echo of our own transmit.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BtRxFrames {
    #[serde(rename = "0x00")]
    pub t00: u64,
    #[serde(rename = "0x01")]
    pub t01: u64,
    #[serde(rename = "0x02")]
    pub t02: u64,
    #[serde(rename = "0x03")]
    pub t03: u64,
    #[serde(rename = "0x09")]
    pub t09: u64,
    pub other: u64,
}

impl BtRxFrames {
    pub fn count(&mut self, kind: u8) {
        match kind {
            0x00 => self.t00 += 1,
            0x01 => self.t01 += 1,
            0x02 => self.t02 += 1,
            0x03 => self.t03 += 1,
            0x09 => self.t09 += 1,
            _ => self.other += 1,
        }
    }

    pub fn total(&self) -> u64 {
        self.t00 + self.t01 + self.t02 + self.t03 + self.t09 + self.other
    }
}

/// The short receive label older clients read (`audio_label`), from the
/// same judgement as `audio_in_word` so the two never disagree (#243):
/// good, low, or hot (high, clipping, noisy). With no word (no live level,
/// Windows) it falls back to the level alone.
pub fn label_for(word: &str, level_db: f32) -> &'static str {
    match word {
        "good" => "good",
        "low" => "low",
        "high" | "clipping" | "noisy" => "hot",
        _ => crate::presets::audio_level_label(level_db),
    }
}

/// `queue_out` at which the app warns (a soft cap: nothing is dropped).
pub const QUEUE_OUT_WARN: u64 = 10;

pub type SharedStatus = Mutex<StatusSnapshot>;

pub fn new_shared() -> Arc<SharedStatus> {
    Arc::new(Mutex::new(StatusSnapshot::default()))
}

pub async fn serve(bind: String, snap: Arc<SharedStatus>) {
    match tokio::net::TcpListener::bind(&bind).await {
        Ok(listener) => {
            tracing::info!("status HTTP on {bind}");
            serve_listener(listener, snap).await;
        }
        Err(e) => tracing::warn!("status HTTP {bind}: {e}"),
    }
}

pub async fn serve_listener(listener: tokio::net::TcpListener, snap: Arc<SharedStatus>) {
    serve_listener_with(listener, snap, axum::Router::new()).await;
}

pub async fn serve_listener_with(
    listener: tokio::net::TcpListener,
    snap: Arc<SharedStatus>,
    extra: axum::Router,
) {
    use axum::{middleware, routing::get, Json, Router};
    let app = Router::new()
        .route(
            "/status",
            get({
                let snap = snap.clone();
                move || {
                    let snap = snap.clone();
                    async move { Json(snap.lock().clone()) }
                }
            }),
        )
        .merge(extra)
        .layer(middleware::from_fn(
            crate::http_local::require_loopback_host,
        ));
    let _ = axum::serve(listener, app).await;
}

/// `/status` SNR: the last decoded frame's, with how long ago it was heard,
/// so a value that has not moved for minutes reads as old, not live.
pub fn snr_with_age(snr: f32, at: u64, now: u64) -> String {
    if at == 0 {
        return "—".into();
    }
    let ago = now.saturating_sub(at);
    let when = if ago < 60 {
        format!("{ago} s ago")
    } else if ago < 3600 {
        format!("{} min ago", ago / 60)
    } else {
        format!("{} h ago", ago / 3600)
    };
    format!("{snr:.1} ({when})")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modem::control::ModemStatus;

    /// QA #365 rc11: /status said 12.019596 for 25 min; it is the last
    /// decode's SNR, and now says how old it is.
    /// QA #402: with modem73 gone, /status said `preset_running: "vhf-fm"`
    /// and nothing about the modem while `queue_out` grew.
    #[test]
    fn a_stopped_modem_is_said_before_anything_else() {
        let mut s = StatusSnapshot {
            preset: "vhf-fm".into(),
            preset_running: "vhf-fm".into(),
            ..StatusSnapshot::default()
        };
        assert_eq!(s.send_warning(), None);
        assert_eq!(s.preset_status(), "vhf-fm");
        s.queue_out = QUEUE_OUT_WARN;
        assert!(s.send_warning().unwrap().starts_with("10 lines waiting"));
        s.quiet_peers = vec!["M7TJF".into()];
        assert_eq!(
            s.send_warning().unwrap(),
            "M7TJF not answering, retries paused until heard again."
        );
        s.modem_down = "modem73 exited".into();
        s.preset_running.clear();
        assert!(s
            .send_warning()
            .unwrap()
            .starts_with("Modem not running (modem73 exited)"));
        assert_eq!(
            s.preset_status(),
            "vhf-fm (modem not running: modem73 exited)"
        );
    }

    #[test]
    fn snr_says_how_old_it_is() {
        assert_eq!(snr_with_age(12.02, 0, 1000), "—");
        assert_eq!(snr_with_age(12.02, 990, 1000), "12.0 (10 s ago)");
        assert_eq!(snr_with_age(-3.0, 1000, 2500), "-3.0 (25 min ago)");
        assert_eq!(snr_with_age(5.0, 1000, 9000), "5.0 (2 h ago)");
    }
    use crate::presets::{AUDIO_FLOOR_DB, AUDIO_TX_NOMINAL_DB};

    /// QA #284: the Mac's live /status in VR-N76 Bluetooth audio mode. `tnc`
    /// names the Bluetooth link, but modem73 is the modem, so the sliders show.
    #[test]
    fn desktop_picker_offers_vhf_fast_over_bluetooth_only_when_set() {
        use crate::presets::Preset;
        let mut s = StatusSnapshot {
            ptt: "bluetooth".into(),
            tnc: "VR-N76 linked".into(),
            ..StatusSnapshot::default()
        };
        assert!(s.bt_audio() && !s.builtin_tnc());
        assert!(!s.offered_presets().contains(&Preset::VhfFast));
        assert!(!s.offered_presets().contains(&Preset::HfGood));
        s.bt_vhf_fast = true;
        assert!(s.offered_presets().contains(&Preset::VhfFast));
        assert!(!s.offered_presets().contains(&Preset::HfGood));
        assert_eq!(s.preset_label(Preset::VhfFast), "vhf-fast (experimental)");
        // A cabled radio lists every preset, untagged, as before.
        s.ptt = "digirig".into();
        assert_eq!(s.offered_presets(), Preset::all());
        assert_eq!(s.preset_label(Preset::VhfFast), "vhf-fast");
    }

    #[test]
    fn bluetooth_audio_shows_the_level_sliders() {
        let mut v = serde_json::to_value(StatusSnapshot::default()).unwrap();
        let live: serde_json::Value = serde_json::from_str(
            r#"{"mode":"internet-radio","ptt":"bluetooth","tnc":"VR-N76 linked","tnc_ok":true,
                "modem73":"2.4.8-wcr","tx_level_db":0.0,"audio_label":"hot",
                "rx_gain":{"kind":"bluetooth","db":0.0,"min_db":-30.0,"max_db":12.0}}"#,
        )
        .unwrap();
        for (k, x) in live.as_object().unwrap() {
            v[k] = x.clone();
        }
        let s: StatusSnapshot = serde_json::from_value(v).unwrap();
        assert!(!s.builtin_tnc());
        assert!(s.shows_level_sliders());
        // The radio's own KISS TNC: no modem73, no sliders.
        let tnc = StatusSnapshot {
            mode: Mode::InternetRadio,
            ptt: "tnc".into(),
            tnc: "VR-N76 linked".into(),
            modem73: "2.4.8".into(),
            ..StatusSnapshot::default()
        };
        assert!(tnc.builtin_tnc());
        assert!(!tnc.shows_level_sliders());
        // A Digirig sound card station.
        let digirig = StatusSnapshot {
            mode: Mode::InternetRadio,
            ptt: "digirig".into(),
            modem73: "2.4.8".into(),
            ..StatusSnapshot::default()
        };
        assert!(digirig.shows_level_sliders());
        let internet = StatusSnapshot {
            mode: Mode::Internet,
            ..digirig.clone()
        };
        assert!(!internet.shows_level_sliders());
    }

    #[test]
    fn modem_audio_ptt_fills_out() {
        let mut s = StatusSnapshot::default();
        s.audio_label = "good".into();
        let st = ModemStatus {
            audio_connected: true,
            ptt_on: true,
            audio_in_db: Some(-16.0),
            ..Default::default()
        };
        s.apply_modem_audio(&st);
        assert_eq!(s.audio_in_db, -16.0);
        assert_eq!(s.audio_out_db, AUDIO_TX_NOMINAL_DB);
        assert_eq!(s.audio_label, "good");
    }

    /// QA #241: the Pi's -1.5 dBFS of squelch-0 hiss with a quarter of the
    /// samples at full scale reads "clipping", with a hint naming the knob.
    #[test]
    fn the_input_is_judged_from_the_live_level() {
        let mut s = StatusSnapshot {
            csma_mode: "sync".into(),
            rx_gain: Some(RxGain {
                kind: "mixer".into(),
                db: 17.9,
                min_db: 0.0,
                max_db: 23.81,
                step_db: 1.49,
                control: "Mic".into(),
                agc: Some(false),
            }),
            ..StatusSnapshot::default()
        };
        let st = ModemStatus {
            audio_connected: true,
            audio_in_db: Some(-1.5),
            audio_in_peak_db: Some(0.0),
            audio_in_clip_pct: Some(26.0),
            ..Default::default()
        };
        s.apply_modem_audio(&st);
        assert_eq!(s.audio_in_word, "clipping");
        assert!(
            s.audio_in_hint.contains("Lower RX gain"),
            "{}",
            s.audio_in_hint
        );
        assert_eq!(s.audio_in_clip_pct, Some(26.0));
        // While we send, the input is our own audio: the idle word stays.
        let tx = ModemStatus {
            audio_connected: true,
            ptt_on: true,
            audio_in_db: Some(-30.0),
            ..Default::default()
        };
        assert_eq!(s.audio_label, "hot");
        s.apply_modem_audio(&tx);
        assert_eq!(s.audio_in_word, "clipping");
        // QA #243: one source of truth, kept while we send.
        assert_eq!(s.audio_label, "hot");
        assert!(!s.audio_in_hint.is_empty());
        // modem73 may stop reporting the level while it sends: still kept.
        let tx_blind = ModemStatus {
            audio_connected: true,
            ptt_on: true,
            ..Default::default()
        };
        s.apply_modem_audio(&tx_blind);
        assert_eq!(s.audio_in_word, "clipping");
        assert_eq!(s.audio_label, "hot");
        // No live level (Windows' modem73): no word, rather than "low"
        // between decodes.
        let mut w = StatusSnapshot::default();
        w.apply_modem_audio(&ModemStatus {
            audio_connected: true,
            ..Default::default()
        });
        assert_eq!(w.audio_in_word, "");
    }

    #[test]
    fn group_prios_summary_and_relay_counter() {
        assert_eq!(group_prio_summary(&[]), "—");
        let rows = vec![
            GroupPrioBrief {
                channel: "#net".into(),
                priority: "routine".into(),
            },
            GroupPrioBrief {
                channel: "#ops".into(),
                priority: "emergency".into(),
            },
        ];
        assert_eq!(group_prio_summary(&rows), "net=routine,ops=emergency");
        let mut s = StatusSnapshot::default();
        assert_eq!(s.relayed, 0);
        assert_eq!(s.relayed_unique, 0);
        s.relayed = s.relayed.saturating_add(1);
        s.relayed_unique = s.relayed_unique.saturating_add(1);
        assert_eq!(s.relayed, 1);
        assert_eq!(s.relayed_unique, 1);
    }

    #[test]
    fn missing_sound_card_clears_meters() {
        let mut s = StatusSnapshot::default();
        s.audio_label = "good".into();
        s.audio_in_db = -12.0;
        let st = ModemStatus {
            audio_connected: false,
            ..Default::default()
        };
        s.apply_modem_audio(&st);
        assert_eq!(s.audio_label, "no audio");
        assert_eq!(s.audio_in_db, AUDIO_FLOOR_DB);
        assert_eq!(s.audio_out_db, AUDIO_FLOOR_DB);
    }

    #[test]
    fn modem73_negative_rx_count_still_fills_out() {
        let mut s = StatusSnapshot::default();
        let st = ModemStatus::from_json(serde_json::json!({
            "channel_state": "tx",
            "ptt_on": true,
            "rx_frame_count": -1,
            "audio_connected": true
        }));
        s.apply_modem_audio(&st);
        assert_eq!(s.audio_out_db, AUDIO_TX_NOMINAL_DB);
        assert_ne!(s.audio_label, "no audio");
    }

    #[test]
    fn reconnect_clears_no_modem_latch() {
        let mut s = StatusSnapshot::default();
        s.audio_label = "no modem".into();
        let st = ModemStatus {
            audio_connected: true,
            ptt_on: true,
            ..Default::default()
        };
        s.apply_modem_audio(&st);
        assert_eq!(s.audio_out_db, AUDIO_TX_NOMINAL_DB);
        assert_ne!(s.audio_label, "no modem");
    }

    #[test]
    fn tx_channel_fills_out_without_ptt_flag() {
        let mut s = StatusSnapshot::default();
        s.apply_modem_audio(&ModemStatus {
            audio_connected: true,
            channel_state: "tx".into(),
            ..Default::default()
        });
        assert_eq!(s.audio_out_db, AUDIO_TX_NOMINAL_DB);
    }

    #[test]
    fn last_rx_in_decays_when_modem_has_no_live_level() {
        let mut s = StatusSnapshot::default();
        s.audio_in_db = -12.0;
        s.audio_label = "low".into();
        s.apply_modem_audio(&ModemStatus {
            audio_connected: true,
            channel_state: "idle".into(),
            audio_in_db: None,
            ..Default::default()
        });
        if cfg!(windows) {
            assert!(s.audio_in_db < -12.0, "{}", s.audio_in_db);
            assert!(s.audio_in_db >= AUDIO_FLOOR_DB);
        } else {
            assert_eq!(s.audio_in_db, -12.0);
        }
    }

    #[test]
    fn unmeasured_capture_is_not_called_low() {
        let mut s = StatusSnapshot::default();
        let idle = ModemStatus {
            audio_connected: true,
            channel_state: "idle".into(),
            ..Default::default()
        };
        s.apply_modem_audio(&idle);
        // Windows too (#364): it read "low" while capture worked.
        assert_eq!(s.audio_label, "—");
        // modem73 reports the live level: a real label again.
        s.apply_modem_audio(&ModemStatus {
            audio_in_db: Some(-20.0),
            ..idle.clone()
        });
        assert_eq!(s.audio_label, "good");
        s.apply_modem_audio(&ModemStatus {
            audio_in_db: Some(-100.0),
            ..idle
        });
        assert_eq!(s.audio_in_db, AUDIO_FLOOR_DB);
        assert_eq!(s.audio_label, "low");
    }

    #[test]
    fn in_holds_during_rx_without_modem_level() {
        let mut s = StatusSnapshot::default();
        s.audio_in_db = -12.0;
        s.apply_modem_audio(&ModemStatus {
            audio_connected: true,
            channel_state: "rx".into(),
            audio_in_db: None,
            ..Default::default()
        });
        assert_eq!(s.audio_in_db, -12.0);
    }

    #[test]
    fn the_inspector_says_the_countdowns_in_plain_words() {
        let mut s = StatusSnapshot::default();
        assert_eq!(s.beacon_words(0.0), ("No beacon due", String::new()));
        assert_eq!(
            s.hold_words(0.0),
            ("No relay or retry waiting", String::new())
        );
        s.beacon_note = "vox".into();
        assert_eq!(s.beacon_words(0.0).0, "Beacon off on VOX");
        s.beacon_note.clear();
        s.beacon_due = 200;
        s.beacon_span = 60;
        assert_eq!(s.beacon_words(180.0), ("Next beacon in", "0:20".into()));
        s.beacon_note = "busy".into();
        assert_eq!(
            s.beacon_words(170.0),
            ("Beacon waits, channel busy", "0:30".into())
        );
        s.set_hold_due(250, "relay", 200);
        assert_eq!(s.hold_words(226.0), ("Relay starts in", "0:24".into()));
        s.set_hold_due(260, "retry", 200);
        assert_eq!(s.hold_words(230.0), ("Retry in", "0:30".into()));
    }

    #[test]
    fn countdown_math_is_exact() {
        assert_eq!(fmt_mmss(0), "0:00");
        assert_eq!(fmt_mmss(75), "1:15");
        assert_eq!(countdown_label(100, 100.0), "now");
        assert_eq!(countdown_label(145, 100.2), "0:45");
        assert!((remaining_frac(160, 60, 130.0) - 0.5).abs() < f32::EPSILON);
        assert_eq!(remaining_frac(0, 60, 130.0), 0.0);
        let mut s = StatusSnapshot::default();
        s.beacon_note = "vox".into();
        assert_eq!(s.beacon_lane(0.0).label, "off · vox");
        s.beacon_note.clear();
        s.beacon_due = 200;
        s.beacon_span = 60;
        let lane = s.beacon_lane(170.0);
        assert!(lane.live);
        assert_eq!(lane.label, "0:30");
        s.beacon_note = "busy".into();
        assert_eq!(s.beacon_lane(170.0).label, "busy 0:30");
        s.beacon_note = "exchange".into();
        assert_eq!(s.beacon_lane(210.0).label, "after exchange");
        s.beacon_note = "pending".into();
        assert_eq!(s.beacon_lane(215.0).label, "pending");
        s.beacon_note.clear();
        s.set_hold_due(250, "relay", 200);
        assert_eq!(s.hold_span, 50);
        s.set_hold_due(250, "relay", 220);
        assert_eq!(s.hold_span, 50);
        assert_eq!(s.hold_lane(230.0).label, "relay 0:20");
        s.set_hold_due(0, "", 0);
        s.beacon_due = 0;
        assert!(!s.has_live_countdown());
    }

    #[test]
    fn expired_retry_hold_stays_now_until_the_due_changes() {
        let mut s = StatusSnapshot::default();
        s.set_hold_due(100, "retry", 33);
        assert_eq!(s.hold_lane(100.0).label, "retry now");
        // The ARQ loop used to skip without bump_retry, so the same due
        // was painted again and the countdown never restarted.
        s.set_hold_due(100, "retry", 160);
        assert_eq!(s.hold_due, 100);
        assert_eq!(s.hold_span, 67);
        assert_eq!(s.hold_lane(160.0).label, "retry now");
        s.set_hold_due(227, "retry", 160);
        assert_eq!(s.hold_lane(160.0).label, "retry 1:07");
    }

    #[test]
    fn status_reports_the_preset_really_running() {
        let mut s = StatusSnapshot {
            preset: "vhf-fm".into(),
            preset_running: "vhf-fm".into(),
            ..Default::default()
        };
        assert_eq!(s.preset_status(), "vhf-fm");
        assert_eq!(s.preset_pending_note(), None);
        s.preset_running.clear();
        assert_eq!(s.preset_status(), "vhf-fm", "unknown modem: the saved one");
        s.preset_running = "vox-safe".into();
        s.modem_restart_pending = true;
        assert_eq!(s.preset_live(), "vox-safe");
        assert_eq!(s.preset_status(), "vox-safe (restarting modem for vhf-fm…)");
        // Stopped for the restart: nothing running yet, still restarting.
        s.preset_running.clear();
        assert_eq!(s.preset_status(), "vhf-fm (restarting modem…)");
        // Restarted: what is shown is what runs, no note.
        s.preset_running = "vhf-fm".into();
        s.modem_restart_pending = false;
        assert_eq!(s.preset_status(), "vhf-fm");
        // Only a failed restart asks for a stop and start.
        s.preset_running = "vox-safe".into();
        s.modem_restart_failed = "port in use".into();
        assert!(s
            .preset_pending_note()
            .unwrap()
            .contains("stop and start to apply"));
    }
}
