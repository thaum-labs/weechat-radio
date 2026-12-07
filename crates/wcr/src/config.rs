//! SPDX-License-Identifier: Apache-2.0
//! Node configuration (`wcr.toml`).

use crate::error::{Error, Result};
use crate::modes::Mode;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const PUBLIC_HUB: &str = "wss://hub.weechatradio.com/ws";
pub const PUBLIC_TELEMETRY: &str = "https://hub.weechatradio.com/api/v1/report";
/// Live map (site homepage is separate at weechatradio.com).
pub const PUBLIC_MAP: &str = "https://weechatradio.com/map.html";

static ACTIVE_PATH: parking_lot::Mutex<Option<PathBuf>> = parking_lot::Mutex::new(None);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub callsign: String,
    pub grid: String,
    pub mode: Mode,
    pub irc: IrcConfig,
    pub modem: ModemConfig,
    pub hub: HubConfig,
    pub telemetry: TelemetryConfig,
    pub gateway: GatewayConfig,
    pub store: StoreConfig,
    pub group: GroupConfig,
    pub lan: LanConfig,
    pub ui: UiConfig,
    pub status: StatusConfig,
    pub relay: RelayConfig,
    pub rig: RigConfig,
    pub rf: RfConfig,
    pub tnc: TncConfig,
    pub mail: MailConfig,
    pub gps: GpsConfig,
    pub web: WebConfig,
    pub encryption: EncryptionConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            callsign: String::new(),
            grid: String::new(),
            mode: Mode::InternetRadio,
            irc: IrcConfig::default(),
            modem: ModemConfig::default(),
            hub: HubConfig::default(),
            telemetry: TelemetryConfig::default(),
            gateway: GatewayConfig::default(),
            store: StoreConfig::default(),
            group: GroupConfig::default(),
            lan: LanConfig::default(),
            ui: UiConfig::default(),
            status: StatusConfig::default(),
            relay: RelayConfig::default(),
            rig: RigConfig::default(),
            rf: RfConfig::default(),
            tnc: TncConfig::default(),
            mail: MailConfig::default(),
            gps: GpsConfig::default(),
            web: WebConfig::default(),
            encryption: EncryptionConfig::default(),
        }
    }
}

/// `wcr web`: the station's web page for other devices on the LAN (a
/// Raspberry Pi gateway, for example). HTTPS only, behind a password.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct WebConfig {
    pub bind: String,
    /// Argon2 hash of the password. Empty: `wcr web` refuses to start.
    /// Set with `wcr web password`.
    pub password_hash: String,
    /// Answer browsers outside the LAN too. Off unless set on purpose.
    pub allow_public: bool,
    /// PEM certificate and key. Empty: a self-signed pair in the data folder.
    pub cert: String,
    pub key: String,
    /// On a laptop: the gateway page `wcr webui` opened last (`IP:port`),
    /// checked first next time. Empty: search the LAN.
    pub gateway: String,
    /// The desktop app also runs this web page beside its station, so
    /// phones can use the station in a browser (setup's "Web page").
    pub run_with_app: bool,
}

impl Default for WebConfig {
    fn default() -> Self {
        Self {
            bind: "0.0.0.0:8443".into(),
            password_hash: String::new(),
            allow_public: false,
            cert: String::new(),
            key: String::new(),
            gateway: String::new(),
            run_with_app: false,
        }
    }
}

/// USB GPS receiver for a moving station. An empty port means no GPS: the
/// grid typed in setup is used.
/// Sealed (encrypted) direct chats and email. Off unless the user switches
/// it on, and only after they accept the warning that most amateur
/// licences forbid it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct EncryptionConfig {
    /// New direct chats and new email start with the padlock closed.
    pub default_on: bool,
    /// The user accepted the legal warning. Nothing seals until this is set.
    pub warning_accepted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GpsConfig {
    /// Serial port of the receiver, e.g. `COM5` or `/dev/tty.usbmodem1101`.
    pub port: String,
    /// Most USB receivers send at 9600; older ones at 4800.
    pub baud: u32,
}

