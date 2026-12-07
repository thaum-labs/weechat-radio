//! SPDX-License-Identifier: Apache-2.0
//! Desktop GUI: setup, station start/stop, live chat, status.

use crate::chat_line::{
    apply_delivery_to, irc_command, parse_delivery, parse_invite, parse_join, parse_notice,
    parse_part, parse_privmsg, ChatLine,
};
use crate::config::{self, Config};
use crate::error::{Error, Result};
use crate::modes::Mode;
use crate::presets::Preset;
use crate::proto::Callsign;
use crate::radios::RADIOS;
use crate::status::StatusSnapshot;
use eframe::egui::{self, Color32, FontId, IconData, RichText, Stroke, ViewportCommand};
use look::pal;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
mod emoji_names;
mod icons;
mod lock_bar;
mod look;
mod mac;
mod map;
mod modem73;
mod native;
mod software;

pub use modem73::set_layout_override;

use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

// Colours come from look::pal(): the look and light or dark chosen now.
/// Chat input's text margin (egui's default), so the `/` list can match its box.
const INPUT_MARGIN: egui::Margin = egui::Margin::symmetric(4.0, 2.0);
/// Padding inside the `/` command list.
const PALETTE_PAD: f32 = 6.0;

static TRAY_QUIT_ID: OnceLock<MenuId> = OnceLock::new();
static TRAY_SHOW_ID: OnceLock<MenuId> = OnceLock::new();
static TRAY_STOP_ID: OnceLock<MenuId> = OnceLock::new();
static TRAY_ACTION: AtomicU8 = AtomicU8::new(0);
static TRAY_WATCH: AtomicBool = AtomicBool::new(false);
static GUI_CTX: OnceLock<egui::Context> = OnceLock::new();

pub fn run() -> Result<()> {
    let icon = app_icon();
    let size = default_window_size();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(size)
            .with_min_inner_size([820.0, 520.0])
            .with_title(&app_window_title())
            .with_icon(icon)
            // Files dropped on the window go to the open direct chat.
            .with_drag_and_drop(true)
            // macOS: the window's own buttons sit over our sidebar and the
            // toolbar takes the title bar's row (macOS 26 layout, Mac
            // polish 2026-12). Every screen leaves room for them.
            .with_fullsize_content_view(cfg!(target_os = "macos"))
            .with_titlebar_shown(!cfg!(target_os = "macos"))
            .with_title_shown(!cfg!(target_os = "macos")),
        // Ignore previously saved huge sizes so the default above always applies.
        persist_window: false,
        ..Default::default()
    };
    eframe::run_native(
        &app_window_title(),
        options,
        Box::new(|cc| {
            let app = GuiApp::new();
            app.apply_look(&cc.egui_ctx);
            Ok(Box::new(app))
        }),
    )
    .map_err(|e| Error::Msg(e.to_string()))
}

/// Preferred first-open size: ~65% × ~80% of the primary display (matches the
/// operator's chosen window on a typical desktop), with a sane fallback.
fn default_window_size() -> egui::Vec2 {
    let (sw, sh) = primary_screen_px().unwrap_or((1920, 1080));
    let w = (sw as f32 * 0.65).clamp(960.0, 1400.0);
    let h = (sh as f32 * 0.80).clamp(640.0, 1000.0);
    egui::vec2(w, h)
}

fn primary_screen_px() -> Option<(u32, u32)> {
    #[cfg(windows)]
    {
        #[link(name = "user32")]
        extern "system" {
            fn GetSystemMetrics(index: i32) -> i32;
        }
        // SM_CXSCREEN = 0, SM_CYSCREEN = 1
        let w = unsafe { GetSystemMetrics(0) };
        let h = unsafe { GetSystemMetrics(1) };
        if w > 0 && h > 0 {
            return Some((w as u32, h as u32));
        }
    }
    None
}

fn hairline(color: Color32) -> Stroke {
    Stroke::new(1.0_f32, color)
}

/// Grey hint text for an empty box. `override_text_color` would otherwise
/// paint hints as bright as typed text, so "M0ABC" looked filled in.
fn placeholder(text: &str) -> RichText {
    RichText::new(text).color(pal().dim)
}

fn app_window_title() -> String {
    format!("WeeChat Radio v{}", crate::update::current_version())
}

fn version_label() -> String {
    format!("v{}", crate::update::current_version())
}

fn module_title(ui: &mut egui::Ui, left: &str, right: &str) {
    if look::look() != look::Look::Classic {
        // The native looks: a plain heading, the note quiet beside it.
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(native_words(left))
                    .color(pal().fg)
                    .size(15.0)
                    .strong(),
            );
            if !right.is_empty() {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(right).color(pal().dim).size(12.0));
                });
            }
        });
        return;
    }
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(left)
                .color(pal().accent)
                .font(FontId::monospace(12.0)),
        );
        if !right.is_empty() {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new(right)
                        .color(pal().orange)
                        .font(FontId::monospace(12.0)),
                );
            });
        }
    });
}

fn with_opacity(c: Color32, a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (a * 255.0) as u8)
}

/// Room around rows that hold inputs (pick lists, radio buttons, text
/// boxes) in the native looks: taller controls and a gap between rows, as
/// in macOS, elementary and Windows settings (Tobias, rc3). Buttons get
/// each platform's own room around their words: Windows 11 the most, as
/// its buttons are 32 px tall with 12 px sides (Tobias 2026-12-03).
/// modem73 keeps its own tight rows.
fn native_spacing(s: &mut egui::style::Spacing, look: look::Look) {
    s.item_spacing = egui::vec2(8.0, 7.0);
    s.icon_spacing = 6.0;
    let (pad, height) = match look {
        look::Look::Windows => (egui::vec2(12.0, 5.0), 28.0),
        look::Look::Elementary => (egui::vec2(10.0, 4.0), 26.0),
        _ => (egui::vec2(9.0, 3.0), 24.0),
    };
    s.button_padding = pad;
    s.interact_size.y = height;
}

/// The native layout's visuals in `look`, light or dark: its palette, its
/// corner radii, and fields and buttons the way that platform draws them.
fn native_visuals(look: look::Look, dark: bool) -> egui::Visuals {
    let p = look.palette(dark);
    let mut v = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    let ctl = egui::Rounding::same(look.control_radius());
    let win = egui::Rounding::same(look.window_radius());
    v.panel_fill = p.bg;
    v.window_fill = p.bg;
    v.extreme_bg_color = p.code;
    v.faint_bg_color = p.shell;
    v.code_bg_color = p.code;
    v.override_text_color = Some(p.fg);
    v.hyperlink_color = p.accent;
    v.selection.bg_fill = p.select;
    v.selection.stroke = hairline(p.accent);
    v.window_stroke = hairline(p.line);
    v.window_rounding = win;
    v.menu_rounding = win;
    v.window_shadow = egui::epaint::Shadow {
        offset: egui::vec2(0.0, 8.0),
        blur: 24.0,
        spread: 0.0,
        color: Color32::from_black_alpha(if dark { 140 } else { 50 }),
    };
    v.popup_shadow = egui::epaint::Shadow {
        offset: egui::vec2(0.0, 3.0),
        blur: 10.0,
        spread: 0.0,
        color: Color32::from_black_alpha(if dark { 120 } else { 40 }),
    };
    let hover = if dark {
        p.control.gamma_multiply(1.25)
    } else {
        p.select
    };
    for (w, fill, stroke) in [
        (&mut v.widgets.noninteractive, p.bg, p.line),
        (&mut v.widgets.inactive, p.control, p.line),
        (&mut v.widgets.hovered, hover, p.line),
        (&mut v.widgets.active, p.select, p.accent),
        (&mut v.widgets.open, p.control, p.line),
    ] {
        w.bg_fill = fill;
        w.weak_bg_fill = fill;
        w.bg_stroke = hairline(stroke);
        w.rounding = ctl;
        w.fg_stroke = hairline(p.fg);
    }
    v.widgets.noninteractive.bg_fill = p.bg;
    v.widgets.noninteractive.fg_stroke = hairline(p.fg);
    v
}

/// The system's own UI font for the native looks, when it can be found:
/// SF on a Mac, Segoe UI on Windows, the desktop's sans (Inter on
/// elementary) on Linux. `None` keeps egui's bundled fonts.
fn system_ui_font() -> Option<Vec<u8>> {
    let mut paths: Vec<std::path::PathBuf> = Vec::new();
    if cfg!(target_os = "macos") {
        paths.push("/System/Library/Fonts/SFNS.ttf".into());
        paths.push("/System/Library/Fonts/Supplemental/Arial.ttf".into());
    } else if cfg!(windows) {
        let root = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
        paths.push(
            std::path::Path::new(&root)
                .join("Fonts")
                .join("segoeui.ttf"),
        );
    } else {
        for family in ["Inter", "sans-serif"] {
            let found = Command::new("fc-match")
                .args(["-f", "%{file}", family])
                .output()
                .ok()
                .filter(|o| o.status.success())
                .and_then(|o| String::from_utf8(o.stdout).ok());
            if let Some(file) = found.filter(|f| f.ends_with(".ttf") || f.ends_with(".otf")) {
                paths.push(file.into());
            }
        }
    }
    paths.into_iter().find_map(|p| std::fs::read(p).ok())
}

/// Fonts for `layout`. modem73 draws everything in monospace. The native
/// looks use the system's UI font for words, monospace stays for logs.
fn apply_fonts_for(ctx: &egui::Context, native: bool) {
    let mut fonts = egui::FontDefinitions::default();
    if native {
        if let Some(bytes) = system_ui_font() {
            fonts
                .font_data
                .insert("system-ui".into(), egui::FontData::from_owned(bytes));
            for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                if let Some(list) = fonts.families.get_mut(&family) {
                    list.insert(0, "system-ui".into());
                }
            }
        } else if let Some(prop) = fonts.families.get(&egui::FontFamily::Proportional).cloned() {
            // No system font found: words in egui's own sans, not monospace.
            fonts.families.insert(egui::FontFamily::Monospace, prop);
        }
    } else if let Some(mono) = fonts.families.get(&egui::FontFamily::Monospace).cloned() {
        fonts.families.insert(egui::FontFamily::Proportional, mono);
    }
    ctx.set_fonts(fonts);
}

impl GuiApp {
    /// Sets the window's fonts, colours and light or dark for the chosen
    /// layout and look. Setup calls it again when either changes.
    fn apply_look(&self, ctx: &egui::Context) {
        let native = self.layout != modem73::Layout::Modem73;
        apply_fonts_for(ctx, native);
        if !native {
            look::set_look(look::Look::Classic);
            look::set_dark(true);
            // Back to egui's own tight rows after a native look's spacing.
            ctx.all_styles_mut(|s| s.spacing = egui::style::Spacing::default());
            modem73::apply_visuals(ctx);
            return;
        }
        look::set_look(self.look);
        let base = {
            let mut s = (*ctx.style()).clone();
            s.interaction.selectable_labels = false;
            s.interaction.tooltip_delay = 0.0;
            s.interaction.show_tooltips_only_when_still = false;
            native_spacing(&mut s.spacing, self.look);
            s
        };
        for (theme, dark) in [(egui::Theme::Light, false), (egui::Theme::Dark, true)] {
            let mut style = base.clone();
            style.visuals = native_visuals(self.look, dark);
            ctx.set_style_of(theme, style);
        }
        ctx.set_theme(self.appearance.preference());
        look::set_dark(ctx.theme() == egui::Theme::Dark);
        macos_set_appearance(match self.appearance {
            look::Appearance::System => None,
            look::Appearance::Light => Some(false),
            look::Appearance::Dark => Some(true),
        });
    }
}

/// modem73 is always dark: keep the Mac's own controls (title bar, menus)
/// dark with it. The native looks follow the chosen appearance.
fn macos_force_dark_appearance() {
    if look::look() == look::Look::Classic {
        macos_set_appearance(Some(true));
    }
}

/// The Mac's window appearance: `None` follows System Settings.
#[cfg(target_os = "macos")]
fn macos_set_appearance(dark: Option<bool>) {
    use objc::runtime::Object;
    use objc::{class, msg_send, sel, sel_impl};
    unsafe {
        let app: *mut Object = msg_send![class!(NSApplication), sharedApplication];
        if app.is_null() {
            return;
        }
        let appearance: *mut Object = match dark {
            None => std::ptr::null_mut(),
            Some(dark) => {
                let raw: &[u8] = if dark {
                    b"NSAppearanceNameDarkAqua\0"
                } else {
                    b"NSAppearanceNameAqua\0"
                };
                let name: *mut Object =
                    msg_send![class!(NSString), stringWithUTF8String: raw.as_ptr()];
                if name.is_null() {
                    return;
                }
                msg_send![class!(NSAppearance), appearanceNamed: name]
            }
        };
        let _: () = msg_send![app, setAppearance: appearance];
    }
}

#[cfg(not(target_os = "macos"))]
fn macos_set_appearance(_dark: Option<bool>) {}

/// Tooltip next to the pointer whenever it is inside `response.rect`.
///
/// Ignores egui hover/scroll gates and child-widget covering, which otherwise
/// swallow `on_hover_text` in this layout (side panel + auto-scrolling chat).
fn hover_tip(response: &egui::Response, tip: impl Into<egui::WidgetText>) {
    let Some(pointer) = response.ctx.pointer_hover_pos() else {
        return;
    };
    if !response.rect.contains(pointer) {
        return;
    }
    let tip = tip.into();
    egui::Area::new(response.id.with("wcr_tip"))
        .kind(egui::UiKind::Tooltip)
        .order(egui::Order::Tooltip)
        .interactable(false)
        .constrain(true)
        .fixed_pos(pointer + egui::vec2(16.0, 18.0))
        .show(&response.ctx, |ui| {
            let classic = look::look() == look::Look::Classic;
            egui::Frame::none()
                .fill(if classic {
                    Color32::from_rgb(22, 22, 34)
                } else {
                    pal().bg
                })
                .stroke(hairline(if classic { pal().orange } else { pal().line }))
                .rounding(look::look().control_radius())
                .inner_margin(egui::Margin::symmetric(10.0, 8.0))
                .show(ui, |ui| {
                    ui.set_max_width(260.0);
                    ui.add(egui::Label::new(tip).wrap());
                });
        });
}

fn chrome(fill: Color32) -> egui::Frame {
    egui::Frame::none()
        .fill(fill)
        .stroke(hairline(pal().line))
        .inner_margin(egui::Margin::symmetric(12.0, 8.0))
        .rounding(0.0)
}

fn hair_btn(label: &str, color: Color32) -> egui::Button<'_> {
    egui::Button::new(RichText::new(label).color(color).monospace())
        .fill(btn_fill())
        .stroke(btn_stroke(color))
}

/// A button's fill: see-through in modem73's shared screens, the look's
/// own button colour in the native looks.
fn btn_fill() -> Color32 {
    if look::look() == look::Look::Classic {
        Color32::TRANSPARENT
    } else {
        pal().control
    }
}

/// A button's outline: the given colour in modem73's shared screens, the
/// look's quiet edge in the native looks (the text keeps the colour).
fn btn_stroke(color: Color32) -> Stroke {
    if look::look() == look::Look::Classic {
        hairline(color)
    } else {
        hairline(pal().line)
    }
}

enum IrcEvent {
    Line(ChatLine),
    Status(String),
    /// A note for the direct chat with `peer` (encryption key swaps).
    PeerNote {
        peer: String,
        text: String,
    },
    Delivery {
        msgid: String,
        state: String,
        tries: u32,
        /// How the receipt behind an `[ok]` came back (`rf`, `inet`, `lan`).
        via: Option<String>,
        /// A long message: how far each piece got (#365, #403).
        parts: Option<crate::chat_line::Sending>,
    },
    /// A file transfer moved along: the bar to show on line `msgid`.
    FileProgress {
        msgid: String,
        bar: String,
    },
    Joined(String),
    Invited {
        from: String,
        channel: String,
    },
    Parted {
        nick: String,
        channel: String,
    },
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct GuiSession {
    #[serde(default = "default_active_channel")]
    active_channel: String,
    #[serde(default = "default_joined")]
    joined: Vec<String>,
    #[serde(default)]
    members: HashMap<String, Vec<String>>,
    /// Direct chats by the other station's callsign, newest first.
    #[serde(default)]
    direct: Vec<String>,
}

fn default_active_channel() -> String {
    "#bulletin".into()
}

fn default_joined() -> Vec<String> {
    vec!["#bulletin".into()]
}

impl Default for GuiSession {
    fn default() -> Self {
        Self {
            active_channel: default_active_channel(),
            joined: default_joined(),
            members: HashMap::new(),
            direct: Vec::new(),
        }
    }
}

fn session_path() -> PathBuf {
    config::default_config_dir().join("gui-session.json")
}

fn load_session() -> GuiSession {
    let path = session_path();
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return GuiSession::default();
    };
    let mut s: GuiSession = serde_json::from_str(&raw).unwrap_or_default();
    if s.joined.is_empty() {
        s.joined = default_joined();
    }
    if !s.joined.iter().any(|c| c.eq_ignore_ascii_case("#bulletin")) {
        s.joined.insert(0, "#bulletin".into());
    }
    s.direct = s
        .direct
        .into_iter()
        .map(|c| c.trim().to_ascii_uppercase())
        .filter(|c| Callsign::parse(c).is_ok())
        .collect();
    s.direct.dedup();
    let active = s.active_channel.trim().to_ascii_uppercase();
    if crate::chat_line::is_direct(&active) && s.direct.contains(&active) {
        s.active_channel = active;
    } else {
        s.active_channel = crate::slash::normalize_channel(&s.active_channel);
        if s.active_channel.len() < 2 {
            s.active_channel = "#bulletin".into();
        }
    }
    s.joined = s
        .joined
        .into_iter()
        .map(|c| crate::slash::normalize_channel(&c))
        .filter(|c| c.len() >= 2)
        .collect();
    s.joined.sort();
    s.joined.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    let mut members = HashMap::new();
    for (k, v) in s.members {
        let key = crate::slash::normalize_channel(&k);
        members.entry(key).or_insert_with(Vec::new).extend(v);
    }
    s.members = members;
    if !crate::chat_line::is_direct(&s.active_channel)
        && !s
            .joined
            .iter()
            .any(|c| c.eq_ignore_ascii_case(&s.active_channel))
    {
        s.joined.push(s.active_channel.clone());
    }
    s
}

fn save_session(
    active: &str,
    joined: &[String],
    members: &HashMap<String, Vec<String>>,
    direct: &[String],
) {
    let _ = config::ensure_dirs();
    let s = GuiSession {
        active_channel: active.to_string(),
        joined: joined.to_vec(),
        members: members.clone(),
        direct: direct.to_vec(),
    };
    if let Ok(raw) = serde_json::to_string_pretty(&s) {
        let _ = std::fs::write(session_path(), raw);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CenterView {
    Chat,
    Email,
    /// Every frame heard or sent on air, read only (#243).
    Traffic,
    /// The station map (Tobias 2026-12-04, in place of the website's).
    Map,
}

/// One email being sent. The send window stays up, and the rest of the app
/// stays out of reach, until this is done.
struct MailSend {
    id: String,
    to: String,
    subject: String,
    /// Radio+ keys chunks to a gateway; otherwise the station posts to the hub.
    rf: bool,
    /// Planned airtime of the first burst, from the confirm box.
    airtime: f64,
    started: Instant,
    sent_at: Option<Instant>,
    /// Last time the station answered about this mail.
    heard: Instant,
    row: Option<crate::mail::MailRow>,
    /// Chunks keyed on the air so far (big mail, live from the station).
    keyed: u32,
    /// Cancel was pressed; the station is told once.
    cancelled: bool,
    step: crate::mail::SendStep,
    /// A send from compose clears To, subject and body once it succeeds; a
    /// Retry of an older mail leaves compose alone.
    from_compose: bool,
}

/// A Radio+ Get under way: the gateway sends the mail back in chunks.
struct MailGet {
    from: String,
    subject: String,
    step: crate::mail::SendStep,
    /// The fetched mail's Inbox row, once it is in, for the Open button.
    mail_id: String,
}

/// The last mail that came in, for the clickable "new mail" alert.
#[derive(Clone, Debug, PartialEq, Eq)]
struct NewMail {
    id: String,
    from: String,
    subject: String,
}

impl NewMail {
    /// The `newest` object of `GET /mail/tab`.
    fn from_tab(tab: &serde_json::Value) -> Option<Self> {
        let n = tab.get("newest")?;
        let text = |k: &str| n.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
        let id = text("id");
        (!id.is_empty()).then(|| Self {
            id,
            from: text("from_addr"),
            subject: text("subject"),
        })
    }

    /// "New mail from A: subject", for the alert and the system notification.
    fn line(&self) -> String {
        let subject = if self.subject.trim().is_empty() {
            "(no subject)"
        } else {
            self.subject.trim()
        };
        format!("New mail from {}: {subject}", self.from)
    }
}

/// The station stopped answering about a send for this long.
const MAIL_SEND_SILENT: Duration = Duration::from_secs(30);

#[derive(Clone)]
struct MailConfirm {
    kind: &'static str,
    to: String,
    subject: String,
    bytes: usize,
    ids: Vec<String>,
}

struct GuiApp {
    callsign: String,
    grid: String,
    grid_note: String,
    grid_overwrite: bool,
    grid_rx: Option<Receiver<Option<crate::grid::DetectedGrid>>>,
    path: usize,
    /// Supported radio picked in setup (index into [`RADIOS`]).
    radio: Option<usize>,
    /// CAT serial port for a supported CAT radio.
    cat_port: String,
    com_port: String,
    /// Bluetooth radio chosen in setup (VR-N76 / UV-PRO / GA-5WB).
    bt_found: Option<crate::tnc::BtDevice>,
    bt_note: String,
    bt_rx: Option<Receiver<crate::tnc::FindOutcome>>,
    bt_name: String,
    /// Serial path for a KISS TNC on a port (`COM7`, `/dev/rfcomm0`).
    serial_path: String,
    /// USB GPS receiver port; empty for none.
    gps_port: String,
    /// Setup's "Web page": run `wcr web --page-only` beside the station.
    web_page: bool,
    /// A new web page password typed in setup (empty: keep the saved one).
    web_password: String,
    /// wcr.toml already has a web page password.
    web_has_password: bool,
    /// The running web page (`wcr web --page-only`), when the option is on.
    web_child: Option<Child>,
    rigctl: String,
    audio_input: String,
    audio_output: String,
    hw: Option<HardwareProbe>,
    hw_rx: Option<Receiver<HardwareProbe>>,
    /// Re-open the setup panel from the toolbar to change the radio path.
    show_setup: bool,
    error: String,
    draft: String,
    chat: Vec<ChatLine>,
    status: Option<StatusSnapshot>,
    /// The encryption warning is open; what to switch on once accepted.
    enc_warning: Option<EncAsk>,
    /// The New mail padlock; `None` follows the station default.
    mail_sealed: Option<bool>,
    node: Option<Child>,
    /// Last lines from the node process. The GUI used to discard these, so a
    /// start that exited stayed on "station starting…".
    node_log: Arc<Mutex<String>>,
    node_log_done: Arc<AtomicBool>,
    node_started: Option<Instant>,
    station_pending: bool,
    station_warned: bool,
    last_poll: Instant,
    irc_tx: Option<Sender<String>>,
    irc_rx: Option<Receiver<IrcEvent>>,
    auto_started: bool,
    palette_i: usize,
    /// The draft as the command picker left it, with its placeholder
    /// selected: Return on it untouched selects the placeholder again
    /// instead of sending `/invite CALLSIGN`.
    placeholder_draft: Option<(String, usize, usize)>,
    /// A selection for the chat box, set when the picker fills it and
    /// applied at the start of the next frame.
    input_select: Option<(usize, usize)>,
    confirm_radio: bool,
    /// A callsign clicked in a HEARD list: "Open a private chat with it?"
    /// waits for Open or Cancel (#403).
    chat_ask: Option<String>,
    tray: Option<TrayIcon>,
    tray_show: MenuId,
    tray_stop: MenuId,
    tray_quit: MenuId,
    tray_icon_key: i8,
    allow_close: bool,
    user_stopped: bool,
    /// Updates and restarts (#280).
    software: software::Software,
    active_channel: String,
    joined: Vec<String>,
    chan_new: String,
    /// The key that explains the marks after each line.
    show_key: bool,
    invite_draft: String,
    members: HashMap<String, Vec<String>>,
    /// Direct chats by callsign, newest first, and their unread counts.
    direct: Vec<String>,
    direct_unread: HashMap<String, u32>,
    /// Callsign typed into the "direct" row.
    direct_new: String,
    /// Optimistic dial frequency until /status catches up after /qsy.
    freq_pending: Option<u32>,
    /// A saved preset change the station is applying by restarting modem73:
    /// when it was saved, and whether the restart was seen under way.
    restart_watch: Option<(Instant, bool)>,
    /// Last FREQ-list row picked (keeps CB region/mode when several share a kHz).
    freq_pick_last: Option<crate::band::CallingFreq>,
    /// RX gain / TX level slider values the operator just set, shown until
    /// /status catches up (#241).
    rx_held: Option<(f32, Instant)>,
    /// The keys and commands help: collapsed by default; open, it takes the
    /// whole left column (Tobias 2026-11-06).
    help_open: bool,
    tx_held: Option<(f32, Instant)>,
    /// Channels already JOINed on the current IRC connection (avoid duplicate history).
    irc_joined: Vec<String>,
    /// Skip OS notifications while IRC history is replaying after connect.
    irc_connected_at: Option<Instant>,
    center: CenterView,
    mail_folder: String,
    mail_to: String,
    mail_subject: String,
    mail_body: String,
    /// Files dropped on the Email screen, in order, each attached or
    /// refused (QA #365 rc13: a second file used to replace the first).
    /// While one is refused, Send is blocked: a mail never goes without a
    /// file quietly (QA #365).
    mail_picks: Vec<MailPick>,
    /// The limit the files were checked against: a preset or mode change
    /// checks them again, both ways, so Send opens up without dropping
    /// them again (QA #365 rc12).
    mail_picks_limit: Option<crate::mail::attach::Limit>,
    /// The compose hint, worked out once per change: a 512 KB file makes it
    /// too slow to work out every frame.
    mail_hint_cache: Option<(u64, String)>,
    mail_hold: bool,
    mail_send: Option<MailSend>,
    mail_toast: String,
    mail_toast_warn: bool,
    mail_notice: String,
    mail_open: Option<crate::mail::MailView>,
    /// Rooms whose one-line note (macOS look) the operator closed.
    hint_closed: std::collections::HashSet<String>,
    /// macOS On air: which kinds of frame show (All, Chat, Beacons, Mail).
    traffic_filter: usize,
    /// The compose form is open (New, Reply, Re-send or a dropped file).
    mail_compose: bool,
    /// The Email settings panel under the gear is open.
    mail_settings: bool,
    mail_rows: Vec<crate::mail::MailView>,
    /// The folder `mail_rows` was fetched for. Another folder's rows never
    /// show under a tab.
    mail_rows_folder: String,
    mail_waiting: Vec<crate::mail::WaitHeader>,
    mail_get: Option<MailGet>,
    /// Mail that came in and is not read yet: the alert that opens it.
    mail_new: Option<NewMail>,
    mail_confirm: Option<MailConfirm>,
    mail_unread: u64,
    mail_gateway: String,
    /// Radio+ picks its mail gateway by asking (#275). On by default.
    mail_auto: bool,
    /// The mode saved in wcr.toml, for setup while the station is stopped.
    saved_mode: Mode,
    copy_addr: String,
    copy_code: String,
    copy_note: String,
    /// The copy-to state from `GET /mail/copy`, read when the Email tab opens.
    copy_state: String,
    copy_loaded: bool,
    /// A copy-to save or confirm still waiting on the hub.
    copy_rx: Option<Receiver<CopyReply>>,
    last_mail_poll: Instant,
    /// The all-traffic monitor's rows (newest last) and the last row number.
    traffic: Vec<serde_json::Value>,
    traffic_last: u64,
    last_traffic_poll: Instant,
    /// `[ui] layout`: the native window or the modem73-style one.
    layout: modem73::Layout,
    /// `[ui] look` and `[ui] appearance`: how the native layout is drawn.
    look: look::Look,
    appearance: look::Appearance,
    /// State only the modem73 layout uses (ACTIVITY samples, ON AIR filter).
    m73: modem73::State,
    /// The Map screen's place, tiles and stations.
    map: map::MapState,
}

/// A copy-to save or confirm, answered off the UI thread.
enum CopyReply {
    Saved(std::result::Result<serde_json::Value, String>),
    Confirmed(std::result::Result<serde_json::Value, String>),
}

impl GuiApp {
    fn new() -> Self {
        let cfg_ui = Config::load(&Config::active_path())
            .map(|c| c.ui)
            .unwrap_or_default();
        let form = load_form();
        let session = load_session();
        let need_grid = form.grid.is_empty();
        let bt_found =
            crate::tnc::bluetooth::parse_addr(&form.bt_addr).map(|addr| crate::tnc::BtDevice {
                name: form.bt_name.clone(),
                addr,
                paired: true,
                connected: false,
            });
        let mut app = Self {
            callsign: form.callsign,
            grid: form.grid,
            grid_note: if need_grid {
                "detecting from IP…".into()
            } else {
                String::new()
            },
            grid_overwrite: false,
            grid_rx: if need_grid {
                Some(spawn_grid_detect())
            } else {
                None
            },
            path: form.path,
            radio: form.radio,
            cat_port: form.cat_port,
            com_port: form.com_port,
            bt_found,
            bt_note: String::new(),
            bt_rx: None,
            bt_name: if form.bt_name.is_empty() {
                "VR-N76".into()
            } else {
                form.bt_name
            },
            serial_path: form.serial,
            gps_port: form.gps_port,
            web_page: form.web_page,
            web_password: String::new(),
            web_has_password: form.web_has_password,
            web_child: None,
            rigctl: form.rigctl,
            audio_input: form.audio_input,
            audio_output: form.audio_output,
            hw: None,
            hw_rx: None,
            show_setup: false,
            error: String::new(),
            draft: String::new(),
            chat: Vec::new(),
            status: None,
            enc_warning: None,
            mail_sealed: None,
            node: None,
            node_log: Arc::new(Mutex::new(String::new())),
            node_log_done: Arc::new(AtomicBool::new(true)),
            node_started: None,
            station_pending: false,
            station_warned: false,
            last_poll: Instant::now() - Duration::from_secs(2),
            irc_tx: None,
            irc_rx: None,
            auto_started: false,
            palette_i: 0,
            placeholder_draft: None,
            input_select: None,
            confirm_radio: false,
            chat_ask: None,
            tray: None,
            tray_show: MenuId::new(""),
            tray_stop: MenuId::new(""),
            tray_quit: MenuId::new(""),
            tray_icon_key: 0,
            allow_close: false,
            // After an update restart, the station comes back as it was.
            user_stopped: software::station_was_stopped(),
            software: software::Software::start(),
            active_channel: session.active_channel,
            joined: session.joined,
            chan_new: String::new(),
            show_key: false,
            invite_draft: String::new(),
            members: session.members,
            direct: session.direct,
            direct_unread: HashMap::new(),
            direct_new: String::new(),
            freq_pending: None,
            restart_watch: None,
            freq_pick_last: None,
            rx_held: None,
            help_open: false,
            tx_held: None,
            irc_joined: Vec::new(),
            irc_connected_at: None,
            center: CenterView::Chat,
            mail_folder: "inbox".into(),
            mail_to: String::new(),
            mail_subject: String::new(),
            mail_body: String::new(),
            mail_picks: Vec::new(),
            mail_picks_limit: None,
            mail_hint_cache: None,
            mail_hold: false,
            mail_send: None,
            mail_toast: String::new(),
            mail_toast_warn: false,
            mail_notice: String::new(),
            mail_open: None,
            hint_closed: Default::default(),
            traffic_filter: 0,
            mail_compose: false,
            mail_settings: false,
            mail_rows: Vec::new(),
            mail_rows_folder: String::new(),
            mail_waiting: Vec::new(),
            mail_get: None,
            mail_new: None,
            mail_confirm: None,
            mail_unread: 0,
            mail_gateway: form.mail_gateway,
            mail_auto: form.mail_auto,
            saved_mode: form.mode,
            copy_addr: String::new(),
            copy_code: String::new(),
            copy_note: String::new(),
            copy_state: String::new(),
            copy_loaded: false,
            copy_rx: None,
            last_mail_poll: Instant::now() - Duration::from_secs(5),
            traffic: Vec::new(),
            traffic_last: 0,
            last_traffic_poll: Instant::now() - Duration::from_secs(5),
            layout: modem73::Layout::chosen(),
            look: look::Look::parse(&cfg_ui.look),
            appearance: look::Appearance::parse(&cfg_ui.appearance),
            m73: modem73::State::default(),
            map: map::MapState::default(),
        };
        app.install_tray();
        crate::service::soften_keep_alive();
        app
    }

    fn persist_session(&self) {
        save_session(
            &self.active_channel,
            &self.joined,
            &self.members,
            &self.direct,
        );
    }

    fn configured(&self) -> bool {
        Config::active_path().is_file() && Callsign::parse(&self.callsign).is_ok()
    }

    /// Leaving the setup page (a nav link, Back) saves it first, so a change
    /// made without pressing Save and start is not lost (Tobias, #284).
    /// Stays on the page, with the reason, when the form cannot be saved.
    fn leave_setup(&mut self) {
        if !self.show_setup || !self.configured() {
            self.show_setup = false;
            return;
        }
        let path = Config::active_path();
        let before = std::fs::read_to_string(&path).unwrap_or_default();
        let before_cfg = Config::load(&path).ok();
        self.save_setup();
        if !self.error.is_empty() {
            return;
        }
        self.show_setup = false;
        let after_cfg = Config::load(&path).ok();
        // The web page starts and stops on its own: a change to [web] alone
        // needs no station restart.
        let only_web = match (&before_cfg, &after_cfg) {
            (Some(b), Some(a)) => {
                let mut a = a.clone();
                a.web = b.web.clone();
                toml::to_string(&a).ok() == toml::to_string(b).ok()
            }
            _ => false,
        };
        let changed = std::fs::read_to_string(&path).unwrap_or_default() != before;
        if changed && !only_web && self.status.is_some() {
            // A preset or other modem setting: the station restarts modem73
            // by itself once the radio is idle (#365 rc4).
            let modem_only = before_cfg.zip(after_cfg).is_some_and(|(b, a)| {
                crate::modem::supervise::only_restart_settings_differ(&b, &a)
            });
            self.error = if modem_only {
                self.restart_watch = Some((Instant::now(), false));
                RESTARTING_NOTE.into()
            } else {
                "Setup saved. Stop and start the station to use the new settings.".into()
            };
        }
    }

    /// Replace "Restarting modem…" once the station says how the restart
    /// went (QA #365): "now running <preset>" for a few seconds, or the
    /// failure. The note never outlives the restart.
    fn follow_modem_restart(&mut self) {
        let Some((asked, seen)) = self.restart_watch else {
            return;
        };
        if self.error != RESTARTING_NOTE && !self.error.starts_with(NOW_RUNNING) {
            self.restart_watch = None;
            return;
        }
        let Some(s) = self.status.as_ref() else {
            return;
        };
        match restart_follow(s, seen, asked.elapsed()) {
            RestartFollow::Wait { seen } => self.restart_watch = Some((asked, seen)),
            RestartFollow::Done(text) => {
                if self.error == RESTARTING_NOTE {
                    self.error = text;
                    // Clear "now running" a few seconds later.
                    self.restart_watch = Some((Instant::now(), true));
                } else if asked.elapsed() > Duration::from_secs(6) {
                    self.error.clear();
                    self.restart_watch = None;
                }
            }
            RestartFollow::Failed(text) => {
                self.error = text;
                self.restart_watch = None;
            }
        }
    }

    fn save_setup(&mut self) {
        self.error.clear();
        if let Err(e) = Callsign::parse(&self.callsign) {
            self.error = e.to_string();
            return;
        }
        if !self.grid.is_empty() {
            if let Err(e) = crate::grid::normalize(&self.grid) {
                self.error = e.to_string();
                return;
            }
        }
        let mut cfg = if Config::active_path().is_file() {
            Config::load(&Config::active_path()).unwrap_or_default()
        } else {
            Config::default()
        };
        cfg.callsign = self.callsign.trim().to_ascii_uppercase();
        cfg.grid = self.grid.trim().to_ascii_uppercase();
        cfg.ui.layout = self.layout.key().into();
        cfg.ui.appearance = self.appearance.key().into();
        cfg.gps.port = self.gps_port.trim().to_string();
        if !self.web_password.is_empty() {
            match crate::web::hash_password(&self.web_password) {
                Ok(hash) => cfg.web.password_hash = hash,
                Err(e) => {
                    self.error = format!("Web page password: {e}");
                    return;
                }
            }
        }
        if self.web_page && cfg.web.password_hash.trim().is_empty() {
            self.error = "Web page: set a password first, so only you can use it.".into();
            return;
        }
        let web_changed = cfg.web.run_with_app != self.web_page || !self.web_password.is_empty();
        cfg.web.run_with_app = self.web_page;
        match self.path {
            0 => {
                cfg.mode = Mode::Internet;
                cfg.modem.manage = false;
                cfg.modem.ptt = "none".into();
            }
            1 => {
                cfg.mode = Mode::InternetRadio;
                cfg.modem.ptt = "digirig".into();
                cfg.modem.preset = Preset::VhfFm.as_str().into();
                cfg.modem.com_port = self.com_port.clone();
                cfg.modem.com_line = "rts".into();
            }
            2 => {
                cfg.mode = Mode::InternetRadio;
                cfg.modem.ptt = "vox".into();
                cfg.modem.preset = Preset::VoxSafe.as_str().into();
                cfg.modem.vox_lead_ms = Preset::VOX_SAFE_LEAD_MS;
                cfg.modem.vox_tail_ms = Preset::VOX_SAFE_TAIL_MS;
            }
            3 => {
                cfg.mode = Mode::InternetRadio;
                cfg.modem.backend = "modem73".into();
                cfg.modem.ptt = "rigctl".into();
                cfg.modem.preset = Preset::HfGood.as_str().into();
                cfg.modem.rigctl = self.rigctl.trim().to_string();
                cfg.rig.enabled = true;
            }
            SUPPORTED_CAT => {
                let Some(r) = self.radio.map(|i| &RADIOS[i]) else {
                    self.error = "pick a radio".into();
                    return;
                };
                if self.cat_port.trim().is_empty() {
                    self.error = "pick the radio's CAT port (COM5 or /dev/ttyUSB0)".into();
                    return;
                }
                r.apply(&mut cfg);
                cfg.modem.hamlib_device = self.cat_port.trim().to_string();
            }
            4 | BT_AUDIO => {
                cfg.mode = Mode::InternetRadio;
                if self.path == BT_AUDIO {
                    cfg.modem.backend = "modem73".into();
                    cfg.modem.manage = true;
                    cfg.modem.ptt = "bluetooth".into();
                    cfg.modem.preset = Preset::VhfFm.as_str().into();
                } else {
                    cfg.modem.backend = "bluetooth".into();
                    cfg.modem.manage = false;
                    cfg.modem.ptt = "tnc".into();
                    cfg.modem.preset = Preset::Afsk1200.as_str().into();
                }
                match &self.bt_found {
                    Some(dev) => {
                        cfg.tnc.bt_name = dev.short_name();
                        cfg.tnc.bt_addr = dev.addr_str();
                    }
                    None => {
                        // No device picked yet: the node will look for a paired radio by name.
                        cfg.tnc.bt_name = if self.bt_name.trim().is_empty() {
                            "VR-N76".into()
                        } else {
                            self.bt_name.trim().to_string()
                        };
                        cfg.tnc.bt_addr.clear();
                    }
                }
            }
            5 => {
                if self.serial_path.trim().is_empty() {
                    self.error = "enter the TNC serial port (COM7 or /dev/rfcomm0)".into();
                    return;
                }
                cfg.mode = Mode::InternetRadio;
                cfg.modem.backend = "serial".into();
                cfg.modem.manage = false;
                cfg.modem.ptt = "tnc".into();
                cfg.modem.preset = Preset::Afsk1200.as_str().into();
                cfg.tnc.serial = self.serial_path.trim().to_string();
            }
            _ => {}
        }
        if matches!(self.path, 1 | 2) {
            cfg.modem.backend = "modem73".into();
            cfg.modem.manage = true;
        }
        match self.radio.map(|i| &RADIOS[i]) {
            // Digirig or VOX radio: the generic path above, with this radio's preset.
            Some(r) if matches!(self.path, 1 | 2) => r.apply(&mut cfg),
            Some(r) => cfg.modem.radio = r.name.into(),
            None => cfg.modem.radio.clear(),
        }
        if matches!(self.path, 1 | 2 | 3 | SUPPORTED_CAT) {
            cfg.modem.audio_input = self.audio_input.trim().to_string();
            cfg.modem.audio_output = self.audio_output.trim().to_string();
        } else if self.path == BT_AUDIO {
            // The sound goes over wcr's Bluetooth link, never a sound card
            // (QA #284: the Mac's built-in devices were left in the file).
            cfg.modem.audio_input.clear();
            cfg.modem.audio_output.clear();
        }
        // A radio setup saved again keeps Radio or Radio+: setup picks how the
        // station reaches the air, the main page picks the mode.
        if self.path != 0 && matches!(self.saved_mode, Mode::Radio | Mode::RadioPlus) {
            cfg.mode = self.saved_mode;
        }
        // Kept whatever the mode, so Radio+ finds it again (#274).
        cfg.mail.gateway = self.mail_gateway.trim().to_ascii_uppercase();
        cfg.mail.auto = Some(self.mail_auto);
        if fetch_status().is_some() {
            let body = serde_json::json!({
                "gateway": cfg.mail.gateway,
                "auto": self.mail_auto,
            })
            .to_string();
            let _ = mail_http("POST", "/mail/gateway", Some(&body));
        }
        self.saved_mode = cfg.mode;
        cfg.ui.theme = "tron".into();
        // The dial is set from FREQ on the main page; setup only seeds a first
        // one, or replaces one the chosen radio cannot use (#232, #233).
        let mut dial_note = None;
        if self.path != 0 {
            match self.radio.map(|i| &RADIOS[i]) {
                Some(r) => {
                    let (khz, note) = r.dial_for(cfg.rf.frequency_khz);
                    cfg.rf.frequency_khz = khz;
                    dial_note = note;
                }
                None if cfg.rf.frequency_khz == 0 => {
                    cfg.rf.frequency_khz = if self.path == 3 { 7045 } else { 144950 };
                }
                None => {}
            }
        }
        if let Err(e) = config::ensure_dirs() {
            self.error = e.to_string();
            return;
        }
        let path = Config::active_path();
        let backup = match config::backup_before_setup(&path) {
            Ok(b) => b,
            Err(e) => {
                self.error = format!("could not back up {}: {e}", path.display());
                return;
            }
        };
        if let Err(e) = cfg.save(&path) {
            self.error = e.to_string();
            return;
        }
        let _ = crate::weechat_app::configure(&path);
        self.chat
            .push(ChatLine::sys(format!("saved {}", path.display()), ""));
        if let Some(b) = backup {
            self.chat.push(ChatLine::sys(
                format!("previous settings kept in {}", b.display()),
                "",
            ));
        }
        if let Some(note) = dial_note {
            self.chat.push(ChatLine::sys(note, ""));
        }
        self.web_password.clear();
        self.web_has_password = !cfg.web.password_hash.trim().is_empty();
        if web_changed {
            // A new password or the option switched: the page starts again
            // on the saved settings.
            self.stop_web_page();
            self.sync_web_page();
        }
    }

    /// Setup's "Web page": the page runs while the station is wanted on,
    /// and stops with it.
    fn sync_web_page(&mut self) {
        if let Some(c) = self.web_child.as_mut() {
            if matches!(c.try_wait(), Ok(Some(_))) {
                self.web_child = None;
            }
        }
        let want = self.web_page && !self.user_stopped;
        if !want {
            self.stop_web_page();
            return;
        }
        if self.web_child.is_some() {
            return;
        }
        match spawn_web_page() {
            Ok(child) => {
                self.web_child = Some(child);
                self.chat.push(ChatLine::sys(
                    format!("web page on: {}", web_page_addresses().join("  ")),
                    "",
                ));
            }
            Err(e) => self.error = format!("Web page: {e}"),
        }
    }

    fn stop_web_page(&mut self) {
        if let Some(mut c) = self.web_child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    fn start_station(&mut self) {
        self.error.clear();
        self.user_stopped = false;
        self.sync_web_page();
        if fetch_status().is_some() {
            self.connect_chat();
            return;
        }
        crate::service::stop_job();
        if let Ok(mut log) = self.node_log.lock() {
            log.clear();
        }
        self.node_log_done.store(false, Ordering::SeqCst);
        match spawn_node(self.node_log.clone(), self.node_log_done.clone()) {
            Ok(child) => {
                OWN_NODE.store(child.id(), Ordering::SeqCst);
                self.node = Some(child);
                self.node_started = Some(Instant::now());
                self.station_pending = true;
                self.station_warned = false;
                self.chat.push(ChatLine::sys("station starting…", ""));
            }
            Err(e) => self.error = e.to_string(),
        }
    }

    fn stop_station(&mut self) {
        self.user_stopped = true;
        self.stop_web_page();
        crate::service::stop_job();
        if let Some(mut c) = self.node.take() {
            OWN_NODE.store(0, Ordering::SeqCst);
            stop_node_child(&mut c);
        }
        stop_attached_station();
        self.irc_tx = None;
        self.irc_rx = None;
        self.irc_joined.clear();
        self.status = None;
        self.node_started = None;
        self.station_pending = false;
        self.station_warned = false;
        self.chat.push(ChatLine::sys("station stopped", ""));
        if let Some(tray) = &self.tray {
            let _ = tray.set_tooltip(Some("WeeChat Radio: station stopped"));
        }
    }

    fn show_window(&self, ctx: &egui::Context) {
        bring_window_front(ctx);
    }

    fn hide_to_tray(&mut self, ctx: &egui::Context) {
        ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        if let Some(tray) = &self.tray {
            let tip = if self.status.is_some() {
                "WeeChat Radio: station running"
            } else {
                "WeeChat Radio"
            };
            let _ = tray.set_tooltip(Some(tip));
        }
    }

    fn quit_app(&mut self, ctx: &egui::Context) {
        self.allow_close = true;
        self.stop_station();
        crate::service::forget_login_agent();
        drop(self.tray.take());
        ctx.send_viewport_cmd(ViewportCommand::Close);
        force_quit();
    }

    fn install_tray(&mut self) {
        #[cfg(all(target_os = "linux", feature = "desktop"))]
        {
            if gtk::init().is_err() {
                tracing::warn!("system tray unavailable (GTK init failed)");
                return;
            }
        }
        let show = MenuItem::new("Show window", true, None);
        let stop = MenuItem::new("Stop station", true, None);
        let quit = MenuItem::new("Quit", true, None);
        self.tray_show = show.id().clone();
        self.tray_stop = stop.id().clone();
        self.tray_quit = quit.id().clone();
        let _ = TRAY_SHOW_ID.set(self.tray_show.clone());
        let _ = TRAY_STOP_ID.set(self.tray_stop.clone());
        let _ = TRAY_QUIT_ID.set(self.tray_quit.clone());
        start_tray_watch();
        let menu = Menu::new();
        if menu
            .append_items(&[&show, &stop, &PredefinedMenuItem::separator(), &quit])
            .is_err()
        {
            return;
        }
        let (rgba, w, h) = raster_mark(32, [125, 155, 255], true, true);
        let Ok(icon) = tray_icon::Icon::from_rgba(rgba, w, h) else {
            return;
        };
        match TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("WeeChat Radio")
            .with_icon(icon)
            .build()
        {
            Ok(tray) => self.tray = Some(tray),
            Err(_) => {}
        }
    }

    fn poll_tray(&mut self, ctx: &egui::Context) {
        let _ = GUI_CTX.set(ctx.clone());
        match TRAY_ACTION.swap(0, Ordering::SeqCst) {
            1 => self.show_window(ctx),
            2 => self.stop_station(),
            _ => {}
        }
        if ctx.input(|i| i.viewport().close_requested()) {
            if self.allow_close || self.tray.is_none() {
                self.allow_close = true;
                force_quit();
            } else {
                self.hide_to_tray(ctx);
            }
        }
    }

    fn poll_node(&mut self) {
        if self.user_stopped {
            return;
        }
        let exited = self
            .node
            .as_mut()
            .and_then(|child| child.try_wait().ok().flatten());
        if exited.is_some() && !self.node_log_done.load(Ordering::SeqCst) {
            return;
        }
        if let Some(status) = exited {
            let log = self.node_log.lock().map(|g| g.clone()).unwrap_or_default();
            let msg = station_exit_message(status.code(), &log);
            OWN_NODE.store(0, Ordering::SeqCst);
            self.node = None;
            self.node_started = None;
            self.station_pending = false;
            self.error = msg.clone();
            self.replace_station_line(&msg);
            return;
        }
        if self.status.is_some() {
            if self.station_pending {
                self.station_pending = false;
                self.station_warned = false;
                self.replace_station_line("station up");
            }
            return;
        }
        let stalled = self
            .node_started
            .is_some_and(|t| t.elapsed() > Duration::from_secs(12));
        if self.node.is_some() && self.station_pending && stalled && !self.station_warned {
            self.station_warned = true;
            self.replace_station_line(
                "station is still starting (the local status port is not open yet)",
            );
        }
    }

    fn replace_station_line(&mut self, msg: &str) {
        self.chat.retain(|l| !is_station_progress(&l.text));
        self.chat.push(ChatLine::sys(msg, ""));
    }

    fn connect_chat(&mut self) {
        if self.irc_tx.is_some() {
            return;
        }
        let nick = self.callsign.trim().to_ascii_uppercase();
        if nick.is_empty() {
            return;
        }
        self.irc_joined.clear();
        let channels = self.joined.clone();
        let (out_tx, out_rx) = mpsc::channel::<String>();
        let (ev_tx, ev_rx) = mpsc::channel::<IrcEvent>();
        std::thread::spawn(move || irc_session(nick, channels, out_rx, ev_tx));
        self.irc_tx = Some(out_tx);
        self.irc_rx = Some(ev_rx);
        self.irc_joined = self.joined.clone();
        self.irc_connected_at = Some(Instant::now());
    }

    fn send_chat(&mut self) {
        if let Some((draft, a, b)) = self.placeholder_draft.take() {
            if draft == self.draft {
                self.input_select = Some((a, b));
                self.placeholder_draft = Some((draft, a, b));
                return;
            }
        }
        // The box shows emoji as :names:; what goes out is the emoji (#365 rc4).
        let text = emoji_names::from_names(self.draft.trim());
        if text.is_empty() {
            return;
        }
        self.draft.clear();
        if text.starts_with('/') {
            self.send_line(&text.replace(['\r', '\n'], " "));
            return;
        }
        // One line, however long: the station cuts it into tagged pieces
        // and the chat shows it as one message with a progress bar (#365).
        self.send_line(&text.replace(['\r', '\n'], " "));
    }

    fn send_cmd(&mut self, cmd: &str) {
        self.send_line(cmd);
    }

    /// One IRC line straight to the station, with no chat echo.
    fn send_irc(&self, line: &str) {
        if let Some(tx) = &self.irc_tx {
            let _ = tx.send(line.to_string());
        }
    }

    /// A file dropped on the window goes to the open direct chat as `/file`
    /// (4 KB max, vhf-fm, vhf-fast or afsk-1200; the station checks and says why not).
    fn take_dropped_files(&mut self, ctx: &egui::Context) {
        let hovering = ctx.input(|i| !i.raw.hovered_files.is_empty());
        let dropped: Vec<std::path::PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        let email = self.center == CenterView::Email;
        let direct =
            !self.active_channel.is_empty() && !self.active_channel.starts_with(['#', '&']);
        if hovering {
            let text = if email {
                format!(
                    "drop to attach to this mail. {}",
                    self.mail_attach_limit().line()
                )
            } else if direct {
                format!(
                    "drop to send to {} (up to {}, VHF/UHF only; pictures shrink to fit, vhf-fast)",
                    self.active_channel.to_ascii_uppercase(),
                    crate::proto::file::human_size(crate::proto::file::FILE_MAX_BYTES)
                )
            } else {
                "open a direct chat first: files go to one station".to_string()
            };
            let painter = ctx.layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::new("file-drop"),
            ));
            let rect = ctx.screen_rect();
            painter.rect_filled(rect, 0.0, Color32::from_black_alpha(170));
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                text,
                egui::FontId::monospace(18.0),
                if direct { pal().accent } else { pal().orange },
            );
        }
        for path in dropped {
            if email {
                if !self.mail_compose {
                    self.start_compose(String::new(), String::new());
                }
                self.attach_mail_file(&path);
                continue;
            }
            if !direct {
                self.error =
                    "Files go in a direct chat: open one, then drop the file there.".into();
                continue;
            }
            self.send_line(&format!("/file {}", path.display()));
        }
    }

    /// What this station may attach: by mode and the saved preset (an
    /// internet or gateway station sends its own mail over the internet).
    fn mail_attach_limit(&self) -> crate::mail::attach::Limit {
        let (mode, preset) = self
            .status
            .as_ref()
            .map(|s| (s.mode, Preset::parse(&s.preset).unwrap_or(Preset::HfPoor)))
            .unwrap_or((Mode::Internet, Preset::HfPoor));
        crate::mail::attach::Limit::for_station(mode, preset)
    }

    /// Read a file dropped on the Email screen and add it to the mail's
    /// files: a picture is shrunk into the room left, other files must
    /// fit. A file that does not fit shows on its own line, with why,
    /// until it is removed.
    fn attach_mail_file(&mut self, path: &std::path::Path) {
        if self.mail_hold {
            return;
        }
        let limit = self.mail_attach_limit();
        self.mail_picks_limit = Some(limit);
        let used = mail_picks_bytes(&self.mail_picks);
        let pick = MailPick::read(path, limit, used);
        if let Some(note) = &pick.note {
            self.mail_toast = note.clone();
            self.mail_toast_warn = false;
        }
        self.mail_picks.push(pick);
    }

    /// Check every dropped file again against `limit`, in order.
    fn recheck_mail_files(&mut self, limit: crate::mail::attach::Limit) {
        self.mail_picks_limit = Some(limit);
        let paths: Vec<_> = self.mail_picks.iter().map(|p| p.path.clone()).collect();
        self.mail_picks.clear();
        for path in paths {
            let used = mail_picks_bytes(&self.mail_picks);
            self.mail_picks.push(MailPick::read(&path, limit, used));
        }
    }

    fn clear_mail_files(&mut self) {
        self.mail_picks.clear();
        self.mail_picks_limit = None;
    }

    /// The mail body as it goes: the message, plus the attached files.
    fn mail_full_body(&self) -> String {
        let files: Vec<_> = self
            .mail_picks
            .iter()
            .filter_map(|p| p.file.clone())
            .collect();
        crate::mail::attach::join_all(self.mail_body.trim(), &files)
    }

    fn open_received_files(&mut self) {
        let store = Config::load(&Config::active_path())
            .map(|c| c.store)
            .unwrap_or_else(|_| crate::config::StoreConfig {
                path: crate::config::default_data_dir().join("wcr.db"),
                ..Default::default()
            });
        let dir = crate::proto::file::received_dir(&store);
        let _ = std::fs::create_dir_all(&dir);
        if let Err(e) = open::that(&dir) {
            self.error = format!("Could not open {}: {e}", dir.display());
        }
    }

    fn send_line(&mut self, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        if let Some(err) = crate::slash::line_error(text, &self.active_channel) {
            self.error = err;
            return;
        }
        let wires = crate::slash::to_wire(text, &self.active_channel);
        if wires.is_empty() {
            self.error = "need a channel name or callsign".into();
            return;
        }
        if self.irc_tx.is_none() {
            self.error = "station is not connected. Press Start".into();
            return;
        }
        if text.starts_with('/') {
            self.chat.push(ChatLine::sys(
                // "›", not "▸": the desktop UI fonts have no "▸" and
                // drew an empty box (Tobias 2026-12-04).
                format!("› {text}"),
                self.active_channel.clone(),
            ));
        } else {
            let mut line = ChatLine::user(
                self.callsign.to_ascii_uppercase(),
                text,
                self.active_channel.clone(),
            );
            line.ticks = crate::store::Delivery::Queued.ticks_bracket().into();
            self.chat.push(line);
        }
        for line in &wires {
            if let Some(ch) = line.strip_prefix("JOIN ") {
                self.ensure_joined(ch);
                self.active_channel = ch.to_string();
            }
        }
        if let Some(tx) = &self.irc_tx {
            for line in wires {
                let _ = tx.send(line);
            }
        }
    }

    fn ensure_joined(&mut self, ch: &str) {
        let ch = crate::slash::normalize_channel(ch);
        if !self.joined.iter().any(|c| c.eq_ignore_ascii_case(&ch)) {
            self.joined.push(ch);
            self.persist_session();
        }
    }

    fn create_channel(&mut self) {
        self.error.clear();
        let filtered: String = self
            .chan_new
            .trim()
            .trim_start_matches('#')
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
            .collect();
        if filtered.len() > crate::slash::CHANNEL_NAME_MAX {
            self.error = format!(
                "channel names are {} letters on the radio. Try a shorter name",
                crate::slash::CHANNEL_NAME_MAX
            );
            return;
        }
        let ch = crate::slash::normalize_channel(&self.chan_new);
        if ch.len() < 3 {
            self.error = "channel name is too short".into();
            return;
        }
        self.chan_new.clear();
        self.ensure_joined(&ch);
        self.active_channel = ch.clone();
        self.persist_session();
        let me = self.callsign.to_ascii_uppercase();
        if !crate::slash::is_bulletin(&ch) {
            self.members
                .entry(ch.clone())
                .or_insert_with(|| vec![me.clone()]);
            self.persist_session();
            self.send_line(&format!("/join {ch}"));
            self.send_line(&format!(
                "/group create {} {me}",
                ch.trim_start_matches('#')
            ));
        } else {
            self.send_line(&format!("/join {ch}"));
        }
        if !self.irc_joined.iter().any(|c| c.eq_ignore_ascii_case(&ch)) {
            self.irc_joined.push(ch);
        }
    }

    fn invite_to_current(&mut self) {
        self.error.clear();
        if crate::slash::is_bulletin(&self.active_channel) {
            self.error = "create a closed channel first, because #bulletin is public".into();
            return;
        }
        let nick = self.invite_draft.trim().to_ascii_uppercase();
        if nick.is_empty() || Callsign::parse(&nick).is_err() {
            self.error = "invite needs a callsign (or ~NICK)".into();
            return;
        }
        self.invite_draft.clear();
        self.members
            .entry(self.active_channel.clone())
            .or_default()
            .push(nick.clone());
        self.persist_session();
        self.send_line(&format!("/invite {nick}"));
    }

    fn clear_active_chat(&mut self) {
        let ch = self.active_channel.clone();
        self.chat.retain(|l| !l.channel.eq_ignore_ascii_case(&ch));
        self.chat.push(ChatLine::sys(
            format!("cleared {ch} on this computer"),
            ch.clone(),
        ));
        if self.irc_tx.is_some() {
            if let Some(tx) = &self.irc_tx {
                let _ = tx.send(format!("RADIO clear {ch}"));
            }
        }
    }

    fn switch_channel(&mut self, ch: String) {
        let ch = crate::slash::normalize_channel(&ch);
        self.ensure_joined(&ch);
        let need_join = !self.irc_joined.iter().any(|c| c.eq_ignore_ascii_case(&ch));
        self.active_channel = ch.clone();
        self.persist_session();
        if need_join {
            self.irc_joined.push(ch.clone());
            self.send_line(&format!("/join {ch}"));
        }
    }

    /// Puts a picked command in the chat box (Tab, Space, Return or a
    /// click). A command that takes a callsign or a room gets a placeholder,
    /// selected so typing replaces it; in a direct chat a callsign is that
    /// chat's station, still selected so it can be changed (Tobias
    /// 2026-12-04). A finished command with nothing to fill is sent when
    /// `send` is set.
    fn apply_suggestion(&mut self, s: &crate::slash::Suggestion, send: bool) {
        self.palette_i = 0;
        self.placeholder_draft = None;
        let peer = crate::chat_line::is_direct(&self.active_channel)
            .then(|| self.active_channel.to_ascii_uppercase());
        let (fill, generic) = match (s.call, peer) {
            (true, Some(p)) => (Some(p), false),
            _ => (s.fill.map(str::to_string), true),
        };
        self.draft = s.insert.clone();
        let Some(fill) = fill else {
            if send && s.send_now {
                self.send_chat();
            } else {
                let end = self.draft.chars().count();
                self.input_select = Some((end, end));
            }
            return;
        };
        if !self.draft.ends_with(' ') {
            self.draft.push(' ');
        }
        let a = self.draft.chars().count();
        self.draft.push_str(&fill);
        let b = self.draft.chars().count();
        self.input_select = Some((a, b));
        if generic {
            self.placeholder_draft = Some((self.draft.clone(), a, b));
        }
    }

    fn drain_irc(&mut self, viewport_focused: bool) {
        let mut incoming = Vec::new();
        if let Some(rx) = &self.irc_rx {
            while let Ok(ev) = rx.try_recv() {
                incoming.push(ev);
            }
        }
        let me = self.callsign.to_ascii_uppercase();
        for ev in incoming {
            match ev {
                IrcEvent::Line(line) => {
                    let replaying = self
                        .irc_connected_at
                        .map(|t| t.elapsed() < Duration::from_secs(3))
                        .unwrap_or(true);
                    let theirs =
                        !line.sys && !line.nick.is_empty() && !line.nick.eq_ignore_ascii_case(&me);
                    let direct = crate::chat_line::is_direct(&line.channel);
                    if direct {
                        self.note_direct(&line.channel);
                    }
                    if theirs && direct {
                        // A direct message always pops up, unless its chat is
                        // already open in front of the user.
                        let reading = viewport_focused
                            && self.center == CenterView::Chat
                            && !self.show_setup
                            && self.active_channel.eq_ignore_ascii_case(&line.channel);
                        if !reading {
                            *self.direct_unread.entry(line.channel.clone()).or_insert(0) += 1;
                            crate::tui::notify(
                                &format!("WeeChat Radio: direct message from {}", line.nick),
                                &notify_body(&line.text),
                            );
                        }
                    } else if theirs
                        && !replaying
                        && !viewport_focused
                        && (line.text.starts_with('!')
                            || line
                                .text
                                .to_ascii_uppercase()
                                .contains(&me.to_ascii_uppercase()))
                    {
                        crate::tui::notify(
                            &format!("WeeChat Radio: {}", line.nick),
                            &notify_body(&line.text),
                        );
                    }
                    crate::chat_line::push_grouped(&mut self.chat, line);
                }
                IrcEvent::Delivery {
                    msgid,
                    state,
                    tries,
                    via,
                    parts,
                } => {
                    self.apply_delivery(&msgid, &state, tries);
                    crate::chat_line::drop_file_send_notice(&mut self.chat, &msgid, &state);
                    if let Some(p) = parts {
                        crate::chat_line::apply_sending(&mut self.chat, &msgid, p);
                    }
                    if let Some(via) = via {
                        crate::chat_line::apply_receipt_via(&mut self.chat, &msgid, &via);
                    }
                }
                IrcEvent::FileProgress { msgid, bar } => {
                    crate::chat_line::apply_file_progress(&mut self.chat, &msgid, &bar);
                }
                IrcEvent::PeerNote { peer, text } => {
                    self.note_direct(&peer);
                    self.chat.push(ChatLine::sys(text, peer));
                }
                IrcEvent::Status(s) => {
                    if let Some((nick, ch)) = crate::slash::parse_peer_left_notice(&s) {
                        if nick.eq_ignore_ascii_case(&me) {
                            self.apply_left_local(&ch);
                        } else {
                            self.apply_peer_left(&nick, &ch);
                        }
                    } else {
                        // `/encrypt` answers: the words after the state.
                        let s = crate::chat_line::encrypt_answer(&s).unwrap_or(s);
                        self.chat
                            .push(ChatLine::sys(s, self.active_channel.clone()));
                    }
                }
                IrcEvent::Joined(ch) => {
                    let ch = crate::slash::normalize_channel(&ch);
                    // Fresh history replay follows JOIN — drop stale lines for this room.
                    self.chat.retain(|l| !l.channel.eq_ignore_ascii_case(&ch));
                    self.ensure_joined(&ch);
                    if !self.irc_joined.iter().any(|c| c.eq_ignore_ascii_case(&ch)) {
                        self.irc_joined.push(ch);
                    }
                }
                IrcEvent::Invited { from, channel } => {
                    self.apply_invited(&from, &channel, viewport_focused);
                }
                IrcEvent::Parted { nick, channel } => {
                    if nick.eq_ignore_ascii_case(&me) {
                        self.apply_left_local(&channel);
                    } else {
                        self.apply_peer_left(&nick, &channel);
                    }
                }
            }
        }
    }

    /// Keep a direct chat in the "direct" list, newest first.
    fn note_direct(&mut self, peer: &str) {
        let peer = peer.to_ascii_uppercase();
        if self.direct.first() == Some(&peer) {
            return;
        }
        self.direct.retain(|c| c != &peer);
        self.direct.insert(0, peer);
        self.direct.truncate(MAX_DIRECT);
        self.persist_session();
    }

    /// Open the direct chat with `peer` (a callsign) and mark it read.
    fn open_direct(&mut self, peer: &str) {
        self.error.clear();
        let peer = peer.trim().to_ascii_uppercase();
        if Callsign::parse(&peer).is_err() {
            self.error = "a direct chat needs a callsign, like M0ABC".into();
            return;
        }
        if peer.eq_ignore_ascii_case(&self.callsign) {
            self.error = "that is your own callsign".into();
            return;
        }
        self.direct_unread.remove(&peer);
        self.active_channel = peer.clone();
        self.note_direct(&peer);
        self.persist_session();
    }

    /// A callsign clicked in a HEARD list (#403): asks "Open a private chat
    /// with CALL?" first, or just switches when that chat is already open.
    fn heard_clicked(&mut self, call: &str) {
        let call = call.trim().to_ascii_uppercase();
        if self.direct.iter().any(|c| c.eq_ignore_ascii_case(&call)) {
            self.open_direct(&call);
            self.center = CenterView::Chat;
        } else {
            self.chat_ask = Some(call);
        }
    }

    /// The "Open a private chat with CALL?" box (#403). Open does what the
    /// direct box does; Cancel (or Esc) leaves the current chat.
    fn paint_chat_ask(&mut self, ctx: &egui::Context, look: AskLook) {
        let Some(call) = self.chat_ask.clone() else {
            return;
        };
        let (mut open, mut cancel) = (false, false);
        ctx.input_mut(|i| {
            open = i.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
            cancel = i.consume_key(egui::Modifiers::NONE, egui::Key::Escape);
        });
        let font = FontId::monospace(look.size);
        egui::Window::new(
            RichText::new("PRIVATE CHAT")
                .color(look.dim)
                .font(FontId::monospace(12.0)),
        )
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .frame(chrome(look.bg))
        .show(ctx, |ui| {
            ui.label(
                RichText::new(format!("Open a private chat with {call}?"))
                    .color(look.fg)
                    .font(font.clone()),
            );
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let btn = |t: &str, c: Color32| {
                    egui::Button::new(RichText::new(t).color(c).font(font.clone()))
                        .fill(btn_fill())
                        .stroke(btn_stroke(c))
                };
                if ui.add(btn("Open", look.go)).clicked() {
                    open = true;
                }
                if ui.add(btn("Cancel", look.fg)).clicked() {
                    cancel = true;
                }
            });
        });
        if open {
            self.chat_ask = None;
            self.open_direct(&call);
            self.center = CenterView::Chat;
        } else if cancel {
            self.chat_ask = None;
        }
    }

    /// Take a direct chat off the list; its lines stay on the station.
    fn close_direct(&mut self) {
        let peer = self.active_channel.clone();
        self.direct.retain(|c| !c.eq_ignore_ascii_case(&peer));
        self.direct_unread.remove(&peer);
        self.chat.retain(|l| !l.channel.eq_ignore_ascii_case(&peer));
        self.active_channel = "#bulletin".into();
        self.persist_session();
    }

    fn direct_unread_total(&self) -> u32 {
        self.direct_unread.values().sum()
    }

    /// Rest between mail blocks by the station's `[rf] duty` (QA #365); a
    /// handheld's until the station says.
    fn rest_secs(&self) -> u32 {
        crate::config::duty_rest_secs(self.status.as_ref().map_or("", |s| s.duty.as_str()))
    }

    fn apply_delivery(&mut self, msgid: &str, state: &str, tries: u32) {
        apply_delivery_to(&mut self.chat, &self.callsign, msgid, state, tries);
    }

    fn apply_invited(&mut self, from: &str, channel: &str, viewport_focused: bool) {
        let ch = crate::slash::normalize_channel(channel);
        if ch.len() < 3 || crate::slash::is_bulletin(&ch) {
            return;
        }
        let already = self.joined.iter().any(|c| c.eq_ignore_ascii_case(&ch));
        self.ensure_joined(&ch);
        let me = self.callsign.to_ascii_uppercase();
        let from_u = from.to_ascii_uppercase();
        let list = self.members.entry(ch.clone()).or_default();
        for n in [from_u, me] {
            if !n.is_empty() && !list.iter().any(|x| x.eq_ignore_ascii_case(&n)) {
                list.push(n);
            }
        }
        if !already {
            self.chat.push(ChatLine::sys(
                format!("{from} invited you to {ch}"),
                ch.clone(),
            ));
        }
        self.active_channel = ch.clone();
        self.persist_session();
        if !viewport_focused {
            crate::tui::notify("WeeChat Radio", &format!("{from} invited you to {ch}"));
        }
        if !self.irc_joined.iter().any(|c| c.eq_ignore_ascii_case(&ch)) {
            self.irc_joined.push(ch.clone());
            self.send_line(&format!("/join {ch}"));
        }
    }

    fn leave_current(&mut self) {
        self.error.clear();
        if crate::slash::is_bulletin(&self.active_channel) {
            self.error = "#bulletin is public, so you cannot leave it".into();
            return;
        }
        let ch = self.active_channel.clone();
        self.send_line("/part");
        self.apply_left_local(&ch);
    }

    fn apply_left_local(&mut self, channel: &str) {
        let ch = crate::slash::normalize_channel(channel);
        if crate::slash::is_bulletin(&ch) {
            return;
        }
        self.joined.retain(|c| !c.eq_ignore_ascii_case(&ch));
        self.irc_joined.retain(|c| !c.eq_ignore_ascii_case(&ch));
        self.members.remove(&ch);
        self.chat.retain(|l| !l.channel.eq_ignore_ascii_case(&ch));
        if !self
            .joined
            .iter()
            .any(|c| c.eq_ignore_ascii_case("#bulletin"))
        {
            self.joined.insert(0, "#bulletin".into());
        }
        if self.active_channel.eq_ignore_ascii_case(&ch) {
            self.active_channel = "#bulletin".into();
        }
        self.persist_session();
    }

    fn apply_peer_left(&mut self, nick: &str, channel: &str) {
        let ch = crate::slash::normalize_channel(channel);
        if let Some(list) = self.members.get_mut(&ch) {
            list.retain(|n| !n.eq_ignore_ascii_case(nick));
        }
        self.chat
            .push(ChatLine::sys(format!("{nick} left {ch}"), ch));
        self.persist_session();
    }
}

impl eframe::App for GuiApp {
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.stop_web_page();
        crate::service::stop_job();
        crate::service::forget_login_agent();
        if let Some(mut c) = self.node.take() {
            OWN_NODE.store(0, Ordering::SeqCst);
            stop_node_child(&mut c);
        }
        stop_attached_station();
    }

    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        if self.layout == modem73::Layout::Modem73 {
            ctx.set_theme(egui::ThemePreference::Dark);
            look::set_dark(true);
        } else {
            look::set_dark(ctx.theme() == egui::Theme::Dark);
        }
        let tick = if self
            .status
            .as_ref()
            .map(|s| s.has_live_countdown())
            .unwrap_or(false)
        {
            Duration::from_millis(50)
        } else {
            Duration::from_millis(250)
        };
        ctx.request_repaint_after(tick);
        self.poll_grid_detect();
        self.poll_find_radio();
        self.poll_tray(ctx);
        if let Some(ask) = self.enc_warning.clone() {
            let mut open = true;
            if encryption_warning(ctx, &mut open) {
                self.send_irc("RADIO encrypt accept");
                match ask {
                    EncAsk::Chat(peer) => self.send_irc(&format!("RADIO encrypt {peer} on")),
                    EncAsk::Default => self.send_irc("RADIO encrypt default on"),
                    EncAsk::Mail => self.mail_sealed = Some(true),
                }
            }
            if !open {
                self.enc_warning = None;
            }
        }
        if self.last_poll.elapsed() > Duration::from_millis(250) {
            self.last_poll = Instant::now();
            if self.user_stopped {
                stop_attached_station();
                self.status = None;
            } else {
                self.status = fetch_status();
                self.follow_modem_restart();
                if let (Some(pending), Some(s)) = (self.freq_pending, self.status.as_ref()) {
                    if s.freq_khz == pending {
                        self.freq_pending = None;
                    }
                }
                self.poll_node();
                if self.status.is_some() {
                    self.connect_chat();
                }
                self.poll_mail();
                self.poll_traffic();
            }
        }
        self.take_dropped_files(ctx);
        let station_failed = self.configured()
            && self.auto_started
            && !self.user_stopped
            && self.status.is_none()
            && self.node.is_none();
        if let software::Tick::Relaunch = self.software.tick(self.status.as_ref(), station_failed) {
            let was_running = self.status.is_some() && !self.user_stopped;
            self.stop_station();
            let err = software::relaunch(was_running);
            self.error = format!("Could not restart: {err}");
        }
        if self.configured() && !self.auto_started && !self.user_stopped {
            self.auto_started = true;
            self.start_station();
        }
        let focused = ctx.input(|i| i.focused);
        self.drain_irc(focused);

        let mut suggestions = crate::slash::suggestions(&self.draft);
        if self.palette_i >= suggestions.len() {
            self.palette_i = 0;
        }
        let mut tab = false;
        let mut space = false;
        let mut up = false;
        let mut down = false;
        let mut enter = false;
        let mut esc = false;
        let palette_open = !suggestions.is_empty();
        // Setup has no chat box: its own fields get Return (the web page
        // password acts on it).
        if self.configured() && !self.show_setup {
            ctx.input_mut(|i| {
                // Shift+Enter is a new line in the chat box (#365 rc4).
                enter =
                    !i.modifiers.shift && i.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
                if palette_open {
                    down = i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown);
                    up = i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp);
                    tab = i.consume_key(egui::Modifiers::NONE, egui::Key::Tab);
                    esc = i.consume_key(egui::Modifiers::NONE, egui::Key::Escape);
                    // Space after a command name picks the highlighted
                    // command, like Tab (Tobias 2026-12-04). Once the name
                    // is done a space is just a space.
                    let naming = {
                        let t = self.draft.trim_start();
                        t.starts_with('/') && !t.contains(char::is_whitespace)
                    };
                    if naming {
                        let before = i.events.len();
                        i.events
                            .retain(|e| !matches!(e, egui::Event::Text(t) if t == " "));
                        space = i.events.len() != before;
                    }
                }
            });
        }
        if palette_open {
            if down {
                self.palette_i = (self.palette_i + 1) % suggestions.len();
            }
            if up {
                self.palette_i = (self.palette_i + suggestions.len() - 1) % suggestions.len();
            }
            if tab || space {
                if let Some(s) = suggestions.get(self.palette_i).cloned() {
                    self.apply_suggestion(&s, false);
                }
            }
            if esc {
                self.draft.clear();
            }
            if enter {
                if let Some(s) = suggestions.get(self.palette_i).cloned() {
                    let typed = self.draft.trim();
                    let target = s.insert.trim();
                    let completing = (typed != target
                        && (target.starts_with(typed)
                            || (!typed.contains(' ') && s.label.starts_with(typed))))
                        // `/invite ` from Tab still wants its callsign.
                        || (typed == target && (s.fill.is_some() || s.call));
                    if completing {
                        self.apply_suggestion(&s, true);
                    } else {
                        self.send_chat();
                    }
                }
            }
        } else if enter && self.center == CenterView::Chat {
            self.send_chat();
        }
        suggestions = crate::slash::suggestions(&self.draft);
        if self.palette_i >= suggestions.len() {
            self.palette_i = 0;
        }
        if let Some((a, b)) = self.input_select.take() {
            select_in_chat_input(ctx, a, b);
        }

        mac::tall_title_bar(
            frame,
            self.layout != modem73::Layout::Modem73 && look::mac(),
        );
        if self.layout == modem73::Layout::Modem73 {
            mac::title_strip(ctx, look::MODEM73.bg, look::MODEM73.dim);
            self.update_modem73(ctx, &suggestions, enter);
            return;
        }
        if !look::mac() {
            mac::title_strip(ctx, pal().topbar, pal().dim);
        }
        self.update_native(ctx, &suggestions, enter);
    }
}

impl GuiApp {
    /// The station's settings and readings: the classic left panel,
    /// now the native inspector.
    fn station_panel(&mut self, ui: &mut egui::Ui) {
        let mut mode_cmd = None;
        let mut preset_cmd = None;
        let mut file_cmd = None;
        let mut enc_cmd: Option<EncRow> = None;
        let mut freq_cmd = None;
        let mut tower_cmd = None;
        let mut level_cmd = None;
        let mut freq_pending_set = None;
        let mut freq_pick_last_set = None;
        let mut want_radio_confirm = false;
        if let Some(s) = &self.status {
            let p = pal();
            let display_khz = self.freq_pending.unwrap_or(s.freq_khz);
            if let Some(next) = station_header(ui, s) {
                if next == Mode::Radio && s.mode != Mode::Radio {
                    want_radio_confirm = true;
                } else if next != s.mode {
                    mode_cmd = Some(format!("/mode {}", next.as_str()));
                }
            }

            inspector_group(ui, "Signal");
            signal_strip(ui, s);

            inspector_group(ui, "Setup");
            egui::Frame::none()
                .fill(p.shell)
                .rounding(8.0)
                .inner_margin(egui::Margin {
                    left: SETUP_PAD,
                    right: SETUP_PAD_RIGHT,
                    top: 1.0,
                    bottom: 1.0,
                })
                .show(ui, |ui| {
                    flat_controls(ui);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let mut card = SetupCard::default();
                    if !s.gps.is_empty() {
                        let colour = match crate::gps::light(&s.gps) {
                            crate::gps::Light::Green => p.green,
                            crate::gps::Light::Amber => p.amber,
                            crate::gps::Light::Red => p.red,
                        };
                        let text = format!("● {}", s.gps.trim_start_matches("GPS: "));
                        card.text(ui, "GPS", RichText::new(text).color(colour));
                    }
                    let picked = card.row(ui, "Frequency", SetupRow::PICK, "", |ui, w| {
                        freq_combo(
                            ui,
                            display_khz,
                            &s.freq_source,
                            self.freq_pick_last,
                            w,
                            no_icon,
                        )
                    });
                    if let Some(c) = picked {
                        freq_pick_last_set = Some(c);
                        if c.khz != display_khz {
                            freq_pending_set = Some(c.khz);
                            freq_cmd = Some(format!("/qsy {}", crate::band::fmt_mhz(c.khz)));
                        }
                    }
                    if !s.tnc.is_empty() {
                        let colour = if s.tnc_ok { p.green } else { p.orange };
                        card.text(ui, "Radio", RichText::new(&s.tnc).color(colour));
                    }
                    // A radio's own TNC is fixed at afsk-1200; Bluetooth
                    // audio runs modem73, so it gets the picker (QA #392).
                    if !s.tnc.is_empty() && !s.bt_audio() {
                        card.text(ui, "Preset", RichText::new(&s.preset).color(p.fg));
                    } else if let Some(next) =
                        card.row(ui, "Preset", SetupRow::PICK, "", |ui, w| {
                            preset_combo(ui, s, w, no_icon)
                        })
                    {
                        if next != s.preset {
                            preset_cmd = Some(format!("/preset {next}"));
                        }
                    }
                    if s.bt_audio() {
                        let on = s.bt_vhf_fast;
                        let (word, colour) = if on {
                            ("On (experimental)", p.orange)
                        } else {
                            ("Off", p.fg)
                        };
                        let flip =
                            card.row(ui, "BT fast", SetupRow::PLAIN, &bt_fast_tip(), |ui, w| {
                                switch_button(ui, w, word, colour, "", on, p.orange)
                            });
                        if flip.clicked() {
                            preset_cmd = Some(format!("/btfast {}", if on { "off" } else { "on" }));
                        }
                    }
                    if s.mode == Mode::InternetRadio {
                        let on = s.tower;
                        let (word, note) = if on {
                            ("On", "Shown on the public map")
                        } else {
                            ("Off", "Not on the public map")
                        };
                        let flip = card.row(ui, "Tower", SetupRow::TALL, TOWER_TIP, |ui, w| {
                            switch_button(ui, w, word, p.fg, note, on, p.green)
                        });
                        if flip.clicked() {
                            tower_cmd = Some(format!("/tower {}", if on { "off" } else { "on" }));
                        }
                    }
                    if let Some(rf) = duty_setting(s) {
                        if let Some(c) = card.row(ui, "Radio", SetupRow::PICK, DUTY_TIP, |ui, w| {
                            duty_combo(ui, &rf, w, no_icon)
                        }) {
                            file_cmd = Some(c);
                        }
                    }
                    if let Some((rf, preset)) = file_send_setting(s) {
                        if let Some(c) =
                            card.row(ui, "Files", SetupRow::TALL_PICK, FILES_TIP, |ui, w| {
                                // Room for the words: the pick list keeps its
                                // padding and the chevron's place clear.
                                let sp = ui.spacing();
                                let room =
                                    w - 2.0 * sp.button_padding.x - sp.icon_spacing - sp.icon_width;
                                let text = two_lines(
                                    ui,
                                    &pick_word(&rf.file_send),
                                    p.fg,
                                    rf.file_send_phrase(preset),
                                    room,
                                );
                                file_send_combo(ui, &rf, w, no_icon, text)
                            })
                        {
                            file_cmd = Some(c);
                        }
                    }
                    // Encryption is words, not a box: a click still flips
                    // it, with the licence warning before the first time.
                    let on = s.encrypt_accepted && s.encrypt_default;
                    let (word, colour) = if on {
                        ("On by default", p.accent)
                    } else {
                        ("Off by default", p.dim)
                    };
                    // With a direct chat open, its own padlock under the
                    // default: a chat keeps its own setting, so "Off by
                    // default" alone hid that this chat was encrypted
                    // (Tobias 2026-12-04).
                    let peer = self.active_channel.clone();
                    let chat_note =
                        (!peer.is_empty() && !peer.starts_with(['#', '&'])).then(|| {
                            if s.sealed_for(&peer) {
                                format!("This chat with {peer}: encrypted")
                            } else {
                                format!("This chat with {peer}: unencrypted")
                            }
                        });
                    let kind = if chat_note.is_some() {
                        SetupRow::TALL
                    } else {
                        SetupRow::PLAIN
                    };
                    let flip =
                        card.row(
                            ui,
                            "Encryption",
                            kind,
                            ENCRYPT_TIP,
                            |ui, w| match &chat_note {
                                Some(note) => {
                                    let room = w - 2.0 * ui.spacing().button_padding.x;
                                    let text = two_lines(ui, word, colour, note, room);
                                    row_button(ui, w, text)
                                }
                                None => row_button(ui, w, RichText::new(word).color(colour)),
                            },
                        );
                    if flip.clicked() {
                        enc_cmd = Some(if on {
                            EncRow::Set(false)
                        } else if s.encrypt_accepted {
                            EncRow::Set(true)
                        } else {
                            EncRow::Warn
                        });
                    }
                    if !s.builtin_tnc() && !s.modem73.is_empty() {
                        let text = format!("modem73 v{}", s.modem73);
                        card.text(ui, "Modem", RichText::new(text).color(p.dim));
                    }
                });
            // A modem that is down is said once, by the warning at the
            // foot of the panel, not here as well.
            if let Some(note) = s.preset_pending_note().filter(|_| s.modem_down.is_empty()) {
                inspector_warning(ui, note);
            }

            // Receive gain and transmit level are set once, so they sit
            // behind a closed disclosure (Tobias 2026-12-04).
            if s.shows_level_sliders() && audio_levels_open(ui) {
                if let Some(g) = &s.rx_gain {
                    let tip = if g.kind == "bluetooth" {
                        "Receive gain: wcr's gain on the radio's Bluetooth audio (the radio's volume knob does not change it). Leave it at 0 dB unless Receive says too quiet. At squelch 0 the hiss reads loud; that is normal."
                    } else {
                        "Receive gain: the sound card's capture gain (automatic gain off). Set it so the Receive meter sits in the green band. If it is at its lowest and still clipping, turn the radio's volume down."
                    };
                    if let Some(db) = level_slider(
                        ui,
                        "Receive gain",
                        &mut self.rx_held,
                        g.db,
                        g.min_db..=g.max_db,
                        0.5,
                        tip,
                    ) {
                        level_cmd = Some(format!("/level rx {db:.1}"));
                    }
                }
                if let Some(db) = level_slider(
                    ui,
                    "Transmit level",
                    &mut self.tx_held,
                    s.tx_level_db,
                    crate::levels::TX_LEVEL_MIN_DB..=crate::levels::TX_LEVEL_MAX_DB,
                    1.0,
                    "Transmit level: only turns down, the modem already sends at full scale. Set the deviation with the radio's own mic gain (the Bluetooth mic gain on a VR-N76), then lower Transmit level until the far end's SNR stops getting better.",
                ) {
                    level_cmd = Some(format!("/level tx {db:.0}"));
                }
            }

            inspector_group(ui, "Traffic");
            traffic_line(ui, s);
            let now = crate::status::unix_now_f64();
            let beacon = s.beacon_lane(now);
            let (title, clock) = s.beacon_words(now);
            countdown_row(
                ui,
                "beacon",
                title,
                &clock,
                &beacon,
                p.accent,
                "Next automatic identity beacon. Counts down to the scheduled key-up. Off on VOX so the tone does not walk on inbound chat.",
            );
            let hold = s.hold_lane(now);
            // A retry, or a hold about to run out, is our own transmitter:
            // orange. A relay waiting its turn is amber.
            let hold_color = if hold.frac < 0.08 || s.hold_kind == "retry" {
                p.orange
            } else {
                p.amber
            };
            let (title, clock) = s.hold_words(now);
            countdown_row(
                ui,
                "hold",
                title,
                &clock,
                &hold,
                hold_color,
                "Next store-and-forward relay or your own unacked retry. The bar empties as the hold timer runs out.",
            );
            if s.mode == Mode::RadioPlus && !s.mail_gateway.is_empty() {
                mail_gw_row(ui, &s.mail_gateway);
            }
            ui.add_space(2.0);
            if s.mode.uses_internet() && !s.hub_ok && !s.hub_banner.is_empty() {
                inspector_warning(ui, &s.hub_banner);
            }
            // QA #402: modem down, a station not answering,
            // or a long queue: said, not just counted.
            if let Some(w) = s.send_warning() {
                inspector_warning(ui, w);
            }
            if s.clock_warn {
                inspector_warning(ui, "Clock skew: check system time or GPS");
            }
        } else {
            ui.label(RichText::new("node offline").color(pal().orange));
        }
        if want_radio_confirm {
            self.confirm_radio = true;
        }
        if let Some(khz) = freq_pending_set {
            self.freq_pending = Some(khz);
        }
        if let Some(c) = freq_pick_last_set {
            self.freq_pick_last = Some(c);
        }
        if let Some(cmd) = mode_cmd {
            self.send_cmd(&cmd);
        }
        if let Some(cmd) = tower_cmd {
            self.send_cmd(&cmd);
        }
        if let Some(cmd) = preset_cmd {
            self.send_cmd(&cmd);
        }
        if let Some(cmd) = file_cmd {
            self.send_cmd(&cmd);
        }
        match enc_cmd {
            Some(EncRow::Warn) => self.enc_warning = Some(EncAsk::Default),
            Some(EncRow::Set(on)) => self.send_cmd(&format!(
                "/encrypt default {}",
                if on { "on" } else { "off" }
            )),
            None => {}
        }
        if let Some(cmd) = level_cmd {
            self.send_cmd(&cmd);
        }
        if let Some(cmd) = freq_cmd {
            self.send_cmd(&cmd);
        }
        if !self.error.is_empty() {
            ui.add_space(12.0);
            ui.label(RichText::new(&self.error).color(pal().orange).small());
        }
    }

    /// The setup page: Save and start bar and the form (first run, or the
    /// setup link). Both layouts show it.
    /// Setup's Save and start: write wcr.toml, then start the station, or
    /// restart it when Setup was opened on a running station.
    fn save_and_start(&mut self, reopened: bool) {
        self.save_setup();
        if self.error.is_empty() {
            if reopened {
                // The node reads wcr.toml at start: restart it on the new path.
                self.stop_station();
                self.show_setup = false;
            }
            self.auto_started = true;
            self.start_station();
        }
    }

    fn paint_setup(&mut self, ctx: &egui::Context, fill: Color32) {
        self.poll_hardware_probe();
        let reopened = self.configured();
        if look::mac() {
            self.mac_setup(ctx, reopened);
            return;
        }
        // Save and start stays on screen however long the form is (#232).
        egui::TopBottomPanel::bottom("setup_actions")
            .frame(chrome(fill))
            .show(ctx, |ui| {
                ui.add_space(8.0);
                ui.add_space(16.0);
                ui.horizontal(|ui| {
                    ui.add_space(20.0);
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("Save and start")
                                    .color(pal().accent)
                                    .monospace(),
                            )
                            .fill(btn_fill())
                            .stroke(btn_stroke(pal().accent)),
                        )
                        .clicked()
                    {
                        self.save_and_start(reopened);
                    }
                    if reopened
                        && ui
                            .add(
                                egui::Button::new(
                                    RichText::new("Back").color(pal().dim).monospace(),
                                )
                                .fill(btn_fill())
                                .stroke(btn_stroke(pal().line)),
                            )
                            .clicked()
                    {
                        self.error.clear();
                        self.leave_setup();
                    }
                });
                if !self.error.is_empty() {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.add_space(20.0);
                        ui.label(RichText::new(&self.error).color(pal().orange));
                    });
                }
                ui.add_space(8.0);
            });
        egui::CentralPanel::default()
            .frame(chrome(fill))
            .show(ctx, |ui| {
                ui.add_space(8.0);
                let setup_meta = if reopened {
                    format!("STATION · {}", version_label())
                } else {
                    format!("FIRST RUN · {}", version_label())
                };
                module_title(ui, "SETUP", &setup_meta);
                ui.add_space(12.0);
                egui::ScrollArea::vertical()
                    .id_salt("setup_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        // Two columns when there is room: who you are and the
                        // look left, the radio pickers and their settings right (#232).
                        if ui.available_width() >= SETUP_TWO_COLUMNS_PX {
                            let web_left = self.web_page_goes_left();
                            ui.columns(2, |cols| {
                                self.setup_identity_ui(&mut cols[0]);
                                cols[0].add_space(8.0);
                                self.setup_appearance_ui(&mut cols[0]);
                                self.setup_radio_list_ui(&mut cols[1]);
                                self.setup_details_ui(&mut cols[1]);
                                let col = if web_left { 0 } else { 1 };
                                cols[col].add_space(8.0);
                                self.setup_web_page_ui(&mut cols[col]);
                            });
                        } else {
                            self.setup_identity_ui(ui);
                            self.setup_radio_list_ui(ui);
                            self.setup_details_ui(ui);
                            ui.add_space(8.0);
                            self.setup_appearance_ui(ui);
                            ui.add_space(8.0);
                            self.setup_web_page_ui(ui);
                        }
                        ui.add_space(12.0);
                    });
            });
    }

    /// "Switch to radio?" after picking radio mode.
    fn paint_confirm_radio(&mut self, ctx: &egui::Context) {
        if !self.confirm_radio {
            return;
        }
        egui::Window::new("Switch to radio?")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .frame(chrome(pal().topbar))
            .show(ctx, |ui| {
                ui.label(
                    RichText::new("Radio mode drops hub chat. Messages stay on RF. The map still updates if telemetry is on.")
                        .color(pal().fg)
                        .monospace(),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("Confirm").color(pal().orange).monospace(),
                            )
                            .fill(btn_fill())
                            .stroke(btn_stroke(pal().orange)),
                        )
                        .clicked()
                    {
                        self.send_cmd("/mode radio confirm");
                        self.confirm_radio = false;
                    }
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("Cancel").color(look::value()).monospace(),
                            )
                            .fill(btn_fill())
                            .stroke(btn_stroke(pal().line)),
                        )
                        .clicked()
                    {
                        self.confirm_radio = false;
                    }
                });
            });
    }

    /// The command list on an opaque panel right above the input, drawn
    /// over the chat. Inline in the layout, the chat painted through it
    /// (QA v0.1.109: /snr /wx /report unreadable).
    fn paint_slash_palette(
        &mut self,
        ui: &mut egui::Ui,
        input_rect: Option<egui::Rect>,
        panel_top: f32,
        suggestions: &[crate::slash::Suggestion],
        palette_h: f32,
    ) {
        let (Some(input), false) = (input_rect, suggestions.is_empty()) else {
            return;
        };
        let room = (input.top() - panel_top - 8.0).max(28.0);
        let height = palette_h.min(room);
        // Same edges as the input box (QA v0.1.110: 4–6 px off).
        let width = input.width() - 2.0 * PALETTE_PAD;
        let mut pick = None;
        if look::look() != look::Look::Classic {
            pick = self.native_palette(ui.ctx(), input, height, suggestions);
        } else {
            egui::Area::new(egui::Id::new("slash_palette_popup"))
                .order(egui::Order::Foreground)
                .fixed_pos(egui::pos2(input.left(), input.top() - height - 4.0))
                .show(ui.ctx(), |ui| {
                    egui::Frame::none()
                        .fill(pal().shell)
                        .stroke(hairline(pal().accent))
                        .inner_margin(egui::Margin::same(PALETTE_PAD))
                        .show(ui, |ui| {
                            ui.set_width(width);
                            ui.set_max_height(height);
                            ui.label(
                                RichText::new("tab complete  ·  ↑↓ pick  ·  enter run")
                                    .color(pal().dim)
                                    .small()
                                    .monospace(),
                            );
                            egui::ScrollArea::vertical()
                                .id_salt("slash_palette")
                                .max_height((height - 28.0).max(8.0))
                                .show(ui, |ui| {
                                    // One line per command. A narrow window cuts
                                    // the hint short (hover shows it) instead of
                                    // wrapping it under the names (QA v0.1.111).
                                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                                    for (i, s) in suggestions.iter().enumerate() {
                                        let selected = i == self.palette_i;
                                        let row = format!("{:<22}  {}", s.label, s.hint);
                                        let color = if selected {
                                            look::pick()
                                        } else {
                                            look::value()
                                        };
                                        let resp = ui
                                            .selectable_label(
                                                selected,
                                                RichText::new(row).color(color).monospace(),
                                            )
                                            .on_hover_text(&s.hint);
                                        if resp.clicked() {
                                            pick = Some(s.clone());
                                        }
                                    }
                                });
                        });
                });
        }
        if let Some(s) = pick {
            self.apply_suggestion(&s, true);
        }
    }

    /// The command picker in the native looks: a rounded menu over the chat
    /// box, one row per command (name, then what it does), the chosen row
    /// filled with the accent like a macOS menu (Tobias 2026-12-04: the
    /// monospace list was hard to read and pick from).
    fn native_palette(
        &self,
        ctx: &egui::Context,
        input: egui::Rect,
        height: f32,
        suggestions: &[crate::slash::Suggestion],
    ) -> Option<crate::slash::Suggestion> {
        const ROW_H: f32 = 28.0;
        const NAME_W: f32 = 150.0;
        let p = pal();
        let mut pick = None;
        egui::Area::new(egui::Id::new("slash_palette_popup"))
            .order(egui::Order::Foreground)
            // Pinned by its bottom edge just above the chat box, so it
            // grows upwards and never covers what is being typed.
            .pivot(egui::Align2::LEFT_BOTTOM)
            .fixed_pos(egui::pos2(input.left(), input.top() - 6.0))
            .show(ctx, |ui| {
                egui::Frame::none()
                    .fill(p.shell)
                    .stroke(hairline(mac::edge()))
                    .rounding(10.0)
                    .shadow(egui::epaint::Shadow {
                        offset: egui::vec2(0.0, 4.0),
                        blur: 16.0,
                        spread: 0.0,
                        color: egui::Color32::from_black_alpha(40),
                    })
                    .inner_margin(egui::Margin::same(PALETTE_PAD))
                    .show(ui, |ui| {
                        ui.set_width(input.width() - 2.0 * PALETTE_PAD);
                        ui.set_max_height(height);
                        ui.horizontal(|ui| {
                            ui.add_space(8.0);
                            ui.label(
                                native::words(
                                    "Tab, Space or Return to use  ·  ↑ ↓ to choose",
                                    p.dim,
                                )
                                .size(11.0),
                            );
                        });
                        ui.add_space(2.0);
                        egui::ScrollArea::vertical()
                            .id_salt("slash_palette")
                            .max_height((height - 28.0).max(8.0))
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 0.0;
                                for (i, s) in suggestions.iter().enumerate() {
                                    let selected = i == self.palette_i;
                                    let (rect, resp) = ui.allocate_exact_size(
                                        egui::vec2(ui.available_width(), ROW_H),
                                        egui::Sense::click(),
                                    );
                                    let (name_c, hint_c) = if selected {
                                        (egui::Color32::WHITE, egui::Color32::WHITE)
                                    } else {
                                        (p.fg, p.dim)
                                    };
                                    if selected {
                                        ui.painter().rect_filled(rect, 6.0, p.accent);
                                    } else if resp.hovered() {
                                        ui.painter().rect_filled(
                                            rect,
                                            6.0,
                                            mac::tint(p.shell, p.fg, 0.06),
                                        );
                                    }
                                    let painter = ui.painter().with_clip_rect(rect);
                                    painter.text(
                                        egui::pos2(rect.left() + 10.0, rect.center().y),
                                        egui::Align2::LEFT_CENTER,
                                        &s.label,
                                        egui::FontId::proportional(13.0),
                                        name_c,
                                    );
                                    let hint_x = rect.left() + 10.0 + NAME_W;
                                    let job = egui::text::LayoutJob {
                                        wrap: egui::text::TextWrapping::truncate_at_width(
                                            (rect.right() - hint_x - 8.0).max(10.0),
                                        ),
                                        ..egui::text::LayoutJob::simple_singleline(
                                            s.hint.clone(),
                                            egui::FontId::proportional(12.0),
                                            hint_c,
                                        )
                                    };
                                    let galley = ui.fonts(|f| f.layout_job(job));
                                    let y = rect.center().y - galley.size().y / 2.0;
                                    painter.galley(egui::pos2(hint_x, y), galley, hint_c);
                                    if resp.on_hover_text(&s.hint).clicked() {
                                        pick = Some(s.clone());
                                    }
                                }
                            });
                    });
            });
        pick
    }

    fn sync_tray(&mut self) {
        if self.tray.is_none() {
            return;
        }
        let mode = self.status.as_ref().map(|s| s.mode);
        let key = tray_key(mode);
        if self.tray_icon_key == key {
            return;
        }
        self.tray_icon_key = key;
        let stopped = mode.is_none();
        let (rgba, w, h) = raster_mark(32, wave_rgb(mode), true, stopped);
        let Ok(icon) = tray_icon::Icon::from_rgba(rgba, w, h) else {
            return;
        };
        let tip = match mode {
            Some(m) => format!("WeeChat Radio: {}", m.as_str()),
            None => "WeeChat Radio: station stopped".into(),
        };
        if let Some(tray) = &self.tray {
            let _ = tray.set_icon(Some(icon));
            let _ = tray.set_tooltip(Some(tip.as_str()));
        }
    }
}

/// modem73's short capital keys as the native looks say them.
fn native_words(k: &str) -> String {
    let w = match k.trim() {
        "CALL" => "Call",
        "GRID" => "Grid",
        "GPS" => "GPS",
        "MODE" => "Mode",
        "FREQ" => "Frequency",
        "PRESET" => "Preset",
        "PTT" => "PTT",
        "MODEM" => "Modem",
        "RADIO" => "Radio",
        "LEVELS" => "Levels",
        "IN" => "In",
        "OUT" => "Out",
        "SNR" => "SNR",
        "TX" => "Send speed",
        "RETRY" => "Retries",
        "OCC" => "Busy",
        "QUEUE" => "Queue",
        "AIR" => "On air",
        "BEACN" => "Beacon",
        "HOLD" => "Hold",
        "HUB" => "Hub",
        "MAIL GW" => "Mail gateway",
        "TOWER" => "Tower",
        "BT FAST" => "BT fast",
        "FILES" => "Files",
        "CRYPT" | "ENCRYPT" => "Encryption",
        "DUTY" => "Duty",
        "STATION" => "Station",
        "SETUP" => "Setup",
        "LIVE CHAT" => "Live chat",
        "EMAIL" => "Email",
        "ON AIR" => "On air",
        other => return title_case(other),
    };
    w.to_string()
}

/// `RX GAIN` -> `Rx gain`: first letter up, the rest down, for keys the
/// table above does not name.
fn title_case(k: &str) -> String {
    if k.chars().any(|c| c.is_ascii_lowercase()) {
        return k.to_string();
    }
    let lower = k.to_ascii_lowercase();
    let mut c = lower.chars();
    match c.next() {
        Some(f) => f.to_ascii_uppercase().to_string() + c.as_str(),
        None => String::new(),
    }
}

// ---- The native station inspector (redesign, Tobias 2026-12-04) ----
// Header, Signal, Setup, Audio levels and Traffic. The modem73 layout
// draws its own station box (gui/modem73.rs) and shares only the pick
// lists further down.

/// Key column of the inspector's Setup card ("Encryption").
const SETUP_KEY_W: f32 = 86.0;
/// Room inside the Setup card: before the keys, and after the values
/// (whose own padding carries the chevrons in from the edge).
const SETUP_PAD: f32 = 12.0;
/// Width of a button beside a Setup field on a Mac (Detect).
const SETUP_BTN_W: f32 = 84.0;
const SETUP_PAD_RIGHT: f32 = 3.0;
/// A Setup switch (Tower, BT fast), and the room it takes from the words
/// beside it.
const SWITCH_SIZE: egui::Vec2 = egui::vec2(30.0, 18.0);
const SWITCH_ROOM: f32 = SWITCH_SIZE.x + 8.0;
/// Key column of the Signal meters ("Transmit").
const METER_KEY_W: f32 = 62.0;
/// Room for the words after a Signal bar ("Quiet", "−38"), right-aligned
/// on the panel's edge.
const METER_NOTE_W: f32 = 58.0;
/// Height of the Receive and Transmit bars, and of the thin countdown
/// bars under Traffic.
const METER_BAR_H: f32 = 8.0;
const DUE_BAR_H: f32 = 4.0;
/// Room between a Traffic row's words and its bar (Tobias 2026-12-04).
const DUE_BAR_GAP: f32 = 5.0;

/// A level as the inspector says it: a real minus sign, not a hyphen.
fn db_text(db: f32, decimals: usize) -> String {
    format!("{db:.decimals$}").replace('-', "−")
}

/// A quiet capital heading over one group of the station inspector, with
/// a line above it: Signal, Setup, Traffic.
fn inspector_group(ui: &mut egui::Ui, title: &str) {
    ui.add_space(2.0);
    ui.add(egui::Separator::default().spacing(7.0));
    ui.label(
        RichText::new(title.to_uppercase())
            .color(pal().dim)
            .size(10.5)
            .extra_letter_spacing(0.8),
    );
}

/// A warning in the inspector, in the small print of the Setup rows.
/// macOS: a short card with a warning sign; the words in brackets (the
/// raw error) move to its hover tip.
fn inspector_warning(ui: &mut egui::Ui, text: impl Into<String>) {
    ui.label(RichText::new(text).color(pal().orange).size(11.0));
}

/// What the station is doing right now, as the header's bar names it.
fn station_state(s: &StatusSnapshot) -> &'static str {
    if s.ptt_on {
        "Sending"
    } else if s.deferred {
        "Waiting"
    } else if s.channel.eq_ignore_ascii_case("rx") {
        "Receiving"
    } else {
        "Idle"
    }
}

/// The station's state as one bar of four parts under the callsign
/// (Tobias picked design A, 2026-12-04): every state named, the current
/// one filled in its colour.
fn state_bar(ui: &mut egui::Ui, s: &StatusSnapshot) {
    let p = pal();
    let now = station_state(s);
    let parts = [
        ("Idle", p.dim),
        ("Receiving", p.green),
        ("Waiting", p.amber),
        ("Sending", p.orange),
    ];
    // Room around and inside the bar (Tobias 2026-12-04, after rc6).
    ui.add_space(STATE_BAR_PAD_ABOVE);
    let resp = segmented_bar(ui, &parts, now, STATE_BAR_H, STATE_BAR_TEXT);
    ui.add_space(STATE_BAR_PAD);
    hover_tip(
        &resp,
        "What the station is doing: Sending while the transmitter is keyed, Waiting while it holds off for a busy frequency, Receiving while a signal is on the channel, else Idle.",
    );
}

/// The space above the station state bar, under the callsign.
const STATE_BAR_PAD_ABOVE: f32 = 12.0;
/// The space below the station state bar.
const STATE_BAR_PAD: f32 = 5.0;
/// The space between a bar's heading and the bar (Mail gateway).
const BAR_HEADING_GAP: f32 = 6.0;
/// The height and text size of the station state and mail gateway bars,
/// kept the same so the two read as a pair.
const STATE_BAR_H: f32 = 28.0;
const STATE_BAR_TEXT: f32 = 12.0;

/// The label column of the inspector's Operator mode row, level with the
/// Setup values under it.
const HEADER_KEY_W: f32 = 107.0;

/// A bar of named parts, the width of the panel, with `active` filled in
/// its colour and the rest quiet: the station state and the mail gateway.
fn segmented_bar(
    ui: &mut egui::Ui,
    parts: &[(&str, Color32)],
    active: &str,
    h: f32,
    text: f32,
) -> egui::Response {
    let p = pal();
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), h), egui::Sense::hover());
    let r = look::look().control_radius().max(4.0);
    let painter = ui.painter();
    painter.rect(rect, r, p.control, hairline(p.line));
    let n = parts.len().max(1);
    let dot = 3.0;
    let galleys: Vec<_> = parts
        .iter()
        .map(|(word, color)| {
            let ink = if *word == active { *color } else { p.dim };
            ui.fonts(|f| f.layout_no_wrap(word.to_string(), FontId::proportional(text), ink))
        })
        .collect();
    // Each part as wide as its words, and the spare width shared out
    // evenly, so a long word ("None heard") is not pressed to its edges.
    let groups: Vec<f32> = galleys
        .iter()
        .map(|g| dot * 2.0 + 5.0 + g.size().x)
        .collect();
    let spare = (rect.width() - groups.iter().sum::<f32>()) / n as f32;
    let mut left = rect.left();
    for (i, ((word, color), galley)) in parts.iter().zip(galleys).enumerate() {
        let w = groups[i] + spare;
        let cell = egui::Rect::from_min_size(egui::pos2(left, rect.top()), egui::vec2(w, h));
        left += w;
        let on = *word == active;
        if on {
            let (first, last) = (i == 0, i + 1 == n);
            let round = egui::Rounding {
                nw: if first { r } else { 0.0 },
                sw: if first { r } else { 0.0 },
                ne: if last { r } else { 0.0 },
                se: if last { r } else { 0.0 },
            };
            painter.rect_filled(cell.shrink(0.5), round, color.gamma_multiply(0.2));
        } else if i > 0 && parts[i - 1].0 != active {
            painter.vline(cell.left(), cell.y_range().shrink(5.0), hairline(p.line));
        }
        let ink = if on { *color } else { p.dim };
        let x = cell.center().x - groups[i] / 2.0;
        painter.circle_filled(
            egui::pos2(x + dot, cell.center().y),
            dot,
            if on {
                *color
            } else {
                with_opacity(p.dim, 0.55)
            },
        );
        let at = egui::pos2(x + dot * 2.0 + 5.0, cell.center().y - galley.size().y / 2.0);
        painter.galley(at, galley.clone(), ink);
        if on {
            // The UI font has no bold of its own here: twice, a hair apart.
            painter.galley(at + egui::vec2(0.5, 0.0), galley, ink);
        }
    }
    resp
}

/// A padlock drawn as lines, `h` tall around `c`: the emoji lock is a
/// blurred glyph in the desktop fonts (Tobias 2026-12-04). Open lifts
/// the shackle off its right post.
fn paint_padlock(painter: &egui::Painter, c: egui::Pos2, h: f32, open: bool, color: Color32) {
    let w = h * 0.78;
    let body = egui::Rect::from_min_max(
        egui::pos2(c.x - w / 2.0, c.y - h / 2.0 + h * 0.42),
        egui::pos2(c.x + w / 2.0, c.y + h / 2.0),
    );
    painter.rect_filled(body, h * 0.12, color);
    let r = w * 0.31;
    let lift = if open { h * 0.16 } else { 0.0 };
    let top = body.top() - lift;
    let stroke = Stroke::new((h * 0.13).max(1.2), color);
    // The shackle: two posts and a half circle over them.
    let mut pts = vec![egui::pos2(c.x - r, body.top())];
    pts.push(egui::pos2(c.x - r, top - h * 0.12));
    for i in 0..=12 {
        let a = std::f32::consts::PI * (1.0 - i as f32 / 12.0);
        pts.push(egui::pos2(c.x + r * a.cos(), top - h * 0.12 - r * a.sin()));
    }
    let right_end = if open { top - h * 0.12 } else { body.top() };
    pts.push(egui::pos2(c.x + r, right_end));
    painter.add(egui::Shape::line(pts, stroke));
    // The keyhole, cut out of the body.
    let hole = egui::pos2(c.x, body.center().y - h * 0.02);
    painter.circle_filled(hole, (h * 0.09).max(1.0), pal().bg);
}

/// Spaces that leave room for a padlock in front of `word` in `font`.
fn lock_room(ui: &egui::Ui, font: &FontId, word: &str) -> String {
    let space = ui
        .fonts(|f| f.layout_no_wrap(" ".into(), font.clone(), Color32::WHITE))
        .size()
        .x
        .max(2.0);
    let n = (LOCK_ROOM / space).ceil() as usize;
    format!("{}{word}", " ".repeat(n))
}

/// The room a padlock takes before its word, gap included.
const LOCK_ROOM: f32 = 17.0;

/// A button whose word follows a drawn padlock: `make` builds the button
/// from the spaced label, the padlock is painted in its gap.
fn lock_button<'a>(
    ui: &mut egui::Ui,
    word: &str,
    open: bool,
    color: Color32,
    make: impl FnOnce(String) -> egui::Button<'a>,
) -> egui::Response {
    let font = if m73() {
        egui::TextStyle::Monospace.resolve(ui.style())
    } else {
        egui::TextStyle::Button.resolve(ui.style())
    };
    let label = lock_room(ui, &font, word);
    let resp = ui.add(make(label));
    let x = resp.rect.left() + ui.spacing().button_padding.x + 6.0;
    paint_padlock(
        ui.painter(),
        egui::pos2(x, resp.rect.center().y),
        12.0,
        open,
        color,
    );
    resp
}

/// A label that leads with a drawn padlock (a chat line about keys, or
/// "Encrypted over the radio"), centred or not.
fn lock_label(ui: &mut egui::Ui, text: &str, size: f32, open: bool, color: Color32, ink: Color32) {
    // Laid out by hand: a label drops leading room on a centred, wrapped
    // line, so the padlock would sit on the first letter.
    let wrap = (ui.available_width() - LOCK_ROOM).max(40.0);
    let galley = ui.fonts(|f| f.layout(text.to_string(), FontId::proportional(size), ink, wrap));
    let size_all = egui::vec2(LOCK_ROOM + galley.size().x, galley.size().y);
    let (rect, _) = ui.allocate_exact_size(size_all, egui::Sense::hover());
    let first_row_h = galley.rows.first().map_or(size, |r| r.rect.height());
    paint_padlock(
        ui.painter(),
        egui::pos2(rect.left() + 6.0, rect.top() + first_row_h / 2.0),
        size * 0.95,
        open,
        color,
    );
    ui.painter()
        .galley(egui::pos2(rect.left() + LOCK_ROOM, rect.top()), galley, ink);
}

/// A line from the station that starts with a padlock emoji: the emoji
/// (closed or open) and the words after it.
fn split_lock(text: &str) -> Option<(bool, &str)> {
    if let Some(rest) = text.strip_prefix('\u{1f512}') {
        Some((false, rest.trim_start()))
    } else {
        text.strip_prefix('\u{1f513}')
            .map(|rest| (true, rest.trim_start()))
    }
}

/// A mode in plain words for the inspector ("Internet radio"); the
/// setting itself stays `internet-radio`.
fn mode_words(m: Mode) -> &'static str {
    match m {
        Mode::Internet => "Internet",
        Mode::InternetRadio => "Internet radio",
        Mode::Radio => "Radio",
        Mode::RadioPlus => "Radio+",
    }
}

/// What a mode does, for its row in the header's pick list.
fn mode_hint(m: Mode) -> &'static str {
    match m {
        Mode::Internet => "Chat with no radio: this computer talks to the hub.",
        Mode::InternetRadio => "Radio plus the hub: this computer is a gateway.",
        Mode::Radio => "Radio only. A gateway that hears you leaves your lines on the radio.",
        Mode::RadioPlus => {
            "Radio only. A gateway that hears you may pass your lines on to the internet."
        }
    }
}

/// The top of the inspector: the callsign with the live status beside it,
/// the locator under it, then the operator mode as a compact pick list in
/// plain words.
/// Returns the mode the operator picked.
fn station_header(ui: &mut egui::Ui, s: &StatusSnapshot) -> Option<Mode> {
    let p = pal();
    let mut chosen = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().interact_size.y = 26.0;
        // Twice, a hair apart: the UI font has no bold of its own here.
        let galley = ui
            .fonts(|f| f.layout_no_wrap(s.callsign.clone(), FontId::proportional(20.0), p.accent));
        let (rect, _) = ui.allocate_exact_size(
            egui::vec2(galley.size().x + 0.6, 26.0),
            egui::Sense::hover(),
        );
        let at = egui::pos2(rect.left(), rect.center().y - galley.size().y / 2.0);
        ui.painter().galley(at, galley.clone(), p.accent);
        ui.painter()
            .galley(at + egui::vec2(0.6, 0.0), galley, p.accent);
        // The grid square on the callsign's line, so the panel still fits
        // a small laptop without scrolling (Tobias 2026-12-03).
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(RichText::new(&s.grid).color(p.fg))
                .on_hover_text("Grid square");
        });
    });
    state_bar(ui, s);
    ui.add_space(2.0);
    // The mode under the grid square, named (Tobias 2026-12-04).
    let key = |ui: &mut egui::Ui, word: &str| {
        let (rect, _) =
            ui.allocate_exact_size(egui::vec2(HEADER_KEY_W, 20.0), egui::Sense::hover());
        ui.painter().text(
            egui::pos2(rect.left(), rect.center().y),
            egui::Align2::LEFT_CENTER,
            word,
            FontId::proportional(13.0),
            p.dim,
        );
    };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.spacing_mut().interact_size.y = 20.0;
        key(ui, "Operator mode");
        flat_controls(ui);
        ui.spacing_mut().button_padding = egui::vec2(2.0, 1.0);
        ui.spacing_mut().icon_spacing = 4.0;
        egui::ComboBox::from_id_salt("mode_pick")
            .icon(small_chevron_icon)
            .selected_text(RichText::new(mode_words(s.mode)).color(p.fg))
            .width(0.0)
            .show_ui(ui, |ui| {
                ui.set_min_width(170.0);
                for m in Mode::all() {
                    let row =
                        ui.selectable_label(m == s.mode, RichText::new(mode_words(m)).color(p.fg));
                    hover_tip(&row, mode_hint(m));
                    if row.clicked() {
                        chosen = Some(m);
                    }
                }
            })
            .response
            .on_hover_text("Mode. Click to change it.");
    });
    chosen
}

/// Flat controls for the inspector's rows: no box until the pointer is
/// over one, so a Setup row reads as words with a chevron.
fn flat_controls(ui: &mut egui::Ui) {
    let hover = with_opacity(pal().fg, 0.07);
    let w = &mut ui.visuals_mut().widgets;
    for state in [&mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
        state.weak_bg_fill = Color32::TRANSPARENT;
        state.bg_fill = Color32::TRANSPARENT;
        state.bg_stroke = Stroke::NONE;
        state.expansion = 0.0;
    }
    w.hovered.weak_bg_fill = hover;
    w.active.weak_bg_fill = hover;
    w.open.weak_bg_fill = hover;
}

/// The small filled chevron of a Setup row and of the mode in the header.
fn paint_small_chevron(painter: &egui::Painter, center: egui::Pos2, color: Color32) {
    let (hw, hh) = (3.6, 2.4);
    painter.add(egui::Shape::convex_polygon(
        vec![
            egui::pos2(center.x - hw, center.y - hh),
            egui::pos2(center.x + hw, center.y - hh),
            egui::pos2(center.x, center.y + hh),
        ],
        color,
        Stroke::NONE,
    ));
}

fn small_chevron_icon(
    ui: &egui::Ui,
    rect: egui::Rect,
    _visuals: &egui::style::WidgetVisuals,
    _open: bool,
    _side: egui::AboveOrBelow,
) {
    paint_small_chevron(ui.painter(), rect.center(), pal().dim);
}

/// No arrow from the pick list itself: a Setup row paints its own
/// chevron, so every row's sits in one column.
fn no_icon(
    _ui: &egui::Ui,
    _rect: egui::Rect,
    _visuals: &egui::style::WidgetVisuals,
    _open: bool,
    _side: egui::AboveOrBelow,
) {
}

/// How a Setup row is built: one line or two, with a chevron or without.
#[derive(Clone, Copy)]
struct SetupRow {
    tall: bool,
    chevron: bool,
}

impl SetupRow {
    const PLAIN: Self = Self {
        tall: false,
        chevron: false,
    };
    const PICK: Self = Self {
        tall: false,
        chevron: true,
    };
    const TALL: Self = Self {
        tall: true,
        chevron: false,
    };
    const TALL_PICK: Self = Self {
        tall: true,
        chevron: true,
    };

    fn height(self) -> f32 {
        if self.tall {
            38.0
        } else {
            28.0
        }
    }
}

/// The inspector's Setup card: rows of key and value with a hairline
/// between them.
#[derive(Default)]
struct SetupCard {
    rows: usize,
}

impl SetupCard {
    /// One row: the key in its column, then `add` with the width left
    /// for the value. `tip` shows over the whole row.
    fn row<R>(
        &mut self,
        ui: &mut egui::Ui,
        key: &str,
        kind: SetupRow,
        tip: &str,
        add: impl FnOnce(&mut egui::Ui, f32) -> R,
    ) -> R {
        let p = pal();
        if self.rows > 0 {
            let r = ui.max_rect();
            ui.painter().hline(
                (r.left() - SETUP_PAD)..=(r.right() + SETUP_PAD_RIGHT),
                ui.cursor().top(),
                hairline(p.line),
            );
        }
        self.rows += 1;
        let h = kind.height();
        let inner = ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), h),
            // Min, not egui's centre: a button's words start at its left.
            egui::Layout::left_to_right(egui::Align::Center).with_main_align(egui::Align::Min),
            |ui| {
                ui.set_min_height(h);
                ui.spacing_mut().item_spacing.x = 0.0;
                // The value's box, seen on hover, sits a little inside the
                // row, in every look (Windows pads its buttons the most).
                ui.spacing_mut().interact_size.y = h - 6.0;
                ui.spacing_mut().button_padding.y = 2.0;
                ui.allocate_ui_with_layout(
                    egui::vec2(SETUP_KEY_W, h),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.set_min_width(SETUP_KEY_W);
                        ui.add(egui::Label::new(RichText::new(key).color(p.dim)).truncate());
                    },
                );
                let w = ui.available_width();
                add(ui, w)
            },
        );
        let rect = inner.response.rect;
        if kind.chevron {
            let sp = ui.spacing();
            let x = rect.right() - sp.button_padding.x - sp.icon_width / 2.0;
            paint_small_chevron(ui.painter(), egui::pos2(x, rect.center().y), p.dim);
        }
        if !tip.is_empty() {
            let resp = ui.interact(rect, ui.id().with(("setup_row", key)), egui::Sense::hover());
            hover_tip(&resp, tip);
        }
        inner.inner
    }

    /// A row that only says something (GPS, Modem), on the pickers' text.
    fn text(&mut self, ui: &mut egui::Ui, key: &str, text: RichText) {
        self.row(ui, key, SetupRow::PLAIN, "", |ui, _| {
            ui.add_space(ui.spacing().button_padding.x);
            ui.add(egui::Label::new(text).truncate());
        });
    }
}

/// A flat, full-width button of a Setup row, its words on the pickers'
/// text. The row's hover box is the button's own.
fn row_button(ui: &mut egui::Ui, w: f32, text: impl Into<egui::WidgetText>) -> egui::Response {
    let h = ui.spacing().interact_size.y;
    ui.add(
        egui::Button::new(text)
            .wrap_mode(egui::TextWrapMode::Truncate)
            .min_size(egui::vec2(w, h)),
    )
}

/// A word over a line of small print, for a Setup row with two lines.
/// Laid out here so the small print is cut with an ellipsis, never
/// wrapped or run past the card.
fn two_lines(
    ui: &egui::Ui,
    title: &str,
    color: Color32,
    note: &str,
    max_w: f32,
) -> std::sync::Arc<egui::Galley> {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let mut job = egui::text::LayoutJob::default();
    job.append(title, 0.0, egui::TextFormat::simple(font, color));
    if !note.is_empty() {
        job.append(
            &format!("\n{note}"),
            0.0,
            egui::TextFormat::simple(FontId::proportional(11.0), pal().dim),
        );
    }
    job.wrap = egui::text::TextWrapping {
        max_width: max_w.max(40.0),
        max_rows: 2,
        break_anywhere: false,
        overflow_character: Some('…'),
    };
    ui.fonts(|f| f.layout_job(job))
}

/// A Setup row that is a switch (Tower, BT fast): its state in words,
/// small print under it when there is some, and the switch at the right.
/// A click anywhere on the row flips it.
fn switch_button(
    ui: &mut egui::Ui,
    w: f32,
    word: &str,
    color: Color32,
    note: &str,
    on: bool,
    on_color: Color32,
) -> egui::Response {
    let room = w - 2.0 * ui.spacing().button_padding.x - SWITCH_ROOM;
    let resp = row_button(ui, w, two_lines(ui, word, color, note, room));
    let sp = ui.spacing();
    let right = resp.rect.right() - sp.button_padding.x - sp.icon_width / 2.0 + 3.6;
    let track = egui::Rect::from_min_size(
        egui::pos2(
            right - SWITCH_SIZE.x,
            resp.rect.center().y - SWITCH_SIZE.y / 2.0,
        ),
        SWITCH_SIZE,
    );
    paint_switch(ui.painter(), track, on, on_color);
    resp
}

/// The switch on its own, with no words beside it.
fn toggle_switch(ui: &mut egui::Ui, on: bool, on_color: Color32) -> egui::Response {
    let (track, resp) = ui.allocate_exact_size(SWITCH_SIZE, egui::Sense::click());
    paint_switch(ui.painter(), track, on, on_color);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn paint_switch(painter: &egui::Painter, track: egui::Rect, on: bool, on_color: Color32) {
    let fill = if on { on_color } else { pal().line };
    painter.rect_filled(track, SWITCH_SIZE.y / 2.0, fill);
    let r = SWITCH_SIZE.y / 2.0 - 2.0;
    let x = if on {
        track.right() - 2.0 - r
    } else {
        track.left() + 2.0 + r
    };
    painter.circle_filled(egui::pos2(x, track.center().y), r, Color32::WHITE);
}

/// A small reading in a line of them ("SNR 7 dB", "0 queued"): each word
/// in its own colour, one hover tip over the lot.
fn reading(ui: &mut egui::Ui, words: &[(&str, Color32)], tip: &str) {
    let inner = ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for (word, color) in words {
            ui.label(RichText::new(*word).color(*color));
        }
    });
    let id = ui.id().with(("reading", words.last().map(|w| w.0)));
    let resp = ui.interact(inner.response.rect, id, egui::Sense::hover());
    hover_tip(&resp, tip);
}

/// The dot between two readings.
fn reading_dot(ui: &mut egui::Ui) {
    ui.label(RichText::new("·").color(pal().dim));
}

/// Signal as one strip (Tobias 2026-12-04): SNR and Busy on a line, the
/// Receive and Transmit meters, and the send speed.
fn signal_strip(ui: &mut egui::Ui, s: &StatusSnapshot) {
    let p = pal();
    ui.spacing_mut().interact_size.y = 20.0;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 7.0;
        reading(
            ui,
            &[("SNR", p.dim), (&format!("{} dB", db_text(s.snr, 0)), p.fg)],
            "Signal to noise of the last frame heard, in dB.",
        );
        reading_dot(ui);
        reading(
            ui,
            &[("Busy", p.dim), (&format!("{}%", s.occupancy_pct), p.fg)],
            "Channel occupancy 0–100 from the modem CSMA sense. High values mean the frequency is busy, so beacons slow down and relays wait.",
        );
    });
    ui.spacing_mut().interact_size.y = 18.0;
    // The level hint lives in Receive's hover tip: as a line here its
    // changing length moved every row below (Tobias 2026-11-06). The
    // meter's colour shows the word.
    input_meter_row(ui, s);
    audio_meter_row(
        ui,
        "Transmit",
        meter_idle(s, "Idle"),
        s.audio_out_db,
        crate::presets::audio_meter_live(&s.audio_label),
        // Orange is our own transmitter everywhere else too.
        Some(p.orange),
        "Transmit audio to the radio (sound card playback). Fills while the transmitter is keyed.",
    );
    if !s.tx_rung.is_empty() {
        ui.spacing_mut().interact_size.y = 20.0;
        let inner = ui.horizontal(|ui| {
            ui.label(RichText::new("Send speed").color(p.dim));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let color = if s.ptt_on { p.orange } else { p.fg };
                ui.label(RichText::new(&s.tx_rung).color(color));
            });
        });
        let resp = ui.interact(
            inner.response.rect,
            ui.id().with("send_speed"),
            egui::Sense::hover(),
        );
        hover_tip(&resp, "The modem speed this station sends at right now.");
    }
}

/// What a Signal meter says while nothing is on it: its own idle word
/// ("Quiet", "Idle"), or why it has no level at all.
fn meter_idle<'a>(s: &StatusSnapshot, word: &'a str) -> (&'a str, Color32) {
    if crate::presets::audio_meter_live(&s.audio_label) {
        (word, pal().dim)
    } else if !s.mode.uses_radio() {
        ("Off", pal().dim)
    } else {
        ("No audio", pal().orange)
    }
}

/// The word in front of a Signal meter, in its own column so both bars
/// start on one line.
fn meter_key(ui: &mut egui::Ui, k: &str) {
    let size = egui::vec2(METER_KEY_W, ui.spacing().interact_size.y);
    ui.allocate_ui_with_layout(
        size,
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_min_size(size);
            ui.label(RichText::new(k).color(pal().dim));
        },
    );
}

/// The words after a Signal bar, right-aligned on the panel's edge.
fn meter_note(ui: &mut egui::Ui, h: f32, text: RichText) {
    ui.allocate_ui_with_layout(
        egui::vec2(METER_NOTE_W, h),
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            ui.set_min_width(METER_NOTE_W);
            ui.add(egui::Label::new(text.size(12.0)).truncate());
        },
    );
}

/// The bar of a Signal meter: the room left between its word and its note.
fn meter_bar(ui: &mut egui::Ui) -> (egui::Rect, egui::Rect) {
    let h = ui.spacing().interact_size.y;
    // Leave room for the gap before the note too. Without it the row
    // overflows, egui widens the panel, and the next meter's bar is longer.
    let gap = ui.spacing().item_spacing.x;
    let bar_w = (ui.available_width() - gap - METER_NOTE_W).max(28.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(bar_w, h), egui::Sense::hover());
    let bar = egui::Rect::from_center_size(rect.center(), egui::vec2(rect.width(), METER_BAR_H));
    (rect, bar)
}

/// A countdown as a thin bar that empties as the time runs out (Tobias
/// 2026-12-04: bars, not the old rings).
fn paint_due_bar(
    painter: &egui::Painter,
    bar: egui::Rect,
    lane: &crate::status::DueLane,
    color: Color32,
) {
    let round = bar.height() / 2.0;
    painter.rect_filled(bar, round, pal().line);
    if !lane.live {
        return;
    }
    let pulse = if lane.frac < 0.08 {
        0.55 + 0.45 * (crate::status::unix_now_f64() * 5.0).sin().abs() as f32
    } else {
        1.0
    };
    let w = bar.width() * lane.frac.clamp(0.0, 1.0);
    if w >= 1.0 {
        painter.rect_filled(
            egui::Rect::from_min_size(bar.min, egui::vec2(w.max(bar.height()), bar.height())),
            round,
            with_opacity(color, pulse),
        );
    }
}

/// One Traffic countdown: what it counts down to in plain words, the
/// clock at the right, and a thin bar under them.
fn countdown_row(
    ui: &mut egui::Ui,
    id: &str,
    title: &str,
    clock: &str,
    lane: &crate::status::DueLane,
    color: Color32,
    tip: &str,
) {
    let p = pal();
    // A relay's clock is plain text; its bar keeps the waiting colour.
    let clock_color = if color == p.amber { p.fg } else { color };
    let inner = ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = DUE_BAR_GAP;
        ui.spacing_mut().interact_size.y = 18.0;
        ui.horizontal(|ui| {
            let title_color = if lane.live { p.fg } else { p.dim };
            ui.label(RichText::new(title).color(title_color));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(clock).color(clock_color));
            });
        });
        let (bar, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), DUE_BAR_H),
            egui::Sense::hover(),
        );
        paint_due_bar(ui.painter(), bar, lane, color);
        ui.add_space(2.0);
    });
    let resp = ui.interact(
        inner.response.rect,
        ui.id().with(("countdown", id)),
        egui::Sense::hover(),
    );
    hover_tip(&resp, tip);
}

/// Traffic as one line (Tobias 2026-12-04): retries, queue, on air and
/// the hub, each with its hover tip.
fn traffic_line(ui: &mut egui::Ui, s: &StatusSnapshot) {
    let p = pal();
    let (hub, hub_color) = match hub_row(s.mode, s.hub_ok) {
        ("UP", c) => ("Hub up", c),
        ("DOWN", c) => ("Hub down", c),
        (_, c) => ("Hub off", c),
    };
    ui.spacing_mut().interact_size.y = 20.0;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 7.0;
        reading(
            ui,
            &[(&s.retries.to_string(), p.fg), ("retries", p.dim)],
            "How many times the last line was sent again because no receipt came back yet.",
        );
        reading_dot(ui);
        reading(
            ui,
            &[(&s.queue_out.to_string(), p.fg), ("queued", p.dim)],
            "Your outbound messages still in the store (status queued or sent, not yet delivered). This is not the chat draft. It stays up until the other station ACKs, or a relay is still holding the copy.",
        );
        reading_dot(ui);
        reading(
            ui,
            &[(&s.queue_air.to_string(), p.fg), ("on air", p.dim)],
            "Radio frames waiting to leave this station’s TNC right now. Grows when the frequency is busy (the pill says Waiting) or the modem is pacing. 0 means nothing is keyed or about to key.",
        );
        reading_dot(ui);
        reading(
            ui,
            &[(hub, hub_color)],
            "The internet hub: up when connected, down when it cannot be reached, off in modes that do not use it.",
        );
    });
}

/// The window height from which Audio levels starts open: below it the
/// open sliders would make the station panel scroll.
const AUDIO_OPEN_MIN_H: f32 = 780.0;

/// The Audio levels disclosure: open by default (Tobias 2026-12-04, after
/// rc5) when the window is tall enough for the panel not to scroll (his
/// rule from the night before), closed on a smaller screen until the
/// operator opens it. True while open.
fn audio_levels_open(ui: &mut egui::Ui) -> bool {
    let p = pal();
    let id = egui::Id::new("wcr_audio_levels_open");
    let roomy = ui.ctx().screen_rect().height() >= AUDIO_OPEN_MIN_H;
    let mut open = ui.data(|d| d.get_temp::<bool>(id).unwrap_or(roomy));
    ui.add_space(2.0);
    ui.spacing_mut().interact_size.y = 22.0;
    let inner = ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let (mark, _) = ui.allocate_exact_size(egui::vec2(9.0, 22.0), egui::Sense::hover());
        let (c, a) = (mark.center(), 3.6);
        let points = if open {
            vec![
                egui::pos2(c.x - a, c.y - a * 0.6),
                egui::pos2(c.x + a, c.y - a * 0.6),
                egui::pos2(c.x, c.y + a * 0.7),
            ]
        } else {
            vec![
                egui::pos2(c.x - a * 0.6, c.y - a),
                egui::pos2(c.x - a * 0.6, c.y + a),
                egui::pos2(c.x + a * 0.7, c.y),
            ]
        };
        ui.painter()
            .add(egui::Shape::convex_polygon(points, p.dim, Stroke::NONE));
        ui.label(RichText::new("Audio levels").color(p.fg));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add(
                egui::Label::new(
                    RichText::new("Trim only if you need to")
                        .color(p.dim)
                        .size(11.0),
                )
                .truncate(),
            );
        });
    });
    let resp = ui
        .interact(inner.response.rect, id, egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.clicked() {
        open = !open;
        ui.data_mut(|d| d.insert_temp(id, open));
    }
    hover_tip(
        &resp,
        "Receive gain and transmit level. Set once for your radio; click to show or hide them.",
    );
    open
}

/// A level slider (#241; a slider again since the 2026-12-04 redesign):
/// drag the knob, scroll to step it, double-click for 0 dB. Returns the
/// value to send once the operator lets go of it.
fn level_slider(
    ui: &mut egui::Ui,
    k: &str,
    held: &mut Option<(f32, Instant)>,
    now_db: f32,
    range: std::ops::RangeInclusive<f32>,
    step: f64,
    tip: &str,
) -> Option<f32> {
    let p = pal();
    let (lo, hi) = (*range.start(), *range.end());
    let snap = |v: f32| (((v as f64 / step).round() * step) as f32).clamp(lo, hi);
    let mut v = match *held {
        Some((v, at)) if at.elapsed() < Duration::from_secs(4) => v,
        _ => now_db,
    }
    .clamp(lo, hi);
    let mut send = None;
    let knob = 7.0;
    let inner = ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.spacing_mut().interact_size.y = 18.0;
        let (rect, resp) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), 18.0 + 2.0 * knob + 2.0),
            egui::Sense::click_and_drag(),
        );
        let track = egui::Rect::from_min_max(
            egui::pos2(rect.left() + knob, rect.bottom() - knob - 3.0),
            egui::pos2(rect.right() - knob, rect.bottom() - knob + 1.0),
        );
        if resp.dragged() {
            if let Some(at) = resp.interact_pointer_pos() {
                let f = ((at.x - track.left()) / track.width()).clamp(0.0, 1.0);
                v = lo + f * (hi - lo);
                *held = Some((v, Instant::now()));
            }
        }
        if resp.drag_stopped() {
            v = snap(v);
            *held = Some((v, Instant::now()));
            send = Some(v);
        }
        if resp.hovered() {
            let scroll = ui.input(|i| i.raw_scroll_delta.y);
            if scroll != 0.0 {
                v = snap(v + scroll.signum() * step as f32);
                *held = Some((v, Instant::now()));
                send = Some(v);
            }
        }
        if resp.double_clicked() {
            v = 0.0f32.clamp(lo, hi);
            *held = Some((v, Instant::now()));
            send = Some(v);
        }
        let frac = ((v - lo) / (hi - lo)).clamp(0.0, 1.0);
        let painter = ui.painter();
        let words_y = rect.top() + 9.0;
        painter.text(
            egui::pos2(rect.left(), words_y),
            egui::Align2::LEFT_CENTER,
            k,
            FontId::proportional(12.5),
            p.dim,
        );
        painter.text(
            egui::pos2(rect.right(), words_y),
            egui::Align2::RIGHT_CENTER,
            format!("{} dB", db_text(v, 1)),
            FontId::proportional(12.5),
            p.fg,
        );
        painter.rect_filled(track, 2.0, p.line);
        let x = track.left() + track.width() * frac;
        if frac > 0.0 {
            painter.rect_filled(
                egui::Rect::from_min_max(track.min, egui::pos2(x, track.bottom())),
                2.0,
                p.accent,
            );
        }
        let active = resp.dragged() || resp.hovered();
        painter.circle(
            egui::pos2(x, track.center().y),
            knob,
            if p.dark {
                Color32::from_gray(228)
            } else {
                Color32::WHITE
            },
            Stroke::new(1.0_f32, if active { p.accent } else { p.dim }),
        );
        resp
    });
    hover_tip(
        &inner.inner,
        format!("{k} {v:.1} dB. Drag to change, scroll to step, double-click for 0 dB. {tip}"),
    );
    send
}

/// Faint target zones behind the IN meter (#241): too quiet, good, noisy
/// (HF level busy test), too hot.
const ZONE_GOOD: Color32 = Color32::from_rgb(23, 61, 31);
const ZONE_BUSY: Color32 = Color32::from_rgb(61, 52, 22);
const ZONE_HOT: Color32 = Color32::from_rgb(74, 36, 24);

/// A target zone's fill: modem73's fixed dark tints, or the look's green,
/// amber and red faintly over its own background.
fn zone(classic: Color32, tone: Color32) -> Color32 {
    if look::look() == look::Look::Classic {
        classic
    } else {
        tone.gamma_multiply(if pal().dark { 0.28 } else { 0.22 })
    }
}

/// The colour of the station's word for the receive level (#241).
fn word_color(word: &str) -> Color32 {
    match word {
        "good" => pal().green,
        "high" | "noisy" => pal().amber,
        "clipping" => pal().red,
        _ => pal().dim,
    }
}

/// The Receive meter (#241): the level over its target zones in the colour of
/// the station's word, with the last half second's peak as a tick. Without
/// a live level (Windows, an older modem73) it is the plain meter.
fn input_meter_row(ui: &mut egui::Ui, s: &StatusSnapshot) {
    let live = crate::presets::audio_meter_live(&s.audio_label);
    if s.audio_in_word.is_empty() || !live {
        audio_meter_row(
            ui,
            "Receive",
            meter_idle(s, "Quiet"),
            s.audio_in_db,
            live,
            None,
            "Receive audio from the radio (sound card capture). Green is a healthy level; orange is clipping.",
        );
        return;
    }
    use crate::levels::{BUSY_MARGIN_DB, HIGH_DB, LOW_DB, LOW_DB_LEVEL};
    let (low, good) = match (s.csma_mode.as_str(), s.csma_threshold_db) {
        ("level", Some(th)) => (LOW_DB_LEVEL, (th - BUSY_MARGIN_DB).min(HIGH_DB)),
        _ => (LOW_DB, HIGH_DB),
    };
    let color = word_color(&s.audio_in_word);
    let inner = ui.horizontal(|ui| {
        meter_key(ui, "Receive");
        let h = ui.spacing().interact_size.y;
        let (rect, bar) = meter_bar(ui);
        let x_of = |db: f32| bar.left() + bar.width() * crate::presets::audio_level_frac(db);
        let painter = ui.painter();
        painter.rect_filled(bar, 2.0, pal().line);
        for (a, b, c) in [
            (low, good, zone(ZONE_GOOD, pal().green)),
            (good, HIGH_DB, zone(ZONE_BUSY, pal().amber)),
            (HIGH_DB, 0.0, zone(ZONE_HOT, pal().red)),
        ] {
            if b > a {
                painter.rect_filled(
                    egui::Rect::from_min_max(
                        egui::pos2(x_of(a), bar.top()),
                        egui::pos2(x_of(b), bar.bottom()),
                    ),
                    0.0,
                    c,
                );
            }
        }
        let level = egui::Rect::from_min_max(
            egui::pos2(bar.left(), bar.top() + 2.0),
            egui::pos2(x_of(s.audio_in_db), bar.bottom() - 2.0),
        );
        if level.width() > 0.5 {
            painter.rect_filled(level, 0.0, color);
        }
        if let Some(peak) = s.audio_in_peak_db {
            let x = x_of(peak);
            painter.line_segment(
                [
                    egui::pos2(x, rect.top() + 2.0),
                    egui::pos2(x, rect.bottom() - 2.0),
                ],
                egui::Stroke::new(1.5_f32, pal().fg),
            );
        }
        meter_note(ui, h, RichText::new(db_text(s.audio_in_db, 0)).color(color));
    });
    let resp = ui.interact(
        inner.response.rect,
        ui.id().with(("audio_meter", "IN")),
        egui::Sense::hover(),
    );
    let mut tip = format!(
        "Receive audio from the radio: {:.0} dBFS RMS",
        s.audio_in_db
    );
    if let Some(p) = s.audio_in_peak_db {
        tip.push_str(&format!(", peak {p:.0}"));
    }
    if let Some(c) = s.audio_in_clip_pct {
        tip.push_str(&format!(", {c:.1}% clipped"));
    }
    tip.push_str(&format!(
        " ({}). The green band is the target ({low:.0} to {good:.0} dBFS); the white tick is the peak.",
        s.audio_in_word
    ));
    if !s.audio_in_hint.is_empty() {
        tip.push_str("\n\n");
        tip.push_str(&s.audio_in_hint);
    }
    hover_tip(&resp, tip);
}

/// How far the mail gateway search has got, for the MAIL GW bar: lit
/// segments (of [`MAIL_GW_STEPS`]) and their colour. Read from the status
/// line, so the line itself can go in the hover tip.
fn mail_gw_stage(line: &str) -> (usize, Color32) {
    if line.starts_with("Auto: not asked") {
        (0, pal().dim)
    } else if line.starts_with("Auto: asking") {
        (1, pal().purple)
    } else if line.starts_with(crate::mail::pick::NO_GATEWAY_HEARD) || line.starts_with("Radio+") {
        (MAIL_GW_STEPS, pal().orange)
    } else {
        // Auto picked a gateway, or one is typed in setup.
        (MAIL_GW_STEPS, pal().green)
    }
}

/// Ask, heard, ready.
const MAIL_GW_STEPS: usize = 3;

/// The mail gateway search in a word, for the inspector's Mail gateway row.
fn mail_gw_word(line: &str) -> &'static str {
    match mail_gw_stage(line) {
        (0, _) => "Not asked",
        (1, _) => "Asking",
        (_, c) if c == pal().orange => "None heard",
        _ => "Ready",
    }
}

/// The mail gateway as a bar of its four states (Tobias 2026-12-04, like
/// the station state): Not asked, Asking, Ready and None heard, the
/// current one filled in its colour. The same size as the station state
/// bar, under its own heading. The full line is the hover tip.
fn mail_gw_row(ui: &mut egui::Ui, line: &str) {
    let p = pal();
    let now = mail_gw_word(line);
    inspector_group(ui, "Mail gateway");
    ui.add_space(BAR_HEADING_GAP);
    let resp = segmented_bar(
        ui,
        &[
            ("Not asked", p.dim),
            ("Asking", p.purple),
            ("Ready", p.green),
            ("None heard", p.orange),
        ],
        now,
        STATE_BAR_H,
        STATE_BAR_TEXT,
    );
    hover_tip(
        &resp,
        format!(
            "Mail gateway: {}. Not asked: no mail has needed one yet. Asking: looking for one over the radio. Ready: a gateway answered. None heard: no gateway answered.",
            line.trim_end_matches(['…', '.'])
        ),
    );
}

/// A plain Signal meter (Transmit, or Receive without a live level): the
/// level in `tone`, or in green, purple and orange bands without one,
/// then its dBFS. While nothing
/// is on it the note says `idle` (see [`meter_idle`]), not a dash
/// (Tobias 2026-12-04).
fn audio_meter_row(
    ui: &mut egui::Ui,
    k: &str,
    idle: (&str, Color32),
    db: f32,
    live: bool,
    tone: Option<Color32>,
    tip: &str,
) {
    let inner = ui.horizontal(|ui| {
        meter_key(ui, k);
        let h = ui.spacing().interact_size.y;
        let (_, bar) = meter_bar(ui);
        let painter = ui.painter();
        painter.rect_filled(bar, 2.0, pal().line);
        let show = live && !crate::presets::audio_level_idle(db);
        let frac = if show {
            crate::presets::audio_level_frac(db)
        } else {
            0.0
        };
        if frac > 0.01 {
            let zones = match tone {
                Some(c) => [(0.00, 1.00, c); 3],
                None => [
                    (0.00, 0.66, pal().green),
                    (0.66, 0.88, pal().purple),
                    (0.88, 1.00, pal().orange),
                ],
            };
            for (start, end, color) in zones {
                let a = frac.min(end);
                if a <= start {
                    continue;
                }
                let x0 = bar.left() + bar.width() * start;
                let x1 = bar.left() + bar.width() * a;
                painter.rect_filled(
                    egui::Rect::from_min_max(
                        egui::pos2(x0, bar.top()),
                        egui::pos2(x1, bar.bottom()),
                    ),
                    2.0,
                    color,
                );
            }
        }
        let note = if show {
            db_text(db, 0)
        } else {
            idle.0.to_string()
        };
        let color = if !show {
            idle.1
        } else if let Some(c) = tone {
            c
        } else if db > -3.0 {
            pal().orange
        } else if db < -35.0 {
            pal().dim
        } else {
            pal().green
        };
        meter_note(ui, h, RichText::new(note).color(color));
    });
    let resp = ui.interact(
        inner.response.rect,
        ui.id().with(("audio_meter", k)),
        egui::Sense::hover(),
    );
    hover_tip(&resp, tip);
}

/// Window width from which setup shows two columns.
const SETUP_TWO_COLUMNS_PX: f32 = 900.0;

/// A pick list's arrow, drawn the way each platform draws it: macOS pop-up
/// buttons show up and down chevrons (HIG Pop-up buttons), elementary and
/// Windows 11 a down chevron, modem73 egui's filled triangle.
fn pick_icon(
    ui: &egui::Ui,
    rect: egui::Rect,
    visuals: &egui::style::WidgetVisuals,
    _open: bool,
    _side: egui::AboveOrBelow,
) {
    if look::mac() {
        // The blue pop-up mark, as on the station inspector's rows.
        mac::popup_mark(ui.painter(), rect.center());
        return;
    }
    paint_pick_arrow(ui.painter(), rect, visuals.fg_stroke.color);
}

fn paint_pick_arrow(painter: &egui::Painter, rect: egui::Rect, color: Color32) {
    let c = rect.center();
    let w = rect.width() * 0.32;
    match look::look() {
        look::Look::Classic => {
            let (hw, hh) = (rect.width() * 0.35, rect.height() * 0.225);
            painter.add(egui::Shape::convex_polygon(
                vec![
                    egui::pos2(c.x - hw, c.y - hh),
                    egui::pos2(c.x + hw, c.y - hh),
                    egui::pos2(c.x, c.y + hh),
                ],
                color,
                Stroke::NONE,
            ));
        }
        look::Look::MacOs => {
            let stroke = Stroke::new(1.4_f32, color);
            let (h, gap) = (w * 0.62, 2.2);
            painter.line_segment(
                [
                    egui::pos2(c.x - w, c.y - gap),
                    egui::pos2(c.x, c.y - gap - h),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    egui::pos2(c.x, c.y - gap - h),
                    egui::pos2(c.x + w, c.y - gap),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    egui::pos2(c.x - w, c.y + gap),
                    egui::pos2(c.x, c.y + gap + h),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    egui::pos2(c.x, c.y + gap + h),
                    egui::pos2(c.x + w, c.y + gap),
                ],
                stroke,
            );
        }
        _ => {
            let stroke = Stroke::new(1.3_f32, color);
            let h = w * 0.55;
            painter.line_segment(
                [
                    egui::pos2(c.x - w, c.y - h / 2.0),
                    egui::pos2(c.x, c.y + h / 2.0),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    egui::pos2(c.x, c.y + h / 2.0),
                    egui::pos2(c.x + w, c.y - h / 2.0),
                ],
                stroke,
            );
        }
    }
}

/// The setups that work with any radio, under "Any other radio" in Setup:
/// (setup path, label).
const GENERIC_SETUPS: [(usize, &str); 4] = [
    (1, "Handheld + Digirig"),
    (2, "Audio cable (VOX)"),
    (3, "HF rig through rigctld (any Hamlib radio)"),
    (5, "KISS TNC on a serial port"),
];
const OTHER_RADIO: &str = "Any other radio";

/// Room inside a one-line text box: in the native looks the box is as
/// tall as a button beside it; modem73 keeps egui's tight box.
fn field_margin(ui: &egui::Ui) -> egui::Margin {
    if look::look() == look::Look::Classic {
        return egui::Margin::symmetric(4.0, 2.0);
    }
    let text = ui.text_style_height(&egui::TextStyle::Body);
    let y = ((ui.spacing().interact_size.y - text) / 2.0).max(2.0);
    egui::Margin::symmetric(6.0, y)
}

/// Setup's device rows (CAT, Serial, Port, Radio, In, Out): one key
/// width, one picker width and one box width, so the rows line up.
const SETUP_PICK_W: f32 = 220.0;

/// A device row's text box: 160 wide, narrower only when the column is.
fn setup_box_w(ui: &egui::Ui) -> f32 {
    if look::mac() {
        // macOS: fields fill their grouped box.
        return (ui.available_width() - field_margin(ui).sum().x).max(80.0);
    }
    (ui.available_width() - 8.0).clamp(80.0, 160.0)
}

/// Width of a Setup text box with `beside` points of buttons after it:
/// 160 in most looks, the rest of the row on a Mac.
fn setup_text_w(ui: &egui::Ui, beside: f32) -> f32 {
    if look::mac() {
        (ui.available_width() - beside - field_margin(ui).sum().x).max(80.0)
    } else {
        160.0
    }
}

/// A Setup note under the fields: indented like them, and only as tall as
/// its words (a row would be as tall as a button, leaving gaps).
fn setup_note<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let left = setup_note_indent(ui);
    egui::Frame::none()
        .inner_margin(egui::Margin {
            left,
            ..Default::default()
        })
        .show(ui, |ui| {
            // Left-aligned, not justified like the column it sits in.
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), add)
                .inner
        })
        .inner
}

/// Where Setup's notes start: under the fields, not under the labels.
fn setup_note_indent(ui: &egui::Ui) -> f32 {
    20.0 + setup_key_w() + ui.spacing().item_spacing.x
}

fn setup_key_w() -> f32 {
    // modem73 is monospaced: room for "Local web server".
    if look::look() == look::Look::Classic {
        128.0
    } else {
        104.0
    }
}

/// The label column every Setup row shares (Callsign, Mail gateway, Grid,
/// GPS, Look, Operator mode, Make, Model, CAT, In, Out...), so fields start together.
fn setup_key(ui: &mut egui::Ui, k: &str) {
    let size = egui::vec2(setup_key_w(), ui.spacing().interact_size.y);
    ui.allocate_ui_with_layout(
        size,
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_min_size(size);
            ui.label(RichText::new(k).color(pal().dim));
        },
    );
}

fn audio_device_row(
    ui: &mut egui::Ui,
    label: &str,
    hint: &str,
    value: &mut String,
    devices: &[String],
    salt: &str,
) {
    ui.horizontal(|ui| {
        ui.add_space(20.0);
        setup_key(ui, label);
        if !devices.is_empty() {
            let shown = if value.is_empty() {
                "(system default)".to_string()
            } else {
                value.clone()
            };
            egui::ComboBox::from_id_salt(salt)
                .icon(pick_icon)
                .selected_text(shown)
                .width(SETUP_PICK_W)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(value.is_empty(), "(system default)")
                        .clicked()
                    {
                        value.clear();
                    }
                    for d in devices {
                        ui.selectable_value(value, d.clone(), d);
                    }
                });
        }
        ui.add(
            egui::TextEdit::singleline(value)
                .margin(field_margin(ui))
                .desired_width(setup_box_w(ui))
                .hint_text(placeholder(hint)),
        );
    });
}

fn cheat_line(ui: &mut egui::Ui, key: &str, tip: &str) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!("{key:11}"))
                .color(look::value())
                .font(FontId::monospace(10.0)),
        );
        ui.add(
            egui::Label::new(
                RichText::new(tip)
                    .color(pal().dim)
                    .font(FontId::monospace(10.0)),
            )
            .wrap(),
        );
    });
}

fn cheat_sheet(ui: &mut egui::Ui) {
    cheat_line(ui, "type", "send on this channel");
    cheat_line(ui, "/join #x", "open or create a room");
    cheat_line(ui, "/invite C", "add a callsign to room");
    cheat_line(ui, "/part", "leave this room on this computer");
    cheat_line(ui, "/prio", "channel default priority");
    cheat_line(ui, "! / !!", "priority / emergency line");
    cheat_line(ui, "CALL", "1:1, type their callsign");
    cheat_line(ui, "FREQ", "dial radio to match");
    cheat_line(ui, "MODE", "internet / RF / both");
    cheat_line(ui, "TOWER", "map pin in internet-radio");
    cheat_line(ui, "[tx] [ok]", "sent / delivered");
    cheat_line(ui, "RF", "rooms never encrypted");
    cheat_line(ui, "hub", "TLS to the map");
    cheat_line(ui, "close", "hides to the tray");
    cheat_line(ui, "quit", "stops station + beacon");
    cheat_line(ui, "setup", "toolbar → change radio");
    ui.add_space(2.0);
    ui.label(
        RichText::new("#bulletin is public · closed = invite list")
            .color(pal().dim)
            .font(FontId::monospace(9.0)),
    );
}

/// Draws a picker's key: the modem73 layout's own left-aligned key column.
type KeyFn = fn(&mut egui::Ui, &str);

/// Paints a pick list's arrow: [`pick_icon`] in the modem73 layout and
/// Setup, [`no_icon`] in the inspector's Setup rows.
type PickIcon = fn(&egui::Ui, egui::Rect, &egui::style::WidgetVisuals, bool, egui::AboveOrBelow);

/// A setting's saved word as the look says it: modem73 keeps `handheld`,
/// the native looks say `Handheld`.
fn pick_word(raw: &str) -> String {
    if look::look() == look::Look::Classic {
        return raw.to_string();
    }
    let mut c = raw.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

const TOWER_TIP: &str = "While internet-radio is on, show this station as a tower on the public map with its frequency beside the icon.";
const FILES_TIP: &str =
    "How a file in a direct chat goes out. Saved in wcr.toml as [rf] file_send.";
const DUTY_TIP: &str = "Radio type. A handheld rests 20 s after each 2 min block of mail TX so it does not heat-fade, a mobile 10 s, a base not at all. Saved in wcr.toml as [rf] duty.";
const ENCRYPT_TIP: &str = "Whether new direct chats and Radio+ mail start encrypted. Each chat and each new mail has its own padlock too. Groups are never encrypted. Saved in wcr.toml as [encryption] default_on.";

/// The BT FAST row's hover tip (QA #392).
fn bt_fast_tip() -> String {
    format!(
        "On switches the preset to vhf-fast; off goes back to vhf-fm. {} hf-good stays refused. Saved in wcr.toml as [modem] experimental_bt_vhf_fast.",
        crate::btaudio::VHF_FAST_WARNING
    )
}

/// Width left for a STATION picker or button on its row. Capped at the
/// panel's visible edge: one wide row (a long callsign, a narrow window)
/// widens the panel's layout past what is shown, and the pickers then
/// ran off the right side and got cropped (Tobias 2026-11-24).
fn row_width(ui: &egui::Ui) -> f32 {
    // A few points short of the edge, so the box's own right border is
    // drawn inside the clip and not cut off (Tobias 2026-11-24, on a Mac).
    let visible = ui.clip_rect().right() - ui.cursor().min.x - 3.0;
    ui.available_width().min(visible).max(40.0)
}

fn mode_pick(ui: &mut egui::Ui, current: Mode, key: KeyFn) -> Option<Mode> {
    let mut chosen = None;
    ui.horizontal(|ui| {
        key(ui, "MODE");
        let w = row_width(ui);
        egui::ComboBox::from_id_salt("mode_pick")
            .icon(pick_icon)
            .selected_text(
                RichText::new(current.as_str())
                    .color(mode_text(current))
                    .monospace(),
            )
            .width(w)
            .truncate()
            .show_ui(ui, |ui| {
                ui.set_min_width(w.max(160.0));
                for m in Mode::all() {
                    let row = ui.selectable_label(
                        m == current,
                        RichText::new(m.as_str()).color(mode_text(m)).monospace(),
                    );
                    hover_tip(&row, m.display_name());
                    if row.clicked() {
                        chosen = Some(m);
                    }
                }
            });
    });
    chosen
}

fn tower_toggle(ui: &mut egui::Ui, on: bool, key: KeyFn) -> Option<bool> {
    let mut flipped = None;
    let inner = ui.horizontal(|ui| {
        key(ui, "TOWER");
        let w = row_width(ui);
        let h = ui.spacing().interact_size.y;
        let label = if on { "on" } else { "off" };
        let color = if on { pal().green } else { pal().dim };
        let btn = ui.add_sized(
            [w, h],
            egui::Button::new(RichText::new(label).color(color).monospace())
                .fill(btn_fill())
                .stroke(btn_stroke(if on { pal().green } else { pal().line })),
        );
        if btn.clicked() {
            flipped = Some(!on);
        }
    });
    let resp = ui.interact(
        inner.response.rect,
        ui.id().with("tower_toggle"),
        egui::Sense::hover(),
    );
    hover_tip(&resp, TOWER_TIP);
    flipped
}

/// The BT FAST row (QA #392): experimental vhf-fast over Bluetooth audio.
/// Shown only on a Bluetooth audio radio. Returns the `/btfast` command when
/// the operator flips it; the node then moves the preset to vhf-fast (on)
/// or back to vhf-fm (off).
pub(crate) fn bt_fast_row(
    ui: &mut egui::Ui,
    s: &StatusSnapshot,
    key: KeyFn,
    warn: Color32,
) -> Option<String> {
    if !s.bt_audio() {
        return None;
    }
    let on = s.bt_vhf_fast;
    let mut chosen = None;
    let inner = ui.horizontal(|ui| {
        key(ui, "BT FAST");
        let w = row_width(ui);
        let h = ui.spacing().interact_size.y;
        let label = if on { "on (experimental)" } else { "off" };
        let color = if on { warn } else { pal().dim };
        let btn = ui.add_sized(
            [w, h],
            egui::Button::new(RichText::new(label).color(color).monospace())
                .truncate()
                .fill(btn_fill())
                .stroke(btn_stroke(if on { warn } else { pal().line })),
        );
        if btn.clicked() {
            chosen = Some(format!("/btfast {}", if on { "off" } else { "on" }));
        }
    });
    let resp = ui.interact(
        inner.response.rect,
        ui.id().with("bt_fast_row"),
        egui::Sense::hover(),
    );
    // The SBC warning lives in the hover tip only: as a line under the
    // row it was messy (Tobias 2026-11-24).
    hover_tip(&resp, bt_fast_tip());
    chosen
}

/// The FILES setting (QA #365): how a file in a direct chat goes out.
/// `None` on a preset or a TNC that carries no files, so no row shows.
fn file_send_setting(s: &StatusSnapshot) -> Option<(crate::config::RfConfig, Preset)> {
    let preset = Preset::parse(&s.preset)?;
    if !s.tnc.is_empty() || !crate::proto::file::preset_allows(preset) {
        return None;
    }
    let mut rf = crate::config::RfConfig::default();
    if !s.file_send.is_empty() {
        let _ = rf.set_file_send(&s.file_send);
    }
    Some((rf, preset))
}

/// The FILES pick list, `selected` on its face. Returns the command to send.
fn file_send_combo(
    ui: &mut egui::Ui,
    rf: &crate::config::RfConfig,
    w: f32,
    icon: PickIcon,
    selected: impl Into<egui::WidgetText>,
) -> Option<String> {
    let mut chosen = None;
    egui::ComboBox::from_id_salt("file_send_pick")
        .icon(icon)
        .selected_text(selected)
        .width(w)
        .truncate()
        .show_ui(ui, |ui| {
            ui.set_min_width(w.max(160.0));
            for c in crate::config::FILE_SEND_CHOICES {
                let row = ui.selectable_label(
                    rf.file_send == c,
                    RichText::new(pick_word(c))
                        .color(look::value())
                        .monospace(),
                );
                hover_tip(
                    &row,
                    match c {
                        "auto" => "Burst on vhf-fast, piece by piece on vhf-fm and afsk-1200.",
                        "burst" => "Every piece back to back, then the far end says once what it lacks and only that goes again. For a strong link.",
                        _ => "One piece at a time, each with its own receipt. Slower; for a weak or marginal link.",
                    },
                );
                if row.clicked() && rf.file_send != c {
                    chosen = Some(format!("/filesend {c}"));
                }
            }
        });
    chosen
}

/// The FILES row of the modem73 layout. Returns the command to send.
fn file_send_row(ui: &mut egui::Ui, s: &StatusSnapshot, key: KeyFn) -> Option<String> {
    let (rf, preset) = file_send_setting(s)?;
    let mut chosen = None;
    let inner = ui.horizontal(|ui| {
        key(ui, "FILES");
        let w = row_width(ui);
        let current = RichText::new(rf.file_send_word(preset))
            .color(look::value())
            .monospace();
        chosen = file_send_combo(ui, &rf, w, pick_icon, current);
    });
    let resp = ui.interact(
        inner.response.rect,
        ui.id().with("file_send_row"),
        egui::Sense::hover(),
    );
    hover_tip(&resp, FILES_TIP);
    chosen
}

/// What switches on once the encryption warning is accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
enum EncAsk {
    /// The padlock on this direct chat.
    Chat(String),
    /// The station default.
    Default,
    /// The New mail padlock.
    Mail,
}

/// What the ENCRYPT row asks for.
enum EncRow {
    /// Show the warning first.
    Warn,
    Set(bool),
}

/// The ENCRYPT row: whether new direct chats and Radio+ mail start
/// encrypted. Switching it on the first time shows the legal warning.
fn encrypt_row(ui: &mut egui::Ui, s: &StatusSnapshot, key: KeyFn) -> Option<EncRow> {
    let on = s.encrypt_accepted && s.encrypt_default;
    let mut chosen = None;
    let inner = ui.horizontal(|ui| {
        key(ui, "ENCRYPT");
        let w = row_width(ui);
        let h = ui.spacing().interact_size.y;
        // Words only: the monospace font has no padlock glyph.
        let label = if on {
            "on by default"
        } else {
            "off by default"
        };
        let color = if on { pal().accent } else { pal().dim };
        let btn = ui.add_sized(
            [w, h],
            egui::Button::new(RichText::new(label).color(color).monospace())
                .truncate()
                .fill(btn_fill())
                .stroke(btn_stroke(if on { pal().accent } else { pal().line })),
        );
        if btn.clicked() {
            chosen = Some(if on {
                EncRow::Set(false)
            } else if s.encrypt_accepted {
                EncRow::Set(true)
            } else {
                EncRow::Warn
            });
        }
    });
    let resp = ui.interact(
        inner.response.rect,
        ui.id().with("encrypt_row"),
        egui::Sense::hover(),
    );
    hover_tip(&resp, ENCRYPT_TIP);
    chosen
}

/// The warning shown before anything is encrypted. True once accepted.
fn encryption_warning(ctx: &egui::Context, open: &mut bool) -> bool {
    let mut accepted = false;
    egui::Window::new(
        RichText::new("Encryption and your licence")
            .color(pal().orange)
            .monospace(),
    )
    .collapsible(false)
    .resizable(false)
    .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
    .show(ctx, |ui| {
        ui.set_max_width(420.0);
        ui.label(RichText::new(crate::sealing::words::WARNING).monospace());
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if ui
                .add(hair_btn("I understand, switch on", pal().orange))
                .clicked()
            {
                accepted = true;
                *open = false;
            }
            if ui.add(hair_btn("Cancel", look::value())).clicked() {
                *open = false;
            }
        });
    });
    accepted
}

/// The RADIO setting (QA #365): handheld, mobile or base, for rests
/// between long blocks of TX. `None` on a hardware TNC, so no row shows.
fn duty_setting(s: &StatusSnapshot) -> Option<crate::config::RfConfig> {
    if !s.tnc.is_empty() {
        return None;
    }
    let mut rf = crate::config::RfConfig::default();
    if !s.duty.is_empty() {
        let _ = rf.set_duty(&s.duty);
    }
    Some(rf)
}

/// The RADIO pick list. Returns the command to send.
fn duty_combo(
    ui: &mut egui::Ui,
    rf: &crate::config::RfConfig,
    w: f32,
    icon: PickIcon,
) -> Option<String> {
    let mut chosen = None;
    egui::ComboBox::from_id_salt("duty_pick")
        .icon(icon)
        .selected_text(
            RichText::new(pick_word(&rf.duty))
                .color(look::value())
                .monospace(),
        )
        .width(w)
        .truncate()
        .show_ui(ui, |ui| {
            ui.set_min_width(w.max(160.0));
            for c in crate::config::DUTY_CHOICES {
                let row = ui.selectable_label(
                    rf.duty == c,
                    RichText::new(pick_word(c)).color(look::value()).monospace(),
                );
                hover_tip(&row, &crate::config::duty_help(c));
                if row.clicked() && rf.duty != c {
                    chosen = Some(format!("/duty {c}"));
                }
            }
        });
    chosen
}

/// The RADIO row of the modem73 layout. Returns the command to send.
fn duty_row(ui: &mut egui::Ui, s: &StatusSnapshot, key: KeyFn) -> Option<String> {
    let rf = duty_setting(s)?;
    let mut chosen = None;
    let inner = ui.horizontal(|ui| {
        key(ui, "RADIO");
        let w = row_width(ui);
        chosen = duty_combo(ui, &rf, w, pick_icon);
    });
    let resp = ui.interact(
        inner.response.rect,
        ui.id().with("duty_row"),
        egui::Sense::hover(),
    );
    hover_tip(&resp, DUTY_TIP);
    chosen
}

/// The PRESET row of the modem73 layout. Returns the preset picked.
fn preset_pick(ui: &mut egui::Ui, s: &StatusSnapshot, key: KeyFn) -> Option<String> {
    let mut chosen = None;
    ui.horizontal(|ui| {
        key(ui, "PRESET");
        let w = row_width(ui);
        chosen = preset_combo(ui, s, w, pick_icon);
    });
    chosen
}

/// The PRESET pick list. Returns the preset picked.
fn preset_combo(ui: &mut egui::Ui, s: &StatusSnapshot, w: f32, icon: PickIcon) -> Option<String> {
    let current = s.preset.as_str();
    let shown = Preset::parse(current).map_or_else(|| current.to_string(), |p| s.preset_label(p));
    let mut chosen = None;
    egui::ComboBox::from_id_salt("preset_pick")
        .icon(icon)
        .selected_text(RichText::new(shown).color(look::value()).monospace())
        .width(w)
        .truncate()
        .show_ui(ui, |ui| {
            ui.set_min_width(w.max(160.0));
            for p in s.offered_presets() {
                let value = p.as_str();
                let row = ui.selectable_label(
                    value == current,
                    RichText::new(s.preset_label(p))
                        .color(look::value())
                        .monospace(),
                );
                let tip = if p == Preset::VhfFast && s.bt_audio() {
                    crate::btaudio::VHF_FAST_WARNING
                } else {
                    p.description()
                };
                hover_tip(&row, tip);
                if row.clicked() {
                    chosen = Some(value.to_string());
                }
            }
        });
    chosen
}

/// The FREQ row of the modem73 layout. Returns the selected row when the
/// operator picks one.
fn freq_pick(
    ui: &mut egui::Ui,
    current_khz: u32,
    source: &str,
    last: Option<crate::band::CallingFreq>,
    key: KeyFn,
) -> Option<crate::band::CallingFreq> {
    let mut picked = None;
    ui.horizontal(|ui| {
        key(ui, "FREQ");
        let w = row_width(ui);
        picked = freq_combo(ui, current_khz, source, last, w, pick_icon);
    });
    picked
}

/// Calling-frequency picker, `w` wide. Returns the selected row when the
/// operator picks one.
fn freq_combo(
    ui: &mut egui::Ui,
    current_khz: u32,
    source: &str,
    last: Option<crate::band::CallingFreq>,
    w: f32,
    icon: PickIcon,
) -> Option<crate::band::CallingFreq> {
    let options = crate::band::calling_freqs();
    let current_row = last
        .filter(|c| c.khz == current_khz)
        .or_else(|| options.iter().copied().find(|c| c.khz == current_khz));
    let mut selected = current_row;
    let current_label = if current_khz == 0 {
        pick_word("set frequency…")
    } else if let Some(c) = current_row {
        c.closed_label()
    } else {
        match crate::band::band_for_khz(current_khz) {
            Some(b) => format!("{} {b}", crate::band::fmt_mhz(current_khz)),
            None => crate::band::fmt_mhz(current_khz),
        }
    };
    let hover = if current_khz == 0 {
        "Suggested calling spots. Type to filter. HF data is USB; CB is per region.".to_string()
    } else if let Some(c) = current_row {
        if source.is_empty() || source == "none" {
            c.detail()
        } else {
            format!("{} · {source}", c.detail())
        }
    } else if source.is_empty() || source == "none" {
        crate::band::describe(current_khz)
    } else {
        format!("{} · {source}", crate::band::describe(current_khz))
    };
    ui.horizontal(|ui| {
        let popup_id = ui.make_persistent_id("freq_pick_popup");
        // Text left-aligned like the MODE and PRESET pickers' (a button
        // places its text by the layout it sits in).
        let button = ui
            .with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_max_width(w);
                ui.add(
                    egui::Button::new(
                        RichText::new(format!("{current_label}  "))
                            .color(if current_khz == 0 {
                                pal().dim
                            } else {
                                look::value()
                            })
                            .monospace(),
                    )
                    .wrap_mode(egui::TextWrapMode::Truncate)
                    .min_size(egui::vec2(w, ui.spacing().interact_size.y)),
                )
            })
            .inner;
        // The same arrow, in the same place, as the MODE and PRESET pickers.
        let r = button.rect;
        let sp = ui.spacing();
        let arrow = egui::Rect::from_center_size(
            egui::pos2(
                r.right() - sp.button_padding.x - sp.icon_width / 2.0,
                r.center().y,
            ),
            egui::vec2(sp.icon_width, sp.icon_width),
        );
        icon(
            ui,
            arrow,
            &ui.visuals().widgets.inactive,
            false,
            egui::AboveOrBelow::Below,
        );
        if button.clicked() {
            ui.memory_mut(|m| m.toggle_popup(popup_id));
        }
        egui::popup::popup_below_widget(
            ui,
            popup_id,
            &button,
            egui::popup::PopupCloseBehavior::CloseOnClickOutside,
            |ui| {
                ui.set_min_width(268.0);
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                egui::ScrollArea::vertical()
                    .max_height(360.0)
                    .show(ui, |ui| {
                        let filter_id = egui::Id::new("wcr_freq_pick_filter");
                        let mut filter =
                            ui.data_mut(|d| d.get_temp::<String>(filter_id).unwrap_or_default());
                        ui.add(
                            egui::TextEdit::singleline(&mut filter)
                                .margin(field_margin(ui))
                                .hint_text(placeholder("filter band, USB, UK…"))
                                .font(FontId::monospace(12.0))
                                .desired_width(f32::INFINITY),
                        );
                        ui.data_mut(|d| d.insert_temp(filter_id, filter.clone()));
                        let q = filter.trim().to_ascii_lowercase();
                        let filtering = !q.is_empty();
                        ui.add_space(4.0);

                        if current_khz > 0 && !options.iter().any(|c| c.khz == current_khz) {
                            let label = match crate::band::band_for_khz(current_khz) {
                                Some(b) => {
                                    format!("{} {b}  current", crate::band::fmt_mhz(current_khz))
                                }
                                None => format!("{}  current", crate::band::fmt_mhz(current_khz)),
                            };
                            ui.label(RichText::new(label).color(look::value()).monospace());
                            ui.separator();
                        }

                        let current_is_cb = current_row.map(|c| c.band() == "CB").unwrap_or(false);
                        let current_is_lf = current_row
                            .map(|c| matches!(c.band(), "MURS" | "PMR446" | "FRS"))
                            .unwrap_or(false);

                        freq_group_block(
                            ui,
                            "HF",
                            &mut selected,
                            |c| freq_kind(c) == FreqKind::Hf,
                            options,
                            &q,
                        );
                        freq_group_block(
                            ui,
                            "VHF / UHF",
                            &mut selected,
                            |c| freq_kind(c) == FreqKind::Vhf,
                            options,
                            &q,
                        );

                        let cb_rows = freq_filtered(options, &q, FreqKind::Cb);
                        if !cb_rows.is_empty() {
                            freq_fold(
                                ui,
                                "wcr_freq_cb_open",
                                "CB  11m",
                                current_is_cb || filtering,
                                |ui| freq_cb_rows(ui, &mut selected, &cb_rows),
                            );
                        }

                        let lf_rows = freq_filtered(options, &q, FreqKind::LicenceFree);
                        if !lf_rows.is_empty() {
                            freq_fold(
                                ui,
                                "wcr_freq_lf_open",
                                "licence-free",
                                current_is_lf || filtering,
                                |ui| {
                                    for c in lf_rows {
                                        freq_row(ui, &mut selected, c);
                                    }
                                },
                            );
                        }
                    });
                if selected != current_row {
                    ui.memory_mut(|m| m.close_popup());
                }
            },
        );
        hover_tip(&button, hover);
    });
    let picked = match (selected, current_row) {
        (Some(next), Some(cur)) if next == cur => None,
        (Some(next), _) => Some(next),
        (None, _) => None,
    };
    if picked.is_some() {
        ui.data_mut(|d| d.insert_temp(egui::Id::new("wcr_freq_pick_filter"), String::new()));
    }
    picked
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FreqKind {
    Hf,
    Vhf,
    Cb,
    LicenceFree,
}

fn freq_kind(c: &crate::band::CallingFreq) -> FreqKind {
    match c.band() {
        "CB" => FreqKind::Cb,
        "MURS" | "PMR446" | "FRS" => FreqKind::LicenceFree,
        "6m" | "4m" | "2m" | "1.25m" | "70cm" | "23cm" => FreqKind::Vhf,
        _ => FreqKind::Hf,
    }
}

fn freq_matches(c: &crate::band::CallingFreq, q: &str) -> bool {
    if q.is_empty() {
        return true;
    }
    format!(
        "{} {} {} {} {} {}",
        c.region,
        c.band(),
        c.mode,
        c.note,
        crate::band::fmt_mhz(c.khz),
        c.preset
    )
    .to_ascii_lowercase()
    .contains(q)
}

fn freq_filtered(
    options: &[crate::band::CallingFreq],
    q: &str,
    kind: FreqKind,
) -> Vec<crate::band::CallingFreq> {
    options
        .iter()
        .copied()
        .filter(|c| freq_kind(c) == kind && freq_matches(c, q))
        .collect()
}

fn freq_fold(
    ui: &mut egui::Ui,
    id: &'static str,
    title: &str,
    force_open: bool,
    add: impl FnOnce(&mut egui::Ui),
) {
    let store = egui::Id::new(id);
    let mut open = ui.data_mut(|d| d.get_temp::<bool>(store).unwrap_or(false));
    let arrow = if open { "▾" } else { "▸" };
    let header = ui.add(
        egui::Label::new(
            RichText::new(format!("{arrow}  {title}"))
                .color(pal().dim)
                .monospace(),
        )
        .sense(egui::Sense::click()),
    );
    if header.clicked() {
        open = !open;
    }
    if force_open {
        open = true;
    }
    ui.data_mut(|d| d.insert_temp(store, open));
    if open {
        ui.indent(id, |ui| add(ui));
    }
}

fn freq_group_block(
    ui: &mut egui::Ui,
    title: &str,
    selected: &mut Option<crate::band::CallingFreq>,
    keep: impl Fn(&crate::band::CallingFreq) -> bool,
    options: &[crate::band::CallingFreq],
    q: &str,
) {
    let rows: Vec<_> = options
        .iter()
        .copied()
        .filter(|c| keep(c) && freq_matches(c, q))
        .collect();
    if rows.is_empty() {
        return;
    }
    ui.label(RichText::new(title).color(pal().dim).monospace());
    for c in rows {
        freq_row(ui, selected, c);
    }
    ui.add_space(2.0);
}

fn freq_cb_rows(
    ui: &mut egui::Ui,
    selected: &mut Option<crate::band::CallingFreq>,
    rows: &[crate::band::CallingFreq],
) {
    let mut rows = rows.to_vec();
    rows.sort_by_key(|c| (cb_region_rank(c.region), cb_mode_rank(c.mode), c.khz));
    let mut last_region = "";
    for c in rows {
        if c.region != last_region {
            last_region = c.region;
            ui.label(
                RichText::new(last_region)
                    .color(pal().accent)
                    .small()
                    .monospace(),
            );
        }
        freq_row(ui, selected, c);
    }
}

fn cb_region_rank(region: &str) -> u8 {
    match region {
        "US/CA" => 0,
        "EU" => 1,
        "UK" => 2,
        "DE" => 3,
        "AU" => 4,
        "NZ" => 5,
        _ => 9,
    }
}

fn cb_mode_rank(mode: &str) -> u8 {
    match mode {
        "AM" | "FM" => 0,
        "USB" => 1,
        "LSB" => 2,
        _ => 3,
    }
}

fn freq_row(
    ui: &mut egui::Ui,
    selected: &mut Option<crate::band::CallingFreq>,
    c: crate::band::CallingFreq,
) {
    let row = ui.selectable_value(
        selected,
        Some(c),
        RichText::new(c.list_label())
            .color(look::value())
            .monospace(),
    );
    hover_tip(&row, c.detail());
}

fn prio_pick(ui: &mut egui::Ui, current: &str) -> Option<&'static str> {
    let levels = ["routine", "priority", "emergency"];
    let mut selected = current.to_ascii_lowercase();
    if !levels.contains(&selected.as_str()) {
        selected = "routine".into();
    }
    let mut chosen = None;
    ui.horizontal(|ui| {
        ui.label(RichText::new("priority").color(pal().dim).monospace());
        let combo = egui::ComboBox::from_id_salt("chan_prio_pick")
            .icon(pick_icon)
            .selected_text(RichText::new(&selected).color(pal().orange).monospace())
            .width(120.0)
            .show_ui(ui, |ui| {
                for level in levels {
                    let row = ui.selectable_label(
                        selected == level,
                        RichText::new(level).color(pal().orange).monospace(),
                    );
                    hover_tip(
                        &row,
                        match level {
                            "routine" => "Default TTL 3 hops",
                            "priority" => "Faster relays, TTL 4. Or start a line with !",
                            "emergency" => "Double TX on RF, TTL 5. Or start a line with !!",
                            _ => "",
                        },
                    );
                    if row.clicked() {
                        chosen = Some(level);
                    }
                }
            });
        hover_tip(
            &combo.response,
            "Default priority for messages on this channel (synced to other stations). Override a line with ! or !!.",
        );
    });
    chosen.filter(|c| *c != current)
}

/// A mode's name in the pickers: its own colour in modem73, plain text in
/// the native looks.
fn mode_text(m: Mode) -> Color32 {
    if look::look() == look::Look::Classic {
        mode_color(m)
    } else {
        pal().fg
    }
}

fn mode_color(m: Mode) -> Color32 {
    match m {
        Mode::Internet => Color32::from_rgb(0, 229, 255),
        Mode::InternetRadio => pal().green,
        Mode::Radio => Color32::from_rgb(255, 191, 0),
        Mode::RadioPlus => Color32::from_rgb(255, 77, 255),
    }
}

fn tray_key(mode: Option<Mode>) -> i8 {
    match mode {
        None => 0,
        Some(Mode::Internet) => 1,
        Some(Mode::InternetRadio) => 2,
        Some(Mode::Radio) => 3,
        Some(Mode::RadioPlus) => 4,
    }
}

fn wave_rgb(mode: Option<Mode>) -> [u8; 3] {
    let c = mode.map(mode_color).unwrap_or(pal().accent);
    [c.r(), c.g(), c.b()]
}

fn app_icon() -> IconData {
    let (rgba, width, height) = raster_mark(256, [125, 155, 255], true, false);
    IconData {
        rgba,
        width,
        height,
    }
}

fn dist_seg(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let vx = bx - ax;
    let vy = by - ay;
    let l2 = vx * vx + vy * vy;
    if l2 < 1e-12 {
        return (px - ax).hypot(py - ay);
    }
    let t = ((px - ax) * vx + (py - ay) * vy) / l2;
    let t = t.clamp(0.0, 1.0);
    (px - (ax + t * vx)).hypot(py - (ay + t * vy))
}

fn dist_arc(px: f32, py: f32, cx: f32, cy: f32, radius: f32) -> f32 {
    let dx = px - cx;
    let dy = py - cy;
    let ang = dy.atan2(dx);
    if (-std::f32::consts::FRAC_PI_2..=0.0).contains(&ang) {
        return (dx.hypot(dy) - radius).abs();
    }
    let e0 = (px - cx).hypot(py - (cy - radius));
    let e1 = (px - (cx + radius)).hypot(py - cy);
    e0.min(e1)
}

fn rbox(px: f32, py: f32, cx: f32, cy: f32, hw: f32, hh: f32, rad: f32) -> f32 {
    let dx = (px - cx).abs() - (hw - rad);
    let dy = (py - cy).abs() - (hh - rad);
    let ox = dx.max(0.0);
    let dy0 = dy.max(0.0);
    ox.hypot(dy0) + dx.max(dy).min(0.0) - rad
}

fn cover(signed: f32, aa: f32) -> f32 {
    (0.5 - signed / aa).clamp(0.0, 1.0)
}

fn over(dst: &mut [u8; 4], r: u8, g: u8, b: u8, a: f32) {
    let a = a.clamp(0.0, 1.0);
    if a <= 0.0 {
        return;
    }
    let inv = 1.0 - a;
    dst[0] = (r as f32 * a + dst[0] as f32 * inv).round() as u8;
    dst[1] = (g as f32 * a + dst[1] as f32 * inv).round() as u8;
    dst[2] = (b as f32 * a + dst[2] as f32 * inv).round() as u8;
    dst[3] = (255.0 * (a + (dst[3] as f32 / 255.0) * inv)).round() as u8;
}

fn to_grey(c: [u8; 3]) -> [u8; 3] {
    let y = ((c[0] as u16 * 77 + c[1] as u16 * 150 + c[2] as u16 * 29) / 256) as u8;
    [y, y, y]
}

fn raster_mark(size: u32, wave: [u8; 3], framed: bool, grey: bool) -> (Vec<u8>, u32, u32) {
    const CHEVRON: [u8; 3] = [216, 208, 232];
    const TILE: [u8; 3] = [7, 7, 10];
    const BORDER: [u8; 3] = [125, 155, 255];
    let wave = if grey { to_grey(wave) } else { wave };
    let chevron = if grey { to_grey(CHEVRON) } else { CHEVRON };
    let tile = TILE;
    let border = if grey { to_grey(BORDER) } else { BORDER };
    let n = size as usize;
    let mut rgba = vec![0u8; n * n * 4];
    let dim = size as f32;
    let pad = if framed { dim * 0.18 } else { dim * 0.08 };
    let inner = dim - 2.0 * pad;
    let scale = (inner / 64.0).min(inner / 60.0);
    let ox = (dim - 64.0 * scale) * 0.5;
    let oy = (dim - 60.0 * scale) * 0.5;
    let aa = 0.65_f32;
    let radius = dim * (26.0 / 120.0);
    let border_w = (dim / 120.0).max(1.0);
    for y in 0..n {
        for x in 0..n {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let mut pix = [0u8; 4];
            if framed {
                let sdf = rbox(
                    px,
                    py,
                    dim * 0.5,
                    dim * 0.5,
                    dim * 0.5 - 0.5,
                    dim * 0.5 - 0.5,
                    radius,
                );
                over(&mut pix, tile[0], tile[1], tile[2], cover(sdf, aa));
                over(
                    &mut pix,
                    border[0],
                    border[1],
                    border[2],
                    cover(sdf.abs() - border_w * 0.5, aa) * 0.22,
                );
            }
            let mx = (px - ox) / scale;
            let my = (py - oy) / scale;
            let aa_v = aa / scale;
            let d_chev = dist_seg(mx, my, 8.0, 20.0, 20.0, 30.0)
                .min(dist_seg(mx, my, 20.0, 30.0, 8.0, 40.0));
            over(
                &mut pix,
                chevron[0],
                chevron[1],
                chevron[2],
                cover(d_chev - 2.5, aa_v),
            );
            let d_bar = rbox(mx, my, 32.5, 38.5, 7.5, 2.5, 1.0);
            over(&mut pix, wave[0], wave[1], wave[2], cover(d_bar, aa_v));
            for (arc_r, op) in [(7.0, 1.0), (13.0, 0.7), (19.0, 0.4)] {
                let d = dist_arc(mx, my, 40.0, 36.0, arc_r);
                over(
                    &mut pix,
                    wave[0],
                    wave[1],
                    wave[2],
                    cover(d - 2.0, aa_v) * op,
                );
            }
            let i = (y * n + x) * 4;
            rgba[i..i + 4].copy_from_slice(&pix);
        }
    }
    (rgba, size, size)
}

#[cfg(windows)]
fn system32(name: &str) -> PathBuf {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    PathBuf::from(root).join("System32").join(name)
}

#[cfg(windows)]
fn run_hidden(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let Ok(mut child) = cmd.spawn() else {
        return;
    };
    let deadline = Instant::now() + Duration::from_millis(400);
    while Instant::now() < deadline {
        if child.try_wait().ok().flatten().is_some() {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = child.kill();
}

/// The `wcr node` this window started, 0 when none.
static OWN_NODE: AtomicU32 = AtomicU32::new(0);

fn force_quit() -> ! {
    crate::service::stop_job();
    crate::service::forget_login_agent();
    // Only this window's own station, as Stop does (#235).
    let own = OWN_NODE.swap(0, Ordering::SeqCst);
    if own != 0 {
        kill_pid_tree(own);
    }
    stop_attached_station();
    std::process::exit(0);
}

fn request_show() {
    TRAY_ACTION.store(1, Ordering::SeqCst);
    os_bring_window_front();
    if let Some(ctx) = GUI_CTX.get() {
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
        ctx.request_repaint();
    }
}

fn bring_window_front(ctx: &egui::Context) {
    os_bring_window_front();
    ctx.send_viewport_cmd(ViewportCommand::Visible(true));
    ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
    ctx.send_viewport_cmd(ViewportCommand::Focus);
    ctx.request_repaint();
}

#[cfg(not(any(windows, target_os = "macos")))]
fn os_bring_window_front() {}

#[cfg(windows)]
fn os_bring_window_front() {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, FindWindowW, SetForegroundWindow, ShowWindow, SW_RESTORE, SW_SHOW,
    };
    let title: Vec<u16> = app_window_title()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let hwnd: HWND = FindWindowW(std::ptr::null(), title.as_ptr());
        if hwnd.is_null() {
            return;
        }
        ShowWindow(hwnd, SW_RESTORE);
        ShowWindow(hwnd, SW_SHOW);
        BringWindowToTop(hwnd);
        SetForegroundWindow(hwnd);
    }
}

#[cfg(target_os = "macos")]
fn os_bring_window_front() {
    extern "C" {
        static _dispatch_main_q: u8;
        fn dispatch_async_f(
            queue: *const u8,
            context: *mut std::ffi::c_void,
            work: extern "C" fn(*mut std::ffi::c_void),
        );
    }
    unsafe {
        dispatch_async_f(
            &_dispatch_main_q,
            std::ptr::null_mut(),
            macos_unhide_on_main,
        );
    }
}

#[cfg(target_os = "macos")]
extern "C" fn macos_unhide_on_main(_: *mut std::ffi::c_void) {
    use objc::runtime::{Object, BOOL, YES};
    use objc::{class, msg_send, sel, sel_impl};
    use std::ffi::CStr;
    unsafe {
        let null: *mut Object = std::ptr::null_mut();
        let app: *mut Object = msg_send![class!(NSApplication), sharedApplication];
        if app.is_null() {
            return;
        }
        let _: () = msg_send![app, unhide: null];
        let _: () = msg_send![app, activateIgnoringOtherApps: YES];
        macos_force_dark_appearance();
        let windows: *mut Object = msg_send![app, windows];
        if windows.is_null() {
            return;
        }
        let n: usize = msg_send![windows, count];
        for i in 0..n {
            let w: *mut Object = msg_send![windows, objectAtIndex: i];
            if w.is_null() {
                continue;
            }
            let can_key: BOOL = msg_send![w, canBecomeKeyWindow];
            if can_key != YES {
                continue;
            }
            let title: *mut Object = msg_send![w, title];
            if title.is_null() {
                continue;
            }
            let utf8: *const std::os::raw::c_char = msg_send![title, UTF8String];
            if utf8.is_null() {
                continue;
            }
            let Ok(s) = CStr::from_ptr(utf8).to_str() else {
                continue;
            };
            if !s.starts_with("WeeChat Radio") {
                continue;
            }
            let _: () = msg_send![w, deminiaturize: null];
            let _: () = msg_send![w, makeKeyAndOrderFront: null];
        }
    }
}

fn start_tray_watch() {
    if TRAY_WATCH.swap(true, Ordering::SeqCst) {
        return;
    }
    MenuEvent::set_event_handler(Some(|ev: MenuEvent| {
        if TRAY_QUIT_ID.get().is_some_and(|id| &ev.id == id) {
            force_quit();
        } else if TRAY_SHOW_ID.get().is_some_and(|id| &ev.id == id) {
            request_show();
        } else if TRAY_STOP_ID.get().is_some_and(|id| &ev.id == id) {
            TRAY_ACTION.store(2, Ordering::SeqCst);
            if let Some(ctx) = GUI_CTX.get() {
                ctx.request_repaint();
            }
        }
    }));
    TrayIconEvent::set_event_handler(Some(|event| {
        if let TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } = event
        {
            request_show();
        }
    }));
}

/// How long Stop waits for the station to close modem73 and the radio
/// link by itself (modem73 gets 5 s, the Bluetooth channel 3 s).
const NODE_STOP_WAIT: Duration = Duration::from_secs(9);

/// Stop the station this window started. It gets time to stop modem73 and
/// close the radio's Bluetooth channel before a kill: killed at once, it
/// left both half closed, the next start attached to the dying modem73 and
/// found the radio silent (QA #402).
fn stop_node_child(c: &mut Child) {
    kill_pid_tree(c.id());
    let began = Instant::now();
    while began.elapsed() < NODE_STOP_WAIT {
        if matches!(c.try_wait(), Ok(Some(_))) {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = c.kill();
    let _ = c.wait();
}

fn kill_pid_tree(pid: u32) {
    #[cfg(windows)]
    {
        let mut cmd = Command::new(system32("taskkill.exe"));
        cmd.args(["/F", "/T", "/PID", &pid.to_string()]);
        run_hidden(&mut cmd);
    }
    #[cfg(not(windows))]
    {
        // Children (modem73) first: once the parent is gone they belong to
        // init and `pkill -P` no longer finds them.
        let _ = Command::new("pkill")
            .args(["-P", &pid.to_string()])
            .status();
        let _ = Command::new("kill")
            .args(["-TERM", &pid.to_string()])
            .status();
    }
}

/// Ends the station this window is attached to (the one answering its status
/// port) and that station's modem73. Never this window, and never another
/// station on the machine: killing every wcr and modem73 by name stopped
/// unrelated stations once `-c` made a second one possible (#235).
fn stop_attached_station() {
    let our = std::process::id();
    if let Some(pid) = fetch_status()
        .map(|s| s.pid)
        .filter(|&p| p != 0 && p != our)
    {
        kill_pid_tree(pid);
    }
}

fn spawn_grid_detect() -> Receiver<Option<crate::grid::DetectedGrid>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(crate::grid::detect_from_ip());
    });
    rx
}

impl GuiApp {
    fn poll_grid_detect(&mut self) {
        let result = match &self.grid_rx {
            Some(rx) => match rx.try_recv() {
                Ok(v) => Some(Ok(v)),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => Some(Err(())),
            },
            None => return,
        };
        let Some(result) = result else {
            return;
        };
        self.grid_rx = None;
        match result {
            Ok(Some(hit)) => {
                let note = if hit.label.is_empty() {
                    format!("from IP · {}", hit.grid)
                } else {
                    format!("from IP · {}", hit.label)
                };
                if self.grid.is_empty() || self.grid_overwrite {
                    self.grid = hit.grid;
                    self.grid_note = note;
                } else {
                    self.grid_note = format!("detected {note} (kept your value)");
                }
            }
            Ok(None) | Err(()) => {
                if self.grid.is_empty() {
                    self.grid_note =
                        "IP location disagreed. Type your Maidenhead square (for example IO81UF)"
                            .into();
                } else {
                    self.grid_note =
                        "IP location disagreed, so your grid was kept (check it)".into();
                }
            }
        }
        self.grid_overwrite = false;
    }

    /// Reads `GET /mail/copy` into the address box and the state line.
    fn load_copy_state(&mut self) -> bool {
        let Some(v) = mail_http("GET", "/mail/copy", None) else {
            return false;
        };
        let text = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
        let (address, pending, state) = (text("address"), text("pending"), text("state"));
        let shown = if pending.is_empty() { address } else { pending };
        if self.copy_rx.is_none() {
            self.copy_addr = shown.clone();
        }
        self.copy_state = copy_state_line(&state, &shown);
        true
    }

    fn take_copy_reply(&mut self) {
        let reply = match self.copy_rx.as_ref().map(|rx| rx.try_recv()) {
            Some(Ok(r)) => r,
            Some(Err(mpsc::TryRecvError::Empty)) | None => return,
            Some(Err(mpsc::TryRecvError::Disconnected)) => {
                self.copy_rx = None;
                return;
            }
        };
        self.copy_rx = None;
        self.copy_note = match reply {
            CopyReply::Saved(Ok(v)) => {
                if v.get("state").and_then(|s| s.as_str()) == Some("off") {
                    "Copy-to is off.".into()
                } else {
                    "Check that inbox for a code, then type it in the code box and press confirm."
                        .into()
                }
            }
            CopyReply::Confirmed(Ok(v)) => {
                let flag = |k: &str| v.get(k).and_then(|x| x.as_bool()).unwrap_or(false);
                if !flag("ok") {
                    "That code did not match.".into()
                } else if flag("hub") {
                    self.copy_code.clear();
                    "Copy-to is on.".into()
                } else {
                    "The code is right, but the hub has not confirmed it, so copy-to is still off. The code is kept: press confirm again when the hub is up.".into()
                }
            }
            CopyReply::Saved(Err(e)) | CopyReply::Confirmed(Err(e)) if !e.is_empty() => e,
            CopyReply::Saved(Err(_)) | CopyReply::Confirmed(Err(_)) => {
                "No answer from the station in time. Nothing was changed by this screen; the line above shows the current state.".into()
            }
        };
        self.load_copy_state();
    }

    /// New rows for the all-traffic monitor, while it is open (#243).
    fn poll_traffic(&mut self) {
        // The modem73 layout's SIGNAL column graphs the SNR of frames heard,
        // so it keeps the traffic list fresh on every tab.
        let wanted = self.center == CenterView::Traffic || self.layout == modem73::Layout::Modem73;
        if !wanted || self.last_traffic_poll.elapsed() < Duration::from_secs(2) {
            return;
        }
        self.last_traffic_poll = Instant::now();
        let Some(v) = mail_http(
            "GET",
            &format!("/traffic?since={}", self.traffic_last),
            None,
        ) else {
            return;
        };
        let last = v["last"].as_u64().unwrap_or(0);
        if last < self.traffic_last {
            // The station restarted: its row numbers start again.
            self.traffic.clear();
            self.traffic_last = 0;
            return;
        }
        if let Some(rows) = v["rows"].as_array() {
            self.traffic.extend(rows.iter().cloned());
            let over = self.traffic.len().saturating_sub(crate::traffic::KEEP);
            self.traffic.drain(..over);
        }
        self.traffic_last = last;
    }

    /// The all-traffic monitor: every frame heard or sent, newest first.
    /// Read only; nothing is ever posted from here.
    fn paint_traffic(&mut self, ui: &mut egui::Ui) {
        if look::mac() {
            self.mac_traffic(ui);
            return;
        }
        module_title(ui, "ON THE AIR", &format!("{} frames", self.traffic.len()));
        ui.label(
            RichText::new(
                "Every frame this station heard or sent, newest first. Read only: to answer a \
                 station, type its callsign in the direct box on live chat.",
            )
            .color(pal().dim)
            .size(12.0),
        );
        ui.add_space(6.0);
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.traffic.is_empty() {
                    ui.label(
                        RichText::new("Nothing heard or sent since the station started.")
                            .color(pal().dim),
                    );
                }
                for r in self.traffic.iter().rev() {
                    let s = |k: &str| r[k].as_str().unwrap_or("").to_string();
                    let ts = r["ts"].as_i64().unwrap_or(0);
                    let when = chrono::DateTime::from_timestamp(ts, 0)
                        .map(|d| {
                            d.with_timezone(&chrono::Local)
                                .format("%H:%M:%S")
                                .to_string()
                        })
                        .unwrap_or_default();
                    let kind = s("kind");
                    let kind_color = match kind.as_str() {
                        "dm" => pal().accent,
                        "bulletin" | "group" => pal().purple,
                        "receipt" => pal().green,
                        "mail" => pal().amber,
                        _ => pal().dim,
                    };
                    let sent = s("dir") == "sent";
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(when).color(pal().dim).monospace().size(12.0));
                        ui.label(
                            RichText::new(&kind)
                                .color(kind_color)
                                .monospace()
                                .size(12.0),
                        );
                        let to = s("to");
                        let who = if to.is_empty() {
                            s("from")
                        } else {
                            format!("{} -> {to}", s("from"))
                        };
                        ui.label(
                            RichText::new(who)
                                .color(if sent { pal().orange } else { pal().fg })
                                .monospace(),
                        );
                        if let Some(snr) = r["snr"].as_f64() {
                            let c = if snr >= 10.0 {
                                pal().green
                            } else if snr >= 6.0 {
                                pal().amber
                            } else {
                                pal().red
                            };
                            ui.label(
                                RichText::new(format!("{snr:.0} dB"))
                                    .color(c)
                                    .monospace()
                                    .size(12.0),
                            );
                        }
                        let via = s("via");
                        ui.label(
                            RichText::new(match (sent, via.as_str()) {
                                (true, _) if r["relayed"].as_bool() == Some(true) => {
                                    "relayed".to_string()
                                }
                                (true, _) => "sent".to_string(),
                                (false, "inet") => "internet".to_string(),
                                (false, v) => v.to_string(),
                            })
                            .color(pal().dim)
                            .monospace()
                            .size(12.0),
                        );
                    });
                    let text = s("text");
                    if !text.is_empty() {
                        ui.label(RichText::new(text).color(pal().fg));
                    }
                    ui.separator();
                }
            });
    }

    fn poll_mail(&mut self) {
        if self.last_mail_poll.elapsed() < Duration::from_secs(2) {
            return;
        }
        self.last_mail_poll = Instant::now();
        let Some(tab) = mail_http("GET", "/mail/tab", None) else {
            return;
        };
        let unread = tab.get("unread").and_then(|v| v.as_u64()).unwrap_or(0);
        if let Some(get) = self.mail_get.as_mut().filter(|g| !g.step.done) {
            if let Some(p) = tab
                .get("get")
                .and_then(|v| serde_json::from_value::<crate::mail::GetProgress>(v.clone()).ok())
            {
                let next = crate::mail::get_step(&p);
                let fraction = next.fraction.max(get.step.fraction);
                get.step = crate::mail::SendStep { fraction, ..next };
                if !p.mail_id.is_empty() {
                    get.mail_id = p.mail_id;
                }
            }
        }
        let notice = tab.get("notice").and_then(|v| v.as_str()).unwrap_or("");
        if !notice.is_empty() && notice != self.mail_notice {
            self.mail_notice = notice.to_string();
            self.mail_toast = notice.to_string();
            self.mail_toast_warn = true;
        }
        if unread > self.mail_unread {
            let newest = NewMail::from_tab(&tab);
            if self.center != CenterView::Email {
                let line = newest
                    .as_ref()
                    .map(NewMail::line)
                    .unwrap_or_else(|| "New mail".into());
                crate::tui::notify("WeeChat Radio", &line);
                if let Some(tray) = &self.tray {
                    let _ = tray.set_tooltip(Some("WeeChat Radio: new mail"));
                }
            }
            // The in-app alert opens the mail: system notifications cannot be
            // clicked on every system, so this is the one that always works.
            if newest.is_some() {
                self.mail_new = newest;
            }
        }
        if unread == 0 {
            self.mail_new = None;
        }
        self.mail_unread = unread;
        if self.center != CenterView::Email {
            self.copy_loaded = false;
            return;
        }
        if !self.copy_loaded {
            self.copy_loaded = self.load_copy_state();
        }
        if let Some(list) = mail_http(
            "GET",
            &format!("/mail/list?folder={}", self.mail_folder),
            None,
        ) {
            if let Ok(rows) = serde_json::from_value::<Vec<crate::mail::MailView>>(list) {
                // The opened mail follows its row, so its chip and timeline move on.
                // A Retry moves it to another folder: then ask for it by id.
                if let Some(open) = self.mail_open.as_mut() {
                    if let Some(fresh) = rows.iter().find(|r| r.row.id == open.row.id) {
                        *open = fresh.clone();
                    } else if let Some(fresh) =
                        mail_http("GET", &format!("/mail/open?id={}", open.row.id), None)
                            .and_then(|v| serde_json::from_value(v).ok())
                    {
                        *open = fresh;
                    }
                }
                self.mail_rows = rows;
                self.mail_rows_folder = self.mail_folder.clone();
            }
        }
        if let Some(wait) = mail_http("GET", "/mail/waiting", None) {
            if let Ok(rows) = serde_json::from_value(wait) {
                self.mail_waiting = rows;
            }
        }
        if self.mail_toast == "Checking…" || is_waiting_notice(&self.mail_toast) {
            // QA v0.1.113: keep the count in step after a Get; clear it at 0.
            if !self.mail_waiting.is_empty() {
                self.mail_toast = waiting_notice(self.mail_waiting.len());
                self.mail_toast_warn = false;
            } else if is_waiting_notice(&self.mail_toast) {
                self.mail_toast.clear();
            }
        }
        if let Some(send) = self.mail_send.as_mut() {
            if !send.step.done {
                if let Some(v) = mail_http("GET", &format!("/mail/open?id={}", send.id), None) {
                    send.keyed = v.get("keyed").and_then(|k| k.as_u64()).unwrap_or(0) as u32;
                    if let Ok(row) = serde_json::from_value::<crate::mail::MailRow>(v) {
                        send.heard = Instant::now();
                        if row.state == "sent" && send.sent_at.is_none() {
                            send.sent_at = Some(Instant::now());
                        }
                        send.row = Some(row);
                    }
                }
            }
        }
    }

    /// Moves the send window on from the latest row. Progress never goes back.
    fn step_mail_send(&mut self) {
        let Some(send) = self.mail_send.as_mut() else {
            return;
        };
        if send.step.done {
            return;
        }
        let next = if send.heard.elapsed() > MAIL_SEND_SILENT {
            crate::mail::SendStep {
                fraction: send.step.fraction,
                label: "No answer from the station about this mail. Check the Outbox.".into(),
                done: true,
                ok: false,
            }
        } else {
            let row = send.row.clone().unwrap_or_default();
            // Finding a gateway first (#275): the airtime estimate starts
            // once it is over, not when Send was pressed.
            if row.state == "locating" {
                send.started = Instant::now();
            }
            crate::mail::send_step(&crate::mail::SendView {
                state: if row.state.is_empty() {
                    "queued"
                } else {
                    &row.state
                },
                chunks: row.chunks,
                got: &row.got,
                delivery: &row.delivery,
                detail: &row.detail,
                rf: send.rf,
                elapsed_secs: send.started.elapsed().as_secs_f64(),
                airtime_secs: send.airtime,
                since_sent_secs: send
                    .sent_at
                    .map(|t| t.elapsed().as_secs_f64())
                    .unwrap_or(0.0),
                keyed: send.keyed,
            })
        };
        let fraction = next.fraction.max(send.step.fraction);
        send.step = crate::mail::SendStep { fraction, ..next };
        if send.step.done {
            self.mail_hold = false;
            if send.step.ok && send.from_compose {
                self.mail_to.clear();
                self.mail_subject.clear();
                self.mail_sealed = None;
                self.mail_body.clear();
                self.clear_mail_files();
                self.mail_folder = "sent".into();
                self.mail_compose = false;
            }
        }
    }

    /// The send window. A blocking layer under it keeps the rest of the app
    /// out of reach until the send is done and OK is pressed.
    fn paint_mail_send(&mut self, ctx: &egui::Context) {
        if self.mail_send.is_none() {
            return;
        }
        self.step_mail_send();
        let Some(send) = self.mail_send.as_ref() else {
            return;
        };
        let step = send.step.clone();
        // The compose hint sits behind this window while it is open, so the
        // window says it too.
        let hold_note = if send.rf {
            "On the air. To, subject and body stay until TX finishes."
        } else {
            "Sending via the hub. To, subject and body stay until the hub answers."
        };
        // Sent, but Resend's answer is bad news (Bounced, Spam, Failed).
        let bad = send
            .row
            .as_ref()
            .filter(|_| step.done && step.ok)
            .map(|row| crate::mail::mail_status(row, &[], 0, true))
            .filter(|st| st.mark == "[no]");
        let screen = ctx.screen_rect();
        egui::Area::new(egui::Id::new("mail_send_block"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                ui.allocate_rect(screen, egui::Sense::click_and_drag());
                ui.painter()
                    .rect_filled(screen, 0.0, Color32::from_black_alpha(150));
            });
        ctx.memory_mut(|m| m.stop_text_input());
        let mut close = false;
        let mut resend = false;
        let mut cancel = false;
        let can_cancel = send.rf && !send.cancelled;
        let title = match &bad {
            Some(st) => st.label.clone(),
            None if step.done && step.ok => "Success".into(),
            None if step.done => "Not sent".into(),
            None => "Sending email".into(),
        };
        egui::Window::new(title)
            .id(egui::Id::new("mail_send_window"))
            .order(egui::Order::Tooltip)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .frame(chrome(pal().topbar))
            .show(ctx, |ui| {
                ui.set_min_width(420.0);
                ui.label(
                    RichText::new(format!("{}  {}", send.to, send.subject))
                        .color(pal().accent)
                        .monospace(),
                );
                ui.add_space(6.0);
                let color = if bad.is_some() {
                    pal().red
                } else if step.done && !step.ok {
                    pal().orange
                } else {
                    pal().green
                };
                solid_bar(ui, step.fraction, color);
                ui.add_space(4.0);
                ui.label(RichText::new(&step.label).color(pal().fg).monospace());
                if let Some(st) = &bad {
                    ui.label(RichText::new(&st.reason).color(pal().red).monospace());
                }
                if step.done {
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.add(hair_btn("OK", pal().orange)).clicked() {
                            close = true;
                        }
                        if bad.as_ref().is_some_and(|st| st.resend)
                            && ui.add(hair_btn("Re-send", pal().orange)).clicked()
                        {
                            resend = true;
                        }
                    });
                } else {
                    ui.label(
                        RichText::new(hold_note)
                            .color(pal().dim)
                            .small()
                            .monospace(),
                    );
                    ui.label(
                        RichText::new("Stay on this screen until the send finishes.")
                            .color(pal().dim)
                            .small()
                            .monospace(),
                    );
                    // QA #365: a long send (big mail on vhf-fast) can stop.
                    if can_cancel {
                        ui.add_space(6.0);
                        if ui.add(hair_btn("Cancel", pal().orange)).clicked() {
                            cancel = true;
                        }
                    }
                }
            });
        if cancel {
            if let Some(send) = self.mail_send.as_mut() {
                send.cancelled = true;
                let _ = mail_http(
                    "POST",
                    "/mail/cancel",
                    Some(&serde_json::json!({ "id": send.id }).to_string()),
                );
                send.step.label = "Cancelling…".into();
            }
        }
        if resend {
            if let Some(row) = self.mail_send.take().and_then(|s| s.row) {
                self.mail_to = row.to_addr;
                self.mail_subject = row.subject;
                self.mail_body = row.body;
                self.mail_toast =
                    "Compose has the mail again. Check the address, then press Send.".into();
                self.mail_toast_warn = false;
            }
        } else if close {
            self.mail_send = None;
        } else {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }

    /// The Radio+ Get window. It does not block the app: a Get only listens.
    fn paint_mail_get(&mut self, ctx: &egui::Context) {
        let Some(get) = self.mail_get.as_ref() else {
            return;
        };
        let step = get.step.clone();
        let fetched_id = get.mail_id.clone();
        let mut close = false;
        let mut open_id: Option<String> = None;
        egui::Window::new(if step.done {
            if step.ok {
                "Fetched"
            } else {
                "Not fetched"
            }
        } else {
            "Getting email"
        })
        .id(egui::Id::new("mail_get_window"))
        .order(egui::Order::Foreground)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .frame(chrome(pal().topbar))
        .show(ctx, |ui| {
            ui.set_min_width(420.0);
            ui.label(
                RichText::new(format!("{}  {}", get.from, get.subject))
                    .color(pal().accent)
                    .monospace(),
            );
            ui.add_space(6.0);
            let color = if step.done && !step.ok {
                pal().orange
            } else {
                pal().green
            };
            solid_bar(ui, step.fraction, color);
            ui.add_space(4.0);
            ui.label(RichText::new(&step.label).color(pal().fg).monospace());
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if step.done
                    && step.ok
                    && !fetched_id.is_empty()
                    && ui.add(hair_btn("Open", pal().orange)).clicked()
                {
                    open_id = Some(fetched_id.clone());
                }
                if ui
                    .add(hair_btn(
                        if step.done { "OK" } else { "Hide" },
                        pal().orange,
                    ))
                    .clicked()
                {
                    close = true;
                }
            });
        });
        if let Some(id) = open_id {
            self.mail_get = None;
            self.open_mail(&id);
        } else if close {
            self.mail_get = None;
        } else {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }

    /// Shows mail `id` on the Email page: from the new-mail alert or the
    /// Get window's Open button.
    fn open_mail(&mut self, id: &str) {
        self.leave_setup();
        self.center = CenterView::Email;
        self.mail_folder = "inbox".into();
        self.mail_compose = false;
        if let Some(view) = mail_http(
            "GET",
            &format!(
                "/mail/open?id={}",
                url::form_urlencoded::byte_serialize(id.as_bytes()).collect::<String>()
            ),
            None,
        )
        .and_then(|v| serde_json::from_value::<crate::mail::MailView>(v).ok())
        {
            if let Some(r) = self.mail_rows.iter_mut().find(|r| r.row.id == id) {
                r.row.unread = false;
            }
            self.mail_open = Some(view);
        }
        if self.mail_new.as_ref().is_some_and(|n| n.id == id) {
            self.mail_new = None;
        }
        // Fetch the Inbox list on the next frame.
        self.last_mail_poll = Instant::now() - Duration::from_secs(5);
    }

    /// The "new mail" alert at the top right: click it to read the mail.
    fn paint_mail_new(&mut self, ctx: &egui::Context) {
        let Some(new) = self.mail_new.clone() else {
            return;
        };
        // Already open on the Email page: nothing to point at.
        if self.center == CenterView::Email
            && self.mail_open.as_ref().is_some_and(|m| m.row.id == new.id)
        {
            self.mail_new = None;
            return;
        }
        // A sheet is up: the alert waits behind it.
        if look::mac() && self.mail_settings {
            return;
        }
        let mut open = false;
        let mut dismiss = false;
        if look::mac() {
            let beside = matches!(self.center, CenterView::Chat | CenterView::Traffic);
            let right = if beside {
                native::INSPECTOR_W + 16.0
            } else {
                16.0
            };
            let bottom = if self.center == CenterView::Chat {
                66.0
            } else {
                16.0
            };
            (open, dismiss) =
                mac::mail_toast(ctx, &new.from, &new.subject, egui::vec2(-right, -bottom));
        } else {
            egui::Area::new(egui::Id::new("mail_new_alert"))
                .order(egui::Order::Foreground)
                .anchor(egui::Align2::RIGHT_TOP, [-12.0, 44.0])
                .show(ctx, |ui| {
                    chrome(pal().topbar).show(ui, |ui| {
                        ui.set_max_width(420.0);
                        ui.horizontal(|ui| {
                            let text = ui
                                .add(
                                    egui::Label::new(
                                        RichText::new(new.line()).color(pal().orange).monospace(),
                                    )
                                    .truncate()
                                    .sense(egui::Sense::click()),
                                )
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .on_hover_text("Open this mail");
                            if text.clicked() {
                                open = true;
                            }
                            if ui.add(hair_btn("Open", pal().orange)).clicked() {
                                open = true;
                            }
                            if ui
                                .add(hair_btn("x", pal().dim))
                                .on_hover_text("Hide this alert")
                                .clicked()
                            {
                                dismiss = true;
                            }
                        });
                    });
                });
        }
        if open {
            self.open_mail(&new.id);
        } else if dismiss {
            self.mail_new = None;
        }
    }

    /// The Email screen, laid out like a web mail client (Tobias
    /// 2026-12-04, as the Pi web Mail of PR #431): folders, the folder's
    /// mail, and a reading pane that also holds New mail. A narrower
    /// window puts the folders in a bar over the list, and the narrowest
    /// shows one pane at a time.
    fn paint_email(&mut self, ui: &mut egui::Ui) {
        // modem73 draws its Email flat in its own colours (Tobias
        // 2026-12-04); the native looks are unchanged by this.
        look::set_modem73_mail(true);
        self.paint_email_screen(ui);
        look::set_modem73_mail(false);
    }

    fn paint_email_screen(&mut self, ui: &mut egui::Ui) {
        let mode = self
            .status
            .as_ref()
            .map(|s| s.mode)
            .unwrap_or(Mode::Internet);
        let preset = self
            .status
            .as_ref()
            .and_then(|s| Preset::parse(&s.preset))
            .unwrap_or(Preset::HfPoor);
        let full = ui.available_rect_before_wrap();
        let split = full.width() >= MAIL_SPLIT_W;
        // modem73: no cards, the panes meet at thin lines like Station
        // and Signal above them.
        let gap = if mail_flat() { 0.0 } else { MAIL_GAP };
        let mut seams: Vec<f32> = Vec::new();
        let mut area = full;
        let gear = if full.width() >= MAIL_FOLDERS_W {
            let col =
                egui::Rect::from_min_size(area.min, egui::vec2(MAIL_FOLDER_COL, area.height()));
            area.min.x = col.right() + gap;
            seams.push(col.right());
            self.mail_folder_column(ui, col)
        } else {
            let bar = egui::Rect::from_min_size(area.min, egui::vec2(area.width(), MAIL_HEAD_H));
            area.min.y = bar.bottom() + gap;
            if mail_flat() {
                ui.painter()
                    .hline(bar.x_range(), bar.bottom(), hairline(pal().line));
            }
            self.mail_folder_bar(ui, bar)
        };
        if !self.mail_toast.is_empty() {
            let color = if self.mail_toast_warn {
                pal().orange
            } else {
                pal().green
            };
            let line = egui::Rect::from_min_size(area.min, egui::vec2(area.width(), 20.0));
            in_rect(ui, line, |ui| {
                ui.add(
                    egui::Label::new(RichText::new(&self.mail_toast).color(color).monospace())
                        .truncate(),
                );
            });
            area.min.y = line.bottom() + 6.0;
        }
        let view = if self.mail_compose {
            MailPane::Compose
        } else if self.mail_open.is_some() {
            MailPane::Read
        } else {
            MailPane::List
        };
        if split {
            let list_w = (area.width() * 0.4).clamp(MAIL_LIST_MIN, MAIL_LIST_MAX);
            let list = egui::Rect::from_min_size(area.min, egui::vec2(list_w, area.height()));
            let pane =
                egui::Rect::from_min_max(egui::pos2(list.right() + gap, area.top()), area.max);
            seams.push(list.right());
            self.mail_list_pane(ui, list, mode);
            self.mail_right_pane(ui, pane, view, mode, preset, false);
        } else if view == MailPane::List {
            self.mail_list_pane(ui, area, mode);
        } else {
            self.mail_right_pane(ui, area, view, mode, preset, true);
        }
        if mail_flat() {
            for x in seams {
                ui.painter().vline(x, full.y_range(), hairline(pal().line));
            }
        }
        ui.advance_cursor_after_rect(full);
        if gear.clicked() {
            self.mail_settings = !self.mail_settings;
        }
        if self.mail_settings {
            self.paint_mail_settings(ui);
        }
        if let Some(confirm) = self.mail_confirm.clone() {
            self.paint_mail_confirm(ui, &confirm, mode, preset);
        }
    }

    /// Opens a folder's list: the open mail closes and the list is
    /// fetched on the next frame.
    fn open_mail_folder(&mut self, id: &str) {
        self.mail_folder = id.into();
        self.mail_open = None;
        self.mail_compose = false;
        self.mail_toast.clear();
        self.last_mail_poll = Instant::now() - Duration::from_secs(5);
    }

    /// New mail, the folders and, at the foot, this station's address
    /// and the settings gear. Returns the gear.
    fn mail_folder_column(&mut self, ui: &mut egui::Ui, rect: egui::Rect) -> egui::Response {
        mail_pane_frame(ui, rect);
        let inner = rect.shrink(10.0);
        in_rect(ui, inner, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            if m73() {
                ui.label(m73_label("FOLDERS"));
                ui.add_space(8.0);
            }
            // macOS: New mail is in the toolbar, as in Mail.
            if !look::mac()
                && ui
                    .add_sized(
                        egui::vec2(inner.width(), 32.0),
                        mail_primary(mail_word("✏ New mail", "+ new mail")),
                    )
                    .clicked()
            {
                self.start_compose(String::new(), String::new());
            }
            if !look::mac() {
                ui.add_space(10.0);
            }
            for (id, icon, label) in MAIL_FOLDERS {
                let count = if id == "inbox" { self.mail_unread } else { 0 };
                let on = self.mail_folder == id;
                let row = egui::vec2(inner.width(), 30.0);
                if mail_folder_row(ui, row, icon, label, on, count).clicked() {
                    self.open_mail_folder(id);
                }
            }
            let foot_h = if m73() { 96.0 } else { 74.0 };
            let foot = egui::Rect::from_min_max(
                egui::pos2(inner.left(), inner.bottom() - foot_h),
                inner.max,
            );
            in_rect(ui, foot, |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                if m73() {
                    ui.label(m73_label("ADDRESS"));
                }
                // Callsign and domain on two lines: the column is narrow.
                let address = crate::mail::wcr_address(&self.callsign).replacen('@', "\n@", 1);
                let ink = if m73() { pal().orange } else { pal().dim };
                ui.add(egui::Label::new(RichText::new(address).color(ink).size(11.0)).wrap())
                    .on_hover_text("Your mail address");
                let gear = ui.add_sized(
                    egui::vec2(inner.width(), 26.0),
                    hair_btn(
                        if look::mac() {
                            "Email settings"
                        } else {
                            mail_word("⚙ Email settings", "settings")
                        },
                        look::value(),
                    ),
                );
                hover_tip(&gear, "Copy-to and the mail gateway");
                gear
            })
        })
    }

    /// The folders as one bar over the list, for a narrow window: the
    /// folders at the left, the gear and New mail at the right.
    fn mail_folder_bar(&mut self, ui: &mut egui::Ui, rect: egui::Rect) -> egui::Response {
        mail_pane_frame(ui, rect);
        let inner = rect.shrink2(egui::vec2(8.0, 6.0));
        in_rect(ui, inner, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                for (id, icon, label) in MAIL_FOLDERS {
                    let count = if id == "inbox" { self.mail_unread } else { 0 };
                    let on = self.mail_folder == id;
                    let w = 34.0 + label.len() as f32 * 7.5 + if count > 0 { 26.0 } else { 0.0 };
                    if mail_folder_row(ui, egui::vec2(w, 30.0), icon, label, on, count).clicked() {
                        self.open_mail_folder(id);
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if !look::mac()
                        && ui
                            .add(mail_primary(mail_word("✏ New mail", "+ new mail")))
                            .clicked()
                    {
                        self.start_compose(String::new(), String::new());
                    }
                    let gear = ui.add(hair_btn(mail_word("⚙", "settings"), look::value()));
                    hover_tip(&gear, "Email settings: Copy-to and the mail gateway");
                    gear
                })
                .inner
            })
            .inner
        })
    }

    /// The open folder: its name and Check mail, the mail gateway, then
    /// one card per mail filling the pane.
    fn mail_list_pane(&mut self, ui: &mut egui::Ui, rect: egui::Rect, mode: Mode) {
        mail_pane_frame(ui, rect);
        let head = egui::Rect::from_min_size(rect.min, egui::vec2(rect.width(), MAIL_HEAD_H));
        mail_band_line(ui, head);
        // macOS: Check mail is in the toolbar.
        let check = mode == Mode::RadioPlus && self.mail_folder == "inbox" && !look::mac();
        in_rect(ui, head.shrink2(egui::vec2(14.0, 0.0)), |ui| {
            ui.horizontal_centered(|ui| {
                if m73() {
                    ui.label(m73_label(&folder_name(&self.mail_folder).to_uppercase()));
                    if self.mail_folder == "inbox" && self.mail_unread > 0 {
                        ui.label(
                            RichText::new(format!("{} new", self.mail_unread))
                                .color(M73_PLUS)
                                .size(11.0),
                        );
                    }
                } else {
                    ui.label(
                        RichText::new(folder_name(&self.mail_folder))
                            .color(look::strong())
                            .size(15.0),
                    );
                }
                if check {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let (word, color) = if m73() {
                            ("check mail", pal().orange)
                        } else {
                            ("⟳ Check mail", look::value())
                        };
                        let b = ui.add(hair_btn(word, color));
                        hover_tip(
                            &b,
                            "Ask the mail gateway over the radio which mail waits for you. Only the headers come back; Get pulls a mail in.",
                        );
                        if b.clicked() {
                            self.mail_notice.clear();
                            self.mail_toast = "Checking…".into();
                            self.mail_toast_warn = false;
                            let _ = mail_http("POST", "/mail/check", Some("{}"));
                        }
                    });
                }
            });
        });
        let mut top = head.bottom();
        if mode == Mode::RadioPlus {
            let note = egui::Rect::from_min_size(
                egui::pos2(rect.left(), top),
                egui::vec2(rect.width(), 28.0),
            );
            mail_band_line(ui, note);
            let gw = self.mail_gateway_line();
            in_rect(ui, note.shrink2(egui::vec2(14.0, 0.0)), |ui| {
                ui.horizontal_centered(|ui| {
                    if m73() {
                        ui.label(m73_label("MAIL GW"));
                        ui.add_space(4.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(gw.to_lowercase()).color(pal().dim).size(11.5),
                            )
                            .truncate(),
                        );
                    } else {
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!("Mail gateway: {gw}"))
                                    .color(pal().dim)
                                    .size(11.5),
                            )
                            .truncate(),
                        );
                    }
                });
            });
            top = note.bottom();
        }
        let body = egui::Rect::from_min_max(
            egui::pos2(rect.left() + 1.0, top),
            rect.max - egui::vec2(1.0, 4.0),
        );
        in_rect(ui, body, |ui| self.paint_mail_rows(ui, mode));
    }

    /// The mail gateway as the list's note says it: the one in use, or
    /// the setting.
    fn mail_gateway_line(&self) -> String {
        let now = self
            .status
            .as_ref()
            .map(|s| s.mail_gateway.clone())
            .filter(|g| !g.is_empty())
            .unwrap_or_else(|| self.mail_gateway_choice());
        if now == "AUTO" {
            "Auto".into()
        } else {
            now
        }
    }

    /// The folder's mail, one card each, filling the pane.
    fn paint_mail_rows(&mut self, ui: &mut egui::Ui, mode: Mode) {
        let loading = self.mail_rows_folder != self.mail_folder;
        let rows = if loading {
            Vec::new()
        } else {
            self.mail_rows.clone()
        };
        let waiting = self.mail_folder == "inbox" && mode == Mode::RadioPlus;
        let open_now = self.mail_open.as_ref().map(|m| m.row.id.clone());
        let mut open_id = None;
        let mut delete_id = None;
        egui::ScrollArea::vertical()
            .id_salt("mail_rows")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                if rows.is_empty() && !(waiting && !self.mail_waiting.is_empty()) {
                    let empty = if loading {
                        "Loading…".to_string()
                    } else if self.mail_folder == "inbox" {
                        "No mail yet.".to_string()
                    } else {
                        format!("Nothing in {}.", folder_name(&self.mail_folder))
                    };
                    ui.add_space(14.0);
                    ui.horizontal(|ui| {
                        ui.add_space(14.0);
                        ui.label(RichText::new(empty).color(pal().dim));
                    });
                }
                if waiting {
                    for w in &self.mail_waiting {
                        // Only the header is here; the gateway holds the
                        // body until Get.
                        let size = crate::proto::file::human_size(w.bytes);
                        let act = mail_row(
                            ui,
                            &MailRowLook {
                                selected: false,
                                unread: true,
                                who: &w.from_addr,
                                when: "",
                                subject: &w.subject,
                                files: false,
                                chip: Some(("Waiting", "waiting")),
                                snip: &format!("Header only, {size}, waiting at the gateway"),
                                get: true,
                            },
                        );
                        if act.opened || act.get {
                            self.mail_confirm = Some(MailConfirm {
                                kind: "get",
                                to: w.from_addr.clone(),
                                subject: w.subject.clone(),
                                bytes: w.bytes,
                                ids: vec![w.id.clone()],
                            });
                        }
                        if act.deleted {
                            delete_id = Some(w.id.clone());
                        }
                    }
                }
                let outgoing = self.mail_folder == "outbox" || self.mail_folder == "sent";
                for view in &rows {
                    let row = &view.row;
                    let st = &view.status;
                    let who = if outgoing {
                        format!("To {}", row.to_addr)
                    } else {
                        row.from_addr.clone()
                    };
                    // The gateway actually used (#275), before the text.
                    let mut snip = mail_snippet(&row.body);
                    if outgoing {
                        if let Some(v) = view.via.last() {
                            snip = format!("via {} · {snip}", v.gateway);
                        }
                    }
                    let chip =
                        (st.key != "received").then_some((st.label.as_str(), st.key.as_str()));
                    let act = mail_row(
                        ui,
                        &MailRowLook {
                            selected: open_now.as_deref() == Some(row.id.as_str()),
                            unread: row.folder == "inbox" && row.unread,
                            who: &who,
                            when: &local_short(row.ts),
                            subject: &row.subject,
                            files: !view.files.is_empty(),
                            chip,
                            snip: &snip,
                            get: false,
                        },
                    );
                    if act.opened {
                        open_id = Some(row.id.clone());
                    }
                }
            });
        if let Some(id) = delete_id {
            self.delete_mail(&id);
        }
        if let Some(id) = open_id {
            if let Some(v) = mail_http("GET", &format!("/mail/open?id={id}"), None) {
                if let Ok(view) = serde_json::from_value::<crate::mail::MailView>(v) {
                    if let Some(r) = self.mail_rows.iter_mut().find(|r| r.row.id == id) {
                        r.row.unread = false;
                    }
                    self.mail_settings = false;
                    // The draft stays: New mail brings it back while it
                    // is not sent.
                    self.mail_compose = false;
                    self.mail_open = Some(view);
                }
            }
        }
    }

    /// The reading pane: the open mail, New mail, or a quiet word when
    /// nothing is open. `back`: one pane at a time, so it leads with a
    /// way back to the list.
    fn mail_right_pane(
        &mut self,
        ui: &mut egui::Ui,
        rect: egui::Rect,
        view: MailPane,
        mode: Mode,
        preset: Preset,
        back: bool,
    ) {
        mail_pane_frame(ui, rect);
        let head = egui::Rect::from_min_size(rect.min, egui::vec2(rect.width(), MAIL_HEAD_H));
        let body = egui::Rect::from_min_max(egui::pos2(rect.left(), head.bottom()), rect.max);
        match view {
            MailPane::Compose => {
                mail_band_line(ui, head);
                in_rect(ui, head.shrink2(egui::vec2(14.0, 0.0)), |ui| {
                    self.paint_mail_compose_bar(ui, back)
                });
                in_rect(ui, body.shrink2(egui::vec2(18.0, 12.0)), |ui| {
                    self.paint_mail_compose(ui, mode, preset)
                });
            }
            MailPane::Read => {
                let Some(open) = self.mail_open.clone() else {
                    return;
                };
                // macOS: Reply and Delete are in the toolbar, so the bar
                // only shows when it has something (Back, Retry, Re-send).
                let bar = !look::mac() || back || open.status.retry || open.status.resend;
                let body = if bar {
                    mail_band_line(ui, head);
                    in_rect(ui, head.shrink2(egui::vec2(14.0, 0.0)), |ui| {
                        self.paint_mail_read_bar(ui, &open, preset, back)
                    });
                    body
                } else {
                    rect
                };
                in_rect(ui, body.shrink2(egui::vec2(2.0, 2.0)), |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("mail_read")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            egui::Frame::none()
                                .inner_margin(egui::Margin::symmetric(16.0, 14.0))
                                .show(ui, |ui| self.paint_mail_open(ui, &open));
                        });
                });
            }
            MailPane::List => {
                in_rect(ui, rect, |ui| {
                    ui.centered_and_justified(|ui| {
                        ui.label(
                            RichText::new("No mail open. Click a mail to read it.")
                                .color(pal().dim),
                        );
                    });
                });
            }
        }
    }

    /// The reading pane's bar: back to the list in a narrow window, and
    /// what can be done with this mail (Retry, Re-send, Reply, Delete).
    fn paint_mail_read_bar(
        &mut self,
        ui: &mut egui::Ui,
        open: &crate::mail::MailView,
        preset: Preset,
        back: bool,
    ) {
        let row = &open.row;
        let st = &open.status;
        ui.horizontal_centered(|ui| {
            if back {
                if ui
                    .add(hair_btn(
                        &format!("‹ {}", folder_name(&self.mail_folder)),
                        look::value(),
                    ))
                    .clicked()
                {
                    self.mail_open = None;
                    self.last_mail_poll = Instant::now() - Duration::from_secs(5);
                }
                if let Some(n) = self.mail_rows.iter().position(|r| r.row.id == row.id) {
                    ui.label(
                        RichText::new(format!("{} of {}", n + 1, self.mail_rows.len()))
                            .color(pal().dim),
                    );
                }
            }
            if !back && m73() {
                ui.label(m73_label("MESSAGE"));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // macOS: Reply and Delete are in the toolbar.
                let mac = look::mac();
                if !mac
                    && ui
                        .add(hair_btn(mail_word("🗑 Delete", "delete"), pal().red))
                        .clicked()
                {
                    self.delete_mail(&row.id);
                }
                if !mac
                    && row.folder == "inbox"
                    && ui
                        .add(hair_btn(mail_word("↩ Reply", "reply"), look::value()))
                        .clicked()
                {
                    self.start_compose(row.from_addr.clone(), reply_subject(&row.subject));
                }
                if st.resend
                    && ui
                        .add(hair_btn(mail_word("Re-send", "re-send"), pal().orange))
                        .clicked()
                {
                    self.start_compose(row.to_addr.clone(), row.subject.clone());
                    self.mail_body = row.body.clone();
                    self.mail_toast =
                        "New mail has it again. Check the address, then press Send.".into();
                    self.mail_toast_warn = false;
                }
                if st.retry
                    && ui
                        .add(hair_btn(mail_word("Retry", "retry"), pal().orange))
                        .clicked()
                {
                    self.retry_mail(row, preset);
                }
            });
        });
    }

    /// New mail's bar: back to the list in a narrow window (the text
    /// stays), the title, and Discard.
    fn paint_mail_compose_bar(&mut self, ui: &mut egui::Ui, back: bool) {
        ui.horizontal_centered(|ui| {
            if back
                && ui
                    .add(hair_btn(
                        &format!("‹ {}", folder_name(&self.mail_folder)),
                        look::value(),
                    ))
                    .clicked()
                && !self.mail_hold
            {
                self.mail_compose = false;
                self.mail_settings = false;
            }
            let title = if self.mail_subject.starts_with("Re: ") && !self.mail_to.is_empty() {
                "Reply"
            } else {
                "New mail"
            };
            if m73() {
                ui.label(m73_label(&title.to_uppercase()));
            } else {
                ui.label(RichText::new(title).color(look::strong()).size(15.0));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let discard = ui.add(hair_btn(mail_word("Discard", "discard"), look::value()));
                hover_tip(&discard, "Throw this mail away");
                if discard.clicked() && !self.mail_hold {
                    self.mail_to.clear();
                    self.mail_subject.clear();
                    self.mail_sealed = None;
                    self.mail_body.clear();
                    self.clear_mail_files();
                    self.mail_compose = false;
                    self.mail_settings = false;
                }
            });
        });
    }

    /// Opens the compose form, To and Subject filled for a reply.
    fn start_compose(&mut self, to: String, subject: String) {
        if self.mail_hold {
            return;
        }
        if !to.is_empty() || !self.mail_compose {
            self.mail_to = to;
            self.mail_subject = subject;
            self.mail_body.clear();
            self.clear_mail_files();
        }
        self.mail_open = None;
        self.mail_compose = true;
        self.mail_toast.clear();
    }

    fn delete_mail(&mut self, id: &str) {
        let _ = mail_http(
            "POST",
            "/mail/delete",
            Some(&serde_json::json!({ "id": id }).to_string()),
        );
        self.mail_rows.retain(|r| r.row.id != id);
        self.mail_waiting.retain(|w| w.id != id);
        if self.mail_open.as_ref().map(|m| m.row.id.as_str()) == Some(id) {
            self.mail_open = None;
        }
    }

    /// New mail: To and Subject on one label column, the message filling
    /// the pane, the files, what sending costs, then Send and the padlock.
    fn paint_mail_compose(&mut self, ui: &mut egui::Ui, mode: Mode, preset: Preset) {
        ui.spacing_mut().item_spacing.y = 0.0;
        let key_w = if m73() { 80.0 } else { MAIL_FIELD_KEY_W };
        for (label, hint, subject) in [("To", "name@example.com", false), ("Subject", "", true)] {
            ui.horizontal(|ui| {
                ui.set_min_height(34.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(key_w, 34.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.set_min_width(key_w);
                        if m73() {
                            ui.label(m73_label(&label.to_uppercase()));
                        } else {
                            ui.label(RichText::new(label).color(pal().dim));
                        }
                    },
                );
                let text = if subject {
                    &mut self.mail_subject
                } else {
                    &mut self.mail_to
                };
                ui.add(
                    egui::TextEdit::singleline(text)
                        .frame(false)
                        .margin(egui::Margin::symmetric(0.0, 4.0))
                        .desired_width(f32::INFINITY)
                        .hint_text(placeholder(hint))
                        .font(FontId::proportional(13.5)),
                );
            });
            let r = ui.max_rect();
            ui.painter()
                .hline(r.x_range(), ui.cursor().top(), hairline(pal().line));
        }
        ui.add_space(12.0);
        // The message takes all the room the rest leaves: the lines under
        // it are measured each frame, so no gap is left at the bottom
        // (Tobias 2026-12-03: no wasted whitespace).
        let below_id = egui::Id::new("mail_compose_below_h");
        let below = ui.data(|d| d.get_temp::<f32>(below_id)).unwrap_or(110.0);
        let box_h = (ui.available_height() - below).max(120.0);
        ui.add(
            egui::TextEdit::multiline(&mut self.mail_body)
                .frame(false)
                .margin(egui::Margin::symmetric(0.0, 4.0))
                .desired_width(f32::INFINITY)
                .min_size(egui::vec2(0.0, box_h))
                .hint_text(placeholder("Write your mail"))
                .font(FontId::proportional(13.5)),
        );
        let box_bottom = ui.min_rect().bottom();
        ui.spacing_mut().item_spacing.y = 6.0;
        let limit = self.mail_attach_limit();
        if let Some(n) = paint_attach_lines(ui, &self.mail_picks, limit) {
            if !self.mail_hold {
                // The rest are checked again: a file refused for the total
                // may fit now.
                self.mail_picks.remove(n);
                self.recheck_mail_files(limit);
            }
        }
        // The preset or mode changed since the files were dropped: check
        // them again.
        if self.mail_picks_limit.is_some_and(|l| l != limit) && !self.mail_hold {
            self.recheck_mail_files(limit);
        }
        let full_body = self.mail_full_body();
        let bytes = full_body.len();
        let from = crate::mail::wcr_address(&self.callsign);
        let gateway = self.mail_gateway_for_airtime();
        let preview = crate::mail::AirtimeMail {
            from: &from,
            to: self.mail_to.trim(),
            subject: self.mail_subject.trim(),
            body: &full_body,
            gateway: &gateway,
            ack: matches!(crate::mail::gateway_path(mode), crate::mail::SendPath::Rf),
        };
        let refused: Vec<String> = self
            .mail_picks
            .iter()
            .filter(|p| p.file.is_none())
            .map(|p| p.name.clone())
            .collect();
        let missing = crate::mail::send_missing(&self.mail_to, &self.mail_subject, &refused);
        let blocked = missing.is_some();
        let hint = if self.mail_hold {
            match crate::mail::gateway_path(mode) {
                crate::mail::SendPath::Hub => {
                    "Sending via the hub. To, subject and body stay until the hub answers"
                }
                _ => "On the air. To, subject and body stay until TX finishes",
            }
            .to_string()
        } else if let Some(why) = missing {
            why
        } else {
            let key = hint_key(&full_body, &preview, mode, preset);
            match &self.mail_hint_cache {
                Some((k, h)) if *k == key => h.clone(),
                _ => {
                    let h = crate::mail::hint_line(&preview, mode, preset, 250, self.rest_secs());
                    self.mail_hint_cache = Some((key, h.clone()));
                    h
                }
            }
        };
        ui.add(egui::Label::new(RichText::new(hint).color(pal().dim).size(11.5)).wrap());
        let r = ui.max_rect();
        ui.add_space(4.0);
        ui.painter()
            .hline(r.x_range(), ui.cursor().top(), hairline(pal().line));
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let send = ui.add_enabled(!blocked, mail_primary(mail_word("Send", "send")));
            if send.clicked() && !self.mail_hold && !blocked {
                self.mail_toast.clear();
                self.mail_confirm = Some(MailConfirm {
                    kind: "send",
                    to: self.mail_to.clone(),
                    subject: self.mail_subject.clone(),
                    bytes,
                    ids: Vec::new(),
                });
            }
            // The padlock: only Radio+ mail goes over the air.
            if mode == Mode::RadioPlus {
                let (default_on, accepted) = self
                    .status
                    .as_ref()
                    .map_or((false, false), |s| (s.encrypt_default, s.encrypt_accepted));
                let sealed = accepted && self.mail_sealed.unwrap_or(default_on);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let (label, color) = if sealed {
                        (mail_word("Encrypted", "encrypted"), pal().accent)
                    } else {
                        (mail_word("Unencrypted", "unencrypted"), look::value())
                    };
                    let lock = lock_button(ui, label, !sealed, color, |l| {
                        egui::Button::new(RichText::new(l).color(color).monospace())
                            .fill(btn_fill())
                            .stroke(btn_stroke(color))
                    });
                    let words = if sealed {
                        crate::mail::seal::words::honest(&gateway)
                    } else {
                        "Goes over the radio as plain text.".to_string()
                    };
                    hover_tip(&lock, format!("{words} Click to change it for this mail."));
                    if lock.clicked() && !self.mail_hold {
                        if !sealed && !accepted {
                            self.enc_warning = Some(EncAsk::Mail);
                        } else {
                            self.mail_sealed = Some(!sealed);
                        }
                    }
                    ui.add(
                        egui::Label::new(RichText::new(words).color(pal().dim).size(11.5))
                            .truncate(),
                    );
                });
            }
        });
        let below = ui.min_rect().bottom() - box_bottom + 6.0;
        if (below - ui.data(|d| d.get_temp::<f32>(below_id)).unwrap_or(0.0)).abs() > 0.5 {
            ui.data_mut(|d| d.insert_temp(below_id, below));
            ui.ctx().request_repaint();
        }
    }

    /// Copy-to and the mail gateway, in a modal opened by the gear.
    fn paint_mail_settings(&mut self, ui: &mut egui::Ui) {
        self.take_copy_reply();
        let busy = self.copy_rx.is_some();
        let gateway = self
            .status
            .as_ref()
            .filter(|s| s.mode == Mode::RadioPlus)
            .map(|s| {
                let now = if s.mail_gateway.is_empty() {
                    self.mail_gateway_choice()
                } else {
                    s.mail_gateway.clone()
                };
                if now == "AUTO" {
                    "Auto".to_string()
                } else {
                    now
                }
            });
        if look::mac() {
            self.mac_mail_sheet(ui.ctx(), busy, gateway);
            return;
        }
        // A modal in the middle of the window, like every other one
        // (Tobias 2026-12-04).
        let mut open = true;
        let p = pal();
        egui::Window::new("Email settings")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            // The look's own window frame: border and shadow, like Software.
            .show(ui.ctx(), |ui| {
                ui.set_width(MAIL_SETTINGS_W);
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
                ui.label(RichText::new("Copy-to").color(look::strong()));
                ui.add(
                    egui::Label::new(
                        RichText::new(
                            "A copy of every mail you send and get goes to this address. Leave it empty to turn copies off.",
                        )
                        .color(p.dim)
                        .size(12.0),
                    )
                    .wrap(),
                );
                // Two rows of a field and its button, the buttons one size.
                let field_w = MAIL_SETTINGS_W - MAIL_SETTINGS_BTN_W - 8.0;
                let btn = egui::vec2(MAIL_SETTINGS_BTN_W, ui.spacing().interact_size.y);
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.copy_addr)
                            .margin(field_margin(ui))
                            .desired_width(field_w)
                            .hint_text(placeholder("name@example.com")),
                    );
                    if ui.add_sized(btn, hair_btn("Save", look::value())).clicked() && !busy {
                        let body =
                            serde_json::json!({ "address": self.copy_addr.trim() }).to_string();
                        self.copy_note = "Asking the hub…".into();
                        self.copy_rx = Some(spawn_copy_call(false, body));
                    }
                });
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.copy_code)
                            .margin(field_margin(ui))
                            .desired_width(field_w)
                            .hint_text(placeholder("Code from the mail the hub sends")),
                    );
                    if ui.add_sized(btn, hair_btn("Confirm", p.orange)).clicked() && !busy {
                        let body =
                            serde_json::json!({ "code": self.copy_code.trim() }).to_string();
                        self.copy_note = "Asking the hub…".into();
                        self.copy_rx = Some(spawn_copy_call(true, body));
                    }
                });
                let state = if self.copy_state.is_empty() {
                    String::new()
                } else {
                    format!("Copy-to is {}.", self.copy_state)
                };
                for line in [state, self.copy_note.clone()] {
                    if !line.is_empty() {
                        ui.add(
                            egui::Label::new(RichText::new(line).color(p.dim).size(12.0)).wrap(),
                        );
                    }
                }
                if let Some(gw) = &gateway {
                    ui.add_space(4.0);
                    ui.separator();
                    ui.add_space(4.0);
                    ui.label(RichText::new("Mail gateway").color(look::strong()));
                    ui.label(RichText::new(gw).color(p.fg));
                    ui.label(RichText::new("Change it in Setup.").color(p.dim).size(12.0));
                }
            });
        if !open {
            self.mail_settings = false;
        }
    }

    /// The open mail as a mail client shows it: the subject, who it is
    /// from with its time, the hops it took, its status when it says
    /// something, then the text and its files.
    fn paint_mail_open(&mut self, ui: &mut egui::Ui, open: &crate::mail::MailView) {
        let p = pal();
        let row = &open.row;
        let st = &open.status;
        let outgoing = row.folder != "inbox";
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.add(
            egui::Label::new(
                RichText::new(if row.subject.is_empty() {
                    "(no subject)"
                } else {
                    row.subject.as_str()
                })
                .color(look::strong())
                .size(18.0),
            )
            .wrap(),
        );
        // The mail's journey on one line, in local time.
        let mut steps: Vec<(i64, String)> = open
            .hops
            .iter()
            .map(|h| (h.ts, lower_first(hop_name(&h.stage, &st.label))))
            .filter(|(_, t)| !t.is_empty())
            .collect();
        steps.extend(
            open.via
                .iter()
                .map(|v| (v.ts, format!("via gateway {}", v.gateway))),
        );
        if outgoing && !steps.is_empty() {
            steps.push((row.ts, "written".into()));
        }
        steps.sort_by_key(|(ts, _)| *ts);
        if m73() {
            // modem73: the header as key and value rows, like Station.
            ui.add_space(4.0);
            egui::Grid::new("m73_mail_head")
                .num_columns(2)
                .min_col_width(68.0)
                .spacing(egui::vec2(12.0, 4.0))
                .show(ui, |ui| {
                    let key = |ui: &mut egui::Ui, k: &str| {
                        ui.label(RichText::new(k).color(p.dim));
                    };
                    key(ui, "FROM");
                    ui.label(RichText::new(&row.from_addr).color(p.purple));
                    ui.end_row();
                    key(ui, "TO");
                    ui.label(RichText::new(&row.to_addr).color(p.fg));
                    ui.end_row();
                    key(ui, "DATE");
                    let when = ui.label(RichText::new(local_day_time(row.ts)).color(p.fg));
                    hover_tip(&when, local_stamp(row.ts));
                    ui.end_row();
                    if !steps.is_empty() {
                        key(ui, "ROUTE");
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            let last = steps.len() - 1;
                            for (n, (ts, t)) in steps.iter().enumerate() {
                                // Held at a gateway gold, passed on cyan,
                                // the last step green: modem73's colours.
                                let color = if n == last {
                                    p.green
                                } else if t.starts_with("via ") {
                                    p.call_cyan
                                } else {
                                    p.amber
                                };
                                if n > 0 {
                                    ui.label(RichText::new("›").color(p.dim));
                                }
                                ui.label(
                                    RichText::new(format!("{} {t}", local_clock(*ts))).color(color),
                                );
                            }
                        });
                        ui.end_row();
                    }
                });
        } else {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let who = row.from_addr.split('@').next().unwrap_or("");
                mail_avatar(ui, who, if outgoing { p.purple } else { p.accent });
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::Label::new(RichText::new(&row.from_addr).color(look::strong()))
                                .truncate(),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let when = ui.label(
                                RichText::new(local_day_time(row.ts))
                                    .color(p.dim)
                                    .size(11.5),
                            );
                            hover_tip(&when, local_stamp(row.ts));
                        });
                    });
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!("to {}", row.to_addr))
                                .color(p.dim)
                                .size(11.5),
                        )
                        .truncate(),
                    );
                });
            });
            if !steps.is_empty() {
                let line = steps
                    .iter()
                    .map(|(ts, t)| format!("{} {t}", local_clock(*ts)))
                    .collect::<Vec<_>>()
                    .join("  ›  ");
                ui.add(egui::Label::new(RichText::new(line).color(p.dim).size(11.5)).wrap());
            }
        }
        if st.key != "received" {
            ui.horizontal_wrapped(|ui| {
                mail_chip(ui, &st.label, &st.key, &st.mark);
                if !st.word.is_empty() {
                    ui.label(RichText::new(&st.word).color(p.dim).size(11.5));
                }
            });
        }
        if !st.reason.is_empty() {
            let color = if matches!(st.key.as_str(), "failed" | "bounced" | "spam") {
                p.orange
            } else {
                p.dim
            };
            ui.add(egui::Label::new(RichText::new(&st.reason).color(color).size(11.5)).wrap());
        }
        if open.sealed {
            lock_label(ui, "Encrypted over the radio", 11.5, false, p.green, p.dim);
        }
        ui.add_space(4.0);
        let r = ui.max_rect();
        ui.painter()
            .hline(r.x_range(), ui.cursor().top(), hairline(p.line));
        ui.add_space(10.0);
        ui.add(
            egui::Label::new(RichText::new(&row.body).color(p.fg).size(13.5))
                .wrap()
                .selectable(true),
        );
        for f in &open.files {
            ui.add_space(6.0);
            if let Some(dir) = mail_file_card(ui, f) {
                if let Err(e) = open::that(&dir) {
                    self.error = format!("Could not open {}: {e}", dir.display());
                }
            }
        }
    }

    /// Retry a Failed mail and follow it in the send window, as a new send is.
    fn retry_mail(&mut self, row: &crate::mail::MailRow, preset: Preset) {
        let asked = mail_http(
            "POST",
            "/mail/retry",
            Some(&serde_json::json!({ "id": row.id }).to_string()),
        );
        if asked.and_then(|v| v.get("ok").and_then(|o| o.as_bool())) != Some(true) {
            self.mail_toast = "Could not retry: the mail is no longer Failed.".into();
            self.mail_toast_warn = true;
            return;
        }
        let gateway = self.mail_gateway_for_airtime();
        let preview = crate::mail::AirtimeMail {
            from: &row.from_addr,
            to: &row.to_addr,
            subject: &row.subject,
            body: &row.body,
            gateway: &gateway,
            ack: row.ack,
        };
        let secs = crate::mail::airtime_parts(&preview, preset, 250, self.rest_secs()).secs;
        self.mail_toast.clear();
        self.mail_send = Some(MailSend {
            id: row.id.clone(),
            to: row.to_addr.clone(),
            subject: row.subject.clone(),
            rf: row.ack,
            airtime: secs,
            started: Instant::now(),
            sent_at: None,
            heard: Instant::now(),
            row: None,
            keyed: 0,
            cancelled: false,
            step: crate::mail::SendStep {
                fraction: 0.0,
                label: "Starting…".into(),
                done: false,
                ok: false,
            },
            from_compose: false,
        });
    }

    fn paint_mail_confirm(
        &mut self,
        ui: &mut egui::Ui,
        confirm: &MailConfirm,
        mode: Mode,
        preset: Preset,
    ) {
        let hub = matches!(crate::mail::gateway_path(mode), crate::mail::SendPath::Hub);
        let from = crate::mail::wcr_address(&self.callsign);
        let gateway = self.mail_gateway_for_airtime();
        let full_body = self.mail_full_body();
        let preview = crate::mail::AirtimeMail {
            from: &from,
            to: confirm.to.trim(),
            subject: confirm.subject.trim(),
            body: &full_body,
            gateway: &gateway,
            ack: !hub,
        };
        let est = crate::mail::airtime_parts(&preview, preset, 250, self.rest_secs());
        let freq = self
            .status
            .as_ref()
            .map(|s| s.frequency.clone())
            .unwrap_or_default();
        egui::Window::new(if confirm.kind == "get" {
            "Get mail?"
        } else if hub {
            "Send via the hub?"
        } else {
            "Send on the radio?"
        })
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .frame(chrome(pal().topbar))
        .show(ui.ctx(), |ui| {
            ui.label(RichText::new(format!("To  {}", confirm.to)).color(pal().fg).monospace());
            ui.label(
                RichText::new(format!("Subject  {}", confirm.subject))
                    .color(pal().fg)
                    .monospace(),
            );
            ui.label(
                RichText::new(format!("{} / 4096 B", confirm.bytes))
                    .color(pal().dim)
                    .monospace(),
            );
            if hub {
                ui.label(
                    RichText::new("This goes via the hub. No radio. Usually a few seconds.")
                        .color(pal().fg)
                        .monospace(),
                );
            } else {
                ui.label(
                    RichText::new(format!(
                        "{}  {}  {}",
                        mode.as_str(),
                        preset.as_str(),
                        freq
                    ))
                    .color(pal().fg)
                    .monospace(),
                );
                ui.label(
                    RichText::new(
                        "Third-party traffic rules apply to Live Chat. They do not block this mail.",
                    )
                    .color(pal().dim)
                    .monospace(),
                );
                ui.label(
                    RichText::new(crate::mail::confirm_air_line(&est, preset.as_str()))
                        .color(pal().fg)
                        .monospace(),
                );
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let send = ui.add(hair_btn(if confirm.kind == "get" { "Get" } else { "Send" }, pal().orange));
                let cancel = ui.add(hair_btn("Cancel", look::value()));
                if send.clicked() {
                    if confirm.kind == "get" {
                        let asked = mail_http(
                            "POST",
                            "/mail/get",
                            Some(&serde_json::json!({ "ids": confirm.ids }).to_string()),
                        );
                        // Over the internet a Get takes a second; Radio+ gets a window.
                        if asked.is_some() && mode == Mode::RadioPlus {
                            self.mail_get = Some(MailGet {
                                from: confirm.to.clone(),
                                subject: confirm.subject.clone(),
                                step: crate::mail::get_step(&crate::mail::GetProgress {
                                    state: "asking".into(),
                                    ..Default::default()
                                }),
                                mail_id: String::new(),
                            });
                        }
                    } else {
                        self.mail_hold = true;
                        // A big file takes the station a moment to check.
                        let sent = mail_http_wait(
                            "POST",
                            "/mail/compose",
                            Some(
                                &serde_json::json!({
                                    "to": self.mail_to,
                                    "subject": self.mail_subject,
                                    "body": self.mail_full_body(),
                                    "sealed": self.mail_sealed,
                                })
                                .to_string(),
                            ),
                            Duration::from_secs(5),
                        );
                        if let Err(why) = &sent {
                            self.mail_hold = false;
                            self.mail_toast_warn = true;
                            self.mail_toast = if why.is_empty() {
                                "Could not send.".into()
                            } else {
                                format!("Not sent: {why}")
                            };
                        }
                        if let Ok(v) = sent {
                            let id = v
                                .get("id")
                                .and_then(|i| i.as_str())
                                .unwrap_or("")
                                .to_string();
                            let path = v.get("path").and_then(|p| p.as_str()).unwrap_or("");
                            self.mail_toast.clear();
                            self.mail_send = Some(MailSend {
                                id,
                                to: confirm.to.clone(),
                                subject: confirm.subject.clone(),
                                rf: path == "rf",
                                airtime: est.secs,
                                started: Instant::now(),
                                sent_at: None,
                                heard: Instant::now(),
                                row: None,
                                keyed: 0,
                                cancelled: false,
                                step: crate::mail::SendStep {
                                    fraction: 0.0,
                                    label: "Starting…".into(),
                                    done: false,
                                    ok: false,
                                },
                                from_compose: true,
                            });
                        }
                    }
                    self.mail_confirm = None;
                }
                if cancel.clicked() {
                    self.mail_confirm = None;
                }
            });
        });
    }
}

/// Chip colour for a mail status key. modem73 keeps its old colours; the
/// native looks follow the status guide (one meaning per colour).
fn mail_chip_color(key: &str) -> Color32 {
    if look::look() != look::Look::Classic {
        return look::mail_tone(key).color();
    }
    match key {
        "delivered" => pal().green,
        "sent" => pal().accent,
        "tx" => pal().orange,
        "gateway" | "waiting" | "keyed" | "locating" => pal().purple,
        "delayed" => pal().amber,
        "bounced" | "spam" | "failed" => pal().red,
        _ => pal().dim,
    }
}

/// Wide enough for "At gateway", so the columns after the chip line up.
const MAIL_CHIP_W: f32 = 84.0;

/// One status chip. Screen readers hear the bracket mark with the word.
fn mail_chip(ui: &mut egui::Ui, label: &str, key: &str, mark: &str) -> egui::Response {
    let color = mail_chip_color(key);
    let galley = ui.fonts(|f| f.layout_no_wrap(label.to_string(), FontId::monospace(11.0), color));
    let size = egui::vec2(
        MAIL_CHIP_W.max(galley.size().x + 12.0),
        galley.size().y + 4.0,
    );
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::hover());
    if look::look() == look::Look::Classic {
        ui.painter().rect(
            rect,
            3.0,
            color.gamma_multiply(0.15),
            egui::Stroke::new(1.0_f32, color),
        );
    } else {
        // The native looks: a tinted pill, no outline (status guide).
        ui.painter()
            .rect_filled(rect, rect.height() / 2.0, color.gamma_multiply(0.16));
    }
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, color);
    let spoken = format!("{mark} {label}").trim().to_string();
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &spoken));
    resp
}

/// The Email screen's widths: with its own folder column from
/// [`MAIL_FOLDERS_W`], the list and the reading pane side by side from
/// [`MAIL_SPLIT_W`], else one pane at a time.
const MAIL_FOLDERS_W: f32 = 860.0;
const MAIL_SPLIT_W: f32 = 600.0;
const MAIL_FOLDER_COL: f32 = 176.0;
const MAIL_LIST_MIN: f32 = 270.0;
const MAIL_LIST_MAX: f32 = 400.0;
/// Between the panes.
const MAIL_GAP: f32 = 12.0;
/// The band at the top of each pane, so their titles line up.
const MAIL_HEAD_H: f32 = 48.0;
/// One mail in the list: who and when, subject, a line of the text.
const MAIL_ROW_H: f32 = 70.0;
/// The label column of New mail's To and Subject.
const MAIL_FIELD_KEY_W: f32 = 64.0;
/// The Email settings modal's width, and its buttons' (Save, Confirm).
const MAIL_SETTINGS_W: f32 = 420.0;
const MAIL_SETTINGS_BTN_W: f32 = 84.0;

/// The folders, with the icon each shows.
const MAIL_FOLDERS: [(&str, FolderIcon, &str); 3] = [
    ("inbox", FolderIcon::Tray, "Inbox"),
    ("outbox", FolderIcon::Clock, "Outbox"),
    ("sent", FolderIcon::Plane, "Sent"),
];

/// A folder's line icon, drawn here: the emoji fonts have no good tray.
#[derive(Clone, Copy)]
enum FolderIcon {
    Tray,
    Clock,
    Plane,
}

fn paint_folder_icon(painter: &egui::Painter, c: egui::Pos2, icon: FolderIcon, color: Color32) {
    let ink = Stroke::new(1.3_f32, color);
    let p = |x: f32, y: f32| egui::pos2(c.x + x, c.y + y);
    match icon {
        FolderIcon::Tray => {
            painter.rect_stroke(
                egui::Rect::from_center_size(c, egui::vec2(13.0, 11.0)),
                2.0,
                ink,
            );
            painter.add(egui::Shape::line(
                vec![
                    p(-6.5, 1.0),
                    p(-2.5, 1.0),
                    p(-1.5, 3.0),
                    p(1.5, 3.0),
                    p(2.5, 1.0),
                    p(6.5, 1.0),
                ],
                ink,
            ));
        }
        FolderIcon::Clock => {
            painter.circle_stroke(c, 6.0, ink);
            painter.add(egui::Shape::line(
                vec![p(0.0, -3.5), p(0.0, 0.0), p(2.8, 1.5)],
                ink,
            ));
        }
        FolderIcon::Plane => {
            painter.add(egui::Shape::closed_line(
                vec![p(-6.5, -0.5), p(6.5, -5.5), p(2.0, 6.0)],
                ink,
            ));
            painter.line_segment([p(6.5, -5.5), p(-0.5, 1.5)], ink);
        }
    }
}

/// Runs `add` in a child placed exactly on `rect`.
fn in_rect<R>(ui: &mut egui::Ui, rect: egui::Rect, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.allocate_new_ui(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
        add,
    )
    .inner
}

/// One pane of the Email screen: a card with the look's edge. modem73
/// draws none: its panes meet at the lines [`GuiApp::paint_email`] draws.
fn mail_pane_frame(ui: &egui::Ui, rect: egui::Rect) {
    if mail_flat() {
        return;
    }
    let r = look::look().control_radius().max(4.0) + 2.0;
    ui.painter().rect(rect, r, pal().code, hairline(pal().line));
}

/// The hairline under a pane's band.
fn mail_band_line(ui: &egui::Ui, band: egui::Rect) {
    ui.painter()
        .hline(band.x_range(), band.bottom(), hairline(pal().line));
}

/// The one strong button of the Email screen (New mail, Send): filled in
/// the native looks, an orange outline in modem73 (like its Send).
fn mail_primary(label: &str) -> egui::Button<'_> {
    if m73() {
        return hair_btn(label, pal().orange);
    }
    egui::Button::new(RichText::new(label).color(pal().on_accent))
        .fill(pal().accent)
        .stroke(Stroke::NONE)
}

/// Email's panes meet at hairlines with no cards or gaps between them:
/// modem73, and macOS (as Mail draws them, Mac polish 2026-12).
fn mail_flat() -> bool {
    m73() || look::mac()
}

/// The modem73 Email screen is on: drawn flat, in modem73's colours, its
/// buttons in lower case.
fn m73() -> bool {
    look::look() == look::Look::Classic
}

/// A button's words: the native looks' or modem73's.
fn mail_word(native: &'static str, modem73: &'static str) -> &'static str {
    if m73() {
        modem73
    } else {
        native
    }
}

/// modem73's magenta, for unread counts and dots (`M_PLUS`).
const M73_PLUS: Color32 = Color32::from_rgb(0xff, 0x4d, 0xff);

/// A modem73 section heading: dim, small, letter-spaced (`FOLDERS`).
fn m73_label(t: &str) -> RichText {
    RichText::new(t)
        .color(Color32::from_rgb(0x6e, 0x66, 0x6a))
        .size(11.0)
        .extra_letter_spacing(1.5)
}

/// A folder: its icon, name and unread count, filled when open.
fn mail_folder_row(
    ui: &mut egui::Ui,
    size: egui::Vec2,
    icon: FolderIcon,
    label: &str,
    on: bool,
    count: u64,
) -> egui::Response {
    let p = pal();
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    let r = look::look().control_radius().max(4.0);
    if on {
        ui.painter().rect_filled(rect, r, p.select);
    } else if resp.hovered() {
        ui.painter().rect_filled(rect, r, with_opacity(p.fg, 0.06));
    }
    if m73() {
        // modem73 marks the open folder as it marks the open tab.
        ui.painter().text(
            rect.left_center() + egui::vec2(8.0, 0.0),
            egui::Align2::LEFT_CENTER,
            if on {
                format!("> {label}")
            } else {
                format!("  {label}")
            },
            FontId::proportional(13.0),
            if on { look::strong() } else { p.dim },
        );
    } else {
        let tone = if on { p.accent } else { p.dim };
        paint_folder_icon(
            ui.painter(),
            rect.left_center() + egui::vec2(17.0, 0.0),
            icon,
            tone,
        );
        ui.painter().text(
            rect.left_center() + egui::vec2(32.0, 0.0),
            egui::Align2::LEFT_CENTER,
            label,
            FontId::proportional(13.0),
            if on { look::strong() } else { p.fg },
        );
    }
    if count > 0 {
        ui.painter().text(
            rect.right_center() - egui::vec2(10.0, 0.0),
            egui::Align2::RIGHT_CENTER,
            count.to_string(),
            FontId::proportional(11.5),
            if m73() { M73_PLUS } else { p.accent },
        );
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// One line of text cut with an ellipsis at `max_w`.
fn mail_line(
    ui: &egui::Ui,
    text: &str,
    size: f32,
    color: Color32,
    max_w: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(
        text.to_string(),
        FontId::proportional(size),
        color,
    );
    job.wrap = egui::text::TextWrapping {
        max_width: max_w.max(10.0),
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    ui.fonts(|f| f.layout_job(job))
}

/// The first words of a mail, for its line in the list.
fn mail_snippet(body: &str) -> String {
    body.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(160)
        .collect()
}

/// How one mail looks in the list.
struct MailRowLook<'a> {
    selected: bool,
    unread: bool,
    who: &'a str,
    when: &'a str,
    subject: &'a str,
    /// The mail carries files: a clip after the subject.
    files: bool,
    /// The status chip: its words and status key.
    chip: Option<(&'a str, &'a str)>,
    snip: &'a str,
    /// A Radio+ header waiting at the gateway: Get and Delete.
    get: bool,
}

#[derive(Default)]
struct MailRowAct {
    opened: bool,
    get: bool,
    deleted: bool,
}

/// One mail in the list, as a card the width of the list: an unread dot,
/// who and when, the subject with its chip, and the first words.
fn mail_row(ui: &mut egui::Ui, r: &MailRowLook<'_>) -> MailRowAct {
    let p = pal();
    let mut act = MailRowAct::default();
    let (rect, resp) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), MAIL_ROW_H),
        egui::Sense::click(),
    );
    if r.selected {
        ui.painter().rect_filled(rect, 0.0, p.select);
    } else if resp.hovered() {
        ui.painter()
            .rect_filled(rect, 0.0, with_opacity(p.fg, 0.05));
    }
    ui.painter()
        .hline(rect.x_range(), rect.bottom() - 0.5, hairline(p.line));
    let left = rect.left() + 26.0;
    let right = rect.right() - 14.0;
    let (y1, y2, y3) = (rect.top() + 17.0, rect.top() + 38.0, rect.top() + 56.0);
    if m73() && r.selected {
        ui.painter().text(
            egui::pos2(rect.left() + 13.0, y1),
            egui::Align2::CENTER_CENTER,
            ">",
            FontId::proportional(13.0),
            p.purple,
        );
    } else if r.unread {
        let dot = if m73() { M73_PLUS } else { p.accent };
        ui.painter()
            .circle_filled(egui::pos2(rect.left() + 13.0, y1), 3.5, dot);
    }
    let strong = if r.unread { look::strong() } else { p.fg };
    // modem73 names a station or address in its peer lavender.
    let who_ink = if m73() { p.purple } else { strong };
    // Line 1: who, and when (or Get for a waiting header).
    let mut end1 = right;
    if r.get {
        let get = ui
            .scope(|ui| {
                ui.spacing_mut().button_padding = egui::vec2(8.0, 0.0);
                ui.spacing_mut().interact_size.y = 16.0;
                let at = egui::Rect::from_min_max(
                    egui::pos2(right - 48.0, y1 - 8.0),
                    egui::pos2(right, y1 + 8.0),
                );
                if m73() {
                    ui.put(at, hair_btn("get", p.call_cyan).rounding(0.0))
                } else {
                    ui.put(
                        at,
                        egui::Button::new(RichText::new("Get").color(p.accent).size(11.5))
                            .fill(p.accent.gamma_multiply(0.16))
                            .stroke(Stroke::NONE)
                            .rounding(9.0),
                    )
                }
            })
            .inner;
        hover_tip(&get, "Pull this mail in over the radio through the gateway");
        act.get = get.clicked();
        end1 -= 60.0;
    } else if !r.when.is_empty() {
        let g = mail_line(ui, r.when, 11.5, p.dim, 90.0);
        end1 -= g.size().x + 10.0;
        ui.painter().galley(
            egui::pos2(right - g.size().x, y1 - g.size().y / 2.0),
            g,
            p.dim,
        );
    }
    let who = mail_line(ui, r.who, 13.5, who_ink, end1 - left);
    let at = egui::pos2(left, y1 - who.size().y / 2.0);
    ui.painter().galley(at, who.clone(), who_ink);
    if r.unread {
        // The UI font has no bold of its own here: twice, a hair apart.
        ui.painter().galley(at + egui::vec2(0.5, 0.0), who, who_ink);
    }
    // Line 2: the subject (and a clip), the chip at the right.
    let mut end2 = right;
    if let (Some((label, key)), true) = (r.chip, m73()) {
        // modem73 tags a state in brackets, as Live chat does: [waiting].
        let color = mail_chip_color(key);
        let g = ui.fonts(|f| {
            f.layout_no_wrap(
                format!("[{}]", label.to_lowercase()),
                FontId::proportional(11.5),
                color,
            )
        });
        let w = g.size().x;
        ui.painter()
            .galley(egui::pos2(right - w, y2 - g.size().y / 2.0), g, color);
        end2 = right - w - 8.0;
    } else if let Some((label, key)) = r.chip {
        let color = mail_chip_color(key);
        let g =
            ui.fonts(|f| f.layout_no_wrap(label.to_string(), FontId::proportional(11.0), color));
        let size = egui::vec2(g.size().x + 14.0, g.size().y + 4.0);
        let chip = egui::Rect::from_min_size(egui::pos2(right - size.x, y2 - size.y / 2.0), size);
        paint_chip_box(ui, chip, color);
        ui.painter()
            .galley(chip.center() - g.size() / 2.0, g, color);
        end2 = chip.left() - 8.0;
    }
    let subject = if r.subject.is_empty() {
        "(no subject)"
    } else {
        r.subject
    };
    let (clip_word, clip) = match (r.files, m73()) {
        (false, _) => ("", 0.0),
        (true, false) => ("📎", 18.0),
        (true, true) => ("[file]", 56.0),
    };
    let g = mail_line(ui, subject, 13.0, strong, end2 - left - clip);
    let at = egui::pos2(left, y2 - g.size().y / 2.0);
    let w = g.size().x;
    ui.painter().galley(at, g, strong);
    if r.files {
        ui.painter().text(
            egui::pos2(left + w + 6.0, y2),
            egui::Align2::LEFT_CENTER,
            clip_word,
            FontId::proportional(11.5),
            p.dim,
        );
    }
    // Line 3: the first words (Delete at the right for a waiting header).
    let mut end3 = right;
    if r.get {
        let del = ui.put(
            egui::Rect::from_min_max(
                egui::pos2(right - 52.0, y3 - 9.0),
                egui::pos2(right, y3 + 9.0),
            ),
            egui::Button::new(
                RichText::new(mail_word("Delete", "del"))
                    .color(if m73() { p.red } else { p.dim })
                    .size(11.5),
            )
            .frame(false),
        );
        hover_tip(&del, "Delete this header: the mail stays at the gateway");
        act.deleted = del.clicked();
        end3 -= 60.0;
    }
    let g = mail_line(ui, r.snip, 11.5, p.dim, end3 - left);
    ui.painter()
        .galley(egui::pos2(left, y3 - g.size().y / 2.0), g, p.dim);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    act.opened = resp.clicked() && !act.get && !act.deleted;
    act
}

/// A chip's box: a tinted pill in the native looks, an edged box in
/// modem73 (as [`mail_chip`]).
fn paint_chip_box(ui: &egui::Ui, rect: egui::Rect, color: Color32) {
    if look::look() == look::Look::Classic {
        ui.painter().rect(
            rect,
            3.0,
            color.gamma_multiply(0.15),
            egui::Stroke::new(1.0_f32, color),
        );
    } else {
        ui.painter()
            .rect_filled(rect, rect.height() / 2.0, color.gamma_multiply(0.16));
    }
}

/// The sender's two letters in a circle, as the web mail shows them.
fn mail_avatar(ui: &mut egui::Ui, name: &str, color: Color32) {
    let size = 36.0;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), size / 2.0, color);
    let letters: String = name
        .chars()
        .filter(|c| c.is_alphanumeric())
        .take(2)
        .collect::<String>()
        .to_uppercase();
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        letters,
        FontId::proportional(13.0),
        Color32::WHITE,
    );
}

/// A file of the open mail as a card: its type, name and size, and Show
/// in folder for a file saved here. The folder to open when pressed.
fn mail_file_card(ui: &mut egui::Ui, f: &crate::mail::FileView) -> Option<std::path::PathBuf> {
    let p = pal();
    let mut open = None;
    if m73() {
        // modem73: one line, FILE then the name, size and the button.
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            ui.label(m73_label("FILE"));
            ui.label(RichText::new(&f.name).color(p.accent));
            ui.label(RichText::new(crate::proto::file::human_size(f.size)).color(p.dim));
            if !f.path.is_empty() && ui.add(hair_btn("show in folder", p.purple)).clicked() {
                open = std::path::Path::new(&f.path)
                    .parent()
                    .map(std::path::Path::to_path_buf);
            }
        });
        return open;
    }
    egui::Frame::none()
        .fill(p.bg)
        .stroke(hairline(p.line))
        .rounding(look::look().control_radius().max(4.0) + 2.0)
        .inner_margin(egui::Margin::symmetric(10.0, 8.0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                let ext: String = f
                    .name
                    .rsplit_once('.')
                    .map(|(_, e)| e)
                    .unwrap_or("")
                    .chars()
                    .take(4)
                    .collect::<String>()
                    .to_uppercase();
                let (icon, _) =
                    ui.allocate_exact_size(egui::vec2(32.0, 32.0), egui::Sense::hover());
                ui.painter().rect_filled(icon, 4.0, p.accent);
                ui.painter().text(
                    icon.center(),
                    egui::Align2::CENTER_CENTER,
                    if ext.is_empty() {
                        "FILE".to_string()
                    } else {
                        ext
                    },
                    FontId::proportional(9.5),
                    p.on_accent,
                );
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.label(RichText::new(&f.name).color(look::strong()));
                    ui.label(
                        RichText::new(crate::proto::file::human_size(f.size))
                            .color(p.dim)
                            .size(11.5),
                    );
                });
                if !f.path.is_empty() && ui.add(hair_btn("Show in folder", p.accent)).clicked() {
                    open = std::path::Path::new(&f.path)
                        .parent()
                        .map(std::path::Path::to_path_buf);
                }
            });
        });
    open
}

/// The name of a hop in the opened mail's timeline. `report` is Resend's
/// final answer, which the chip already names.
fn hop_name<'a>(stage: &str, report: &'a str) -> &'a str {
    match stage {
        "locate" => "Finding a mail gateway",
        "air" => "On air",
        "keyed" => "Burst done, waiting for gateway",
        "gateway" => "At gateway",
        "sent" => "Accepted by Resend",
        "failed" => "Failed",
        "failed_try" => "Failed (earlier try)",
        "retry" => "Retried",
        "fetched" => "Fetched",
        "report" => report,
        _ => "",
    }
}

/// Local time with the zone, for the opened mail and hover text.
fn local_stamp(ts: i64) -> String {
    chrono::DateTime::from_timestamp(ts, 0)
        .map(|t| {
            t.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M:%S UTC%:z")
                .to_string()
        })
        .unwrap_or_default()
}

/// Short local time for the Email list: the time today, the weekday this
/// week, else the date.
fn local_short(ts: i64) -> String {
    short_when(ts, chrono::Local::now())
}

fn short_when(ts: i64, now: chrono::DateTime<chrono::Local>) -> String {
    let Some(t) = chrono::DateTime::from_timestamp(ts, 0) else {
        return String::new();
    };
    let t = t.with_timezone(&chrono::Local);
    let days = (now.date_naive() - t.date_naive()).num_days();
    if days == 0 {
        t.format("%H:%M").to_string()
    } else if (1..7).contains(&days) {
        t.format("%a").to_string()
    } else {
        t.format("%-d %b").to_string()
    }
}

/// "Today 06:50", or "Thu 20 Nov 13:52", for the opened mail.
fn local_day_time(ts: i64) -> String {
    let Some(t) = chrono::DateTime::from_timestamp(ts, 0) else {
        return String::new();
    };
    let t = t.with_timezone(&chrono::Local);
    if t.date_naive() == chrono::Local::now().date_naive() {
        t.format("Today %H:%M").to_string()
    } else {
        t.format("%a %-d %b %H:%M").to_string()
    }
}

/// Local hours and minutes, for the sent mail's journey.
fn local_clock(ts: i64) -> String {
    chrono::DateTime::from_timestamp(ts, 0)
        .map(|t| t.with_timezone(&chrono::Local).format("%H:%M").to_string())
        .unwrap_or_default()
}

/// "Accepted by Resend" -> "accepted by Resend".
fn lower_first(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_lowercase().chain(c).collect(),
        None => String::new(),
    }
}

/// The folder's name on the Back button.
fn folder_name(folder: &str) -> &'static str {
    match folder {
        "outbox" => "Outbox",
        "sent" => "Sent",
        _ => "Inbox",
    }
}

/// "Re: subject", without a second "Re:".
fn reply_subject(subject: &str) -> String {
    let s = subject.trim();
    if s.len() >= 3 && s[..3].eq_ignore_ascii_case("re:") {
        s.to_string()
    } else {
        format!("Re: {s}")
    }
}

/// What the Email screen shows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum MailPane {
    List,
    Read,
    Compose,
}

struct HardwareProbe {
    ports: Vec<crate::discover::LabeledPort>,
    audio_in: Vec<String>,
    audio_out: Vec<String>,
    rigctld: Vec<String>,
    digirig: Option<String>,
}

fn spawn_hardware_probe() -> Receiver<HardwareProbe> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let ports = crate::discover::serial_ports();
        let digirig = crate::discover::find_digirig(&ports);
        let audio_in = crate::discover::list_audio_inputs();
        let audio_out = crate::discover::list_audio_outputs();
        let rigctld = crate::discover::probe_rigctld_hosts();
        let _ = tx.send(HardwareProbe {
            ports,
            audio_in,
            audio_out,
            rigctld,
            digirig,
        });
    });
    rx
}

struct Form {
    callsign: String,
    grid: String,
    path: usize,
    radio: Option<usize>,
    cat_port: String,
    com_port: String,
    bt_name: String,
    bt_addr: String,
    serial: String,
    gps_port: String,
    web_page: bool,
    web_has_password: bool,
    rigctl: String,
    audio_input: String,
    audio_output: String,
    mail_gateway: String,
    mail_auto: bool,
    mode: Mode,
}

impl Default for Form {
    fn default() -> Self {
        Self {
            callsign: String::new(),
            grid: String::new(),
            path: 0,
            radio: None,
            cat_port: String::new(),
            com_port: String::new(),
            bt_name: String::new(),
            bt_addr: String::new(),
            serial: String::new(),
            gps_port: String::new(),
            web_page: false,
            web_has_password: false,
            rigctl: String::new(),
            audio_input: String::new(),
            audio_output: String::new(),
            mail_gateway: String::new(),
            mail_auto: true,
            mode: Mode::InternetRadio,
        }
    }
}

fn load_form() -> Form {
    if let Ok(cfg) = Config::load(&Config::active_path()) {
        let radio =
            crate::radios::from_config(&cfg).and_then(|r| RADIOS.iter().position(|x| x == r));
        let path = if cfg.mode == Mode::Internet {
            0
        } else if let Some(i) = radio {
            RADIOS[i].setup_path()
        } else if cfg.modem.is_bluetooth() {
            4
        } else if cfg.modem.is_bt_audio() {
            BT_AUDIO
        } else if cfg.modem.uses_tnc() {
            5
        } else {
            match cfg.modem.ptt.as_str() {
                "digirig" => 1,
                "vox" => 2,
                "rigctl" => 3,
                _ => 0,
            }
        };
        return Form {
            callsign: cfg.callsign,
            grid: cfg.grid,
            path,
            radio,
            cat_port: cfg.modem.hamlib_device,
            com_port: cfg.modem.com_port,
            bt_name: cfg.tnc.bt_name,
            bt_addr: cfg.tnc.bt_addr,
            serial: cfg.tnc.serial,
            gps_port: cfg.gps.port,
            web_page: cfg.web.run_with_app,
            web_has_password: !cfg.web.password_hash.trim().is_empty(),
            rigctl: cfg.modem.rigctl,
            audio_input: cfg.modem.audio_input,
            audio_output: cfg.modem.audio_output,
            mail_auto: cfg.mail.auto(),
            mail_gateway: cfg.mail.gateway,
            mode: cfg.mode,
        };
    }
    Form {
        rigctl: "127.0.0.1:4532".into(),
        ..Form::default()
    }
}

impl GuiApp {
    fn poll_hardware_probe(&mut self) {
        if self.hw.is_some() {
            return;
        }
        if self.hw_rx.is_none() {
            self.hw_rx = Some(spawn_hardware_probe());
        }
        let Some(rx) = self.hw_rx.as_ref() else {
            return;
        };
        let Ok(probe) = rx.try_recv() else {
            return;
        };
        if self.path == 1 && self.com_port.is_empty() {
            if let Some(d) = &probe.digirig {
                self.com_port = d.clone();
            }
        }
        if self.path == 3 && self.rigctl == "127.0.0.1:4532" {
            if let Some(h) = probe.rigctld.first() {
                self.rigctl = h.clone();
            }
        }
        self.hw = Some(probe);
        self.guess_radio_hardware();
        self.hw_rx = None;
    }
}

/// Setup's one-line explanation of the mail gateway (#274).
const MAIL_GATEWAY_HELP: &str =
    "Callsign of the internet-radio station that posts your email, for example your home Pi.";
const MAIL_GATEWAY_AUTO_HELP: &str =
    "Auto asks which gateways hear you and uses the best two-way link.";
const MAIL_GATEWAY_PIN_HELP: &str = "Mail and Check mail always go to this station.";

/// Setup path for a supported CAT radio ([`crate::radios::Radio::setup_path`]).
const SUPPORTED_CAT: usize = 6;
/// Setup path for modem73 over a radio's Bluetooth audio channel.
const BT_AUDIO: usize = 7;

impl GuiApp {
    /// Look and light or dark (2026-12 themes). Takes effect at once and is
    /// saved straight to wcr.toml: it does not need the station restarted.
    fn setup_appearance_ui(&mut self, ui: &mut egui::Ui) {
        let native = look::Look::native();
        let mut layout = self.layout;
        let mut appearance = self.appearance;
        if look::mac() {
            mac::appearance_rows(ui, self.look.label(), &mut layout, &mut appearance);
        } else {
            ui.horizontal(|ui| {
                ui.add_space(20.0);
                setup_key(ui, "Look");
                for (value, label) in [
                    (modem73::Layout::Native, self.look.label()),
                    (modem73::Layout::Modem73, "modem73"),
                ] {
                    ui.radio_value(&mut layout, value, label);
                }
            });
            if layout == modem73::Layout::Native {
                ui.horizontal(|ui| {
                    ui.add_space(20.0);
                    setup_key(ui, "Light or dark");
                    for value in [
                        look::Appearance::System,
                        look::Appearance::Light,
                        look::Appearance::Dark,
                    ] {
                        ui.radio_value(&mut appearance, value, value.label());
                    }
                });
            }
        }
        if layout != self.layout || appearance != self.appearance {
            self.layout = layout;
            self.appearance = appearance;
            if self.look != native && layout == modem73::Layout::Native {
                // A look forced in wcr.toml stays; Setup only offers this computer's.
                self.look = look::Look::parse(&self.look_saved());
            }
            self.apply_look(ui.ctx());
            if let Err(e) = self.save_appearance() {
                self.error = format!("could not save the look: {e}");
            }
        }
    }

    /// Setup's two columns: the Web page goes under the shorter one, so
    /// neither column is left with a tall gap. With a radio picked the
    /// radio settings fill the right, so it goes left; else right.
    fn web_page_goes_left(&self) -> bool {
        self.path != 0
    }

    /// Setup: "Web page", so phones and other computers can use this
    /// station in a browser. The page runs beside the station while it is
    /// on (`[web] run_with_app`), behind its own password.
    fn setup_web_page_ui(&mut self, ui: &mut egui::Ui) {
        // One row (Tobias 2026-12-05): the name, Open in browser and the
        // switch, no other words. The address is the button's job.
        let mut open = false;
        let mut apply = false;
        ui.horizontal(|ui| {
            ui.add_space(20.0);
            setup_key(ui, "Local web server");
            // macOS: the switch at the right of its box, as in System
            // Settings. Other looks have no box: the switch comes first.
            let modem73 = self.layout == modem73::Layout::Modem73;
            if !look::mac() {
                if modem73 {
                    let was = self.web_page;
                    ui.radio_value(&mut self.web_page, false, "Off");
                    ui.radio_value(&mut self.web_page, true, "On");
                    apply |= self.web_page != was;
                } else if toggle_switch(ui, self.web_page, pal().green).clicked() {
                    self.web_page = !self.web_page;
                    apply = true;
                }
                ui.add_space(4.0);
            }
            let running = self.web_page && self.web_child.is_some();
            let btn = egui::Button::new(
                RichText::new("Open in browser")
                    .color(look::value())
                    .monospace(),
            )
            .fill(btn_fill())
            .stroke(btn_stroke(pal().line));
            let resp = ui.add_enabled(running, btn);
            let resp = if self.web_page && !running {
                resp.on_disabled_hover_text("Starts with the station")
            } else {
                resp
            };
            open = resp.clicked();
            if look::mac() {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if toggle_switch(ui, self.web_page, pal().green).clicked() {
                        self.web_page = !self.web_page;
                        apply = true;
                    }
                });
            }
        });
        if open {
            if let Some(url) = web_page_addresses().first() {
                if let Err(e) = open::that(url) {
                    self.error = format!("Open in browser: {e}");
                }
            }
        }
        if apply {
            self.apply_web_page();
        }
        if !self.web_page {
            return;
        }
        ui.horizontal(|ui| {
            ui.add_space(20.0);
            setup_key(ui, "Password");
            let hint = if self.web_has_password {
                "type to change"
            } else {
                "8+ characters"
            };
            let field = ui.add(
                egui::TextEdit::singleline(&mut self.web_password)
                    .password(true)
                    .margin(field_margin(ui))
                    .desired_width(setup_text_w(ui, 0.0))
                    .hint_text(placeholder(hint)),
            );
            if field.lost_focus()
                && ui.input(|i| i.key_pressed(egui::Key::Enter))
                && !self.web_password.is_empty()
            {
                self.apply_web_page();
            }
        });
    }

    /// The Local web server switch and a new password (Return) act at once
    /// (Tobias 2026-12-07): only `[web]` is saved, the page starts or stops,
    /// and the station keeps running. On a first run there is no wcr.toml
    /// yet: Save and start writes it with the rest.
    fn apply_web_page(&mut self) {
        const ASK: &str = "Web page: type a password (8+ characters) and press Return.";
        let path = Config::active_path();
        if !path.is_file() {
            return;
        }
        let mut cfg = match Config::load(&path) {
            Ok(c) => c,
            Err(e) => {
                self.error = format!("Web page: {e}");
                return;
            }
        };
        if !self.web_password.is_empty() {
            match crate::web::hash_password(&self.web_password) {
                Ok(hash) => cfg.web.password_hash = hash,
                Err(e) => {
                    self.error = format!("Web page password: {e}");
                    return;
                }
            }
        }
        if self.web_page && cfg.web.password_hash.trim().is_empty() {
            // On waits for its password; nothing is saved yet.
            self.error = ASK.into();
            return;
        }
        cfg.web.run_with_app = self.web_page;
        if let Err(e) = cfg.save(&path) {
            self.error = format!("Web page: {e}");
            return;
        }
        if self.error.starts_with("Web page") {
            self.error.clear();
        }
        self.web_password.clear();
        self.web_has_password = !cfg.web.password_hash.trim().is_empty();
        // A new password: the page starts again with it.
        self.stop_web_page();
        self.sync_web_page();
    }

    /// `[ui] look` as wcr.toml has it now.
    fn look_saved(&self) -> String {
        Config::load(&Config::active_path())
            .map(|c| c.ui.look)
            .unwrap_or_default()
    }

    /// Writes `[ui] layout` and `[ui] appearance` to wcr.toml. On a first
    /// run there is no file yet: Save and start writes them with the rest.
    fn save_appearance(&self) -> Result<()> {
        let path = Config::active_path();
        if !path.is_file() {
            return Ok(());
        }
        let mut cfg = Config::load(&path)?;
        cfg.ui.layout = self.layout.key().into();
        cfg.ui.appearance = self.appearance.key().into();
        cfg.save(&path)
    }

    /// Pick a supported radio: set the path and fill what the probe can find.
    /// Setup: callsign, mail gateway, grid and GPS.
    fn setup_identity_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.add_space(20.0);
            setup_key(ui, "Callsign");
            let edit = egui::TextEdit::singleline(&mut self.callsign)
                .margin(field_margin(ui))
                .desired_width(setup_text_w(ui, 0.0))
                .hint_text(placeholder("M7TJF or ~NICK"));
            if ui.add(edit).changed() {
                self.callsign = self.callsign.to_ascii_uppercase();
            }
        });
        if !self.callsign.trim().starts_with('~') && self.setup_mode() == Mode::RadioPlus {
            self.setup_mail_gateway_ui(ui);
        }
        ui.horizontal(|ui| {
            ui.add_space(20.0);
            setup_key(ui, "Grid");
            ui.add(
                egui::TextEdit::singleline(&mut self.grid)
                    .margin(field_margin(ui))
                    .desired_width(setup_text_w(ui, SETUP_BTN_W + 8.0))
                    .hint_text(placeholder("IO81UF")),
            );
            let detect =
                egui::Button::new(RichText::new("Detect").color(look::value()).monospace())
                    .fill(btn_fill())
                    .stroke(btn_stroke(pal().line));
            let detect = if look::mac() {
                detect.min_size(egui::vec2(SETUP_BTN_W, 0.0))
            } else {
                detect
            };
            if ui.add(detect).clicked() {
                self.grid_note = "detecting from IP…".into();
                self.grid_overwrite = true;
                self.grid_rx = Some(spawn_grid_detect());
            }
        });
        if !self.grid_note.is_empty() {
            setup_note(ui, |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(&self.grid_note)
                            .color(pal().dim)
                            .font(FontId::monospace(11.0)),
                    )
                    .wrap(),
                );
            });
        }
        ui.horizontal(|ui| {
            ui.add_space(20.0);
            setup_key(ui, "GPS");
            if let Some(ports) = self.hw.as_ref().map(|h| h.ports.as_slice()) {
                port_combo_ui(ui, ports, &mut self.gps_port, "gps_port");
            }
            ui.add(
                egui::TextEdit::singleline(&mut self.gps_port)
                    .margin(field_margin(ui))
                    .desired_width(setup_text_w(ui, 0.0))
                    .hint_text(placeholder("empty = no GPS")),
            );
        });
        setup_note(ui, |ui| {
            ui.add(
                egui::Label::new(
                    RichText::new("On the move? A USB GPS keeps your grid and map pin current.")
                        .color(pal().dim)
                        .font(FontId::monospace(11.0)),
                )
                .wrap(),
            );
        });
    }

    /// The mode setup shows the mail gateway for: the running station's, or
    /// the saved one while it is stopped.
    fn setup_mode(&self) -> Mode {
        self.status
            .as_ref()
            .map(|s| s.mode)
            .unwrap_or(self.saved_mode)
    }

    /// Setup, Radio+ only (#274): Auto, or a typed gateway callsign. The
    /// typed callsign is kept while Auto is on.
    fn setup_mail_gateway_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.add_space(20.0);
            setup_key(ui, "Mail gateway");
            if ui.radio(self.mail_auto, "Auto").clicked() {
                self.mail_auto = true;
            }
            if ui.radio(!self.mail_auto, "Callsign").clicked() {
                self.mail_auto = false;
            }
            let edit = ui.add_enabled(
                !self.mail_auto,
                egui::TextEdit::singleline(&mut self.mail_gateway)
                    .margin(field_margin(ui))
                    .desired_width(if look::mac() {
                        setup_text_w(ui, 0.0)
                    } else {
                        110.0
                    })
                    .hint_text(placeholder("e.g. TF101")),
            );
            if edit.changed() {
                self.mail_gateway = self.mail_gateway.to_ascii_uppercase();
            }
        });
        for line in [
            MAIL_GATEWAY_HELP,
            if self.mail_auto {
                MAIL_GATEWAY_AUTO_HELP
            } else {
                MAIL_GATEWAY_PIN_HELP
            },
        ] {
            setup_note(ui, |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(line)
                            .color(pal().dim)
                            .font(FontId::monospace(11.0)),
                    )
                    .wrap(),
                );
            });
        }
        let now = self
            .status
            .as_ref()
            .map(|s| s.mail_gateway.clone())
            .unwrap_or_default();
        if !now.is_empty() {
            setup_note(ui, |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("Now: {now}"))
                            .color(look::value())
                            .font(FontId::monospace(11.0)),
                    )
                    .wrap(),
                );
            });
        }
    }

    /// `AUTO`, the typed callsign, or empty: what Radio+ mail goes to.
    fn mail_gateway_choice(&self) -> String {
        if self.mail_auto {
            "AUTO".into()
        } else {
            self.mail_gateway.trim().to_ascii_uppercase()
        }
    }

    /// A gateway callsign for the airtime estimate. Auto's pick is not known
    /// here, so a long callsign stands in.
    fn mail_gateway_for_airtime(&self) -> String {
        match self.mail_gateway_choice().as_str() {
            "AUTO" | "" => "MM0ABC".into(),
            g => g.to_string(),
        }
    }

    /// Setup: Operator mode, then the radio's make and model.
    fn setup_radio_list_ui(&mut self, ui: &mut egui::Ui) {
        // Operator mode (Internet only or Radio), then make and model, so
        // the page stays short however many radios the list grows to
        // (Tobias 2026-12-03).
        const INTERNET: &str = "Internet only";
        const RADIO: &str = "Radio";
        let maker = if let Some(i) = self.radio {
            Some(RADIOS[i].brand)
        } else if GENERIC_SETUPS.iter().any(|(id, _)| *id == self.path) {
            Some(OTHER_RADIO)
        } else {
            None
        };
        let width = if look::mac() {
            // macOS: the pickers fill their grouped box.
            ui.available_width() - setup_note_indent(ui)
        } else {
            (ui.available_width() - 140.0).clamp(160.0, 380.0)
        };
        let mode = if maker.is_some() { RADIO } else { INTERNET };
        let mut pick_mode = None;
        ui.horizontal(|ui| {
            ui.add_space(20.0);
            setup_key(ui, "Operator mode");
            egui::ComboBox::from_id_salt("setup_operator_mode")
                .icon(pick_icon)
                .selected_text(mode)
                .width(width)
                .show_ui(ui, |ui| {
                    for m in [INTERNET, RADIO] {
                        if ui.selectable_label(m == mode, m).clicked() && m != mode {
                            pick_mode = Some(m);
                        }
                    }
                });
        });
        match pick_mode {
            Some(INTERNET) => {
                self.path = 0;
                self.radio = None;
                return;
            }
            Some(_) => {
                self.choose_radio(0);
                return;
            }
            None => {}
        }
        let Some(maker) = maker else {
            return;
        };
        let mut pick_maker = None;
        ui.horizontal(|ui| {
            ui.add_space(20.0);
            setup_key(ui, "Make");
            egui::ComboBox::from_id_salt("setup_maker")
                .icon(pick_icon)
                .height(420.0)
                .selected_text(maker)
                .width(width)
                .show_ui(ui, |ui| {
                    let makers = crate::radios::brands()
                        .into_iter()
                        .chain(std::iter::once(OTHER_RADIO));
                    for m in makers {
                        if ui.selectable_label(m == maker, m).clicked() && m != maker {
                            pick_maker = Some(m);
                        }
                    }
                });
        });
        if let Some(m) = pick_maker {
            if m == OTHER_RADIO {
                self.radio = None;
                self.path = GENERIC_SETUPS[0].0;
            } else if let Some(i) = RADIOS.iter().position(|r| r.brand == m) {
                self.choose_radio(i);
            }
            return;
        }
        let model = match self.radio {
            Some(i) => RADIOS[i].name,
            None => GENERIC_SETUPS
                .iter()
                .find(|(id, _)| *id == self.path)
                .map_or("", |(_, label)| *label),
        };
        let mut pick_radio = None;
        let mut pick_path = None;
        ui.horizontal(|ui| {
            ui.add_space(20.0);
            setup_key(ui, "Model");
            egui::ComboBox::from_id_salt("setup_model")
                .icon(pick_icon)
                .height(420.0)
                .selected_text(model)
                .width(width)
                .show_ui(ui, |ui| {
                    if maker == OTHER_RADIO {
                        for (id, label) in GENERIC_SETUPS {
                            if ui.selectable_label(self.path == id, label).clicked() {
                                pick_path = Some(id);
                            }
                        }
                    } else {
                        for (i, r) in RADIOS.iter().enumerate() {
                            if r.brand == maker
                                && ui.selectable_label(self.radio == Some(i), r.name).clicked()
                            {
                                pick_radio = Some(i);
                            }
                        }
                    }
                });
        });
        if let Some(i) = pick_radio {
            self.choose_radio(i);
        }
        if let Some(id) = pick_path {
            self.radio = None;
            self.path = id;
        }
        if let Some(r) = self.radio.map(|i| &RADIOS[i]) {
            if !r.note.is_empty() {
                setup_note(ui, |ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(r.note)
                                .color(pal().dim)
                                .font(FontId::monospace(11.0)),
                        )
                        .wrap(),
                    );
                });
            }
        }
        ui.add_space(6.0);
    }

    /// Setup: what the chosen radio or setup needs (ports, Bluetooth, audio).
    fn setup_details_ui(&mut self, ui: &mut egui::Ui) {
        if let Some(r) = self.radio.map(|i| &RADIOS[i]) {
            setup_note(ui, |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("On the radio: {}", r.radio_side))
                            .color(pal().dim)
                            .font(FontId::monospace(11.0)),
                    )
                    .wrap(),
                );
            });
            if !r.cable.is_empty() {
                ui.horizontal(|ui| {
                    ui.add_space(setup_note_indent(ui));
                    ui.add(
                        egui::Label::new(
                            RichText::new("Cable:")
                                .color(pal().dim)
                                .font(FontId::monospace(11.0)),
                        )
                        .wrap(),
                    );
                    // "Name: https://…" opens in the browser.
                    match r.cable.split_once(": https://") {
                        Some((name, rest)) => {
                            ui.hyperlink_to(
                                RichText::new(name).font(FontId::monospace(11.0)),
                                format!("https://{rest}"),
                            );
                        }
                        None => {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(r.cable)
                                        .color(pal().dim)
                                        .font(FontId::monospace(11.0)),
                                )
                                .wrap(),
                            );
                        }
                    }
                });
            }
        }
        if self.path == SUPPORTED_CAT {
            ui.horizontal(|ui| {
                ui.add_space(20.0);
                setup_key(ui, "CAT");
                if let Some(ports) = self.hw.as_ref().map(|h| h.ports.as_slice()) {
                    port_combo_ui(ui, ports, &mut self.cat_port, "cat_port");
                }
                ui.add(
                    egui::TextEdit::singleline(&mut self.cat_port)
                        .margin(field_margin(ui))
                        .desired_width(setup_box_w(ui))
                        .hint_text(placeholder("COM5")),
                );
            });
        }
        if self.path == 1 {
            ui.horizontal(|ui| {
                ui.add_space(20.0);
                setup_key(ui, "Serial");
                if let Some(ports) = self.hw.as_ref().map(|h| h.ports.as_slice()) {
                    port_combo_ui(ui, ports, &mut self.com_port, "digirig_port");
                }
                ui.add(
                    egui::TextEdit::singleline(&mut self.com_port)
                        .margin(field_margin(ui))
                        .desired_width(setup_box_w(ui))
                        .hint_text(placeholder("COM5")),
                );
            });
        }
        if self.path == 3 {
            ui.horizontal(|ui| {
                ui.add_space(20.0);
                setup_key(ui, "CAT");
                if let Some(hw) = &self.hw {
                    if !hw.rigctld.is_empty() {
                        egui::ComboBox::from_id_salt("rigctl_pick")
                            .icon(pick_icon)
                            .selected_text(self.rigctl.as_str())
                            .width(SETUP_PICK_W)
                            .show_ui(ui, |ui| {
                                for h in &hw.rigctld {
                                    ui.selectable_value(&mut self.rigctl, h.clone(), h);
                                }
                            });
                    }
                }
                ui.add(
                    egui::TextEdit::singleline(&mut self.rigctl)
                        .margin(field_margin(ui))
                        .desired_width(setup_box_w(ui))
                        .hint_text(placeholder("127.0.0.1:4532")),
                );
            });
        }
        if matches!(self.path, 4 | BT_AUDIO) {
            self.bluetooth_setup_ui(ui);
        }
        if self.path == BT_AUDIO {
            setup_note(ui, |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(crate::setup::bt_audio_sound_note())
                            .color(pal().dim)
                            .font(FontId::monospace(11.0)),
                    )
                    .wrap(),
                );
            });
        }
        if self.path == 2 {
            setup_note(ui, |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(crate::setup::vox_radio_note().replace('\n', " "))
                            .color(pal().dim)
                            .font(FontId::monospace(11.0)),
                    )
                    .wrap(),
                );
            });
        }
        if self.path == 5 {
            ui.horizontal(|ui| {
                ui.add_space(20.0);
                setup_key(ui, "Port");
                if let Some(ports) = self.hw.as_ref().map(|h| h.ports.as_slice()) {
                    port_combo_ui(ui, ports, &mut self.serial_path, "tnc_port");
                }
                ui.add(
                    egui::TextEdit::singleline(&mut self.serial_path)
                        .margin(field_margin(ui))
                        .desired_width(setup_box_w(ui))
                        .hint_text(placeholder("COM7 or /dev/rfcomm0")),
                );
            });
            setup_note(ui, |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(
                            "Any KISS TNC: Mobilinkd, a Bluetooth COM port, or rfcomm bind on Linux.",
                        )
                        .color(pal().dim)
                        .font(FontId::monospace(11.0)),
                    )
                    .wrap(),
                );
            });
        }
        if matches!(self.path, 1 | 2 | 3 | SUPPORTED_CAT) {
            let (ins, outs) = self
                .hw
                .as_ref()
                .map(|h| (h.audio_in.as_slice(), h.audio_out.as_slice()))
                .unwrap_or((&[], &[]));
            audio_device_row(
                ui,
                "In",
                "decode (radio speaker)",
                &mut self.audio_input,
                ins,
                "audio_in",
            );
            audio_device_row(
                ui,
                "Out",
                "transmit (radio mic)",
                &mut self.audio_output,
                outs,
                "audio_out",
            );
        }
    }

    fn choose_radio(&mut self, i: usize) {
        let r = &RADIOS[i];
        self.radio = Some(i);
        self.path = r.setup_path();
        if let Some(bt_name) = r.bt_name() {
            if self.bt_name != bt_name {
                self.bt_name = bt_name.into();
                self.bt_found = None;
                self.bt_note.clear();
            }
        }
        self.guess_radio_hardware();
    }

    /// Fill the CAT port and sound cards from the radio's hints, if still empty.
    fn guess_radio_hardware(&mut self) {
        let (Some(i), Some(hw)) = (self.radio, &self.hw) else {
            return;
        };
        let r = &RADIOS[i];
        let port = match self.path {
            1 => &mut self.com_port,
            SUPPORTED_CAT => &mut self.cat_port,
            _ => return,
        };
        if port.is_empty() {
            if let Some(p) = r.pick_port(&hw.ports) {
                *port = p;
            }
        }
        if self.audio_input.is_empty() {
            if let Some(d) = r.pick_audio(&hw.audio_in) {
                self.audio_input = d;
            }
        }
        if self.audio_output.is_empty() {
            if let Some(d) = r.pick_audio(&hw.audio_out) {
                self.audio_output = d;
            }
        }
    }
}

fn port_combo_ui(
    ui: &mut egui::Ui,
    ports: &[crate::discover::LabeledPort],
    value: &mut String,
    id: &str,
) {
    if ports.is_empty() {
        return;
    }
    let current = if value.is_empty() {
        "select port…".to_string()
    } else {
        value.clone()
    };
    // Each port picker has a text box after it. On a Mac the two share
    // the row, so the box never runs past the edge of its group.
    let w = if look::mac() {
        let pad = ui.spacing().button_padding.x * 2.0;
        ((ui.available_width() - ui.spacing().item_spacing.x) / 2.0 - pad).min(SETUP_PICK_W)
    } else {
        SETUP_PICK_W
    };
    egui::ComboBox::from_id_salt(id)
        .icon(pick_icon)
        .selected_text(current)
        .width(w)
        .show_ui(ui, |ui| {
            for p in ports {
                ui.selectable_value(value, p.name.clone(), &p.label);
            }
        });
}

fn spawn_find_radio(wanted: String) -> Receiver<crate::tnc::FindOutcome> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(crate::tnc::bluetooth::find_radio(&wanted));
    });
    rx
}

impl GuiApp {
    fn start_find_radio(&mut self) {
        if self.bt_rx.is_some() {
            return;
        }
        self.bt_note =
            "looking for a paired radio, then scanning (put the radio in Pairing mode)…".into();
        self.bt_rx = Some(spawn_find_radio(self.bt_name.clone()));
    }

    fn poll_find_radio(&mut self) {
        let outcome = match &self.bt_rx {
            Some(rx) => match rx.try_recv() {
                Ok(v) => Some(v),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => Some(
                    crate::tnc::FindOutcome::Unsupported("scan thread died".into()),
                ),
            },
            None => return,
        };
        let Some(outcome) = outcome else {
            return;
        };
        self.bt_rx = None;
        use crate::tnc::FindOutcome;
        match outcome {
            FindOutcome::Ready(dev) => {
                self.bt_note = format!("{} is paired and ready", dev.label());
                self.bt_name = dev.short_name();
                self.bt_found = Some(dev);
            }
            FindOutcome::Paired(dev) => {
                self.bt_note = format!("paired with {}", dev.label());
                self.bt_name = dev.short_name();
                self.bt_found = Some(dev);
            }
            FindOutcome::PairFailed(dev, why) => {
                self.bt_note = format!(
                    "found {} but pairing failed ({why}). Pair it in Bluetooth settings (PIN 0000), then press Find radio again.",
                    dev.label()
                );
                self.bt_found = None;
            }
            FindOutcome::NotFound { paired_others } => {
                self.bt_found = None;
                self.bt_note = if paired_others.is_empty() {
                    if self.path == BT_AUDIO {
                        "no radio found. On the radio: Menu → Pairing, with KISS TNC off (Bluetooth audio needs it off). Then press Find radio."
                    } else {
                        "no radio found. On the radio: Menu → Pairing, and General Settings → KISS TNC → Enable. Then press Find radio."
                    }
                    .into()
                } else {
                    format!(
                        "no VR-N76 / UV-PRO / GA-5WB seen. Paired devices: {}. Put the radio in Pairing mode and try again.",
                        paired_others
                            .iter()
                            .map(|d| d.short_name())
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                };
            }
            FindOutcome::Unsupported(why) => {
                self.bt_found = None;
                self.bt_note = why;
            }
        }
    }

    fn bluetooth_setup_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.add_space(20.0);
            setup_key(ui, "Radio");
            ui.add(
                egui::TextEdit::singleline(&mut self.bt_name)
                    .margin(field_margin(ui))
                    .desired_width(120.0)
                    .hint_text(placeholder("VR-N76")),
            );
            let busy = self.bt_rx.is_some();
            let label = if busy { "Searching…" } else { "Find radio" };
            if ui
                .add_enabled(
                    !busy,
                    egui::Button::new(RichText::new(label).color(look::value()).monospace())
                        .fill(btn_fill())
                        .stroke(btn_stroke(pal().line)),
                )
                .clicked()
            {
                self.start_find_radio();
            }
            if cfg!(windows)
                && ui
                    .add(
                        egui::Button::new(
                            RichText::new("Bluetooth settings")
                                .color(pal().dim)
                                .monospace(),
                        )
                        .fill(btn_fill())
                        .stroke(btn_stroke(pal().line)),
                    )
                    .clicked()
            {
                let _ = open::that("ms-settings:bluetooth");
            }
        });
        if let Some(dev) = &self.bt_found {
            setup_note(ui, |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("● {}", dev.label()))
                            .color(pal().green)
                            .font(FontId::monospace(11.0)),
                    )
                    .wrap(),
                );
            });
        }
        if !self.bt_note.is_empty() {
            setup_note(ui, |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(&self.bt_note)
                            .color(pal().dim)
                            .font(FontId::monospace(11.0)),
                    )
                    .wrap(),
                );
            });
        }
        // A supported radio already shows its own "On the radio" line.
        if self.radio.is_some() {
            return;
        }
        setup_note(ui, |ui| {
            ui.add(
                egui::Label::new(
                    RichText::new(if self.path == BT_AUDIO {
                        "On the radio: squelch 0, KISS TNC and Digital Mode off. Close the HT phone app, because the radio takes one Bluetooth client at a time."
                    } else {
                        "On the radio: General Settings → KISS TNC → Enable, Digital Mode off. Close the HT phone app, because the radio takes one Bluetooth client at a time."
                    })
                    .color(pal().dim)
                    .font(FontId::monospace(11.0)),
                )
                .wrap(),
            );
        });
    }
}

fn spawn_node(log: Arc<Mutex<String>>, done: Arc<AtomicBool>) -> Result<Child> {
    let mut cmd = node_command();
    // Run the station on the file this GUI loaded (`wcr -c FILE gui`, #232).
    cmd.arg("-c")
        .arg(Config::active_path())
        .arg("node")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn().map_err(|e| Error::Msg(e.to_string()))?;
    if let Some(pipe) = child.stderr.take() {
        std::thread::spawn(move || {
            let mut reader = BufReader::new(pipe);
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        let mut g = log.lock().unwrap_or_else(|e| e.into_inner());
                        g.push_str(line.trim_end());
                        g.push('\n');
                        if g.len() > 4000 {
                            let drop_n = g.len() - 4000;
                            let cut = g
                                .char_indices()
                                .find(|(i, _)| *i >= drop_n)
                                .map(|(i, _)| i)
                                .unwrap_or(g.len());
                            g.drain(..cut);
                        }
                    }
                }
            }
            done.store(true, Ordering::SeqCst);
        });
    } else {
        done.store(true, Ordering::SeqCst);
    }
    Ok(child)
}

fn is_station_progress(text: &str) -> bool {
    text == "station starting…"
        || text == "station up"
        || text.starts_with("station is still starting")
        || text.starts_with("station stopped:")
}

fn station_exit_message(code: Option<i32>, stderr: &str) -> String {
    if let Some(line) = stderr
        .lines()
        .map(str::trim)
        .rev()
        .find(|l| l.starts_with("ERR") || l.contains("panicked at"))
    {
        let line = line.trim_start_matches("ERR").trim();
        return format!("station stopped: {line}");
    }
    match code {
        Some(c) => format!("station stopped (exit {c})"),
        None => "station stopped".into(),
    }
}

/// `wcr web --page-only` beside the station. Its stdin stays open for as
/// long as this app runs: when the app ends (even by a crash) the page sees
/// it close and stops, so it never holds the port on its own.
fn spawn_web_page() -> Result<Child> {
    let log_path = config::default_data_dir().join("web").join("page.log");
    if let Some(dir) = log_path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let log = std::fs::File::create(&log_path).map_err(|e| Error::Msg(e.to_string()))?;
    let log2 = log.try_clone().map_err(|e| Error::Msg(e.to_string()))?;
    let mut cmd = node_command();
    cmd.arg("-c")
        .arg(Config::active_path())
        .args(["web", "--page-only"])
        .stdin(Stdio::piped())
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(log2));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.spawn().map_err(|e| Error::Msg(e.to_string()))
}

/// Where phones open the web page: the trusted name first (no certificate
/// warning) once the station has one, then this computer's addresses.
fn web_page_addresses() -> Vec<String> {
    // Setup paints often: look again at most every few seconds.
    static LAST: Mutex<Option<(Instant, Vec<String>)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, found)) = last.as_ref() {
        if at.elapsed() < Duration::from_secs(5) {
            return found.clone();
        }
    }
    let found = web_page_addresses_now();
    *last = Some((Instant::now(), found.clone()));
    found
}

fn web_page_addresses_now() -> Vec<String> {
    let port = Config::load(&Config::active_path())
        .ok()
        .and_then(|c| c.web.bind.rsplit(':').next().map(str::to_string))
        .unwrap_or_else(|| "8443".into());
    let mut out = Vec::new();
    if let Some(name) = crate::web::named_cert::saved_name() {
        out.push(format!("https://{name}:{port}"));
    }
    if let Some(ip) = crate::web::named_cert::home_address() {
        out.push(format!("https://{ip}:{port}"));
    }
    out
}

fn node_command() -> Command {
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("wcr"));
    let stem = exe.file_stem().and_then(|s| s.to_str()).unwrap_or("wcr");
    if stem.eq_ignore_ascii_case("wcr-gui") {
        Command::new(exe.with_file_name(if cfg!(windows) { "wcr.exe" } else { "wcr" }))
    } else {
        Command::new(exe)
    }
}

/// A progress bar as wide as the window, solid fill, with the percent at
/// the end (QA #365: the block-character bar was short and dithered).
fn solid_bar(ui: &mut egui::Ui, fraction: f32, color: Color32) {
    let f = if fraction.is_finite() {
        fraction.clamp(0.0, 1.0)
    } else {
        0.0
    };
    ui.horizontal(|ui| {
        let pct = format!("{:>3}%", (f * 100.0).round() as u32);
        let label_w = 48.0;
        let w = (ui.available_width() - label_w).max(40.0);
        let (rect, _) = ui.allocate_exact_size(egui::vec2(w, 14.0), egui::Sense::hover());
        let p = ui.painter();
        p.rect_stroke(rect, 2.0, egui::Stroke::new(1.0_f32, color));
        let mut fill = rect.shrink(2.0);
        fill.set_width(fill.width() * f);
        if f > 0.0 {
            p.rect_filled(fill, 1.0, color);
        }
        ui.label(RichText::new(pct).color(color).monospace());
    });
}

const RESTARTING_NOTE: &str =
    "Setup saved. Restarting modem… the new settings apply once the radio is idle.";
const NOW_RUNNING: &str = "Setup saved. Now running ";

#[derive(Debug, PartialEq)]
enum RestartFollow {
    /// Still restarting (or not yet seen to start). `seen`: the restart
    /// has shown as under way.
    Wait {
        seen: bool,
    },
    Done(String),
    Failed(String),
}

/// Where a saved modem restart stands. Before the station shows it under
/// way, give it 15 s: the station may not have read the new setup yet.
fn restart_follow(s: &crate::status::StatusSnapshot, seen: bool, since: Duration) -> RestartFollow {
    if !s.modem_restart_failed.is_empty() {
        return RestartFollow::Failed(format!(
            "Modem restart failed ({}). Stop and start the station to apply.",
            s.modem_restart_failed
        ));
    }
    if s.preset_pending_note().is_some() {
        return RestartFollow::Wait { seen: true };
    }
    if seen || since > Duration::from_secs(15) {
        return RestartFollow::Done(format!("{NOW_RUNNING}{}.", s.preset_live()));
    }
    RestartFollow::Wait { seen }
}

/// Read a file for a mail and get it ready: a picture over `max` is shrunk,
/// any other file must fit. The error names the file, its size and `max`.
/// Cancel on a file line (QA #365 rc13): our own file, still going.
pub(crate) fn file_cancellable(line: &ChatLine, mine: bool) -> bool {
    mine && !line.msgid.is_empty()
        && !line.progress.is_empty()
        && !crate::chat_line::file_line_settled(line)
}

pub(crate) const FILE_CANCEL_HINT: &str =
    "Stop sending this file: nothing more goes on the air, and the line shows [no]";

/// A file dropped on the Email screen: attached, or refused with why.
#[derive(Debug, Clone)]
struct MailPick {
    path: std::path::PathBuf,
    name: String,
    /// The file as it goes (a picture shrunk); `None` when refused.
    file: Option<crate::mail::attach::Attachment>,
    /// Why it is not attached.
    refused: String,
    /// What was done to it ("photo.jpg shrunk from …").
    note: Option<String>,
}

impl MailPick {
    /// Read `path` and check it against `limit`, with `used` bytes of
    /// files attached already.
    fn read(path: &std::path::Path, limit: crate::mail::attach::Limit, used: usize) -> Self {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let size = std::fs::metadata(path)
            .map(|m| m.len() as usize)
            .unwrap_or(0);
        let mut pick = MailPick {
            path: path.to_path_buf(),
            name: crate::proto::file::clean_name(&name),
            file: None,
            refused: String::new(),
            note: None,
        };
        let read = if size > crate::proto::file::PICTURE_SOURCE_MAX {
            Err(limit.refusal(&pick.name, size, used))
        } else {
            std::fs::read(path)
                .map_err(|e| format!("could not read {name}: {e}"))
                .and_then(|data| limit.attach(&name, data, used))
        };
        match read {
            Ok((file, note)) => {
                pick.file = Some(file);
                pick.note = note;
            }
            Err(why) => pick.refused = why,
        }
        pick
    }
}

/// Bytes of the attached (not refused) files.
fn mail_picks_bytes(picks: &[MailPick]) -> usize {
    picks
        .iter()
        .filter_map(|p| p.file.as_ref())
        .map(|f| f.data.len())
        .sum()
}

/// The attachment lines on the Email screen: one per file, attached or
/// refused (orange, with why, until removed), or how to attach one. The
/// index of the file whose "remove" was pressed.
fn paint_attach_lines(
    ui: &mut egui::Ui,
    picks: &[MailPick],
    limit: crate::mail::attach::Limit,
) -> Option<usize> {
    let mut remove = None;
    for (n, pick) in picks.iter().enumerate() {
        ui.horizontal_wrapped(|ui| {
            match &pick.file {
                Some(f) => ui.label(
                    RichText::new(crate::mail::attach::summary(f))
                        .color(pal().fg)
                        .monospace(),
                ),
                None => ui.label(
                    RichText::new(format!("✗ Not attached: {}", pick.refused))
                        .color(pal().orange)
                        .monospace(),
                ),
            };
            if ui.add(hair_btn("remove", look::value())).clicked() {
                remove = Some(n);
            }
        });
    }
    let more = if picks.is_empty() {
        "Drag files onto this window to attach them"
    } else {
        "Drag more files on to add them"
    };
    ui.label(
        RichText::new(format!("{more}. {}", limit.line()))
            .color(pal().dim)
            .small()
            .monospace(),
    );
    remove
}

/// What the compose hint depends on, so it is worked out again only when
/// one of them changes.
fn hint_key(body: &str, mail: &crate::mail::AirtimeMail<'_>, mode: Mode, preset: Preset) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (body, mail.to, mail.subject, mail.gateway, mail.ack).hash(&mut h);
    (mode as u8, preset.as_str()).hash(&mut h);
    h.finish()
}

fn mail_http(method: &str, path: &str, body: Option<&str>) -> Option<serde_json::Value> {
    mail_http_wait(method, path, body, Duration::from_millis(800)).ok()
}

/// Copy-to waits on the hub, which may take up to its own 30 s timeout.
const COPY_WAIT: Duration = Duration::from_secs(40);

fn spawn_copy_call(confirm: bool, body: String) -> Receiver<CopyReply> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let path = if confirm {
            "/mail/copy/confirm"
        } else {
            "/mail/copy"
        };
        let reply = mail_http_wait("POST", path, Some(&body), COPY_WAIT);
        let _ = tx.send(if confirm {
            CopyReply::Confirmed(reply)
        } else {
            CopyReply::Saved(reply)
        });
    });
    rx
}

fn copy_state_line(state: &str, address: &str) -> String {
    match state {
        "on" => format!("on, {address}"),
        "code sent" => format!("code sent to {address}, waiting for it"),
        "hub not confirmed" => format!("hub not confirmed for {address}; press confirm again"),
        "" => String::new(),
        other => other.to_string(),
    }
}

/// `Err("")` means no answer in time. `Err(text)` is the station's refusal.
fn mail_http_wait(
    method: &str,
    path: &str,
    body: Option<&str>,
    wait: Duration,
) -> std::result::Result<serde_json::Value, String> {
    let none = |_| String::new();
    let addr = station_addrs().0.parse().map_err(|_| String::new())?;
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(400)).map_err(none)?;
    let _ = stream.set_read_timeout(Some(wait));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(400)));
    let payload = body.unwrap_or("");
    let req = if method == "GET" {
        format!("GET {path} HTTP/1.0\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
    } else {
        format!(
            "{method} {path} HTTP/1.0\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
            payload.len()
        )
    };
    stream.write_all(req.as_bytes()).map_err(none)?;
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    let mut status_ok = false;
    loop {
        line.clear();
        if reader.read_line(&mut line).map_err(none)? == 0 {
            break;
        }
        if line.starts_with("HTTP/") {
            status_ok = line.contains(" 200 ");
        }
        if line == "\r\n" || line == "\n" {
            break;
        }
    }
    let mut raw = String::new();
    reader.read_to_string(&mut raw).map_err(none)?;
    if !status_ok {
        return Err(raw.trim().to_string());
    }
    serde_json::from_str(raw.trim()).map_err(|_| String::new())
}

/// The attached station's status and IRC addresses, from the active config
/// (`-c`), so a station on other ports is still found (QA #237). Read again
/// every few seconds, since setup can change them.
fn station_addrs() -> (String, String) {
    use std::sync::Mutex;
    static CACHE: Mutex<Option<(Instant, String, String)>> = Mutex::new(None);
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, status, irc)) = cache.as_ref() {
        if at.elapsed() < Duration::from_secs(3) {
            return (status.clone(), irc.clone());
        }
    }
    let cfg = Config::load(&Config::active_path()).unwrap_or_default();
    let status = crate::config::loopback_addr(&cfg.status.bind);
    let irc = crate::config::loopback_addr(&cfg.irc.bind);
    *cache = Some((Instant::now(), status.clone(), irc.clone()));
    (status, irc)
}

fn fetch_status() -> Option<StatusSnapshot> {
    let mut stream =
        TcpStream::connect_timeout(&station_addrs().0.parse().ok()?, Duration::from_millis(250))
            .ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(250)));
    stream
        .write_all(b"GET /status HTTP/1.0\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
        .ok()?;
    let mut body = String::new();
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line).ok()? == 0 {
            break;
        }
        if line == "\r\n" || line == "\n" {
            break;
        }
    }
    reader.read_to_string(&mut body).ok()?;
    serde_json::from_str(body.trim()).ok()
}

fn irc_session(
    nick: String,
    channels: Vec<String>,
    outgoing: Receiver<String>,
    events: Sender<IrcEvent>,
) {
    let mut last_try = Instant::now() - Duration::from_secs(5);
    loop {
        if last_try.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(400));
        }
        last_try = Instant::now();
        let addr = station_addrs().1;
        let Ok(mut stream) = TcpStream::connect_timeout(
            &addr
                .parse()
                .unwrap_or_else(|_| "127.0.0.1:6667".parse().unwrap()),
            Duration::from_secs(2),
        ) else {
            let _ = events.send(IrcEvent::Status("waiting for local node…".into()));
            continue;
        };
        let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
        let _ = stream.set_nodelay(true);
        let mut joins = String::new();
        let mut seen = Vec::new();
        for ch in &channels {
            let ch = crate::slash::normalize_channel(ch);
            if ch.len() < 2 || seen.iter().any(|c: &String| c.eq_ignore_ascii_case(&ch)) {
                continue;
            }
            seen.push(ch.clone());
            joins.push_str(&format!("JOIN {ch}\r\n"));
        }
        if joins.is_empty() {
            joins.push_str("JOIN #bulletin\r\n");
        }
        let hello = format!(
            "CAP LS\r\nNICK {nick}\r\nUSER {nick} 0 * :WeeChat Radio\r\nCAP REQ :message-tags server-time msgid\r\nCAP END\r\n{joins}"
        );
        if stream.write_all(hello.as_bytes()).is_err() {
            continue;
        }
        let _ = events.send(IrcEvent::Status(format!("connected as {nick}")));
        let mut reader = match stream.try_clone() {
            Ok(clone) => BufReader::new(clone),
            Err(_) => {
                let _ = events.send(IrcEvent::Status(
                    "local IRC stream clone failed, retrying".into(),
                ));
                continue;
            }
        };
        loop {
            while let Ok(msg) = outgoing.try_recv() {
                let line = if irc_command(&msg) {
                    format!("{}\r\n", msg.trim_end())
                } else {
                    format!("PRIVMSG #bulletin :{msg}\r\n")
                };
                if stream.write_all(line.as_bytes()).is_err() {
                    break;
                }
            }
            let mut buf = String::new();
            match reader.read_line(&mut buf) {
                Ok(0) => break,
                Ok(_) => {
                    let line = buf.trim_end().to_string();
                    if line.starts_with("PING ") {
                        let pong = format!("PONG {}\r\n", line.trim_start_matches("PING ").trim());
                        let _ = stream.write_all(pong.as_bytes());
                        continue;
                    }
                    if line.contains(" CAP ") {
                        continue;
                    }
                    if let Some((msgid, bar)) = crate::chat_line::parse_file_progress(&line) {
                        let _ = events.send(IrcEvent::FileProgress { msgid, bar });
                    } else if let Some((msgid, state, tries)) = parse_delivery(&line) {
                        let _ = events.send(IrcEvent::Delivery {
                            msgid,
                            state,
                            tries,
                            via: crate::chat_line::delivery_via(&line),
                            parts: crate::chat_line::delivery_parts(&line),
                        });
                    } else if let Some((from, ch)) = parse_invite(&line) {
                        let _ = events.send(IrcEvent::Invited { from, channel: ch });
                    } else if let Some((nick, ch)) = parse_part(&line) {
                        let _ = events.send(IrcEvent::Parted { nick, channel: ch });
                    } else if let Some(ch) = parse_join(&line) {
                        let _ = events.send(IrcEvent::Joined(ch));
                    } else if let Some(mut chat) = parse_privmsg(&line) {
                        // A direct line belongs to the other station's chat,
                        // not to a "#callsign" channel nobody joined.
                        if let Some(peer) = crate::chat_line::dm_peer(&line, &chat.nick, &nick) {
                            chat.channel = peer;
                        }
                        // Include our own lines so channel history replay is complete
                        // (live sends are added locally; the node does not echo without CAP).
                        let _ = events.send(IrcEvent::Line(chat));
                    } else if let Some((peer, text)) = crate::chat_line::parse_peer_notice(&line) {
                        let _ = events.send(IrcEvent::PeerNote { peer, text });
                    } else if let Some(notice) = parse_notice(&line) {
                        let _ = events.send(IrcEvent::Status(notice));
                    }
                }
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut => {}
                Err(_) => break,
            }
        }
        let _ = events.send(IrcEvent::Status("disconnected, retrying".into()));
    }
}

const SNR_HINT: &str =
    "Signal-to-noise ratio this station decoded the line at, from the last radio hop. /snr off hides it.";

/// The marks after a chat line, in the order a line moves through them.
const MARK_KEY: &[(&str, &str)] = &[
    ("[..]", "waiting to go out"),
    ("[tx]", "sent, no receipt yet"),
    ("[x2]", "how many times it was keyed"),
    (
        "[rl]",
        "heard again on the radio (a relay or an echo), not a receipt",
    ),
    ("[gw]", "a gateway put it on the hub"),
    ("[ok]", "delivered, they sent a receipt"),
    ("[all]", "every member of the closed room got it"),
    ("[no]", "refused, or no receipt after the last try"),
    ("[rf]", "reached you by radio"),
    ("[net]", "reached you over the internet"),
    ("[lan]", "reached you on the local network"),
    (
        "-4 dB",
        "signal-to-noise of a radio line (/snr off hides it)",
    ),
];

/// Colours of the "Open a private chat?" box, per layout (#403).
pub(crate) struct AskLook {
    pub(crate) bg: Color32,
    pub(crate) fg: Color32,
    pub(crate) dim: Color32,
    pub(crate) go: Color32,
    pub(crate) size: f32,
}

/// The progress of a long message received or sent as pieces (#365):
/// amber while it is coming or going out, green when done, red when a
/// piece is missing. Since rc4 it sits on the line's own marks row, next to
/// `[tx]` / `[ok]` / `[rf]`, not on a line of its own. Shared by both
/// layouts; `tones` is amber, green, red.
pub(crate) fn group_footer_label(
    ui: &mut egui::Ui,
    line: &ChatLine,
    tones: [Color32; 3],
    font: FontId,
) {
    use crate::chat_line::FooterTone;
    let Some((badge, footer, tone)) =
        crate::chat_line::group_footer(line, crate::chat_parts::unix_now())
    else {
        return;
    };
    let colour = match tone {
        FooterTone::InProgress => tones[0],
        FooterTone::Done => tones[1],
        FooterTone::Missing => tones[2],
    };
    if line.sending.is_some() {
        // Our own long message (#403): one block per piece, yellow on the
        // air, green when that piece's receipt is back, red when it failed,
        // then "k of n parts confirmed".
        let mut job = egui::text::LayoutJob::default();
        for b in crate::chat_line::part_blocks(line) {
            let (glyph, c) = part_block_look(b, tones);
            job.append(glyph, 0.0, egui::TextFormat::simple(font.clone(), c));
        }
        // Beside the marks only the count; which part failed is on hover
        // (the red block shows it too), so the message keeps its width.
        job.append(
            &drawable(ui, &format!(" {}", sending_short(&footer))),
            0.0,
            egui::TextFormat::simple(font, colour),
        );
        ui.label(job).on_hover_text(format!(
            "{footer}\none long message sent as {} pieces, one block each:\n\
             yellow on the air, green when that piece's receipt is back,\n\
             red when it failed after every retry, hollow not sent yet",
            badge.split('/').nth(1).unwrap_or("?")
        ));
        return;
    }
    // Short form beside the marks, full words on hover (Tobias's pick C
    // for rc5).
    let short = drawable(ui, &group_short(line, tone));
    ui.label(RichText::new(short).color(colour).font(font))
        .on_hover_text(format!(
            "{}\none long message sent as {} pieces; {badge}",
            footer.trim(),
            badge.split('/').nth(1).unwrap_or("?")
        ));
    if tone == FooterTone::InProgress {
        // Repaint so "incomplete" shows when its time comes.
        ui.ctx().request_repaint_after(Duration::from_secs(5));
    }
}

/// The footer of our long message up to its first ` · `: `2 of 3 parts
/// confirmed`, without the failed parts' numbers.
fn sending_short(footer: &str) -> &str {
    footer.split(" · ").next().unwrap_or(footer)
}

/// A piece's block and its colour (#403); `tones` is amber, green, red.
fn part_block_look(b: crate::chat_line::PartBlock, tones: [Color32; 3]) -> (&'static str, Color32) {
    use crate::chat_line::PartBlock;
    match b {
        PartBlock::Queued => ("□", tones[0]),
        PartBlock::Sending => ("■", tones[0]),
        PartBlock::Confirmed => ("■", tones[1]),
        PartBlock::Failed => ("■", tones[2]),
    }
}

/// How wide [`group_footer_label`] draws for `line`, with its gap; 0 for an
/// ordinary line.
pub(crate) fn group_footer_width(ui: &egui::Ui, line: &ChatLine, font: &FontId) -> f32 {
    let Some((_, footer, tone)) =
        crate::chat_line::group_footer(line, crate::chat_parts::unix_now())
    else {
        return 0.0;
    };
    let w = ui.fonts(|f| f.glyph_width(font, 'M'));
    let chars = match &line.sending {
        Some(s) => s.total + 1 + sending_short(&footer).chars().count(),
        None => group_short(line, tone).chars().count(),
    };
    (chars as f32 + 1.0) * w + ui.spacing().item_spacing.x
}

/// The short progress beside a long message we received: `⋯ 2/3` arriving,
/// `3/3` complete (no tick, Tobias: the marks already say it), `⚠ 2/3` when
/// a piece is missing. Our own long messages show blocks instead (#403).
pub(crate) fn group_short(line: &ChatLine, tone: crate::chat_line::FooterTone) -> String {
    use crate::chat_line::FooterTone;
    let Some(p) = &line.parts else {
        return String::new();
    };
    let (k, n) = (p.received(), p.total());
    match tone {
        FooterTone::InProgress => format!("⋯ {k}/{n}"),
        FooterTone::Done => format!("{n}/{n}"),
        FooterTone::Missing => format!("⚠ {k}/{n}"),
    }
}

/// Selects characters `a..b` of the chat box and puts the keyboard there,
/// so the next key types over them (`a == b` just moves the cursor).
fn select_in_chat_input(ctx: &egui::Context, a: usize, b: usize) {
    let id = egui::Id::new("chat_input");
    let mut st = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
    st.cursor.set_char_range(Some(egui::text::CCursorRange::two(
        egui::text::CCursor::new(a),
        egui::text::CCursor::new(b),
    )));
    st.store(ctx, id);
    ctx.memory_mut(|m| m.request_focus(id));
}

/// Rows the chat input grows to before it scrolls inside (#365 rc4: "about
/// 4 to 6 lines").
const INPUT_MAX_ROWS: usize = 5;

/// The chat input box (#365 rc4): one line that grows with the text up to
/// [`INPUT_MAX_ROWS`], then scrolls inside, so a long paste can be read
/// before it goes. Enter sends (the app takes plain Enter before this box
/// sees it); Shift+Enter starts a new line, which goes as a space. Emoji
/// typed or pasted show as `:names:` like the chat log, and go back to
/// real emoji when sent.
pub(crate) fn chat_input(
    ui: &mut egui::Ui,
    draft: &mut String,
    width: f32,
    hint: impl Into<egui::WidgetText>,
    font: FontId,
    frame: bool,
) -> egui::Response {
    let id = egui::Id::new("chat_input");
    let row_h = ui.fonts(|f| f.row_height(&font));
    let margin = input_margin(ui, &font);
    let max_h = row_h * INPUT_MAX_ROWS as f32 + 2.0 * margin.top + 2.0;
    let tall = chat_input_rows(ui, draft, width, &font) > INPUT_MAX_ROWS;
    let edit = egui::TextEdit::multiline(draft)
        .id(id)
        .desired_rows(1)
        // egui's width is inside the margin: keep the whole box at `width`,
        // as chat_input_rows wraps it, so it never pushes the row wider.
        .desired_width((width - margin.sum().x).max(40.0))
        .return_key(egui::KeyboardShortcut::new(
            egui::Modifiers::SHIFT,
            egui::Key::Enter,
        ))
        .hint_text(hint)
        .margin(margin)
        .frame(frame)
        .font(font);
    // Past INPUT_MAX_ROWS the box stops growing and scrolls inside.
    let resp = if tall {
        egui::ScrollArea::vertical()
            .id_salt("chat_input_scroll")
            .max_height(max_h)
            .min_scrolled_height(max_h)
            .stick_to_bottom(true)
            .show(ui, |ui| ui.add(edit))
            .inner
    } else {
        ui.add(edit)
    };
    if draft.trim_start().starts_with('/') {
        // Tab picks a command from the list, so it must not also move the
        // keyboard to the next control (egui's Tab is checked first).
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                id,
                egui::EventFilter {
                    tab: true,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: false,
                },
            )
        });
    }
    if resp.changed() && !draft.is_ascii() {
        match egui::TextEdit::load_state(ui.ctx(), id) {
            Some(mut st) => {
                let at = st
                    .cursor
                    .char_range()
                    .map(|r| r.primary.index)
                    .unwrap_or_else(|| draft.chars().count());
                let at = emoji_names::names_in_draft(draft, at);
                st.cursor.set_char_range(Some(egui::text::CCursorRange::one(
                    egui::text::CCursor::new(at),
                )));
                st.store(ui.ctx(), id);
            }
            None => *draft = emoji_names::to_names(draft),
        }
    }
    resp
}

/// The height [`chat_input`] takes for `draft` at `width`: one row, growing
/// with the text to [`INPUT_MAX_ROWS`].
pub(crate) fn chat_input_height(ui: &egui::Ui, draft: &str, width: f32, font: &FontId) -> f32 {
    let rows = chat_input_rows(ui, draft, width, font).min(INPUT_MAX_ROWS);
    rows as f32 * ui.fonts(|f| f.row_height(font)) + 2.0 * input_margin(ui, font).top + 4.0
}

/// Room inside the chat box: in the native looks one line is as tall as
/// the Send button beside it (28 pt); modem73 keeps its tight box.
fn input_margin(ui: &egui::Ui, font: &FontId) -> egui::Margin {
    if look::look() == look::Look::Classic {
        return INPUT_MARGIN;
    }
    let row = ui.fonts(|f| f.row_height(font));
    egui::Margin::symmetric(6.0, ((28.0 - row) / 2.0).max(2.0))
}

/// Wrapped rows of `draft` in the chat input at `width`.
fn chat_input_rows(ui: &egui::Ui, draft: &str, width: f32, font: &FontId) -> usize {
    let wrap = (width - 2.0 * input_margin(ui, font).left).max(40.0);
    ui.fonts(|f| {
        f.layout(draft.to_string(), font.clone(), Color32::WHITE, wrap)
            .rows
            .len()
            .max(1)
    })
}

/// Chat text as the desktop app shows it: emoji as `:names:` (#365 rc4,
/// Tobias: always the named form here; on air and in the database they stay
/// emoji), then anything else the font cannot draw made readable.
pub(crate) fn shown_text(ui: &egui::Ui, text: &str) -> String {
    drawable(ui, &emoji_names::to_names(text))
}

/// `⋯` before a long message still arriving, `⚠` before one missing a
/// piece (the agreed #365 mockup). None when nothing is pending.
pub(crate) fn group_mark(line: &ChatLine) -> Option<(&'static str, crate::chat_line::FooterTone)> {
    use crate::chat_line::FooterTone;
    let (_, _, tone) = crate::chat_line::group_footer(line, crate::chat_parts::unix_now())?;
    line.parts.as_ref()?;
    match tone {
        FooterTone::InProgress => Some(("⋯", tone)),
        FooterTone::Missing => Some(("⚠", tone)),
        FooterTone::Done => None,
    }
}

/// Chat text the app's fonts can draw (#365). Emoji modifiers the font
/// lacks (skin tones, variation selectors, joiners) are left out so the base
/// emoji shows; any other character it cannot draw becomes a readable `[?]`
/// instead of an empty box.
pub(crate) fn drawable(ui: &egui::Ui, text: &str) -> String {
    let font = FontId::monospace(14.0);
    ui.fonts(|f| {
        if text.is_ascii() || f.has_glyphs(&font, text) {
            return text.to_string();
        }
        let mut out = String::with_capacity(text.len());
        for c in text.chars() {
            if c.is_ascii() || f.has_glyph(&font, c) {
                out.push(c);
            } else if c == '✓' {
                // The font has the heavy tick but not the light one.
                out.push('✔');
            } else if matches!(c as u32, 0x200D | 0xFE00..=0xFE0F | 0x1F3FB..=0x1F3FF | 0xE0020..=0xE007F) {
                // Modifier or joiner: the emoji before it still shows.
            } else {
                out.push_str("[?]");
            }
        }
        out
    })
}

/// Hover text for a line's delivery marks, e.g. `[rl] [ok]`.
fn tick_hint(ticks: &str) -> String {
    MARK_KEY
        .iter()
        .filter(|(mark, _)| ticks.contains(mark))
        .map(|(mark, meaning)| format!("{mark} {meaning}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Mail tab notice after Check mail finds headers waiting at the gateway.
/// How many direct chats the "direct" list keeps.
const MAX_DIRECT: usize = 30;

/// A chat line cut to fit a notification.
fn notify_body(text: &str) -> String {
    if text.chars().count() > 120 {
        format!("{}…", text.chars().take(120).collect::<String>())
    } else {
        text.to_string()
    }
}

fn waiting_notice(n: usize) -> String {
    let what = if n == 1 {
        "1 mail".to_string()
    } else {
        format!("{n} mails")
    };
    format!("{what} {WAITING_TAIL}")
}

const WAITING_TAIL: &str = "waiting at the gateway. Click a line to Get it.";

fn is_waiting_notice(toast: &str) -> bool {
    toast.ends_with(WAITING_TAIL)
}

/// HUB row text and colour. Radio and radio-plus never open the hub, so
/// they show a neutral OFF instead of an orange DOWN.
fn hub_row(mode: Mode, hub_ok: bool) -> (&'static str, Color32) {
    if !mode.uses_internet() {
        ("OFF", pal().dim)
    } else if hub_ok {
        ("UP", pal().green)
    } else {
        ("DOWN", pal().orange)
    }
}

fn channel_security(
    channel: &str,
    mode: Option<Mode>,
    preset: &str,
    hub_ok: bool,
) -> (String, String) {
    let access = if crate::slash::is_bulletin(channel) {
        "PUBLIC".to_string()
    } else if crate::chat_line::is_direct(channel) {
        format!("DIRECT · {channel} only")
    } else {
        "CLOSED · invite only".to_string()
    };
    let signed = mode.map(|m| m.uses_internet()).unwrap_or(false);
    let unsigned_hf = matches!(preset, "hf-poor" | "hf-weak" | "hf-deep");
    let mut bits = Vec::new();
    bits.push(if signed {
        "identity SIGNED"
    } else {
        "identity UNSIGNED"
    });
    bits.push(if hub_ok { "hub TLS" } else { "hub OFF" });
    bits.push(if unsigned_hf {
        "RF unencrypted (unsigned HF)"
    } else {
        "RF unencrypted"
    });
    (access, bits.join(" · "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat_line::*;

    #[test]
    fn a_mail_line_in_the_list_is_its_first_words_on_one_line() {
        assert_eq!(
            mail_snippet("Got it.\n\nSHA-256  abc,\n32 KB."),
            "Got it. SHA-256 abc, 32 KB."
        );
        assert_eq!(mail_snippet(&"x ".repeat(200)).chars().count(), 160);
        assert_eq!(mail_snippet(""), "");
    }

    #[test]
    fn the_header_bar_names_what_the_station_is_doing() {
        let mut s = StatusSnapshot::default();
        assert_eq!(station_state(&s), "Idle");
        s.channel = "rx".into();
        assert_eq!(station_state(&s), "Receiving");
        s.deferred = true;
        assert_eq!(station_state(&s), "Waiting");
        s.ptt_on = true;
        assert_eq!(station_state(&s), "Sending");
    }

    #[test]
    fn a_direct_line_lands_in_the_other_stations_chat() {
        let me = "M7TJF";
        let raw = "@msgid=a1 :G4ABC PRIVMSG M7TJF :hello";
        let line = parse_privmsg(raw).unwrap();
        assert_eq!(
            crate::chat_line::dm_peer(raw, &line.nick, me).as_deref(),
            Some("G4ABC")
        );
        let sent = ":M7TJF PRIVMSG G4ABC :hi back";
        assert_eq!(
            crate::chat_line::dm_peer(sent, "M7TJF", me).as_deref(),
            Some("G4ABC")
        );
        assert_eq!(
            crate::chat_line::dm_peer(":G4ABC PRIVMSG #net :all", "G4ABC", me),
            None
        );
        assert!(crate::chat_line::is_direct("G4ABC"));
        assert!(!crate::chat_line::is_direct("#bulletin"));
    }

    /// Every piece of text painted in one frame of `paint`.
    fn painted_text(paint: impl FnMut(&mut egui::Ui)) -> String {
        let ctx = egui::Context::default();
        let mut paint = paint;
        let out = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| paint(ui));
        });
        let mut text = String::new();
        for clipped in &out.shapes {
            if let egui::Shape::Text(t) = &clipped.shape {
                text.push_str(t.galley.text());
                text.push('\n');
            }
        }
        text
    }

    /// QA #365: a refused file shows on its own line in the Email screen,
    /// with why, and files keep adding up (rc13: the second replaced the
    /// first). On vhf-fast the same file is attached.
    #[test]
    fn dropped_mail_files_add_up_and_a_refused_one_says_why() {
        use crate::mail::attach::Limit;
        let dir = tempfile::tempdir().unwrap();
        let big = dir.path().join("qa-32k.bin");
        std::fs::write(&big, vec![b'1'; 32 * 1024]).unwrap();
        let small = dir.path().join("notes.txt");
        std::fs::write(&small, b"hello").unwrap();
        let slow = Limit::NoFiles(Preset::VhfFm);
        let picks = vec![MailPick::read(&big, slow, 0)];
        assert!(picks[0].file.is_none());
        let shown = painted_text(|ui| {
            paint_attach_lines(ui, &picks, slow);
        });
        assert!(
            shown.contains("✗ Not attached: qa-32k.bin can't go on vhf-fm"),
            "{shown}"
        );
        assert!(shown.contains("remove"), "{shown}");
        let mut picks = vec![MailPick::read(&big, Limit::Fast, 0)];
        picks.push(MailPick::read(
            &small,
            Limit::Fast,
            mail_picks_bytes(&picks),
        ));
        assert_eq!(mail_picks_bytes(&picks), 32 * 1024 + 5);
        let shown = painted_text(|ui| {
            paint_attach_lines(ui, &picks, Limit::Fast);
        });
        assert!(shown.contains("📎 qa-32k.bin (32.0 KB)"), "{shown}");
        assert!(shown.contains("📎 notes.txt (5 B)"), "{shown}");
    }

    /// QA #365: "Restarting modem…" gives way to "now running" or the failure.
    #[test]
    fn the_restart_note_follows_the_station() {
        let mut s = crate::status::StatusSnapshot {
            preset: "vhf-fast".into(),
            preset_running: "vhf-fm".into(),
            ..Default::default()
        };
        let quick = Duration::from_secs(1);
        assert_eq!(
            restart_follow(&s, false, quick),
            RestartFollow::Wait { seen: true }
        );
        s.preset_running = "vhf-fast".into();
        assert_eq!(
            restart_follow(&s, true, quick),
            RestartFollow::Done("Setup saved. Now running vhf-fast.".into())
        );
        // Not yet seen under way: wait, unless it has been a while.
        assert_eq!(
            restart_follow(&s, false, quick),
            RestartFollow::Wait { seen: false }
        );
        assert!(matches!(
            restart_follow(&s, false, Duration::from_secs(20)),
            RestartFollow::Done(_)
        ));
        s.modem_restart_failed = "port in use".into();
        assert!(
            matches!(restart_follow(&s, true, quick), RestartFollow::Failed(t) if t.contains("port in use"))
        );
    }

    #[test]
    fn a_reply_subject_gets_one_re() {
        assert_eq!(reply_subject("Field day"), "Re: Field day");
        assert_eq!(reply_subject("Re: Field day"), "Re: Field day");
        assert_eq!(reply_subject("RE: Field day"), "RE: Field day");
        assert_eq!(lower_first("Accepted by Resend"), "accepted by Resend");
    }

    #[test]
    fn the_mail_list_says_the_time_today_the_day_this_week_else_the_date() {
        use chrono::TimeZone;
        let now = chrono::Local
            .with_ymd_and_hms(2026, 11, 21, 12, 0, 0)
            .unwrap();
        let at = |d, h| {
            chrono::Local
                .with_ymd_and_hms(2026, 11, d, h, 30, 0)
                .unwrap()
                .timestamp()
        };
        assert_eq!(short_when(at(21, 6), now), "06:30");
        assert_eq!(short_when(at(19, 6), now), "Thu");
        assert_eq!(short_when(at(10, 6), now), "10 Nov");
    }

    #[test]
    fn the_new_mail_alert_names_the_sender_and_subject() {
        let tab = serde_json::json!({
            "unread": 1,
            "newest": { "id": "m1", "from_addr": "ann@example.com", "subject": " Hello " },
        });
        let n = NewMail::from_tab(&tab).unwrap();
        assert_eq!(n.id, "m1");
        assert_eq!(n.line(), "New mail from ann@example.com: Hello");
        assert!(NewMail::from_tab(&serde_json::json!({ "newest": null })).is_none());
    }

    #[test]
    fn notify_body_cuts_long_lines_on_a_character() {
        let long = "é".repeat(200);
        let body = notify_body(&long);
        assert_eq!(body.chars().count(), 121);
        assert_eq!(notify_body("short"), "short");
    }

    #[test]
    fn hub_row_is_off_for_modes_that_never_use_the_hub() {
        assert_eq!(hub_row(Mode::Radio, false), ("OFF", pal().dim));
        assert_eq!(hub_row(Mode::RadioPlus, false), ("OFF", pal().dim));
        assert_eq!(hub_row(Mode::Internet, false), ("DOWN", pal().orange));
        assert_eq!(hub_row(Mode::InternetRadio, false), ("DOWN", pal().orange));
        assert_eq!(hub_row(Mode::InternetRadio, true), ("UP", pal().green));
    }

    #[test]
    fn parse_tagmsg_delivery() {
        let (id, state, tries) =
            parse_delivery("@+radio/delivery=sent;+radio/msgid=deadbeef TAGMSG *").unwrap();
        assert_eq!(id, "deadbeef");
        assert_eq!(state, "sent");
        assert_eq!(tries, 0);
        assert_eq!(delivery_ticks("queued"), Some("[..]"));
        assert_eq!(delivery_ticks("sent"), Some("[tx]"));
        assert_eq!(delivery_ticks("relayed"), Some("[rl]"));
        assert_eq!(delivery_ticks("gateway"), Some("[gw]"));
        assert_eq!(delivery_ticks("delivered"), Some("[ok]"));
        assert_eq!(delivery_ticks("all"), Some("[all]"));
        assert_eq!(delivery_ticks("waiting"), Some("waiting on acks"));
        assert_eq!(
            waiting_notice(1),
            "1 mail waiting at the gateway. Click a line to Get it."
        );
        assert_eq!(
            waiting_notice(3),
            "3 mails waiting at the gateway. Click a line to Get it."
        );
        assert!(is_waiting_notice(&waiting_notice(2)));
        assert!(!is_waiting_notice("No reply from the gateway."));
    }

    #[test]
    fn waiting_on_acks_replaces_ok_and_not_all() {
        let mut line = ChatLine {
            nick: "G4ABC".into(),
            text: "hi".into(),
            sys: false,
            channel: "#g".into(),
            msgid: "abc".into(),
            ticks: "[ok]".into(),
            via: String::new(),
            tries: 0,
            when: String::new(),
            snr: None,
            progress: String::new(),
            piece: None,
            parts: None,
            sending: None,
            piece_ids: Vec::new(),
        };
        apply_line_delivery(
            &mut line,
            "",
            crate::store::Delivery::Delivered,
            0,
            "waiting",
        );
        assert_eq!(line.ticks, "waiting on acks");
        apply_line_delivery(&mut line, "[all]", crate::store::Delivery::All, 0, "all");
        assert_eq!(line.ticks, "[all]");
        apply_line_delivery(
            &mut line,
            "",
            crate::store::Delivery::Delivered,
            0,
            "waiting",
        );
        assert_eq!(line.ticks, "[all]");
    }

    #[test]
    fn parse_notice_delivery_fallback() {
        let (id, state, tries) =
            parse_delivery(":wcr.local NOTICE * :[delivered] cafe1234").unwrap();
        assert_eq!(id, "cafe1234");
        assert_eq!(state, "delivered");
        assert_eq!(tries, 0);
        let (id, state, tries) =
            parse_delivery(":wcr.local NOTICE * :[retry 1/3 x2] cafe1234").unwrap();
        assert_eq!(id, "cafe1234");
        assert_eq!(state, "retry 1/3");
        assert_eq!(tries, 2);
    }

    #[test]
    fn tagmsg_reads_radio_tries() {
        let (id, state, tries) = parse_delivery(
            "@+radio/delivery=retry-1/3;+radio/msgid=deadbeef;+radio/tries=2 TAGMSG *",
        )
        .unwrap();
        assert_eq!(id, "deadbeef");
        assert_eq!(state, "retry-1/3");
        assert_eq!(tries, 2);
        assert_eq!(crate::store::tries_bracket(tries), "[x2]");
    }

    #[test]
    fn history_privmsg_keeps_delivery_marks() {
        let hist = "@server-time=2026-09-18T12:00:00Z;batch=hist;msgid=cafe1234;+radio/delivery=sent :G4ABC PRIVMSG #bulletin :hello";
        assert!(parse_delivery(hist).is_none());
        let chat = parse_privmsg(hist).unwrap();
        assert_eq!(chat.nick, "G4ABC");
        assert_eq!(chat.text, "hello");
        assert_eq!(chat.msgid, "cafe1234");
        assert_eq!(chat.ticks, "[tx]");
        assert!(chat.via.is_empty());
        assert_eq!(chat.tries, 0);
        assert_eq!(
            chat.when,
            crate::store::chat_stamp(Some("2026-09-18T12:00:00Z"))
        );
        let retried = "@server-time=2026-09-18T12:00:00Z;msgid=cafe1234;+radio/delivery=sent;+radio/tries=3 :G4ABC PRIVMSG #bulletin :hello";
        assert_eq!(parse_privmsg(retried).unwrap().tries, 3);
    }

    #[test]
    fn privmsg_reads_receive_path() {
        let rf = "@server-time=2026-09-18T12:00:00Z;msgid=cafe1234;+radio/via=rf :M0XYZ PRIVMSG #bulletin :heard you";
        let chat = parse_privmsg(rf).unwrap();
        assert_eq!(chat.via, "rf");
        assert_eq!(crate::store::via_bracket(&chat.via), "[rf]");
        let net = "@msgid=aa;+radio/via=inet :M0XYZ PRIVMSG #bulletin :hub";
        assert_eq!(parse_privmsg(net).unwrap().via, "inet");
        assert_eq!(parse_privmsg(net).unwrap().snr, None);
        let heard = "@msgid=bb;+radio/via=rf;+radio/snr=-4.4 :M0XYZ PRIVMSG #bulletin :hi";
        assert_eq!(parse_privmsg(heard).unwrap().snr, Some(-4.4));
        let lan = "@+radio/via=lan :M0XYZ PRIVMSG #bulletin :mesh";
        assert_eq!(parse_privmsg(lan).unwrap().via, "lan");
    }

    #[test]
    fn two_own_lines_keep_distinct_msgids() {
        let mut chat = vec![
            ChatLine::user("M7TJF", "for A", "~RFSIMA"),
            ChatLine::user("M7TJF", "for C", "~RFSIMC"),
        ];
        apply_delivery_to(&mut chat, "M7TJF", "aaaaaaaaaaaaaaaa", "sent", 1);
        apply_delivery_to(&mut chat, "M7TJF", "bbbbbbbbbbbbbbbb", "sent", 1);
        assert_eq!(chat[1].msgid, "aaaaaaaaaaaaaaaa");
        assert_eq!(chat[0].msgid, "bbbbbbbbbbbbbbbb");
        assert_ne!(chat[0].msgid, chat[1].msgid);
        apply_delivery_to(&mut chat, "M7TJF", "aaaaaaaaaaaaaaaa", "delivered", 0);
        assert_eq!(chat[1].ticks, "[ok]");
        assert_eq!(chat[0].ticks, "[tx]");
    }

    #[test]
    fn delivery_does_not_paint_ack_echo_over_ok() {
        let mut mine = ChatLine::user("M7TJF", "hello", "#bulletin");
        mine.msgid = "cafe1234".into();
        mine.ticks = "[ok]".into();
        let mut chat = vec![mine];
        apply_delivery_to(&mut chat, "M7TJF", "ackmsgid99", "relayed", 0);
        assert_eq!(chat[0].ticks, "[ok]");
        assert_eq!(chat[0].msgid, "cafe1234");
        apply_delivery_to(&mut chat, "M7TJF", "cafe1234", "relayed", 0);
        assert_eq!(chat[0].ticks, "[rl] [ok]");
        apply_delivery_to(&mut chat, "M7TJF", "cafe1234", "delivered", 0);
        assert_eq!(chat[0].ticks, "[rl] [ok]");
    }

    #[test]
    fn retry_updates_try_count_without_demoting_tx() {
        let mut mine = ChatLine::user("M7TJF", "radio check", "#bulletin");
        mine.msgid = "deadbeef".into();
        mine.ticks = "[tx]".into();
        mine.tries = 1;
        let mut chat = vec![mine];
        apply_delivery_to(&mut chat, "M7TJF", "deadbeef", "retry-1/3", 2);
        assert_eq!(chat[0].ticks, "[tx]");
        assert_eq!(chat[0].tries, 2);
        chat[0].ticks = "[rl]".into();
        apply_delivery_to(&mut chat, "M7TJF", "deadbeef", "retry-2/3", 3);
        assert_eq!(chat[0].ticks, "[rl]");
        assert_eq!(chat[0].tries, 3);
        chat[0].ticks = "[..]".into();
        chat[0].tries = 0;
        apply_delivery_to(&mut chat, "M7TJF", "deadbeef", "retry-1/3", 2);
        assert_eq!(chat[0].ticks, "[tx]");
        assert_eq!(chat[0].tries, 2);
    }

    #[test]
    fn failed_mark_survives_a_later_relay() {
        let mut mine = ChatLine::user("G4AAA", "ping", "M0BBB");
        mine.msgid = "036d5d15".into();
        mine.ticks = "[rl]".into();
        let mut chat = vec![mine];
        apply_delivery_to(&mut chat, "G4AAA", "036d5d15", "failed", 0);
        assert_eq!(chat[0].ticks, "[no]");
        apply_delivery_to(&mut chat, "G4AAA", "036d5d15", "relayed", 0);
        assert_eq!(chat[0].ticks, "[no]");
        apply_delivery_to(&mut chat, "G4AAA", "036d5d15", "retry-3/3", 3);
        assert_eq!(chat[0].ticks, "[no]");
        apply_delivery_to(&mut chat, "G4AAA", "036d5d15", "delivered", 0);
        assert_eq!(chat[0].ticks, "[ok]");
        apply_delivery_to(&mut chat, "G4AAA", "036d5d15", "relayed", 0);
        assert_eq!(chat[0].ticks, "[rl] [ok]");
        apply_delivery_to(&mut chat, "G4AAA", "036d5d15", "failed", 0);
        assert_eq!(chat[0].ticks, "[no]");
    }

    #[test]
    fn parse_irc_invite_line() {
        let (from, ch) = parse_invite(":M7TJF INVITE TF101 #qa85chai").unwrap();
        assert_eq!(from, "M7TJF");
        assert_eq!(ch, "#qa85chai");
        assert!(parse_invite(":M7TJF INVITE TF101 #qa85chain").is_none());
        assert!(parse_invite(":M7TJF PRIVMSG TF101 :hello").is_none());
    }

    #[test]
    fn parse_irc_part_line() {
        let (nick, ch) = parse_part(":M7TJF PART #qa85chai").unwrap();
        assert_eq!(nick, "M7TJF");
        assert_eq!(ch, "#qa85chai");
        let (nick, ch) = parse_part(":M7TJF PART #ops :goodbye").unwrap();
        assert_eq!(nick, "M7TJF");
        assert_eq!(ch, "#ops");
    }

    #[test]
    fn native_visuals_match_light_and_dark() {
        for l in [
            look::Look::MacOs,
            look::Look::Elementary,
            look::Look::Windows,
        ] {
            let dark = native_visuals(l, true);
            assert!(dark.dark_mode);
            assert!(dark.extreme_bg_color.r() < 80, "{l:?}");
            assert!(dark.widgets.inactive.bg_fill.r() < 80, "{l:?}");
            let light = native_visuals(l, false);
            assert!(!light.dark_mode);
            assert!(light.extreme_bg_color.r() > 200, "{l:?}");
            assert!(light.panel_fill.r() > 200, "{l:?}");
        }
    }

    #[test]
    fn station_exit_reports_the_node_error() {
        assert_eq!(
            station_exit_message(Some(1), ""),
            "station stopped (exit 1)"
        );
        assert_eq!(station_exit_message(None, ""), "station stopped");
        let log = "INFO status HTTP on 127.0.0.1:8074\nERR IRC port 127.0.0.1:6667 is already in use. Stop the other wcr, or set irc.bind in wcr.toml.\n";
        assert_eq!(
            station_exit_message(Some(1), log),
            "station stopped: IRC port 127.0.0.1:6667 is already in use. Stop the other wcr, or set irc.bind in wcr.toml."
        );
        assert_eq!(
            station_exit_message(
                Some(101),
                "thread 'main' panicked at src/node.rs:1:1:\nboom\n"
            ),
            "station stopped: thread 'main' panicked at src/node.rs:1:1:"
        );
    }

    #[test]
    fn tick_hint_explains_each_mark() {
        assert_eq!(tick_hint("[ok]"), "[ok] delivered, they sent a receipt");
        assert_eq!(
            tick_hint("[rl] [ok]"),
            "[rl] heard again on the radio (a relay or an echo), not a receipt\n[ok] delivered, they sent a receipt"
        );
        assert_eq!(tick_hint(""), "");
    }
}