impl Default for GpsConfig {
    fn default() -> Self {
        Self {
            port: String::new(),
            baud: 9600,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct IrcConfig {
    pub bind: String,
}

impl Default for IrcConfig {
    fn default() -> Self {
        Self {
            bind: "127.0.0.1:6667".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ModemConfig {
    /// modem73 (sound-card modem) | bluetooth (radio with built-in KISS TNC) | serial (KISS TNC on a port)
    pub backend: String,
    pub host: String,
    pub kiss_port: u16,
    pub control_port: u16,
    pub manage: bool,
    pub binary: String,
    /// vox | digirig | cm108 | rigctl | hamlib | bluetooth | tnc | none
    /// (`bluetooth`: modem73 audio and PTT over the radio's Bluetooth audio
    /// channel, see `crate::btaudio`).
    pub ptt: String,
    /// Supported radio picked in setup, by its setup name; empty for the
    /// "Other" setups.
    pub radio: String,
    pub preset: String,
    pub com_port: String,
    pub com_line: String,
    pub vox_lead_ms: u32,
    pub vox_tail_ms: u32,
    pub cm108_gpio: u8,
    pub rigctl: String,
    /// `ptt = "hamlib"`: modem73 talks CAT to the radio itself (no rigctld).
    /// Hamlib model number (`rigctl -l`), e.g. 3087 for the Xiegu X6100.
    pub hamlib_model: u32,
    /// CAT serial port (`COM5`, `/dev/ttyUSB0`).
    pub hamlib_device: String,
    /// CAT baud rate; 0 = the radio's Hamlib default.
    pub hamlib_baud: u32,
    /// Optional capture device name for modem73 (empty = system default).
    pub audio_input: String,
    /// Optional playback device name for modem73 (empty = system default).
    pub audio_output: String,
    /// How modem73 tells a busy channel before it sends (#239):
    /// `auto` (default), `level` or `sync`. See [`ModemConfig::csma_mode`].
    pub csma_mode: String,
    /// Sound card capture gain in dB (#241), set on the card's mixer at every
    /// start (Linux: a Digirig or other CM108 card). Unset = the mixer is
    /// left as it is. Setting it also turns the card's automatic gain off.
    pub rx_gain_db: Option<f32>,
    /// Transmit level in dB, -40 to 0 (-26 on Windows; #241, #243): modem73's `tx_drive`. Only
    /// turns down: modem73's audio already peaks at full scale. Set the
    /// radio's own mic gain for more deviation.
    pub tx_level_db: f32,
    /// Experimental (QA #392): offer `vhf-fast` on a Bluetooth audio radio
    /// (VR-N76 and friends). Off by default. Untested over the air: the
    /// radio's SBC audio may break QAM16, and the modem then falls back to
    /// slower modes. `hf-good` stays refused either way.
    pub experimental_bt_vhf_fast: bool,
}

impl Default for ModemConfig {
    fn default() -> Self {
        Self {
            backend: "modem73".into(),
            host: "127.0.0.1".into(),
            kiss_port: 8001,
            control_port: 8073,
            manage: true,
            binary: "modem73".into(),
            ptt: "none".into(),
            radio: String::new(),
            preset: "vhf-fm".into(),
            com_port: String::new(),
            com_line: "rts".into(),
            vox_lead_ms: 900,
            vox_tail_ms: 300,
            cm108_gpio: 3,
            rigctl: "127.0.0.1:4532".into(),
            hamlib_model: 0,
            hamlib_device: String::new(),
            hamlib_baud: 0,
            audio_input: String::new(),
            audio_output: String::new(),
            csma_mode: "auto".into(),
            rx_gain_db: None,
            tx_level_db: 0.0,
            experimental_bt_vhf_fast: false,
        }
    }
}

/// modem73's busy test before it sends (`[modem] csma_mode`, #239).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CsmaMode {
    /// Audio louder than the threshold is busy (modem73's own default).
    Level,
    /// Only another station's modem signal is busy (modem73's DCD: OFDM or
    /// ROBUST sync, or a lead tone). Open-squelch hiss is not.
    Sync,
}

/// `on` / `off` from a page or command (QA #392).
pub fn parse_on_off(value: &str) -> std::result::Result<bool, String> {
    match value.trim().to_ascii_lowercase().as_str() {
        "on" | "yes" | "true" => Ok(true),
        "off" | "no" | "false" => Ok(false),
        _ => Err(format!("{value} is not on or off")),
    }
}

impl ModemConfig {
    /// The radio has its own TNC (VR-N76, UV-PRO, GA-5WB, Mobilinkd…): no modem73.
    pub fn uses_tnc(&self) -> bool {
        matches!(
            self.backend.trim().to_ascii_lowercase().as_str(),
            "bluetooth" | "bt" | "serial" | "tnc"
        )
    }

    pub fn is_bluetooth(&self) -> bool {
        matches!(
            self.backend.trim().to_ascii_lowercase().as_str(),
            "bluetooth" | "bt"
        )
    }

    /// VOX keys the radio (or speakers) for every RF burst, including beacons.
    pub fn is_vox(&self) -> bool {
        self.ptt.trim().eq_ignore_ascii_case("vox")
    }

    /// modem73's audio and PTT go over the radio's Bluetooth audio channel
    /// (VR-N76, VR-N7600 and the other Benshi radios), no cable.
    pub fn is_bt_audio(&self) -> bool {
        !self.uses_tnc() && self.ptt.trim().eq_ignore_ascii_case("bluetooth")
    }

    /// The busy test to start modem73 with, or `None` to leave modem73 at its
    /// default (level). `freq_khz` is the station's frequency, 0 if unknown.
    ///
    /// `auto` (Tobias, #241): `sync` on VHF/UHF FM, `level` on HF. An FM
    /// radio at squelch 0 streams hiss louder than any signal (QA #239: -4
    /// dBFS hiss, -45 dBFS under a carrier), so a level gate never finds the
    /// channel free there. On HF the band is shared with SSB voice, FT8 and
    /// other data users that modem73's sync test cannot see, so HF keeps the
    /// level test. HF is a frequency below 30 MHz; with no frequency set, an
    /// HF preset. A Bluetooth audio radio (VR-N76 and friends) is a VHF/UHF
    /// FM handheld, so it is always `sync`. VOX keeps its level gate whatever
    /// the setting.
    pub fn csma_mode(&self, freq_khz: u32) -> Option<CsmaMode> {
        if self.is_vox() {
            return None;
        }
        match self.csma_mode.trim().to_ascii_lowercase().as_str() {
            "level" | "threshold" => Some(CsmaMode::Level),
            "sync" => Some(CsmaMode::Sync),
            _ if self.is_bt_audio() => Some(CsmaMode::Sync),
            _ if self.on_hf(freq_khz) => Some(CsmaMode::Level),
            _ => Some(CsmaMode::Sync),
        }
    }

    /// HF for the busy test: below 30 MHz, or an HF preset when no frequency
    /// is set.
    fn on_hf(&self, freq_khz: u32) -> bool {
        if freq_khz > 0 {
            return freq_khz < 30_000;
        }
        crate::presets::Preset::parse(&self.preset).is_some_and(|p| p.is_hf())
    }

    /// Whether preset `p` may run on this link's audio. Only a Bluetooth
    /// audio radio limits it: the presets that survive its FM + SBC path,
    /// plus `vhf-fast` while `experimental_bt_vhf_fast` is on (QA #392).
    pub fn link_allows(&self, p: crate::presets::Preset) -> bool {
        !self.is_bt_audio()
            || crate::btaudio::preset_allowed(p)
            || (p == crate::presets::Preset::VhfFast && self.experimental_bt_vhf_fast)
    }

    /// Flip the experimental vhf-fast over Bluetooth switch (QA #392). On a
    /// Bluetooth audio radio the switch moves the preset too: on runs
    /// vhf-fast, off goes back to vhf-fm (Tobias 2026-12-07: on alone only
    /// made vhf-fast selectable). Returns true when the preset changed, so
    /// the caller restarts the modem.
    pub fn set_bt_vhf_fast(&mut self, on: bool) -> bool {
        use crate::presets::Preset;
        self.experimental_bt_vhf_fast = on;
        if !self.is_bt_audio() {
            return false;
        }
        let on_fast = Preset::parse(&self.preset) == Some(Preset::VhfFast);
        if on == on_fast {
            return false;
        }
        let next = if on { Preset::VhfFast } else { Preset::VhfFm };
        self.preset = next.as_str().into();
        true
    }

    /// `vhf-fast` is running over Bluetooth audio on the experimental
    /// setting (QA #392): the pickers tag it and `/status` says so.
    pub fn bt_vhf_fast_active(&self) -> bool {
        self.is_bt_audio()
            && self.experimental_bt_vhf_fast
            && crate::presets::Preset::parse(&self.preset) == Some(crate::presets::Preset::VhfFast)
    }

    /// Why this link cannot run preset `p`, or `None` when it can. The node's
    /// `/preset` and the web page's picker both answer with this (#235).
    pub fn preset_refusal(&self, p: crate::presets::Preset) -> Option<String> {
        if self.uses_tnc() {
            return Some(
                "preset is fixed at afsk-1200: the radio's own TNC does the modulation".into(),
            );
        }
        if !self.link_allows(p) {
            return Some(format!(
                "{} does not survive the radio's Bluetooth audio. Use vhf-fm, hf-poor, hf-weak or hf-deep.",
                p.as_str()
            ));
        }
        None
    }
}

/// Radio-side KISS TNC (Bluetooth SPP or a serial port).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TncConfig {
    /// Bluetooth device name to look for (VR-N76, UV-PRO, GA-5WB…). Case-insensitive.
    pub bt_name: String,
    /// Bluetooth address `38:D2:00:01:03:49`. Empty = find by name among paired devices.
    pub bt_addr: String,
    /// Serial path for `backend = "serial"`: `COM7`, `/dev/rfcomm0`, `/dev/cu.VR-N76`.
    pub serial: String,
    /// KISS TXDELAY. The VR-N76 clips the first symbols below ~600 ms.
    pub txdelay_ms: u32,
    /// KISS persistence 0–255.
    pub persist: u8,
    /// KISS slot time.
    pub slot_ms: u32,
    /// Wrap frames in an AX.25 UI header so other packet stations see your callsign.
    pub ax25: bool,
    /// AX.25 destination for those UI frames.
    pub ax25_dest: String,
    /// Pause between frames so the radio's one-frame-per-PTT TNC keeps up.
    pub frame_gap_ms: u32,
    /// Bluetooth audio (`ptt = "bluetooth"`): transmit level change in dB,
    /// -20 to 0. 0 keeps modem73's own level, which already peaks at full
    /// scale, so only lower it (a radio that distorts). To transmit louder,
    /// raise the radio's own Bluetooth mic gain (#239).
    pub bt_tx_level_db: f32,
    /// Receive level change in dB for Bluetooth audio, -30 to +12 (#241),
    /// applied to the radio's audio before modem73 hears it. The radio sets
    /// its Bluetooth audio level itself (its volume knob does not change it).
    pub bt_rx_level_db: f32,
}

impl Default for TncConfig {
    fn default() -> Self {
        Self {
            bt_name: "VR-N76".into(),
            bt_addr: String::new(),
            serial: String::new(),
            txdelay_ms: 600,
            persist: 63,
            slot_ms: 100,
            ax25: true,
            ax25_dest: "WCR".into(),
            frame_gap_ms: 400,
            bt_tx_level_db: 0.0,
            bt_rx_level_db: 0.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct HubConfig {
    pub url: String,
    pub peers: Vec<String>,
}

impl Default for HubConfig {
    fn default() -> Self {
        Self {
            url: PUBLIC_HUB.into(),
            peers: Vec::new(),
        }
    }
}

impl HubConfig {
    /// Empty URL means do not dial a hub (LAN-only / e2e).
    pub fn enabled(&self) -> bool {
        url_configured(&self.url)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TelemetryConfig {
    pub url: String,
    pub interval_secs: u64,
}

impl Default for TelemetryConfig {
    fn default() -> Self {
        Self {
            url: PUBLIC_TELEMETRY.into(),
            interval_secs: 30,
        }
    }
}

impl TelemetryConfig {
    pub fn enabled(&self) -> bool {
        url_configured(&self.url)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GatewayConfig {
    pub rf_egress: bool,
    /// allow | deny
    pub third_party: String,
    /// Internet-radio only: public map draws a tower and the dial frequency.
    /// On by default: a gateway shows as a tower (Tobias, #220).
    pub tower: bool,
    /// What an internet-radio gateway keys on the air for other stations
    /// (#272): `chat-and-mail` (the default) relays chat lines, answers them
    /// with receipts and carries hub chat onto RF; `mail-only` keeps the
    /// radio quiet for chat (it still hears and shows it) and only keys
    /// mail. The operator's own lines go out either way.
    pub mode: String,
}

impl Default for GatewayConfig {
    fn default() -> Self {
        Self {
            rf_egress: true,
            third_party: "deny".into(),
            tower: true,
            mode: GATEWAY_CHAT_AND_MAIL.into(),
        }
    }
}

/// `[gateway] mode` values.
pub const GATEWAY_CHAT_AND_MAIL: &str = "chat-and-mail";
pub const GATEWAY_MAIL_ONLY: &str = "mail-only";

impl GatewayConfig {
    pub fn third_party_allow(&self) -> bool {
        self.third_party.eq_ignore_ascii_case("allow")
    }

    /// `[gateway] mode = "mail-only"` (#272). Anything else, including a
    /// typo, is the default chat-and-mail.
    pub fn mail_only(&self) -> bool {
        self.mode.trim().eq_ignore_ascii_case(GATEWAY_MAIL_ONLY)
    }

    /// The gateway mode as it is shown and saved.
    pub fn mode_name(&self) -> &'static str {
        if self.mail_only() {
            GATEWAY_MAIL_ONLY
        } else {
            GATEWAY_CHAT_AND_MAIL
        }
    }

    /// Set the gateway mode from a typed value; accepts the two names,
    /// with `mail` and `chat` as short forms.
    pub fn set_mode(&mut self, value: &str) -> std::result::Result<(), String> {
        let v = value.trim().to_ascii_lowercase();
        self.mode = match v.as_str() {
            GATEWAY_MAIL_ONLY | "mail" | "mail_only" => GATEWAY_MAIL_ONLY,
            GATEWAY_CHAT_AND_MAIL | "chat" | "chat_and_mail" | "both" => GATEWAY_CHAT_AND_MAIL,
            _ => {
                return Err(format!(
                    "usage: /gateway {GATEWAY_CHAT_AND_MAIL}|{GATEWAY_MAIL_ONLY}"
                ))
            }
        }
        .into();
        Ok(())
    }

    /// Tower pin only while this node is an internet-radio gateway. A
    /// gateway run by `wcr web` always shows as one (see [`always_tower`]).
    pub fn show_tower(&self, mode: Mode) -> bool {
        (self.tower || always_tower()) && mode.is_gateway()
    }
}

/// Set by `wcr web` on the station it runs.
pub const ALWAYS_TOWER_ENV: &str = "WCR_ALWAYS_TOWER";

/// A gateway run by `wcr web` always shows as a tower on the map (Tobias,
/// #220). Forced at runtime only, so `[gateway] tower` in wcr.toml is never
/// rewritten (#225) and still counts when the same station runs without
/// `wcr web`.
pub fn always_tower() -> bool {
    std::env::var_os(ALWAYS_TOWER_ENV).is_some_and(|v| v == "1")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct StoreConfig {
    pub path: PathBuf,
    /// Override identity key path (for tests and multi-station e2e). Empty = default.
    #[serde(default)]
    pub identity_key: PathBuf,
    /// Where received files are saved. Empty = a "WeeChat Radio" folder on
    /// the Desktop, or `files` beside the store when there is no Desktop.
    #[serde(default)]
    pub files_dir: PathBuf,
    pub max_age_hours: u64,
    pub max_msgs: u64,
}

impl Default for StoreConfig {
    fn default() -> Self {
        Self {
            path: PathBuf::new(),
            identity_key: PathBuf::new(),
            files_dir: PathBuf::new(),
            max_age_hours: 72,
            max_msgs: 10_000,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GroupConfig {
    pub history_max_msgs: usize,
    pub history_max_age_hours: u64,
}

impl Default for GroupConfig {
    fn default() -> Self {
        Self {
            history_max_msgs: 50,
            history_max_age_hours: 24,
        }
    }
}

pub const DEFAULT_LAN_SERVICE: &str = "_wcr._tcp.local.";
pub const E2E_LAN_SERVICE: &str = "_wcr-e2e._tcp.local.";
pub const E2E_LAN_PORT: u16 = 7375;
pub const E2E_HUB_PORT: u16 = 7376;
pub const E2E_IRC_BIND: &str = "127.0.0.1:16667";
pub const E2E_STATUS_BIND: &str = "127.0.0.1:18074";
pub const E2E_RADIO_KISS_A: u16 = 18001;
pub const E2E_RADIO_CTRL_A: u16 = 18073;
pub const E2E_RADIO_KISS_B: u16 = 18002;
pub const E2E_RADIO_CTRL_B: u16 = 18074;
pub const E2E_RADIO_IRC_A: &str = "127.0.0.1:16668";
pub const E2E_RADIO_IRC_B: &str = "127.0.0.1:16669";
pub const E2E_RADIO_STATUS_A: &str = "127.0.0.1:18075";
pub const E2E_RADIO_STATUS_B: &str = "127.0.0.1:18076";
pub const E2E_RADIO_HUB_PORT: u16 = 18077;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LanConfig {
    pub discovery: bool,
    pub port: u16,
    /// mDNS service type. Override for isolated meshes (e.g. paired e2e).
    pub service: String,
    /// Optional `host:port` advertised in UDP hellos so peers can find a private hub.
    pub hub_advertise: String,
}

impl Default for LanConfig {
    fn default() -> Self {
        Self {
            discovery: true,
            port: 7373,
            service: DEFAULT_LAN_SERVICE.into(),
            hub_advertise: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    pub theme: String,
    pub unicode: bool,
    pub activity_panel: bool,
    pub bell: bool,
    /// Show a short boot sequence in the TUI (tron theme).
    #[serde(default = "default_true")]
    pub boot: bool,
    /// Show the SNR next to each line received by radio (`/snr on|off`).
    #[serde(default = "default_true")]
    pub show_snr: bool,
    /// Desktop app layout: `native` (default, this computer's own look) or
    /// `modem73`. An old `classic` opens native. `wcr-gui --ui-layout` or
    /// `WCR_UI_LAYOUT` override it for one run.
    pub layout: String,
    /// The native layout's look: `auto` (this computer's), `macos`,
    /// `elementary` or `windows`.
    pub look: String,
    /// Light or dark for the native layout: `system`, `light` or `dark`.
    /// modem73 is always dark.
    pub appearance: String,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            theme: "tron".into(),
            unicode: true,
            activity_panel: true,
            bell: false,
            boot: true,
            show_snr: true,
            layout: "native".into(),
            look: "auto".into(),
            appearance: "system".into(),
        }
    }
}

/// Where a local client reaches a listener bound to `bind`: the same port on
/// 127.0.0.1 (a `0.0.0.0` bind is reached on loopback too).
pub fn loopback_addr(bind: &str) -> String {
    let port = bind.trim().rsplit(':').next().unwrap_or("");
    format!("127.0.0.1:{port}")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct StatusConfig {
    pub bind: String,
}

impl Default for StatusConfig {
    fn default() -> Self {
        Self {
            bind: "127.0.0.1:8074".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct RelayConfig {
    pub default_ttl: u8,
    pub max_message_bytes: usize,
}

impl Default for RelayConfig {
    fn default() -> Self {
        Self {
            default_ttl: 3,
            max_message_bytes: 300,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct RfConfig {
    /// Retransmit our own unacked RF messages this many times.
    pub max_retries: u32,
    /// Data shards when erasure-coding a frame that does not fit the PHY MTU.
    pub frag_k: u8,
    /// Parity shards (any k of k+m reconstruct).
    pub frag_m: u8,
    /// Delay before a second copy of an emergency (`!!`) frame.
    pub emergency_dup_ms: u32,
    /// Application-layer busy gate / p-persistence (modem73 CSMA is separate).
    pub csma: bool,
    pub slot_ms: u32,
    pub quiet_ms: u32,
    pub max_defer_ms: u32,
    pub emergency_max_defer_ms: u32,
    /// Extra pause after a TX so ACKs can be heard before we key again.
    pub turnaround_ms: u32,
    /// Occupancy at or above this drops beacons/HAVE and defers relays.
    pub congested_pct: u8,
    /// Random delay before a group ACK so responders do not collide.
    pub ack_dither_ms: u32,
    /// Beacons go every 60 s for the first three minutes, then every 5 min,
    /// each ± this many seconds.
    pub beacon_jitter_s: u32,
    /// Randomise ARQ retry hold (±25%).
    pub retry_jitter: bool,
    /// Our own lines sent this many seconds after start wait until another
    /// station has been heard: a neighbour started at the same time may not
    /// be listening yet. `0` sends them at once.
    pub startup_hold_s: u32,
    /// Unacked outbound older than this is marked `[no]` instead of being
    /// keyed again after a restart. `0` disables the limit.
    pub outbound_max_age_secs: u32,
    /// Dial frequency in kHz (0 = unknown). Manual; rigctl overrides when CAT is up.
    #[serde(default)]
    pub frequency_khz: u32,
    /// Answer a `/report` request (`SNR?`) with the SNR we heard it at.
    /// At most once per callsign every five minutes.
    pub auto_report: bool,
    /// How a file in a direct chat goes out (QA #365): `burst` keys every
    /// piece back to back and the far end reports once what it lacks;
    /// `pieces` sends one piece at a time, each with its own receipt (for a
    /// weak link); `auto` (default) is burst on vhf-fast, pieces elsewhere.
    pub file_send: String,
    /// What the radio can take of long TX (QA #365 rc11: an uncooled RT-900
    /// faded from ~10 dB to ~4.7 dB during a 128 KB mail). `handheld`
    /// (default) rests the radio 20 s after each ~2 min mail block,
    /// `mobile` 10 s, `base` (a cooled rig) not at all.
    pub duty: String,
}

/// The `[rf] file_send` choices, in the order the pickers show them.
pub const FILE_SEND_CHOICES: [&str; 3] = ["auto", "burst", "pieces"];

/// The `[rf] duty` choices, in the order the pickers show them.
pub const DUTY_CHOICES: [&str; 3] = ["handheld", "mobile", "base"];

/// Rest after each ~2 min block of TX for a `[rf] duty` word. Anything not
/// mobile or base rests like a handheld, the safe side.
pub fn duty_rest_secs(duty: &str) -> u32 {
    match duty.trim().to_ascii_lowercase().as_str() {
        "base" => 0,
        "mobile" => 10,
        _ => 20,
    }
}

/// What a `[rf] duty` word does, for pickers, `/duty` and help.
pub fn duty_help(duty: &str) -> String {
    match duty_rest_secs(duty) {
        0 => "base: no rests, for a cooled rig".into(),
        s => format!(
            "{}: {s} s rest after each 2 min block of mail TX, so the radio does not heat-fade",
            if s == 10 { "mobile" } else { "handheld" }
        ),
    }
}

impl RfConfig {
    /// A chat file on `preset` goes as one burst.
    pub fn file_burst(&self, preset: crate::presets::Preset) -> bool {
        match self.file_send.trim().to_ascii_lowercase().as_str() {
            "burst" => true,
            "pieces" => false,
            _ => preset == crate::presets::Preset::VhfFast,
        }
    }

    /// Set `file_send` from a picker or `/radio filesend`.
    pub fn set_file_send(&mut self, value: &str) -> std::result::Result<(), String> {
        let v = value.trim().to_ascii_lowercase();
        if !FILE_SEND_CHOICES.contains(&v.as_str()) {
            return Err(format!("file send is auto, burst or pieces, not {value}"));
        }
        self.file_send = v;
        Ok(())
    }

    /// Set `duty` from a picker or `/duty`.
    pub fn set_duty(&mut self, value: &str) -> std::result::Result<(), String> {
        let v = value.trim().to_ascii_lowercase();
        if !DUTY_CHOICES.contains(&v.as_str()) {
            return Err(format!("duty is handheld, mobile or base, not {value}"));
        }
        self.duty = v;
        Ok(())
    }

    /// Seconds to rest the radio after each block of mail TX.
    pub fn rest_secs(&self) -> u32 {
        duty_rest_secs(&self.duty)
    }

    /// `auto (burst)`: the setting, and what it means on `preset`.
    pub fn file_send_word(&self, preset: crate::presets::Preset) -> String {
        let how = if self.file_burst(preset) {
            "burst"
        } else {
            "pieces"
        };
        match self.file_send.trim().to_ascii_lowercase().as_str() {
            "burst" | "pieces" => how.to_string(),
            _ => format!("auto ({how})"),
        }
    }

    /// What the `file_send` setting does on `preset`, as a short phrase
    /// under the picker. The saved word stays auto, burst or pieces.
    pub fn file_send_phrase(&self, preset: crate::presets::Preset) -> &'static str {
        match self.file_send.trim().to_ascii_lowercase().as_str() {
            "burst" => "Every piece back to back",
            "pieces" => "One piece at a time",
            _ if self.file_burst(preset) => "As one burst on this preset",
            _ => "One piece at a time on this preset",
        }
    }
}

impl Default for RfConfig {
    fn default() -> Self {
        Self {
            max_retries: 3,
            frag_k: 2,
            frag_m: 1,
            emergency_dup_ms: 400,
            csma: true,
            slot_ms: 100,
            quiet_ms: 300,
            max_defer_ms: 15_000,
            emergency_max_defer_ms: 3_000,
            turnaround_ms: 250,
            congested_pct: 60,
            ack_dither_ms: 800,
            beacon_jitter_s: 15,
            retry_jitter: true,
            startup_hold_s: crate::relay::STARTUP_HOLD_S,
            outbound_max_age_secs: 3600,
            frequency_khz: 0,
            auto_report: true,
            file_send: "auto".into(),
            duty: "handheld".into(),
        }
    }
}

/// Email gateway. The domain is fixed; there is no domain field.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MailConfig {
    /// Radio+ sends RF to this callsign when Auto is off. Kept when Auto is
    /// on or the mode changes, so switching back restores it.
    pub gateway: String,
    /// Radio+ asks which internet-radio gateways hear it and picks the best
    /// two-way link (#275). Unset means on, unless a gateway callsign is
    /// saved: a config that already named one keeps that pin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto: Option<bool>,
}

impl MailConfig {
    /// Auto is the default. An older config with a named gateway stays pinned.
    pub fn auto(&self) -> bool {
        self.auto.unwrap_or(self.gateway.trim().is_empty())
    }

    /// What Radio+ mail goes to: `AUTO`, the pinned callsign, or empty
    /// when neither is set.
    pub fn choice(&self) -> String {
        if self.auto() {
            "AUTO".into()
        } else {
            self.pinned()
        }
    }

    /// The pinned gateway, or empty when Auto picks one.
    pub fn pinned(&self) -> String {
        if self.auto() {
            String::new()
        } else {
            self.gateway.trim().to_ascii_uppercase()
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct RigConfig {
    pub enabled: bool,
    pub host: String,
}

impl Default for RigConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            host: "127.0.0.1:4532".into(),
        }
    }
}

fn default_true() -> bool {
    true
}

/// Keys of `full` that `old` already has or whose value is not the default.
fn sparse(full: &toml::Value, base: &toml::Value, old: &toml::Value) -> toml::Value {
    let (Some(full), Some(base)) = (full.as_table(), base.as_table()) else {
        return full.clone();
    };
    let empty = toml::Table::new();
    let old = old.as_table().unwrap_or(&empty);
    let mut out = toml::Table::new();
    for (key, value) in full {
        let default = base.get(key);
        match (value, old.get(key)) {
            (toml::Value::Table(_), kept) => {
                let none = toml::Value::Table(toml::Table::new());
                let inner = sparse(value, default.unwrap_or(&none), kept.unwrap_or(&none));
                let has_keys = inner.as_table().is_some_and(|t| !t.is_empty());
                if has_keys || kept.is_some() {
                    out.insert(key.clone(), inner);
                }
            }
            (_, Some(_)) => {
                out.insert(key.clone(), value.clone());
            }
            (_, None) if default != Some(value) => {
                out.insert(key.clone(), value.clone());
            }
            _ => {}
        }
    }
    toml::Value::Table(out)
}

/// Write the keys of `wanted` into `doc`, touching only the ones whose value
/// differs from `old` (the file as last read). Comments and order are kept.
fn edit_in_place(
    doc: &mut toml_edit::Table,
    wanted: &toml::Value,
    old: &toml::Value,
) -> Result<()> {
    let Some(wanted) = wanted.as_table() else {
        return Ok(());
    };
    for (key, value) in wanted {
        let before = old.get(key);
        if before == Some(value) {
            continue;
        }
        if let toml::Value::Table(_) = value {
            let none = toml::Value::Table(toml::Table::new());
            if !doc.get(key).is_some_and(|item| item.is_table()) {
                doc.insert(key, toml_edit::Item::Table(toml_edit::Table::new()));
            }
            let table = doc[key.as_str()].as_table_mut().expect("just made a table");
            edit_in_place(table, value, before.unwrap_or(&none))?;
            continue;
        }
        let mut one = toml::Table::new();
        one.insert(key.clone(), value.clone());
        let text = toml::to_string(&one).map_err(|e| Error::config(e.to_string()))?;
        let parsed = text
            .parse::<toml_edit::Document>()
            .map_err(|e| Error::config(e.to_string()))?;
        let Some(mut item) = parsed.get(key).cloned() else {
            continue;
        };
        // Replace only the value, so the key's comment lines and the line's
        // trailing comment stay.
        match doc.get_mut(key) {
            Some(slot) => {
                if let (Some(new), Some(prev)) = (item.as_value_mut(), slot.as_value()) {
                    *new.decor_mut() = prev.decor().clone();
                }
                *slot = item;
            }
            None => {
                doc.insert(key, item);
            }
        }
    }
    Ok(())
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)?;
        let mut cfg: Config = toml::from_str(&text)?;
        cfg.normalize();
        if !cfg.callsign.is_empty() {
            crate::proto::Callsign::parse(&cfg.callsign)?;
        }
        Ok(cfg)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if !self.callsign.is_empty() {
            crate::proto::Callsign::parse(&self.callsign)?;
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let full = toml::Value::try_from(self).map_err(|e| Error::config(e.to_string()))?;
        // An existing file keeps its own keys and only gains the ones that
        // now differ from the default, so a short `-c` file stays short. It is
        // edited in place, so comments and line order stay as written.
        let existing = std::fs::read_to_string(path).ok().and_then(|text| {
            let old = toml::from_str::<toml::Value>(&text).ok()?;
            let doc = text.parse::<toml_edit::Document>().ok()?;
            Some((old, doc))
        });
        let text = match existing {
            Some((old, mut doc)) => {
                let mut base: Config = toml::from_str("")?;
                base.normalize();
                let base =
                    toml::Value::try_from(&base).map_err(|e| Error::config(e.to_string()))?;
                let wanted = sparse(&full, &base, &old);
                edit_in_place(doc.as_table_mut(), &wanted, &old)?;
                doc.to_string()
            }
            None => toml::to_string_pretty(&full).map_err(|e| Error::config(e.to_string()))?,
        };
        std::fs::write(path, text)?;
        Ok(())
    }

    pub fn normalize(&mut self) {
        self.callsign = self.callsign.trim().to_ascii_uppercase();
        self.grid = self.grid.trim().to_ascii_uppercase();
        if self.store.path.as_os_str().is_empty() {
            self.store.path = default_data_dir().join("wcr.db");
        }
        if url_configured(&self.hub.url) {
            self.hub.url = crate::net::hub_client::websocket_url(&self.hub.url);
        } else {
            self.hub.url.clear();
        }
        if self.lan.service.trim().is_empty() {
            self.lan.service = DEFAULT_LAN_SERVICE.into();
        }
        self.mail.gateway = self.mail.gateway.trim().to_ascii_uppercase();
        if self.mail.gateway == "AUTO" {
            self.mail.gateway.clear();
            self.mail.auto = Some(true);
        }
        if self.modem.uses_tnc() {
            // The radio's TNC is fixed 1200 bd AFSK; modem73 is not involved.
            self.modem.manage = false;
            self.modem.preset = crate::presets::Preset::Afsk1200.as_str().into();
            if self.modem.ptt == "none" || self.modem.ptt.is_empty() {
                self.modem.ptt = "tnc".into();
            }
        }
        if self.modem.is_bt_audio() {
            // wcr runs modem73 against its own Bluetooth bridge. 8PSK and
            // faster fail over the radio's FM + SBC audio path (#202).
            self.modem.manage = true;
            // `vhf-fast` is kept while the experimental setting is on (QA #392).
            if !crate::presets::Preset::parse(&self.modem.preset)
                .is_some_and(|p| self.modem.link_allows(p))
            {
                self.modem.preset = crate::presets::Preset::VhfFm.as_str().into();
            }
        }
    }

    pub fn default_path() -> PathBuf {
        default_config_dir().join("wcr.toml")
    }

    /// Remember the file this process loaded (`wcr -c FILE node`), so
    /// settings changed by commands are saved back to it.
    pub fn set_active_path(path: &Path) {
        *ACTIVE_PATH.lock() = Some(path.to_path_buf());
    }

    /// The file commands save to: the one loaded with `-c`, else the default.
    pub fn active_path() -> PathBuf {
        ACTIVE_PATH
            .lock()
            .clone()
            .unwrap_or_else(Self::default_path)
    }

    pub fn key_path() -> PathBuf {
        default_data_dir().join("identity.key")
    }

    pub fn identity_key_path(&self) -> PathBuf {
        if self.store.identity_key.as_os_str().is_empty() {
            Self::key_path()
        } else {
            self.store.identity_key.clone()
        }
    }

    /// True when this station will open a hub WebSocket.
    pub fn dials_hub(&self) -> bool {
        self.mode.uses_internet() && self.hub.enabled()
    }

    /// Seconds our own lines wait after start for another station to be
    /// heard. The hold waits for a neighbour's first beacon, and VOX sends no
    /// beacons, so on VOX it would only keep the speaker silent: no hold.
    pub fn startup_hold_s(&self) -> u32 {
        if self.modem.is_vox() {
            0
        } else {
            self.rf.startup_hold_s
        }
    }

    /// True when this station will POST map telemetry.
    ///
    /// Independent of chat mode: radio-only conversations stay off the hub,
    /// but a configured telemetry URL still updates the live map.
    pub fn reports_telemetry(&self) -> bool {
        self.telemetry.enabled()
    }
}

/// Non-empty after trim. Empty hub/telemetry URLs mean "do not dial".
pub fn url_configured(url: &str) -> bool {
    !url.trim().is_empty()
}

/// Config and data directories under a `WCR_HOME` root.
pub fn dirs_under_home(home: &Path) -> (PathBuf, PathBuf) {
    (home.join("config"), home.join("data"))
}

fn home_from_env() -> Option<PathBuf> {
    std::env::var_os("WCR_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

pub fn default_config_dir() -> PathBuf {
    if let Some(home) = home_from_env() {
        return dirs_under_home(&home).0;
    }
    directories::ProjectDirs::from("com", "thaum-labs", "wcr")
        .map(|p| p.config_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from(".").join(".wcr"))
}

pub fn default_data_dir() -> PathBuf {
    if let Some(home) = home_from_env() {
        return dirs_under_home(&home).1;
    }
    directories::ProjectDirs::from("com", "thaum-labs", "wcr")
        .map(|p| p.data_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from(".").join(".wcr"))
}

/// Copy an existing config to `<name>.YYYYMMDD-HHMMSS.bak` beside it before
/// setup rewrites it (#233). Nothing is copied when there is no file, or when
/// the newest backup already holds the same bytes (Save pressed twice).
pub fn backup_before_setup(path: &Path) -> std::io::Result<Option<PathBuf>> {
    let Ok(current) = std::fs::read(path) else {
        return Ok(None);
    };
    let (Some(dir), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str())) else {
        return Ok(None);
    };
    let prefix = format!("{name}.");
    let newest = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(&prefix) && n.ends_with(".bak"))
        })
        .max();
    if newest.is_some_and(|b| std::fs::read(b).ok().as_deref() == Some(current.as_slice())) {
        return Ok(None);
    }
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let backup = dir.join(format!("{name}.{stamp}.bak"));
    std::fs::write(&backup, &current)?;
    Ok(Some(backup))
}

pub fn ensure_dirs() -> Result<()> {
    std::fs::create_dir_all(default_config_dir())?;
    std::fs::create_dir_all(default_data_dir())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn bluetooth_audio_refuses_hf_good_with_the_node_text() {
        use super::ModemConfig;
        use crate::presets::Preset;
        let mut m = ModemConfig {
            ptt: "bluetooth".into(),
            ..ModemConfig::default()
        };
        assert!(m.is_bt_audio());
        let why = m.preset_refusal(Preset::HfGood).unwrap();
        assert!(why.starts_with("hf-good does not survive"), "{why}");
        assert_eq!(m.preset_refusal(Preset::HfPoor), None);
        m.ptt = "digirig".into();
        assert_eq!(m.preset_refusal(Preset::HfGood), None);
    }

    /// QA #365: vhf-fast worked over VOX on an RT-900, so VOX may pick it;
    /// Bluetooth audio still refuses it.
    #[test]
    fn file_send_is_burst_on_vhf_fast_unless_set() {
        use crate::presets::Preset;
        let mut rf = RfConfig::default();
        assert_eq!(rf.file_send, "auto");
        assert!(rf.file_burst(Preset::VhfFast));
        assert!(!rf.file_burst(Preset::VhfFm));
        assert!(!rf.file_burst(Preset::Afsk1200));
        rf.set_file_send(" Burst ").unwrap();
        assert!(rf.file_burst(Preset::VhfFm));
        rf.set_file_send("pieces").unwrap();
        assert!(!rf.file_burst(Preset::VhfFast));
        assert!(rf.set_file_send("fast").is_err());
        // An older wcr.toml without the key reads as auto.
        let c: Config = toml::from_str("[rf]\nmax_retries = 3\n").unwrap();
        assert_eq!(c.rf.file_send, "auto");
        assert_eq!(c.rf.file_send_word(Preset::VhfFast), "auto (burst)");
        // The inspector's phrase says what the saved word does here.
        assert_eq!(
            c.rf.file_send_phrase(Preset::VhfFast),
            "As one burst on this preset"
        );
        assert_eq!(
            c.rf.file_send_phrase(Preset::VhfFm),
            "One piece at a time on this preset"
        );
    }

    #[test]
    fn duty_rests_a_handheld_unless_set() {
        let mut rf = RfConfig::default();
        assert_eq!(rf.duty, "handheld");
        assert_eq!(rf.rest_secs(), 20);
        rf.set_duty(" Mobile ").unwrap();
        assert_eq!(rf.rest_secs(), 10);
        rf.set_duty("base").unwrap();
        assert_eq!(rf.rest_secs(), 0);
        assert!(rf.set_duty("hot").is_err());
        // An older wcr.toml without the key rests like a handheld.
        let c: Config = toml::from_str("[rf]\nmax_retries = 3\n").unwrap();
        assert_eq!(c.rf.duty, "handheld");
        assert!(duty_help("base").contains("no rests"));
    }

    #[test]
    fn vhf_fast_is_allowed_on_vox_and_refused_on_bluetooth() {
        use super::ModemConfig;
        use crate::presets::Preset;
        let mut m = ModemConfig {
            ptt: "vox".into(),
            ..ModemConfig::default()
        };
        assert!(m.is_vox());
        assert_eq!(m.preset_refusal(Preset::VhfFast), None);
        m.ptt = "bluetooth".into();
        let why = m.preset_refusal(Preset::VhfFast).unwrap();
        assert!(why.starts_with("vhf-fast does not survive"), "{why}");
    }

    /// QA #392: `[modem] experimental_bt_vhf_fast` lets a Bluetooth audio
    /// radio pick vhf-fast; hf-good stays refused, cables and VOX unchanged.
    #[test]
    fn experimental_setting_allows_vhf_fast_over_bluetooth_only() {
        use super::ModemConfig;
        use crate::presets::Preset;
        // Off by default, and an older wcr.toml without the key reads as off.
        assert!(!ModemConfig::default().experimental_bt_vhf_fast);
        let c: Config = toml::from_str("[modem]\nptt = \"bluetooth\"\n").unwrap();
        assert!(!c.modem.experimental_bt_vhf_fast);
        let mut m = ModemConfig {
            ptt: "bluetooth".into(),
            experimental_bt_vhf_fast: true,
            ..ModemConfig::default()
        };
        assert_eq!(m.preset_refusal(Preset::VhfFast), None);
        let why = m.preset_refusal(Preset::HfGood).unwrap();
        assert!(why.starts_with("hf-good does not survive"), "{why}");
        assert!(!m.bt_vhf_fast_active(), "still on vhf-fm");
        m.preset = "vhf-fast".into();
        assert!(m.bt_vhf_fast_active());
        // A cabled radio is not affected by the setting.
        m.ptt = "digirig".into();
        assert!(!m.bt_vhf_fast_active());
        assert_eq!(m.preset_refusal(Preset::HfGood), None);
        // It round-trips through wcr.toml.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wcr.toml");
        std::fs::write(&path, "[modem]\nptt = \"bluetooth\"\n").unwrap();
        let mut cfg = Config::load(&path).unwrap();
        cfg.modem.experimental_bt_vhf_fast = true;
        cfg.modem.preset = "vhf-fast".into();
        cfg.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("experimental_bt_vhf_fast = true"), "{text}");
        let back = Config::load(&path).unwrap();
        assert!(back.modem.experimental_bt_vhf_fast);
        assert_eq!(back.modem.preset, "vhf-fast");
    }

    /// Tobias 2026-12-07: turning the switch on must run vhf-fast, not just
    /// make it selectable; off goes back to vhf-fm.
    #[test]
    fn bt_vhf_fast_switch_moves_the_preset() {
        use super::ModemConfig;
        let mut m = ModemConfig {
            ptt: "bluetooth".into(),
            preset: "vhf-fm".into(),
            ..ModemConfig::default()
        };
        assert!(m.set_bt_vhf_fast(true), "on moves the preset");
        assert_eq!(m.preset, "vhf-fast");
        assert!(m.bt_vhf_fast_active());
        assert!(!m.set_bt_vhf_fast(true), "already on vhf-fast");
        assert!(m.set_bt_vhf_fast(false), "off moves it back");
        assert_eq!(m.preset, "vhf-fm");
        assert!(!m.experimental_bt_vhf_fast);
        // Off on another preset leaves it alone.
        m.preset = "hf-poor".into();
        assert!(!m.set_bt_vhf_fast(false));
        assert_eq!(m.preset, "hf-poor");
        // A cabled radio: only the setting changes, never the preset.
        let mut cab = ModemConfig {
            ptt: "digirig".into(),
            preset: "vhf-fm".into(),
            ..ModemConfig::default()
        };
        assert!(!cab.set_bt_vhf_fast(true));
        assert_eq!(cab.preset, "vhf-fm");
        assert!(cab.experimental_bt_vhf_fast);
    }

    #[test]
    fn setup_backs_up_an_existing_config_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wcr.toml");
        assert!(super::backup_before_setup(&path).unwrap().is_none());
        std::fs::write(&path, "callsign = \"M7TJF\"\n").unwrap();
        let bak = super::backup_before_setup(&path).unwrap().unwrap();
        assert_eq!(
            std::fs::read_to_string(&bak).unwrap(),
            "callsign = \"M7TJF\"\n"
        );
        let name = bak.file_name().unwrap().to_str().unwrap();
        assert!(
            name.starts_with("wcr.toml.") && name.ends_with(".bak"),
            "{name}"
        );
        // Same bytes again: no second copy.
        assert!(super::backup_before_setup(&path).unwrap().is_none());
    }

    use super::*;

    #[test]
    fn loopback_addr_reaches_a_listener_on_its_port() {
        assert_eq!(loopback_addr("127.0.0.1:8075"), "127.0.0.1:8075");
        assert_eq!(loopback_addr("0.0.0.0:6668"), "127.0.0.1:6668");
        assert_eq!(loopback_addr("[::1]:9000"), "127.0.0.1:9000");
    }

    #[test]
    fn bluetooth_transmit_level_defaults_to_unchanged() {
        let cfg: Config = toml::from_str("[tnc]\nbt_name = \"VR-N76\"\n").unwrap();
        assert_eq!(cfg.tnc.bt_tx_level_db, 0.0);
        let cfg: Config = toml::from_str("[tnc]\nbt_tx_level_db = 4.5\n").unwrap();
        assert_eq!(cfg.tnc.bt_tx_level_db, 4.5);
    }

    fn csma(toml_text: &str) -> Option<CsmaMode> {
        let cfg: Config = toml::from_str(toml_text).unwrap();
        cfg.modem.csma_mode(cfg.rf.frequency_khz)
    }

    /// #241 (Tobias): `auto` is sync on VHF/UHF FM, where squelch-0 hiss
    /// would hold a level gate for ever (#239), and level on HF, where sync
    /// would key over SSB voice and FT8.
    #[test]
    fn csma_auto_is_sync_on_fm_and_level_on_hf() {
        assert_eq!(ModemConfig::default().csma_mode, "auto");
        let digirig =
            "[modem]\nptt = \"digirig\"\npreset = \"vhf-fm\"\n[rf]\nfrequency_khz = 433625\n";
        assert_eq!(csma(digirig), Some(CsmaMode::Sync));
        // A robust preset on an FM channel is still FM.
        let robust_fm =
            "[modem]\nptt = \"digirig\"\npreset = \"hf-poor\"\n[rf]\nfrequency_khz = 145500\n";
        assert_eq!(csma(robust_fm), Some(CsmaMode::Sync));
        let hf = "[modem]\nptt = \"hamlib\"\npreset = \"hf-poor\"\n[rf]\nfrequency_khz = 7074\n";
        assert_eq!(csma(hf), Some(CsmaMode::Level));
        // vhf-fm picked on 10 m is still HF: the band decides.
        let ten = "[modem]\nptt = \"hamlib\"\npreset = \"vhf-fm\"\n[rf]\nfrequency_khz = 28120\n";
        assert_eq!(csma(ten), Some(CsmaMode::Level));
        // No frequency set: the preset's band decides.
        let hf_preset = "[modem]\nptt = \"hamlib\"\npreset = \"hf-weak\"\n";
        assert_eq!(csma(hf_preset), Some(CsmaMode::Level));
        let fm_preset = "[modem]\nptt = \"cm108\"\npreset = \"vhf-fm\"\n";
        assert_eq!(csma(fm_preset), Some(CsmaMode::Sync));
        // A Bluetooth audio radio is a VHF/UHF FM handheld.
        let bt = "[modem]\nptt = \"bluetooth\"\n";
        assert_eq!(csma(bt), Some(CsmaMode::Sync));
        let bt_hf = "[modem]\nptt = \"bluetooth\"\npreset = \"hf-poor\"\n";
        assert_eq!(csma(bt_hf), Some(CsmaMode::Sync));
        // VOX keeps its -30 dB level gate whatever the setting.
        let vox = "[modem]\nptt = \"vox\"\ncsma_mode = \"sync\"\n";
        assert_eq!(csma(vox), None);
    }

    #[test]
    fn csma_mode_can_be_set_by_hand() {
        let level = "[modem]\nptt = \"bluetooth\"\ncsma_mode = \"level\"\n";
        assert_eq!(csma(level), Some(CsmaMode::Level));
        let sync = "[modem]\nptt = \"hamlib\"\npreset = \"hf-weak\"\ncsma_mode = \" Sync \"\n[rf]\nfrequency_khz = 7074\n";
        assert_eq!(csma(sync), Some(CsmaMode::Sync));
        let level_fm =
            "[modem]\nptt = \"digirig\"\ncsma_mode = \"level\"\n[rf]\nfrequency_khz = 433625\n";
        assert_eq!(csma(level_fm), Some(CsmaMode::Level));
    }

    #[test]
    fn load_rejects_invalid_callsign() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wcr.toml");
        std::fs::write(&path, "callsign = \"!!BAD!!\"\n").unwrap();
        let err = Config::load(&path).unwrap_err();
        assert!(err.to_string().contains("callsign") || err.to_string().contains("protocol"));
    }

    #[test]
    fn public_map_is_not_the_site_homepage() {
        assert!(PUBLIC_MAP.ends_with("/map.html"));
        assert_ne!(PUBLIC_MAP, "https://weechatradio.com");
        assert_ne!(PUBLIC_MAP, "https://weechatradio.com/");
    }

    #[test]
    fn vox_has_no_startup_hold() {
        // VOX sends no beacons, so nothing would lift the hold early and the
        // speaker stayed silent for two minutes after every start.
        let mut cfg = Config::default();
        assert_eq!(cfg.startup_hold_s(), crate::relay::STARTUP_HOLD_S);
        cfg.modem.ptt = "vox".into();
        assert_eq!(cfg.startup_hold_s(), 0);
    }

    #[test]
    fn save_keeps_a_short_file_short() {
        // QA v0.1.110: one changed setting rewrote a -c file with ~110 lines.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wcr.toml");
        std::fs::write(&path, "callsign = \"Q0RFA\"\n[modem]\nkiss_port = 8101\n").unwrap();
        let mut cfg = Config::load(&path).unwrap();
        cfg.rf.auto_report = false;
        cfg.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.lines().count() < 10, "{text}");
        let back = Config::load(&path).unwrap();
        assert_eq!(back.callsign, "Q0RFA");
        assert_eq!(back.modem.kiss_port, 8101);
        assert!(!back.rf.auto_report);
        assert_eq!(
            toml::to_string(&back).unwrap(),
            toml::to_string(&cfg).unwrap()
        );
        // A new file is still written in full.
        let fresh = dir.path().join("new.toml");
        cfg.save(&fresh).unwrap();
        assert!(std::fs::read_to_string(&fresh).unwrap().lines().count() > 50);
    }

    #[test]
    fn save_keeps_comments_and_order() {
        // QA v0.1.111: a hand comment vanished and keys were sorted A-Z.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wcr.toml");
        let text = "# my station\ncallsign = \"Q0RFA\"\n\n[ui]\n# quiet\nshow_snr = false\n\n[modem]\nkiss_port = 8101 # B side\n";
        std::fs::write(&path, text).unwrap();
        let mut cfg = Config::load(&path).unwrap();
        cfg.ui.show_snr = true;
        cfg.rf.auto_report = false;
        cfg.save(&path).unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        let expected = text.replace("show_snr = false", "show_snr = true");
        assert!(saved.starts_with(&expected), "{saved}");
        assert!(
            saved[expected.len()..].contains("auto_report = false"),
            "{saved}"
        );
        let back = Config::load(&path).unwrap();
        assert!(back.ui.show_snr);
        assert!(!back.rf.auto_report);
        assert_eq!(back.modem.kiss_port, 8101);
        // Saving again with nothing changed leaves the file as it is.
        back.save(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), saved);
    }

    #[test]
    fn mail_gateway_auto_is_the_default_but_an_old_pin_stays() {
        let fresh = Config::default();
        assert!(fresh.mail.auto());
        assert_eq!(fresh.mail.pinned(), "");
        let old: Config =
            toml::from_str("callsign = \"G4ABC\"\n[mail]\ngateway = \"tf101\"\n").unwrap();
        assert!(!old.mail.auto());
        let mut pinned = old.clone();
        pinned.normalize();
        assert_eq!(pinned.mail.pinned(), "TF101");
        let mut auto = old.clone();
        auto.mail.auto = Some(true);
        assert!(auto.mail.auto());
        assert_eq!(auto.mail.pinned(), "");
        assert_eq!(auto.mail.gateway, "tf101", "the typed callsign is kept");
        let mut word: Config =
            toml::from_str("callsign = \"G4ABC\"\n[mail]\ngateway = \"auto\"\n").unwrap();
        word.normalize();
        assert!(word.mail.auto());
        assert_eq!(word.mail.gateway, "");
    }

    #[test]
    fn gateway_mode_defaults_to_chat_and_mail() {
        let fresh: Config = toml::from_str("callsign = \"G4ABC\"\n").unwrap();
        assert!(!fresh.gateway.mail_only());
        assert_eq!(fresh.gateway.mode_name(), "chat-and-mail");
        let quiet: Config =
            toml::from_str("callsign = \"G4ABC\"\n[gateway]\nmode = \"mail-only\"\n").unwrap();
        assert!(quiet.gateway.mail_only());
        let mut g = GatewayConfig::default();
        g.set_mode("mail").unwrap();
        assert!(g.mail_only());
        g.set_mode("Chat-and-Mail").unwrap();
        assert!(!g.mail_only());
        assert!(g.set_mode("sometimes").is_err());
        let s = toml::to_string(&quiet).unwrap();
        let back: Config = toml::from_str(&s).unwrap();
        assert!(back.gateway.mail_only(), "saved and loaded again: {s}");
    }

    #[test]
    fn roundtrip_toml() {
        let cfg = Config::default();
        let s = toml::to_string(&cfg).unwrap();
        let back: Config = toml::from_str(&s).unwrap();
        assert_eq!(back.mode, Mode::InternetRadio);
        assert_eq!(back.hub.url, PUBLIC_HUB);
        assert!(!back.modem.is_vox());
        let mut vox = Config::default();
        vox.modem.ptt = "vox".into();
        assert!(vox.modem.is_vox());
        assert_eq!(back.modem.backend, "modem73");
        assert_eq!(back.modem.audio_input, "");
        assert_eq!(back.modem.audio_output, "");
        assert_eq!(back.tnc.bt_name, "VR-N76");
        assert!(back.gateway.tower);
    }

    #[test]
    fn gateway_tower_defaults_on_when_missing() {
        let cfg: Config =
            toml::from_str("callsign = \"G4ABC\"\n[gateway]\nrf_egress = true\n").unwrap();
        assert!(cfg.gateway.tower);
        assert!(cfg.gateway.show_tower(Mode::InternetRadio));
        let mut off = cfg.clone();
        off.gateway.tower = false;
        assert!(!off.gateway.show_tower(Mode::InternetRadio));
        let on = cfg;
        assert!(on.gateway.show_tower(Mode::InternetRadio));
        assert!(!on.gateway.show_tower(Mode::Radio));
        assert!(!on.gateway.show_tower(Mode::Internet));
        assert!(!on.gateway.show_tower(Mode::RadioPlus));
    }

    #[test]
    fn tnc_backend_forces_afsk_and_no_modem73() {
        let mut cfg = Config::default();
        cfg.modem.backend = "bluetooth".into();
        cfg.modem.manage = true;
        cfg.modem.preset = "hf-good".into();
        cfg.normalize();
        assert!(cfg.modem.uses_tnc());
        assert!(cfg.modem.is_bluetooth());
        assert!(!cfg.modem.manage);
        assert_eq!(cfg.modem.preset, "afsk-1200");
        assert_eq!(cfg.modem.ptt, "tnc");
    }

    #[test]
    fn dirs_under_home_split_config_and_data() {
        let home = PathBuf::from("/tmp/wcr-e2e-home");
        let (cfg, data) = dirs_under_home(&home);
        assert_eq!(cfg, home.join("config"));
        assert_eq!(data, home.join("data"));
    }

    #[test]
    fn empty_hub_url_does_not_dial() {
        let mut cfg = Config {
            mode: Mode::Internet,
            hub: HubConfig {
                url: String::new(),
                ..Default::default()
            },
            telemetry: TelemetryConfig {
                url: String::new(),
                ..Default::default()
            },
            ..Default::default()
        };
        cfg.normalize();
        assert!(!url_configured(&cfg.hub.url));
        assert!(!cfg.hub.enabled());
        assert!(!cfg.dials_hub());
        assert!(!cfg.reports_telemetry());
        cfg.hub.url = PUBLIC_HUB.into();
        assert!(cfg.dials_hub());
    }

    #[test]
    fn radio_reports_map_without_dialing_hub_chat() {
        let mut cfg = Config {
            mode: Mode::Radio,
            ..Default::default()
        };
        cfg.normalize();
        assert!(!cfg.dials_hub());
        assert!(cfg.reports_telemetry());
        cfg.telemetry.url.clear();
        assert!(!cfg.reports_telemetry());
    }

    #[test]
    fn wcr_home_redirects_config_and_data() {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _g = LOCK.lock().unwrap();
        let prev = std::env::var_os("WCR_HOME");
        let root = std::env::temp_dir().join(format!("wcr-home-test-{}", std::process::id()));
        std::env::set_var("WCR_HOME", &root);
        let cfg = default_config_dir();
        let data = default_data_dir();
        let key = Config::key_path();
        match prev {
            Some(v) => std::env::set_var("WCR_HOME", v),
            None => std::env::remove_var("WCR_HOME"),
        }
        assert_eq!(cfg, root.join("config"));
        assert_eq!(data, root.join("data"));
        assert_eq!(key, root.join("data").join("identity.key"));
    }
}
