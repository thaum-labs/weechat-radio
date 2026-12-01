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
mod modem73;
mod software;

pub use modem73::set_layout_override;

use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

// Match weechatradio.com :root in web/styles.css
const BG: Color32 = Color32::from_rgb(7, 7, 10);
const TOPBAR: Color32 = Color32::from_rgb(5, 5, 8);
const SHELL: Color32 = Color32::from_rgb(21, 21, 30);
const FG: Color32 = Color32::from_rgb(216, 208, 232);
const ACCENT: Color32 = Color32::from_rgb(125, 155, 255);
const ORANGE: Color32 = Color32::from_rgb(255, 122, 61);
const PURPLE: Color32 = Color32::from_rgb(196, 181, 253);
const DIM: Color32 = Color32::from_rgb(122, 115, 136);
/// Our own chat line still waiting for its receipt (#403).
const PENDING: Color32 = Color32::from_rgb(0xe3, 0xcf, 0x96);
const LINE: Color32 = Color32::from_rgb(33, 40, 64);
const GREEN: Color32 = Color32::from_rgb(57, 255, 20);
const AMBER: Color32 = Color32::from_rgb(255, 196, 61);
const RED: Color32 = Color32::from_rgb(255, 77, 109);
/// Another station's callsign where it needs to stand out (#365).
const CALL_CYAN: Color32 = Color32::from_rgb(0, 208, 208);
const CODE: Color32 = Color32::from_rgb(18, 18, 24);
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
            .with_drag_and_drop(true),
        // Ignore previously saved huge sizes so the default above always applies.
        persist_window: false,
        ..Default::default()
    };
    eframe::run_native(
        &app_window_title(),
        options,
        Box::new(|cc| {
            apply_fonts(&cc.egui_ctx);
            let app = GuiApp::new();
            if app.layout == modem73::Layout::Modem73 {
                modem73::apply_visuals(&cc.egui_ctx);
            } else {
                apply_visuals(&cc.egui_ctx);
            }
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
    RichText::new(text).color(DIM)
}

fn app_window_title() -> String {
    format!("WeeChat Radio v{}", crate::update::current_version())
}

fn version_label() -> String {
    format!("v{}", crate::update::current_version())
}

fn apply_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    if let Some(mono) = fonts.families.get(&egui::FontFamily::Monospace).cloned() {
        fonts.families.insert(egui::FontFamily::Proportional, mono);
    }
    ctx.set_fonts(fonts);
}

fn paint_scan(ctx: &egui::Context) {
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Background,
        egui::Id::new("scan"),
    ));
    let rect = ctx.screen_rect();
    let mut y = rect.top();
    while y < rect.bottom() {
        painter.rect_filled(
            egui::Rect::from_min_max(
                egui::pos2(rect.left(), y + 3.0),
                egui::pos2(rect.right(), y + 4.0),
            ),
            0.0,
            Color32::from_black_alpha(46),
        );
        y += 4.0;
    }
}

fn module_title(ui: &mut egui::Ui, left: &str, right: &str) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(left)
                .color(ACCENT)
                .font(FontId::monospace(12.0)),
        );
        if !right.is_empty() {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new(right)
                        .color(ORANGE)
                        .font(FontId::monospace(12.0)),
                );
            });
        }
    });
}

fn prompt_mark(ui: &mut egui::Ui, wave: Color32) -> egui::Response {
    let inner = ui.horizontal(|ui| {
        paint_brand_mark(ui, wave, 26.0);
        ui.add_space(8.0);
        ui.label(
            RichText::new("weechat")
                .color(FG)
                .strong()
                .font(FontId::monospace(18.0)),
        );
        ui.label(
            RichText::new("radio")
                .color(ACCENT)
                .font(FontId::monospace(18.0)),
        );
    });
    let home = ui
        .interact(
            inner.response.rect,
            ui.id().with("brand_home"),
            egui::Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    hover_tip(&home, "Back to live chat");
    home
}

fn paint_brand_mark(ui: &mut egui::Ui, wave: Color32, height: f32) {
    let size = egui::vec2(height * 64.0 / 60.0, height);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let s = rect.width() / 64.0;
    let to = |x: f32, y: f32| rect.min + egui::vec2(x * s, y * s);
    let painter = ui.painter();
    let w5 = 5.0 * s;
    let w4 = 4.0 * s;
    let p1 = to(8.0, 20.0);
    let p2 = to(20.0, 30.0);
    let p3 = to(8.0, 40.0);
    painter.line_segment([p1, p2], Stroke::new(w5, FG));
    painter.line_segment([p2, p3], Stroke::new(w5, FG));
    let cap = w5 * 0.5;
    painter.circle_filled(p1, cap, FG);
    painter.circle_filled(p2, cap, FG);
    painter.circle_filled(p3, cap, FG);
    painter.rect_filled(
        egui::Rect::from_min_size(to(25.0, 36.0), egui::vec2(15.0 * s, 5.0 * s)),
        1.0 * s,
        wave,
    );
    let c = to(40.0, 36.0);
    paint_quarter_arc(painter, c, 7.0 * s, Stroke::new(w4, wave));
    paint_quarter_arc(
        painter,
        c,
        13.0 * s,
        Stroke::new(w4, with_opacity(wave, 0.7)),
    );
    paint_quarter_arc(
        painter,
        c,
        19.0 * s,
        Stroke::new(w4, with_opacity(wave, 0.4)),
    );
}

fn with_opacity(c: Color32, a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (a * 255.0) as u8)
}

fn paint_quarter_arc(painter: &egui::Painter, c: egui::Pos2, r: f32, stroke: Stroke) {
    let n = 18;
    let mut pts = Vec::with_capacity(n + 1);
    for i in 0..=n {
        let t = i as f32 / n as f32;
        let ang = -std::f32::consts::FRAC_PI_2 + t * std::f32::consts::FRAC_PI_2;
        pts.push(egui::pos2(c.x + r * ang.cos(), c.y + r * ang.sin()));
    }
    if let (Some(&a), Some(&b)) = (pts.first(), pts.last()) {
        painter.add(egui::Shape::line(pts, stroke));
        let cap = stroke.width * 0.5;
        painter.circle_filled(a, cap, stroke.color);
        painter.circle_filled(b, cap, stroke.color);
    }
}
fn dark_visuals() -> egui::Visuals {
    let mut v = egui::Visuals::dark();
    v.panel_fill = BG;
    v.extreme_bg_color = TOPBAR;
    v.faint_bg_color = SHELL;
    v.widgets.noninteractive.bg_stroke = hairline(LINE);
    v.override_text_color = Some(FG);
    v.hyperlink_color = ORANGE;
    v.selection.bg_fill = Color32::from_rgb(40, 52, 96);
    v.selection.stroke = hairline(ACCENT);
    v.widgets.inactive.bg_fill = Color32::BLACK;
    v.widgets.inactive.weak_bg_fill = CODE;
    v.widgets.inactive.bg_stroke = hairline(LINE);
    v.widgets.inactive.fg_stroke = hairline(ACCENT);
    v.widgets.inactive.rounding = egui::Rounding::ZERO;
    v.widgets.hovered.bg_fill = Color32::from_rgb(12, 12, 18);
    v.widgets.hovered.weak_bg_fill = Color32::from_rgb(12, 12, 18);
    v.widgets.hovered.bg_stroke = hairline(ORANGE);
    v.widgets.hovered.fg_stroke = hairline(ORANGE);
    v.widgets.hovered.rounding = egui::Rounding::ZERO;
    v.widgets.active.bg_fill = Color32::from_rgb(18, 22, 36);
    v.widgets.active.weak_bg_fill = Color32::from_rgb(18, 22, 36);
    v.widgets.active.bg_stroke = hairline(ORANGE);
    v.widgets.active.fg_stroke = hairline(ORANGE);
    v.widgets.active.rounding = egui::Rounding::ZERO;
    v.widgets.open.bg_fill = Color32::BLACK;
    v.widgets.open.weak_bg_fill = CODE;
    v.widgets.open.fg_stroke = hairline(ACCENT);
    v.widgets.open.rounding = egui::Rounding::ZERO;
    v.widgets.open.bg_stroke = hairline(ACCENT);
    // Popups/tooltips (Frame::popup) — contrast with panel chrome.
    v.window_fill = Color32::from_rgb(28, 28, 42);
    v.window_stroke = hairline(ACCENT);
    v.popup_shadow = egui::epaint::Shadow {
        offset: egui::vec2(0.0, 3.0),
        blur: 10.0,
        spread: 0.0,
        color: Color32::from_black_alpha(200),
    };
    v
}

fn apply_visuals(ctx: &egui::Context) {
    // egui 0.29 follows the OS theme by default. A Mac in Light mode then
    // uses stock light TextEdit/ComboBox fills (white), so mode green
    // disappears. Lock both style slots to the same dark chrome as Windows.
    ctx.set_theme(egui::ThemePreference::Dark);
    let mut style = (*ctx.style()).clone();
    style.visuals = dark_visuals();
    style.interaction.selectable_labels = false;
    style.interaction.tooltip_delay = 0.0;
    style.interaction.show_tooltips_only_when_still = false;
    ctx.set_style_of(egui::Theme::Dark, style.clone());
    ctx.set_style_of(egui::Theme::Light, style);
    macos_force_dark_appearance();
}

#[cfg(target_os = "macos")]
fn macos_force_dark_appearance() {
    use objc::runtime::Object;
    use objc::{class, msg_send, sel, sel_impl};
    unsafe {
        let name: *mut Object = msg_send![
            class!(NSString),
            stringWithUTF8String: b"NSAppearanceNameDarkAqua\0".as_ptr()
        ];
        if name.is_null() {
            return;
        }
        let appearance: *mut Object = msg_send![class!(NSAppearance), appearanceNamed: name];
        let app: *mut Object = msg_send![class!(NSApplication), sharedApplication];
        if !app.is_null() && !appearance.is_null() {
            let _: () = msg_send![app, setAppearance: appearance];
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn macos_force_dark_appearance() {}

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
            egui::Frame::none()
                .fill(Color32::from_rgb(22, 22, 34))
                .stroke(hairline(ORANGE))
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
        .stroke(hairline(LINE))
        .inner_margin(egui::Margin::symmetric(12.0, 8.0))
        .rounding(0.0)
}

fn nav_link_dim(ui: &mut egui::Ui, label: &str) -> egui::Response {
    let font = FontId::monospace(13.0);
    let galley = ui.fonts(|f| f.layout_no_wrap(label.to_string(), font.clone(), DIM));
    let size = galley.size() + egui::vec2(10.0, 6.0);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::hover());
    ui.painter().text(
        rect.left_center() + egui::vec2(5.0, 0.0),
        egui::Align2::LEFT_CENTER,
        label,
        font,
        DIM,
    );
    resp
}

fn hair_btn(label: &str, color: Color32) -> egui::Button<'_> {
    egui::Button::new(RichText::new(label).color(color).monospace())
        .fill(Color32::TRANSPARENT)
        .stroke(hairline(color))
}

fn nav_link(ui: &mut egui::Ui, label: &str) -> egui::Response {
    let font = FontId::monospace(13.0);
    let galley = ui.fonts(|f| f.layout_no_wrap(label.to_string(), font.clone(), FG));
    let size = galley.size() + egui::vec2(10.0, 6.0);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    let color = if resp.hovered() || resp.is_pointer_button_down_on() {
        ORANGE
    } else {
        PURPLE
    };
    ui.painter().text(
        rect.left_center() + egui::vec2(5.0, 0.0),
        egui::Align2::LEFT_CENTER,
        label,
        font,
        color,
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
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
    /// `[ui] layout`: the classic window or the modem73-style one.
    layout: modem73::Layout,
    /// State only the modem73 layout uses (ACTIVITY samples, ON AIR filter).
    m73: modem73::State,
}

/// A copy-to save or confirm, answered off the UI thread.
enum CopyReply {
    Saved(std::result::Result<serde_json::Value, String>),
    Confirmed(std::result::Result<serde_json::Value, String>),
}

impl GuiApp {
    fn new() -> Self {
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
            m73: modem73::State::default(),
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
        let changed = std::fs::read_to_string(&path).unwrap_or_default() != before;
        if changed && self.status.is_some() {
            // A preset or other modem setting: the station restarts modem73
            // by itself once the radio is idle (#365 rc4).
            let modem_only = before_cfg
                .zip(Config::load(&path).ok())
                .is_some_and(|(b, a)| {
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
        cfg.gps.port = self.gps_port.trim().to_string();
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
    }

    fn start_station(&mut self) {
        self.error.clear();
        self.user_stopped = false;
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
            let _ = tray.set_tooltip(Some("WeeChat Radio — station stopped"));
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
                "WeeChat Radio — station running"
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
            self.replace_station_line("station is still starting — local status port is not open");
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
                if direct { ACCENT } else { ORANGE },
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
            self.error = "station is not connected — press Start".into();
            return;
        }
        if text.starts_with('/') {
            self.chat.push(ChatLine::sys(
                format!("▸ {text}"),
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
                "channel names are {} letters on the radio — try a shorter name",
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
            self.error = "create a closed channel first — #bulletin is public".into();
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

    fn apply_suggestion(&mut self, s: &crate::slash::Suggestion, send: bool) {
        self.draft = s.insert.clone();
        if send && s.send_now {
            self.send_chat();
        }
        self.palette_i = 0;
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
                                &format!("WeeChat Radio — direct message from {}", line.nick),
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
                            &format!("WeeChat Radio — {}", line.nick),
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
                        let s = match s.split_once(" · ") {
                            Some((head, words)) if head.starts_with("encrypt ") => {
                                words.to_string()
                            }
                            _ => s,
                        };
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
                        .fill(Color32::TRANSPARENT)
                        .stroke(hairline(c))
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
            self.error = "#bulletin is public — you cannot leave it".into();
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
        crate::service::stop_job();
        crate::service::forget_login_agent();
        if let Some(mut c) = self.node.take() {
            OWN_NODE.store(0, Ordering::SeqCst);
            stop_node_child(&mut c);
        }
        stop_attached_station();
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        ctx.set_theme(egui::ThemePreference::Dark);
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
        let mut up = false;
        let mut down = false;
        let mut enter = false;
        let mut esc = false;
        let palette_open = !suggestions.is_empty();
        if self.configured() {
            ctx.input_mut(|i| {
                // Shift+Enter is a new line in the chat box (#365 rc4).
                enter =
                    !i.modifiers.shift && i.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
                if palette_open {
                    down = i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown);
                    up = i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp);
                    tab = i.consume_key(egui::Modifiers::NONE, egui::Key::Tab);
                    esc = i.consume_key(egui::Modifiers::NONE, egui::Key::Escape);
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
            if tab {
                if let Some(s) = suggestions.get(self.palette_i) {
                    self.draft = s.insert.clone();
                }
            }
            if esc {
                self.draft.clear();
            }
            if enter {
                if let Some(s) = suggestions.get(self.palette_i).cloned() {
                    let typed = self.draft.trim();
                    let target = s.insert.trim();
                    let completing = typed != target
                        && (target.starts_with(typed)
                            || (!typed.contains(' ') && s.label.starts_with(typed)));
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

        if self.layout == modem73::Layout::Modem73 {
            self.update_modem73(ctx, &suggestions, enter);
            return;
        }

        egui::TopBottomPanel::top("top")
            .frame(chrome(TOPBAR))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let wave = self
                        .status
                        .as_ref()
                        .map(|s| mode_color(s.mode))
                        .unwrap_or(ACCENT);
                    if prompt_mark(ui, wave).clicked() && self.configured() {
                        self.error.clear();
                        self.leave_setup();
                    }
                    ui.add_space(14.0);
                    let unread = self.direct_unread_total();
                    let chat_label = if unread > 0 {
                        format!("live chat {unread}")
                    } else {
                        "live chat".into()
                    };
                    if nav_link(ui, &chat_label).clicked() {
                        self.center = CenterView::Chat;
                        self.leave_setup();
                    }
                    self.paint_email_nav(ui);
                    if nav_link(ui, "on air").clicked() {
                        self.center = CenterView::Traffic;
                        self.last_traffic_poll = Instant::now() - Duration::from_secs(5);
                        self.leave_setup();
                    }
                    let running = self.status.is_some();
                    if running {
                        if nav_link(ui, "stop").clicked() {
                            self.stop_station();
                        }
                    } else if nav_link(ui, "start").clicked() {
                        self.start_station();
                    }
                    if nav_link(ui, "weechat").clicked() {
                        if let Err(e) = crate::weechat_app::run(false, &Config::active_path()) {
                            self.error = e.to_string();
                        }
                    }
                    if nav_link(ui, "map").clicked() {
                        let _ = open::that(crate::config::PUBLIC_MAP);
                    }
                    if self.configured() && nav_link(ui, "setup").clicked() {
                        self.error.clear();
                        if self.show_setup {
                            self.leave_setup();
                        } else {
                            self.show_setup = true;
                            self.hw = None;
                            self.hw_rx = None;
                        }
                    }
                    if nav_link(ui, "quit").clicked() {
                        self.quit_app(ctx);
                    }
                    ui.add_space(10.0);
                    self.software.top_link(ui);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(chrono::Local::now().format("LCL %H:%M").to_string())
                                .color(DIM)
                                .font(FontId::monospace(11.0)),
                        );
                        ui.label(
                            RichText::new(chrono::Utc::now().format("UTC %H:%M:%S").to_string())
                                .color(DIM)
                                .font(FontId::monospace(11.0)),
                        );
                    });
                });
            });

        self.software.window(ctx);

        if !self.configured() || self.show_setup {
            self.paint_setup(ctx, SHELL);
            return;
        }

        egui::SidePanel::left("status")
            .exact_width(280.0)
            .frame(chrome(TOPBAR))
            .show(ctx, |ui| {
                if self.help_open {
                    if help_toggle(ui, true) {
                        self.help_open = false;
                    }
                    ui.add_space(6.0);
                    egui::ScrollArea::vertical()
                        .id_salt("cheat_sheet")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            cheat_sheet(ui);
                        });
                    return;
                }
                ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                        module_title(ui, "STATION", "");
                        ui.add_space(8.0);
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
                            let display_khz = self.freq_pending.unwrap_or(s.freq_khz);
                            kv(ui, "CALL", &s.callsign, ACCENT);
                            kv(ui, "GRID", &s.grid, PURPLE);
                            if !s.gps.is_empty() {
                                let colour = match crate::gps::light(&s.gps) {
                                    crate::gps::Light::Green => GREEN,
                                    crate::gps::Light::Amber => AMBER,
                                    crate::gps::Light::Red => RED,
                                };
                                let text = format!("● {}", s.gps.trim_start_matches("GPS: "));
                                kv(ui, "GPS", &text, colour);
                            }
                            if let Some(next) = mode_pick(ui, s.mode, station_key) {
                                if next == Mode::Radio && s.mode != Mode::Radio {
                                    want_radio_confirm = true;
                                } else if next != s.mode {
                                    mode_cmd = Some(format!("/mode {}", next.as_str()));
                                }
                            }
                            if s.mode == Mode::InternetRadio {
                                if let Some(on) = tower_toggle(ui, s.tower, station_key) {
                                    tower_cmd = Some(if on {
                                        "/tower on".to_string()
                                    } else {
                                        "/tower off".to_string()
                                    });
                                }
                            }
                            let ptt_label = if s.ptt_on {
                                "TX".to_string()
                            } else if s.deferred {
                                "WAIT".to_string()
                            } else {
                                s.channel.to_uppercase()
                            };
                            kv(ui, "PTT", &ptt_label, if s.ptt_on { ORANGE } else { DIM });
                            if let Some(c) =
                                freq_pick(ui, display_khz, &s.freq_source, self.freq_pick_last, station_key)
                            {
                                freq_pick_last_set = Some(c);
                                if c.khz != display_khz {
                                    freq_pending_set = Some(c.khz);
                                    freq_cmd =
                                        Some(format!("/qsy {}", crate::band::fmt_mhz(c.khz)));
                                }
                            }
                            if !s.tnc.is_empty() {
                                kv(ui, "RADIO", &s.tnc, if s.tnc_ok { GREEN } else { ORANGE });
                            }
                            // A radio's own TNC is fixed at afsk-1200; Bluetooth
                            // audio runs modem73, so it gets the picker (QA #392).
                            if !s.tnc.is_empty() && !s.bt_audio() {
                                kv(ui, "PRESET", &s.preset, PURPLE);
                            } else if let Some(next) = preset_pick(ui, s, station_key) {
                                if next != s.preset {
                                    preset_cmd = Some(format!("/preset {next}"));
                                }
                            }
                            if let Some(c) = bt_fast_row(ui, s, station_key, ORANGE) {
                                preset_cmd = Some(c);
                            }
                            file_cmd = file_send_row(ui, s, station_key);
                            if let Some(c) = duty_row(ui, s, station_key) {
                                file_cmd = Some(c);
                            }
                            if let Some(c) = encrypt_row(ui, s, station_key) {
                                enc_cmd = Some(c);
                            }
                            if let Some(note) = s.preset_pending_note() {
                                ui.label(RichText::new(note).color(ORANGE).small());
                            }
                            if !s.builtin_tnc() && !s.modem73.is_empty() {
                                kv(ui, "MODEM", &format!("modem73 v{}", s.modem73), DIM);
                            }
                            // The level hint lives in IN's hover tip: as a line
                            // here its changing length moved every row below
                            // (Tobias 2026-11-06). The meter's colour shows the word.
                            input_meter_row(ui, s);
                            audio_meter_row(
                                ui,
                                "OUT",
                                s.audio_out_db,
                                crate::presets::audio_meter_live(&s.audio_label),
                                "Transmit audio to the radio (sound card playback). Fills while PTT is keyed.",
                            );
                            if s.shows_level_sliders() {
                                // RX GAIN and TX LVL as two radio-style knobs
                                // side by side (Tobias 2026-11-06).
                                let tx_tip = "TX level: only turns down, the modem already sends at full scale. Set the deviation with the radio's own mic gain (the Bluetooth mic gain on a VR-N76), then lower TX level until the far end's SNR stops getting better.";
                                ui.horizontal(|ui| {
                                    station_key(ui, "LEVELS");
                                    if let Some(g) = &s.rx_gain {
                                        let tip = if g.kind == "bluetooth" {
                                            "RX gain: wcr's gain on the radio's Bluetooth audio (the radio's volume knob does not change it). Leave it at 0 dB unless IN says too quiet. At squelch 0 the hiss reads loud; that is normal."
                                        } else {
                                            "RX gain: the sound card's capture gain (automatic gain off). Set it so the IN meter sits in the green band. If it is at its lowest and still clipping, turn the radio's volume down."
                                        };
                                        if let Some(db) = level_knob(
                                            ui,
                                            "RX GAIN",
                                            &mut self.rx_held,
                                            g.db,
                                            g.min_db..=g.max_db,
                                            0.5,
                                            tip,
                                        ) {
                                            level_cmd = Some(format!("/level rx {db:.1}"));
                                        }
                                    }
                                    if let Some(db) = level_knob(
                                        ui,
                                        "TX LVL",
                                        &mut self.tx_held,
                                        s.tx_level_db,
                                        crate::levels::TX_LEVEL_MIN_DB
                                            ..=crate::levels::TX_LEVEL_MAX_DB,
                                        1.0,
                                        tx_tip,
                                    ) {
                                        level_cmd = Some(format!("/level tx {db:.0}"));
                                    }
                                });
                            }
                            kv(ui, "SNR", &format!("{:.0}", s.snr), PURPLE);
                            kv(
                                ui,
                                "TX",
                                if s.tx_rung.is_empty() {
                                    "—"
                                } else {
                                    &s.tx_rung
                                },
                                PURPLE,
                            );
                            kv(ui, "RETRY", &format!("{}", s.retries), PURPLE);
                            kv_tip(
                                ui,
                                "OCC",
                                &format!("{}%", s.occupancy_pct),
                                PURPLE,
                                Some(
                                    "Channel occupancy 0–100 from the modem CSMA sense. High values mean the frequency is busy — beacons slow down and relays wait.",
                                ),
                            );
                            kv_tip(
                                ui,
                                "QUEUE",
                                &format!("{}", s.queue_out),
                                PURPLE,
                                Some(
                                    "Your outbound messages still in the store (status queued or sent, not yet delivered). This is not the chat draft. It stays up until the other station ACKs, or a relay is still holding the copy.",
                                ),
                            );
                            kv_tip(
                                ui,
                                "AIR",
                                &format!("{}", s.queue_air),
                                PURPLE,
                                Some(
                                    "Radio frames waiting to leave this station’s TNC right now. Grows when the frequency is busy (PTT shows WAIT) or the modem is pacing. 0 means nothing is keyed or about to key.",
                                ),
                            );
                            let now = crate::status::unix_now_f64();
                            let beacon = s.beacon_lane(now);
                            schedule_row(
                                ui,
                                "BEACN",
                                &beacon,
                                if beacon.live { ACCENT } else { DIM },
                                "Next automatic identity beacon. Counts down to the scheduled key-up. Off on VOX so the tone does not walk on inbound chat.",
                            );
                            let hold = s.hold_lane(now);
                            let hold_color = if !hold.live {
                                DIM
                            } else if hold.frac < 0.08 {
                                ORANGE
                            } else if s.hold_kind == "retry" {
                                ORANGE
                            } else {
                                PURPLE
                            };
                            schedule_row(
                                ui,
                                "HOLD",
                                &hold,
                                hold_color,
                                "Next store-and-forward relay or your own unacked retry. The ring empties as the hold timer runs out.",
                            );
                            let (hub_text, hub_color) = hub_row(s.mode, s.hub_ok);
                            kv(ui, "HUB", hub_text, hub_color);
                            if s.mode == Mode::RadioPlus && !s.mail_gateway.is_empty() {
                                mail_gw_row(ui, &s.mail_gateway);
                            }
                            if s.mode.uses_internet() && !s.hub_ok && !s.hub_banner.is_empty() {
                                ui.label(
                                    RichText::new(&s.hub_banner)
                                        .color(ORANGE)
                                        .small()
                                        .monospace(),
                                );
                            }
                            // QA #402: modem down, a station not answering,
                            // or a long queue: said, not just counted.
                            if let Some(w) = s.send_warning() {
                                ui.label(RichText::new(w).color(ORANGE).small().monospace());
                            }
                            if s.clock_warn {
                                ui.label(
                                    RichText::new("Clock skew — check system time or GPS")
                                        .color(ORANGE)
                                        .small()
                                        .monospace(),
                                );
                            }
                        } else {
                            ui.label(RichText::new("node offline").color(ORANGE).monospace());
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
                            ui.label(RichText::new(&self.error).color(ORANGE).small());
                        }
                    });
                    ui.add_space(8.0);
                    ui.separator();
                    let leftover = ui.available_height();
                    ui.allocate_ui_with_layout(
                        egui::vec2(ui.available_width(), leftover.max(0.0)),
                        egui::Layout::bottom_up(egui::Align::Min),
                        |ui| {
                            let version = ui.add(
                                egui::Label::new(
                                    RichText::new(version_label())
                                        .color(DIM)
                                        .font(FontId::monospace(11.0)),
                                )
                                .sense(egui::Sense::click()),
                            );
                            if version.on_hover_text("Software: updates and restarts").clicked() {
                                self.software.open = true;
                            }
                            ui.add_space(6.0);
                            if help_toggle(ui, false) {
                                self.help_open = true;
                            }
                        },
                    );
                });
            });

        self.paint_mail_send(ctx);
        self.paint_mail_get(ctx);
        self.paint_mail_new(ctx);
        self.paint_confirm_radio(ctx);
        self.paint_chat_ask(
            ctx,
            AskLook {
                bg: TOPBAR,
                fg: FG,
                dim: DIM,
                go: ORANGE,
                size: 13.0,
            },
        );

        let palette_h = if suggestions.is_empty() {
            0.0
        } else {
            (suggestions.len().min(8) as f32) * 28.0 + 28.0
        };
        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(SHELL)
                    .stroke(hairline(LINE))
                    .inner_margin(egui::Margin {
                        left: 12.0,
                        right: 12.0,
                        top: 8.0,
                        bottom: 16.0,
                    })
                    .rounding(0.0),
            )
            .show(ctx, |ui| {
                if self.center == CenterView::Email {
                    self.paint_email(ui);
                    return;
                }
                if self.center == CenterView::Traffic {
                    self.paint_traffic(ui);
                    return;
                }
                let in_direct = crate::chat_line::is_direct(&self.active_channel);
                if in_direct {
                    self.direct_unread.remove(&self.active_channel);
                    module_title(
                        ui,
                        "LIVE CHAT",
                        &format!("direct · {}", self.active_channel),
                    );
                } else {
                    module_title(ui, "LIVE CHAT", &self.active_channel);
                }
                ui.add_space(6.0);
                let mut switch_to = None;
                let mut open_direct = None;
                ui.horizontal(|ui| {
                    ui.label(RichText::new("channel").color(DIM).monospace());
                    let current = self.active_channel.clone();
                    let shown = if in_direct { "—".to_string() } else { current.clone() };
                    egui::ComboBox::from_id_salt("chan_pick")
                        .selected_text(RichText::new(shown).color(ACCENT).monospace())
                        .width(140.0)
                        .show_ui(ui, |ui| {
                            for ch in &self.joined {
                                if ui
                                    .selectable_label(
                                        ch.eq_ignore_ascii_case(&current),
                                        RichText::new(ch).color(ACCENT).monospace(),
                                    )
                                    .clicked()
                                {
                                    switch_to = Some(ch.clone());
                                }
                            }
                        });
                    ui.add(
                        egui::TextEdit::singleline(&mut self.chan_new)
                            .desired_width(110.0)
                            .hint_text(placeholder("8 letters"))
                            .font(FontId::monospace(13.0)),
                    );
                    if ui
                        .add(
                            egui::Button::new(RichText::new("create").color(ORANGE).monospace())
                                .fill(Color32::TRANSPARENT)
                                .stroke(hairline(ORANGE)),
                        )
                        .clicked()
                    {
                        self.create_channel();
                    }
                    let clear = ui
                        .add(
                            egui::Button::new(RichText::new("clear chat").color(DIM).monospace())
                                .fill(Color32::TRANSPARENT)
                                .stroke(hairline(LINE)),
                        )
                        .on_hover_text(
                            "Remove this channel's chat from this computer only. Other stations keep their copy. Station must be running to forget stored history.",
                        );
                    if clear.clicked() {
                        self.clear_active_chat();
                    }
                    let key = ui
                        .add(
                            egui::Button::new(
                                RichText::new(if self.show_key { "hide key" } else { "key" })
                                    .color(ACCENT)
                                    .monospace(),
                            )
                            .fill(Color32::TRANSPARENT)
                            .stroke(hairline(ACCENT)),
                        )
                        .on_hover_text("What the short marks after each line mean.");
                    if key.clicked() {
                        self.show_key = !self.show_key;
                    }
                    if in_direct {
                        let peer = self.active_channel.clone();
                        let (sealed, accepted) = self
                            .status
                            .as_ref()
                            .map_or((false, false), |s| (s.sealed_for(&peer), s.encrypt_accepted));
                        let (label, color) = if sealed {
                            ("\u{1f512} encrypted", ACCENT)
                        } else {
                            ("\u{1f513} plain", DIM)
                        };
                        let lock = ui
                            .add(
                                egui::Button::new(RichText::new(label).color(color).monospace())
                                    .fill(Color32::TRANSPARENT)
                                    .stroke(hairline(color)),
                            )
                            .on_hover_text(if sealed {
                                "Messages and files to this station are encrypted. Click to send plain text instead."
                            } else {
                                "Click to encrypt messages and files to this station. Keys swap over the air by themselves on the first message."
                            });
                        if lock.clicked() {
                            if !sealed && !accepted {
                                self.enc_warning = Some(EncAsk::Chat(peer.clone()));
                            } else {
                                self.send_cmd(if sealed { "/encrypt off" } else { "/encrypt on" });
                            }
                        }
                        let close = ui
                            .add(
                                egui::Button::new(
                                    RichText::new("close chat").color(ORANGE).monospace(),
                                )
                                .fill(Color32::TRANSPARENT)
                                .stroke(hairline(ORANGE)),
                            )
                            .on_hover_text(
                                "Take this direct chat off the list. A new message from them opens it again.",
                            );
                        if close.clicked() {
                            self.close_direct();
                        }
                        let files = ui
                            .add(
                                egui::Button::new(RichText::new("files").color(ACCENT).monospace())
                                    .fill(Color32::TRANSPARENT)
                                    .stroke(hairline(ACCENT)),
                            )
                            .on_hover_text(format!(
                                "To send a file, drag it onto this window (up to {}, vhf-fm, vhf-fast or afsk-1200 only; pictures on vhf-fast only, shrunk to fit 8 KB). Click to open the folder where received files are saved.",
                                crate::proto::file::human_size(crate::proto::file::FILE_MAX_BYTES)
                            ));
                        if files.clicked() {
                            self.open_received_files();
                        }
                    } else if !crate::slash::is_bulletin(&self.active_channel) {
                        let leave = ui
                            .add(
                                egui::Button::new(
                                    RichText::new("leave room").color(ORANGE).monospace(),
                                )
                                .fill(Color32::TRANSPARENT)
                                .stroke(hairline(ORANGE)),
                            )
                            .on_hover_text(
                                "Remove this room on this computer and tell the others you left. The room stays for anyone still in it.",
                            );
                        if leave.clicked() {
                            self.leave_current();
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(RichText::new("direct ").color(DIM).monospace());
                    let unread_total = self.direct_unread_total();
                    let shown = if in_direct {
                        self.active_channel.clone()
                    } else if unread_total > 0 {
                        format!("{unread_total} new")
                    } else if self.direct.is_empty() {
                        "none yet".to_string()
                    } else {
                        "pick".to_string()
                    };
                    egui::ComboBox::from_id_salt("direct_pick")
                        .selected_text(
                            RichText::new(shown)
                                .color(if unread_total > 0 && !in_direct { ORANGE } else { ACCENT })
                                .monospace(),
                        )
                        .width(140.0)
                        .show_ui(ui, |ui| {
                            for peer in &self.direct {
                                let n = self.direct_unread.get(peer).copied().unwrap_or(0);
                                let label = if n > 0 {
                                    format!("{peer}  {n} new")
                                } else {
                                    peer.clone()
                                };
                                if ui
                                    .selectable_label(
                                        peer.eq_ignore_ascii_case(&self.active_channel),
                                        RichText::new(label)
                                            .color(if n > 0 { ORANGE } else { ACCENT })
                                            .monospace(),
                                    )
                                    .clicked()
                                {
                                    open_direct = Some(peer.clone());
                                }
                            }
                        })
                        .response
                        .on_hover_text("Private one-to-one chats with another station.");
                    let typed = ui.add(
                        egui::TextEdit::singleline(&mut self.direct_new)
                            .desired_width(110.0)
                            .hint_text(placeholder("M0ABC"))
                            .font(FontId::monospace(13.0)),
                    );
                    let enter_typed =
                        typed.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if ui
                        .add(
                            egui::Button::new(RichText::new("open").color(ORANGE).monospace())
                                .fill(Color32::TRANSPARENT)
                                .stroke(hairline(ORANGE)),
                        )
                        .on_hover_text("Start a direct chat with this callsign.")
                        .clicked()
                        || enter_typed
                    {
                        let peer = self.direct_new.trim().to_string();
                        if !peer.is_empty() {
                            open_direct = Some(peer);
                        }
                    }
                });
                if let Some(ch) = switch_to {
                    self.switch_channel(ch);
                }
                if let Some(peer) = open_direct {
                    self.direct_new.clear();
                    self.open_direct(&peer);
                }
                let in_direct = crate::chat_line::is_direct(&self.active_channel);
                let (access, crypto) = channel_security(
                    &self.active_channel,
                    self.status.as_ref().map(|s| s.mode),
                    self.status.as_ref().map(|s| s.preset.as_str()).unwrap_or(""),
                    self.status.as_ref().map(|s| s.hub_ok).unwrap_or(false),
                );
                ui.horizontal(|ui| {
                    let colour = if crate::slash::is_bulletin(&self.active_channel) {
                        PURPLE
                    } else {
                        GREEN
                    };
                    // The other station's callsign in its own colour (#365).
                    match access.strip_prefix("DIRECT · ").and_then(|r| r.strip_suffix(" only")) {
                        Some(call) => {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            let mono = |t: &str, c: Color32| {
                                RichText::new(t).color(c).font(FontId::monospace(12.0))
                            };
                            ui.label(mono("DIRECT · ", colour));
                            ui.label(mono(call, CALL_CYAN).strong());
                            ui.label(mono(" only ", colour));
                        }
                        None => {
                            ui.label(RichText::new(&access).color(colour).font(FontId::monospace(12.0)));
                        }
                    }
                    ui.label(RichText::new("·").color(DIM).monospace());
                    ui.label(
                        RichText::new(&crypto)
                            .color(ORANGE)
                            .font(FontId::monospace(12.0)),
                    );
                });
                let mut prio_cmd = None;
                if (self.active_channel.starts_with('#') || self.active_channel.starts_with('&'))
                    && !crate::slash::is_bulletin(&self.active_channel)
                {
                    let current_prio = self
                        .status
                        .as_ref()
                        .map(|s| s.prio_for_channel(&self.active_channel).to_string())
                        .unwrap_or_else(|| "routine".into());
                    ui.add_space(4.0);
                    if let Some(next) = prio_pick(ui, &current_prio) {
                        prio_cmd = Some(format!("/prio {next}"));
                    }
                }
                if let Some(cmd) = prio_cmd {
                    self.send_cmd(&cmd);
                }
                ui.label(
                    RichText::new(
                        "Amateur radio cannot hide message text on RF. Closed channels are invite lists; hub traffic is TLS.",
                    )
                    .color(DIM)
                    .font(FontId::monospace(11.0)),
                );
                if self.show_key {
                    ui.add_space(4.0);
                    mark_key(ui);
                }
                if in_direct {
                    ui.label(
                        RichText::new(
                            "Direct chat: only this station is addressed. Lines here clear when the app restarts; the station keeps its copy.",
                        )
                        .color(DIM)
                        .font(FontId::monospace(11.0)),
                    );
                } else if !crate::slash::is_bulletin(&self.active_channel) {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("invite").color(DIM).monospace());
                        ui.add(
                            egui::TextEdit::singleline(&mut self.invite_draft)
                                .desired_width(120.0)
                                .hint_text(placeholder("M0ABC"))
                                .font(FontId::monospace(13.0)),
                        );
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("send invite").color(ACCENT).monospace(),
                                )
                                .fill(Color32::TRANSPARENT)
                                .stroke(hairline(ACCENT)),
                            )
                            .clicked()
                        {
                            self.invite_to_current();
                        }
                    });
                    let people = self
                        .members
                        .get(&self.active_channel)
                        .cloned()
                        .unwrap_or_default();
                    if !people.is_empty() {
                        ui.label(
                            RichText::new(format!("members {}", people.join(" ")))
                                .color(PURPLE)
                                .font(FontId::monospace(12.0)),
                        );
                    }
                } else {
                    ui.label(
                        RichText::new("anyone on the network can read #bulletin")
                            .color(DIM)
                            .font(FontId::monospace(11.0)),
                    );
                }
                let mut heard_click: Option<String> = None;
                if let Some(s) = &self.status {
                    let ch = self.active_channel.clone();
                    let rows: Vec<&crate::status::HeardBrief> = {
                        let ch_buf = ch.starts_with('#') || ch.starts_with('&');
                        let filtered: Vec<_> = s
                            .heard
                            .iter()
                            .filter(|h| {
                                if ch_buf {
                                    h.channels.iter().any(|c| c.eq_ignore_ascii_case(&ch))
                                        || h.channels.is_empty()
                                } else {
                                    h.callsign.eq_ignore_ascii_case(&ch)
                                }
                            })
                            .collect();
                        if filtered.is_empty() {
                            s.heard.iter().collect()
                        } else {
                            filtered
                        }
                    };
                    let rows = rows.into_iter().take(16).collect::<Vec<_>>();
                    if !rows.is_empty() {
                        ui.add_space(4.0);
                        ui.label(RichText::new("stations").color(DIM).monospace());
                        for h in rows {
                            let row = ui
                                .add(
                                    egui::Label::new(
                                        // Same word as the line tags ([net] [rf] [lan]).
                                        RichText::new(format!(
                                            "{} [{}]",
                                            h.callsign,
                                            match h.band_tag() {
                                                "inet" => "net",
                                                tag => tag,
                                            }
                                        ))
                                        .color(ACCENT)
                                        .font(FontId::monospace(12.0)),
                                    )
                                    .sense(egui::Sense::click()),
                                )
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .on_hover_text(format!("open a private chat with {}", h.callsign));
                            if row.clicked() {
                                heard_click = Some(h.callsign.clone());
                            }
                        }
                    }
                }
                if let Some(call) = heard_click {
                    self.heard_clicked(&call);
                }
                ui.add_space(6.0);
                let active = self.active_channel.clone();
                let panel_top = ui.max_rect().top();
                let mut input_rect: Option<egui::Rect> = None;
                ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                    ui.add_space(6.0);
                    // As tall as the text in the box (#365 rc4), so a row
                    // laid out bottom-up is not cut off below.
                    let row_h = chat_input_height(
                        ui,
                        &self.draft,
                        ui.available_width() - 110.0,
                        &FontId::monospace(14.0),
                    )
                    .max(28.0);
                    ui.allocate_ui_with_layout(
                        egui::vec2(ui.available_width(), row_h),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                        ui.label(
                            RichText::new("$")
                                .color(ACCENT)
                                .font(FontId::monospace(14.0)),
                        );
                        let width = ui.available_width() - 90.0;
                        let resp = chat_input(
                            ui,
                            &mut self.draft,
                            width,
                            placeholder(if in_direct {
                                "direct message, or /commands"
                            } else {
                                "message in this channel, or /join /invite /part"
                            }),
                            FontId::monospace(14.0),
                            true,
                        );
                        if enter {
                            resp.request_focus();
                        }
                        // egui hands back the text area; the drawn box is
                        // the margin wider on each side.
                        input_rect = Some(resp.rect + INPUT_MARGIN);
                        if ui
                            .add(
                                egui::Button::new(RichText::new("send").color(ACCENT).monospace())
                                    .fill(Color32::TRANSPARENT)
                                    .stroke(hairline(ACCENT))
                                    .min_size(egui::vec2(72.0, 28.0)),
                            )
                            .clicked()
                        {
                            self.send_chat();
                            resp.request_focus();
                        }
                    });
                    ui.add_space(4.0);
                    ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                        egui::ScrollArea::vertical()
                            .stick_to_bottom(true)
                            .auto_shrink([false, false])
                            // A drag selects text (#365 rc4); the wheel and
                            // the bar scroll.
                            .drag_to_scroll(false)
                            .show(ui, |ui| {
                                ui.style_mut().interaction.selectable_labels = true;
                                let show_snr =
                                    self.status.as_ref().map(|s| s.show_snr).unwrap_or(true);
                                let mut open_folder_of: Option<String> = None;
                                let mut cancel_file: Option<String> = None;
                                for line in &self.chat {
                                    if !line.channel.is_empty()
                                        && !line.channel.eq_ignore_ascii_case(&active)
                                    {
                                        continue;
                                    }
                                    if line.sys {
                                        ui.label(
                                            RichText::new(&line.text).color(PURPLE).monospace(),
                                        );
                                    } else {
                                        let mine =
                                            line.nick.eq_ignore_ascii_case(&self.callsign);
                                        ui.horizontal_wrapped(|ui| {
                                            if !line.when.is_empty() {
                                                ui.label(
                                                    RichText::new(&line.when)
                                                        .color(DIM)
                                                        .monospace(),
                                                )
                                                .on_hover_text(format!(
                                                    "received {}",
                                                    line.when
                                                ));
                                            }
                                            ui.label(
                                                RichText::new(format!("[{}]", line.nick))
                                                    .color(if mine { ORANGE } else { CALL_CYAN })
                                                    .monospace(),
                                            );
                                            match crate::chat_line::saved_file(&line.text) {
                                                // A received file: the path opens its folder
                                                // (never the file itself, which could be a program).
                                                Some((lead, path)) => {
                                                    ui.label(
                                                        RichText::new(lead.trim_end()).color(FG).monospace(),
                                                    );
                                                    let link = ui
                                                        .link(
                                                            RichText::new(path)
                                                                .color(ACCENT)
                                                                .monospace()
                                                                .underline(),
                                                        )
                                                        .on_hover_text("open the folder it is in");
                                                    if link.clicked() {
                                                        open_folder_of = Some(path.to_string());
                                                    }
                                                }
                                                None => {
                                                    if let Some(mark) = group_mark(line) {
                                                        ui.label(
                                                            RichText::new(mark.0)
                                                                .color(match mark.1 {
                                                                    crate::chat_line::FooterTone::Missing => RED,
                                                                    _ => AMBER,
                                                                })
                                                                .monospace(),
                                                        );
                                                    }
                                                    // Still waiting for its receipt:
                                                    // pale gold (#403).
                                                    let body = if crate::chat_line::unconfirmed(
                                                        line,
                                                        &self.callsign,
                                                    ) {
                                                        PENDING
                                                    } else {
                                                        FG
                                                    };
                                                    ui.label(
                                                        RichText::new(shown_text(ui, &line.text))
                                                            .color(body)
                                                            .monospace(),
                                                    );
                                                }
                                            }
                                            if !line.progress.is_empty() {
                                                ui.label(
                                                    RichText::new(&line.progress)
                                                        .color(GREEN)
                                                        .monospace(),
                                                )
                                                .on_hover_text(if mine {
                                                    "pieces the far station has receipted"
                                                } else {
                                                    "pieces received so far"
                                                });
                                                if file_cancellable(line, mine)
                                                    && ui
                                                        .add(hair_btn("Cancel", PURPLE))
                                                        .on_hover_text(FILE_CANCEL_HINT)
                                                        .clicked()
                                                {
                                                    cancel_file = Some(line.msgid.clone());
                                                }
                                            }
                                            if !line.via.is_empty() {
                                                ui.label(
                                                    RichText::new(crate::store::via_bracket(
                                                        &line.via,
                                                    ))
                                                    .color(via_color(&line.via))
                                                    .monospace(),
                                                )
                                                .on_hover_text(crate::store::via_hint(&line.via));
                                            }
                                            if let Some(db) = line.snr.filter(|_| show_snr) {
                                                ui.label(
                                                    RichText::new(format!("{db:.0} dB"))
                                                        .color(DIM)
                                                        .monospace(),
                                                )
                                                .on_hover_text(SNR_HINT);
                                            }
                                            if mine && !line.ticks.is_empty() {
                                                ui.label(
                                                    RichText::new(&line.ticks)
                                                        .color(tick_color(&line.ticks))
                                                        .monospace(),
                                                )
                                                .on_hover_text(tick_hint(&line.ticks));
                                            }
                                            if mine && line.tries > 0 {
                                                ui.label(
                                                    RichText::new(crate::store::tries_bracket(
                                                        line.tries,
                                                    ))
                                                    .color(DIM)
                                                    .monospace(),
                                                )
                                                .on_hover_text(format!(
                                                    "sent {} time{} over radio",
                                                    line.tries,
                                                    if line.tries == 1 { "" } else { "s" }
                                                ));
                                            }
                                            // On the marks line, after them (#365 rc4).
                                            group_footer_label(
                                                ui,
                                                line,
                                                [AMBER, GREEN, RED],
                                                FontId::monospace(13.0),
                                            );
                                        });
                                    }
                                }
                                if let Some(path) = open_folder_of {
                                    let path = std::path::Path::new(&path);
                                    if let Some(dir) = path.parent() {
                                        let _ = open::that(dir);
                                    }
                                }
                                if let Some(id) = cancel_file {
                                    self.send_cmd(&format!("/radio filecancel {id}"));
                                }
                            });
                    });
                });
                self.paint_slash_palette(ui, input_rect, panel_top, &suggestions, palette_h);
            });
        self.sync_tray();
        paint_scan(ctx);
    }
}

impl GuiApp {
    /// The setup page: Save and start bar and the form (first run, or the
    /// setup link). Both layouts show it.
    fn paint_setup(&mut self, ctx: &egui::Context, fill: Color32) {
        self.poll_hardware_probe();
        let reopened = self.configured();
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
                                RichText::new("Save and start").color(ACCENT).monospace(),
                            )
                            .fill(Color32::TRANSPARENT)
                            .stroke(hairline(ACCENT)),
                        )
                        .clicked()
                    {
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
                    if reopened
                        && ui
                            .add(
                                egui::Button::new(RichText::new("Back").color(DIM).monospace())
                                    .fill(Color32::TRANSPARENT)
                                    .stroke(hairline(LINE)),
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
                        ui.label(RichText::new(&self.error).color(ORANGE));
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
                        // chosen radio's settings left, the radio list right (#232).
                        if ui.available_width() >= SETUP_TWO_COLUMNS_PX {
                            ui.columns(2, |cols| {
                                self.setup_identity_ui(&mut cols[0]);
                                cols[0].add_space(8.0);
                                self.setup_details_ui(&mut cols[0]);
                                self.setup_radio_list_ui(&mut cols[1]);
                            });
                        } else {
                            self.setup_identity_ui(ui);
                            self.setup_radio_list_ui(ui);
                            self.setup_details_ui(ui);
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
            .frame(chrome(TOPBAR))
            .show(ctx, |ui| {
                ui.label(
                    RichText::new("Radio mode drops hub chat. Messages stay on RF. The map still updates if telemetry is on.")
                        .color(FG)
                        .monospace(),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("Confirm").color(ORANGE).monospace(),
                            )
                            .fill(Color32::TRANSPARENT)
                            .stroke(hairline(ORANGE)),
                        )
                        .clicked()
                    {
                        self.send_cmd("/mode radio confirm");
                        self.confirm_radio = false;
                    }
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("Cancel").color(PURPLE).monospace(),
                            )
                            .fill(Color32::TRANSPARENT)
                            .stroke(hairline(LINE)),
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
        egui::Area::new(egui::Id::new("slash_palette_popup"))
            .order(egui::Order::Foreground)
            .fixed_pos(egui::pos2(input.left(), input.top() - height - 4.0))
            .show(ui.ctx(), |ui| {
                egui::Frame::none()
                    .fill(SHELL)
                    .stroke(hairline(ACCENT))
                    .inner_margin(egui::Margin::same(PALETTE_PAD))
                    .show(ui, |ui| {
                        ui.set_width(width);
                        ui.set_max_height(height);
                        ui.label(
                            RichText::new("tab complete  ·  ↑↓ pick  ·  enter run")
                                .color(DIM)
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
                                    let color = if selected { ORANGE } else { PURPLE };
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
        if let Some(s) = pick {
            self.apply_suggestion(&s, true);
        }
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
            Some(m) => format!("WeeChat Radio — {}", m.as_str()),
            None => "WeeChat Radio — station stopped".into(),
        };
        if let Some(tray) = &self.tray {
            let _ = tray.set_icon(Some(icon));
            let _ = tray.set_tooltip(Some(tip.as_str()));
        }
    }
}

fn kv(ui: &mut egui::Ui, k: &str, v: &str, color: Color32) {
    kv_tip(ui, k, v, color, None);
}

fn station_key(ui: &mut egui::Ui, k: &str) {
    ui.add_sized(
        [56.0, ui.spacing().interact_size.y],
        egui::Label::new(RichText::new(k).color(DIM).monospace()),
    );
}

/// A station value, left-aligned with the text in the MODE and PRESET pickers
/// above and below it (centred values zig-zagged down the panel).
fn station_value(ui: &mut egui::Ui, text: RichText) {
    let size = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
    ui.allocate_ui_with_layout(
        size,
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.add_space(6.0);
            ui.add(egui::Label::new(text).truncate());
        },
    );
}

fn kv_tip(ui: &mut egui::Ui, k: &str, v: &str, color: Color32, tip: Option<&str>) {
    let inner = ui.horizontal(|ui| {
        station_key(ui, k);
        station_value(ui, RichText::new(v).color(color).monospace());
    });
    if let Some(tip) = tip {
        let resp = ui.interact(
            inner.response.rect,
            ui.id().with(("kv_tip", k)),
            egui::Sense::hover(),
        );
        hover_tip(&resp, tip);
    }
}

fn schedule_row(
    ui: &mut egui::Ui,
    k: &str,
    lane: &crate::status::DueLane,
    color: Color32,
    tip: &str,
) {
    let inner = ui.horizontal(|ui| {
        station_key(ui, k);
        let h = ui.spacing().interact_size.y;
        let pie = 18.0;
        let (rect, _) = ui.allocate_exact_size(egui::vec2(pie, h), egui::Sense::hover());
        paint_due_ring(ui.painter(), rect.center(), 6.5, lane, color);
        station_value(ui, RichText::new(&lane.label).color(color).monospace());
    });
    let resp = ui.interact(
        inner.response.rect,
        ui.id().with(("schedule", k)),
        egui::Sense::hover(),
    );
    hover_tip(&resp, tip);
}

fn paint_due_ring(
    painter: &egui::Painter,
    c: egui::Pos2,
    r: f32,
    lane: &crate::status::DueLane,
    color: Color32,
) {
    painter.circle_stroke(c, r, Stroke::new(1.6_f32, LINE));
    if !lane.live {
        return;
    }
    let pulse = if lane.frac < 0.08 {
        0.55 + 0.45 * (crate::status::unix_now_f64() * 5.0).sin().abs() as f32
    } else {
        1.0
    };
    let stroke = Stroke::new(2.2_f32, with_opacity(color, pulse));
    paint_remaining_arc(painter, c, r, lane.frac, stroke);
    if lane.frac < 0.08 {
        painter.circle_filled(c, 2.2, with_opacity(color, pulse));
    }
}

fn paint_remaining_arc(painter: &egui::Painter, c: egui::Pos2, r: f32, frac: f32, stroke: Stroke) {
    let frac = frac.clamp(0.0, 1.0);
    if frac < 0.02 {
        return;
    }
    let n = 48;
    let sweep = frac * std::f32::consts::TAU;
    let mut pts = Vec::with_capacity(n + 1);
    for i in 0..=n {
        let t = i as f32 / n as f32;
        let ang = -std::f32::consts::FRAC_PI_2 - t * sweep;
        pts.push(egui::pos2(c.x + r * ang.cos(), c.y + r * ang.sin()));
    }
    for w in pts.windows(2) {
        painter.line_segment([w[0], w[1]], stroke);
    }
}

/// Faint target zones behind the IN meter (#241): too quiet, good, noisy
/// (HF level busy test), too hot.
const ZONE_GOOD: Color32 = Color32::from_rgb(23, 61, 31);
const ZONE_BUSY: Color32 = Color32::from_rgb(61, 52, 22);
const ZONE_HOT: Color32 = Color32::from_rgb(74, 36, 24);

/// The colour of the station's word for the receive level (#241).
fn word_color(word: &str) -> Color32 {
    match word {
        "good" => GREEN,
        "high" | "noisy" => AMBER,
        "clipping" => RED,
        _ => DIM,
    }
}

/// The IN meter (#241): the level over its target zones in the colour of
/// the station's word, with the last half second's peak as a tick. Without
/// a live level (Windows, an older modem73) it is the plain meter.
fn input_meter_row(ui: &mut egui::Ui, s: &StatusSnapshot) {
    let live = crate::presets::audio_meter_live(&s.audio_label);
    if s.audio_in_word.is_empty() || !live {
        audio_meter_row(
            ui,
            "IN",
            s.audio_in_db,
            live,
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
        station_key(ui, "IN");
        let h = ui.spacing().interact_size.y;
        let db_w = 36.0;
        let gap = ui.spacing().item_spacing.x;
        let bar_w = (ui.available_width() - gap - db_w).max(28.0);
        let (rect, _) = ui.allocate_exact_size(egui::vec2(bar_w, h), egui::Sense::hover());
        let bar = egui::Rect::from_center_size(
            rect.center(),
            egui::vec2(rect.width(), (h - 6.0).clamp(8.0, 12.0)),
        );
        let x_of = |db: f32| bar.left() + bar.width() * crate::presets::audio_level_frac(db);
        let painter = ui.painter();
        painter.rect_filled(bar, 0.0, LINE);
        for (a, b, c) in [
            (low, good, ZONE_GOOD),
            (good, HIGH_DB, ZONE_BUSY),
            (HIGH_DB, 0.0, ZONE_HOT),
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
                egui::Stroke::new(1.5_f32, FG),
            );
        }
        ui.add_sized(
            [db_w, h],
            egui::Label::new(
                RichText::new(format!("{:.0}", s.audio_in_db))
                    .color(color)
                    .monospace(),
            ),
        );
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

/// A level knob (#241; a knob since 2026-11-06, Tobias): drag up or right
/// to turn it up, scroll to step it, double-click for 0 dB. The value sits
/// in the middle of the dial. Returns the value to send once the operator
/// lets go of it.
fn level_knob(
    ui: &mut egui::Ui,
    k: &str,
    held: &mut Option<(f32, Instant)>,
    now_db: f32,
    range: std::ops::RangeInclusive<f32>,
    step: f64,
    tip: &str,
) -> Option<f32> {
    use std::f32::consts::PI;
    let (lo, hi) = (*range.start(), *range.end());
    let snap = |v: f32| (((v as f64 / step).round() * step) as f32).clamp(lo, hi);
    let mut v = match *held {
        Some((v, at)) if at.elapsed() < Duration::from_secs(4) => v,
        _ => now_db,
    }
    .clamp(lo, hi);
    let mut send = None;
    let r = 21.0;
    let inner = ui.vertical(|ui| {
        ui.set_width(2.0 * r + 30.0);
        let (rect, resp) = ui.allocate_exact_size(
            egui::vec2(2.0 * r + 30.0, 2.0 * r + 10.0),
            egui::Sense::click_and_drag(),
        );
        // A full turn of the dial is about 160 px of drag.
        if resp.dragged() {
            let d = resp.drag_delta();
            v = (v + (d.x - d.y) * (hi - lo) / 160.0).clamp(lo, hi);
            *held = Some((v, Instant::now()));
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
        let c = rect.center();
        let frac = ((v - lo) / (hi - lo)).clamp(0.0, 1.0);
        // 0 sits at 7 o'clock, full at 5 o'clock, like a radio's knob.
        let at = |f: f32, rad: f32| {
            let a = (225.0 - 270.0 * f) * PI / 180.0;
            c + egui::vec2(a.cos(), -a.sin()) * rad
        };
        let arc = |from: f32, to: f32| -> Vec<egui::Pos2> {
            let n = 48;
            (0..=n)
                .map(|i| at(from + (to - from) * i as f32 / n as f32, r + 3.0))
                .collect()
        };
        let active = resp.dragged() || resp.hovered();
        let painter = ui.painter();
        painter.add(egui::Shape::line(
            arc(0.0, 1.0),
            egui::Stroke::new(3.0_f32, LINE),
        ));
        if frac > 0.0 {
            painter.add(egui::Shape::line(
                arc(0.0, frac),
                egui::Stroke::new(3.0_f32, ACCENT),
            ));
        }
        painter.circle(
            c,
            r - 2.0,
            Color32::from_rgb(22, 22, 34),
            egui::Stroke::new(1.0_f32, if active { ACCENT } else { LINE }),
        );
        painter.line_segment(
            [at(frac, r - 12.0), at(frac, r - 3.0)],
            egui::Stroke::new(2.5_f32, FG),
        );
        painter.text(
            c,
            egui::Align2::CENTER_CENTER,
            format!("{v:.1}"),
            egui::FontId::monospace(10.0),
            if resp.dragged() { FG } else { PURPLE },
        );
        ui.vertical_centered(|ui| {
            ui.label(RichText::new(k).color(DIM).monospace().size(10.0));
        });
        resp
    });
    hover_tip(
        &inner.inner,
        format!("{k} {v:.1} dB. Drag up or right to raise, scroll to step, double-click for 0 dB. {tip}"),
    );
    send
}

/// How far the mail gateway search has got, for the MAIL GW bar: lit
/// segments (of [`MAIL_GW_STEPS`]) and their colour. Read from the status
/// line, so the line itself can go in the hover tip.
fn mail_gw_stage(line: &str) -> (usize, Color32) {
    if line.starts_with("Auto: not asked") {
        (0, DIM)
    } else if line.starts_with("Auto: asking") {
        (1, PURPLE)
    } else if line.starts_with(crate::mail::pick::NO_GATEWAY_HEARD) || line.starts_with("Radio+") {
        (MAIL_GW_STEPS, ORANGE)
    } else {
        // Auto picked a gateway, or one is typed in setup.
        (MAIL_GW_STEPS, GREEN)
    }
}

/// Ask, heard, ready.
const MAIL_GW_STEPS: usize = 3;

/// MAIL GW as a segmented bar the length of the meters (Tobias 2026-11-06):
/// grey = not asked yet, one purple = asking, all green = gateway ready,
/// all orange = no gateway. The words are in the hover tip.
fn mail_gw_row(ui: &mut egui::Ui, line: &str) {
    let inner = ui.horizontal(|ui| {
        station_key(ui, "MAIL GW");
        let h = ui.spacing().interact_size.y;
        let db_w = 36.0;
        let gap = ui.spacing().item_spacing.x;
        let bar_w = (ui.available_width() - gap - db_w).max(28.0);
        let (rect, _) = ui.allocate_exact_size(egui::vec2(bar_w, h), egui::Sense::hover());
        let bar = egui::Rect::from_center_size(
            rect.center(),
            egui::vec2(rect.width(), (h - 8.0).clamp(6.0, 10.0)),
        );
        let (lit, color) = mail_gw_stage(line);
        let seg_gap = 3.0;
        let seg_w = (bar.width() - seg_gap * (MAIL_GW_STEPS as f32 - 1.0)) / MAIL_GW_STEPS as f32;
        let painter = ui.painter();
        for i in 0..MAIL_GW_STEPS {
            let x0 = bar.left() + i as f32 * (seg_w + seg_gap);
            let seg = egui::Rect::from_min_max(
                egui::pos2(x0, bar.top()),
                egui::pos2(x0 + seg_w, bar.bottom()),
            );
            painter.rect_filled(seg, 0.0, if i < lit { color } else { LINE });
        }
        ui.add_space(db_w);
    });
    let resp = ui.interact(
        inner.response.rect,
        ui.id().with("mail_gw_bar"),
        egui::Sense::hover(),
    );
    hover_tip(
        &resp,
        format!("Mail gateway: {}. Grey: not asked yet; one purple segment: asking; all green: gateway ready; all orange: no gateway.", line.trim_end_matches(['…', '.'])),
    );
}

fn audio_meter_row(ui: &mut egui::Ui, k: &str, db: f32, live: bool, tip: &str) {
    let inner = ui.horizontal(|ui| {
        station_key(ui, k);
        let h = ui.spacing().interact_size.y;
        let db_w = 36.0;
        // Leave room for the gap before the dB label too. Without it the row
        // overflows, egui widens the panel, and the next meter's bar is longer.
        let gap = ui.spacing().item_spacing.x;
        let bar_w = (ui.available_width() - gap - db_w).max(28.0);
        let (rect, _) = ui.allocate_exact_size(egui::vec2(bar_w, h), egui::Sense::hover());
        let bar = egui::Rect::from_center_size(
            rect.center(),
            egui::vec2(rect.width(), (h - 8.0).clamp(6.0, 10.0)),
        );
        let painter = ui.painter();
        painter.rect_filled(bar, 0.0, LINE);
        let show = live && !crate::presets::audio_level_idle(db);
        let frac = if show {
            crate::presets::audio_level_frac(db)
        } else {
            0.0
        };
        if frac > 0.01 {
            let zones = [
                (0.00, 0.66, GREEN),
                (0.66, 0.88, PURPLE),
                (0.88, 1.00, ORANGE),
            ];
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
                    0.0,
                    color,
                );
            }
        }
        let db_text = if show {
            format!("{db:.0}")
        } else {
            "—".into()
        };
        let db_color = if !show {
            if live {
                DIM
            } else {
                ORANGE
            }
        } else if db > -3.0 {
            ORANGE
        } else if db < -35.0 {
            DIM
        } else {
            GREEN
        };
        ui.add_sized(
            [db_w, h],
            egui::Label::new(RichText::new(db_text).color(db_color).monospace()),
        );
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

fn setup_group_label(ui: &mut egui::Ui, text: &str) {
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.add_space(20.0);
        ui.label(RichText::new(text).color(DIM).font(FontId::monospace(11.0)));
    });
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
        ui.label(RichText::new(label).color(DIM));
        if !devices.is_empty() {
            let shown = if value.is_empty() {
                "(system default)".to_string()
            } else {
                value.clone()
            };
            egui::ComboBox::from_id_salt(salt)
                .selected_text(shown)
                .width(280.0)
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
                .desired_width(200.0)
                .hint_text(placeholder(hint)),
        );
    });
}

/// The HELP header: click to open or close the keys and commands list.
/// Returns true when clicked.
fn help_toggle(ui: &mut egui::Ui, open: bool) -> bool {
    let text = if open {
        "▾ HELP · keys and commands"
    } else {
        "▸ HELP · keys and commands"
    };
    ui.add(
        egui::Label::new(
            RichText::new(text)
                .color(PURPLE)
                .font(FontId::monospace(11.0)),
        )
        .sense(egui::Sense::click()),
    )
    .on_hover_text(if open {
        "Close help and show the station"
    } else {
        "Open the keys and commands list"
    })
    .clicked()
}

fn cheat_line(ui: &mut egui::Ui, key: &str, tip: &str) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!("{key:11}"))
                .color(PURPLE)
                .font(FontId::monospace(10.0)),
        );
        ui.add(
            egui::Label::new(RichText::new(tip).color(DIM).font(FontId::monospace(10.0))).wrap(),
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
    cheat_line(ui, "CALL", "1:1 — type their callsign");
    cheat_line(ui, "FREQ", "dial radio to match");
    cheat_line(ui, "MODE", "internet / RF / both");
    cheat_line(ui, "TOWER", "map pin in internet-radio");
    cheat_line(ui, "[tx] [ok]", "sent / delivered");
    cheat_line(ui, "RF", "always plaintext");
    cheat_line(ui, "hub", "TLS to the map");
    cheat_line(ui, "close", "hides to the tray");
    cheat_line(ui, "quit", "stops station + beacon");
    cheat_line(ui, "setup", "toolbar → change radio");
    ui.add_space(2.0);
    ui.label(
        RichText::new("#bulletin is public · closed = invite list")
            .color(DIM)
            .font(FontId::monospace(9.0)),
    );
}

/// Draws a picker's key: classic's [`station_key`] or the modem73 layout's
/// own left-aligned key column.
type KeyFn = fn(&mut egui::Ui, &str);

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
            .selected_text(
                RichText::new(current.as_str())
                    .color(mode_color(current))
                    .monospace(),
            )
            .width(w)
            .truncate()
            .show_ui(ui, |ui| {
                ui.set_min_width(w.max(160.0));
                for m in Mode::all() {
                    let row = ui.selectable_label(
                        m == current,
                        RichText::new(m.as_str()).color(mode_color(m)).monospace(),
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
        let color = if on { GREEN } else { DIM };
        let btn = ui.add_sized(
            [w, h],
            egui::Button::new(RichText::new(label).color(color).monospace())
                .fill(Color32::TRANSPARENT)
                .stroke(hairline(if on { GREEN } else { LINE })),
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
    hover_tip(
        &resp,
        "While internet-radio is on, show this station as a tower on the public map with its frequency beside the icon.",
    );
    flipped
}

/// The BT FAST row (QA #392): experimental vhf-fast over Bluetooth audio.
/// Shown only on a Bluetooth audio radio. Returns the `/btfast` command when
/// the operator flips it. While on, a one-line warning sits under it.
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
        let color = if on { warn } else { DIM };
        let btn = ui.add_sized(
            [w, h],
            egui::Button::new(RichText::new(label).color(color).monospace())
                .truncate()
                .fill(Color32::TRANSPARENT)
                .stroke(hairline(if on { warn } else { LINE })),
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
    hover_tip(
        &resp,
        format!(
            "{} hf-good stays refused. Saved in wcr.toml as [modem] experimental_bt_vhf_fast.",
            crate::btaudio::VHF_FAST_WARNING
        ),
    );
    chosen
}

/// The FILES row (QA #365): how a file in a direct chat goes out. Shown
/// on the presets that carry files. Returns the command to send.
fn file_send_row(ui: &mut egui::Ui, s: &StatusSnapshot, key: KeyFn) -> Option<String> {
    let preset = Preset::parse(&s.preset)?;
    if !s.tnc.is_empty() || !crate::proto::file::preset_allows(preset) {
        return None;
    }
    let mut rf = crate::config::RfConfig::default();
    if !s.file_send.is_empty() {
        let _ = rf.set_file_send(&s.file_send);
    }
    let current = rf.file_send_word(preset);
    let mut chosen = None;
    let inner = ui.horizontal(|ui| {
        key(ui, "FILES");
        let w = row_width(ui);
        egui::ComboBox::from_id_salt("file_send_pick")
            .selected_text(RichText::new(&current).color(PURPLE).monospace())
            .width(w)
            .truncate()
            .show_ui(ui, |ui| {
                ui.set_min_width(w.max(160.0));
                for c in crate::config::FILE_SEND_CHOICES {
                    let row = ui.selectable_label(
                        rf.file_send == c,
                        RichText::new(c).color(PURPLE).monospace(),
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
    });
    let resp = ui.interact(
        inner.response.rect,
        ui.id().with("file_send_row"),
        egui::Sense::hover(),
    );
    hover_tip(
        &resp,
        "How a file in a direct chat goes out. Saved in wcr.toml as [rf] file_send.",
    );
    chosen
}

/// The RADIO row (QA #365): handheld, mobile or base, for rests between
/// long blocks of TX. Off on a hardware TNC. Returns the command to send.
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
        let label = if on {
            "\u{1f512} on by default"
        } else {
            "\u{1f513} off by default"
        };
        let color = if on { ACCENT } else { DIM };
        let btn = ui.add_sized(
            [w, h],
            egui::Button::new(RichText::new(label).color(color).monospace())
                .truncate()
                .fill(Color32::TRANSPARENT)
                .stroke(hairline(if on { ACCENT } else { LINE })),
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
    hover_tip(
        &resp,
        "Whether new direct chats and Radio+ mail start encrypted. Each chat and each new mail has its own padlock too. Groups stay plain. Saved in wcr.toml as [encryption] default_on.",
    );
    chosen
}

/// The warning shown before anything is encrypted. True once accepted.
fn encryption_warning(ctx: &egui::Context, open: &mut bool) -> bool {
    let mut accepted = false;
    egui::Window::new(
        RichText::new("Encryption and your licence")
            .color(ORANGE)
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
                .add(hair_btn("I understand, switch on", ORANGE))
                .clicked()
            {
                accepted = true;
                *open = false;
            }
            if ui.add(hair_btn("Cancel", PURPLE)).clicked() {
                *open = false;
            }
        });
    });
    accepted
}

fn duty_row(ui: &mut egui::Ui, s: &StatusSnapshot, key: KeyFn) -> Option<String> {
    if !s.tnc.is_empty() {
        return None;
    }
    let mut rf = crate::config::RfConfig::default();
    if !s.duty.is_empty() {
        let _ = rf.set_duty(&s.duty);
    }
    let mut chosen = None;
    let inner = ui.horizontal(|ui| {
        key(ui, "RADIO");
        let w = row_width(ui);
        egui::ComboBox::from_id_salt("duty_pick")
            .selected_text(RichText::new(&rf.duty).color(PURPLE).monospace())
            .width(w)
            .truncate()
            .show_ui(ui, |ui| {
                ui.set_min_width(w.max(160.0));
                for c in crate::config::DUTY_CHOICES {
                    let row = ui
                        .selectable_label(rf.duty == c, RichText::new(c).color(PURPLE).monospace());
                    hover_tip(&row, &crate::config::duty_help(c));
                    if row.clicked() && rf.duty != c {
                        chosen = Some(format!("/duty {c}"));
                    }
                }
            });
    });
    let resp = ui.interact(
        inner.response.rect,
        ui.id().with("duty_row"),
        egui::Sense::hover(),
    );
    hover_tip(
        &resp,
        "Radio type. A handheld rests 20 s after each 2 min block of mail TX so it does not heat-fade, a mobile 10 s, a base not at all. Saved in wcr.toml as [rf] duty.",
    );
    chosen
}

fn preset_pick(ui: &mut egui::Ui, s: &StatusSnapshot, key: KeyFn) -> Option<String> {
    let current = s.preset.as_str();
    let shown = Preset::parse(current).map_or_else(|| current.to_string(), |p| s.preset_label(p));
    let mut chosen = None;
    ui.horizontal(|ui| {
        key(ui, "PRESET");
        let w = row_width(ui);
        egui::ComboBox::from_id_salt("preset_pick")
            .selected_text(RichText::new(shown).color(PURPLE).monospace())
            .width(w)
            .truncate()
            .show_ui(ui, |ui| {
                ui.set_min_width(w.max(160.0));
                for p in s.offered_presets() {
                    let value = p.as_str();
                    let row = ui.selectable_label(
                        value == current,
                        RichText::new(s.preset_label(p)).color(PURPLE).monospace(),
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
    });
    chosen
}

/// Calling-frequency picker. Returns the selected row when the operator picks one.
fn freq_pick(
    ui: &mut egui::Ui,
    current_khz: u32,
    source: &str,
    last: Option<crate::band::CallingFreq>,
    key: KeyFn,
) -> Option<crate::band::CallingFreq> {
    let options = crate::band::calling_freqs();
    let current_row = last
        .filter(|c| c.khz == current_khz)
        .or_else(|| options.iter().copied().find(|c| c.khz == current_khz));
    let mut selected = current_row;
    let current_label = if current_khz == 0 {
        "set frequency…".to_string()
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
        key(ui, "FREQ");
        let w = row_width(ui);
        let popup_id = ui.make_persistent_id("freq_pick_popup");
        // Text left-aligned like the MODE and PRESET pickers' (a button
        // places its text by the layout it sits in).
        let button = ui
            .with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_max_width(w);
                ui.add(
                    egui::Button::new(
                        RichText::new(format!("{current_label}  ▾"))
                            .color(if current_khz == 0 { DIM } else { PURPLE })
                            .monospace(),
                    )
                    .wrap_mode(egui::TextWrapMode::Truncate)
                    .min_size(egui::vec2(w, ui.spacing().interact_size.y)),
                )
            })
            .inner;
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
                            ui.label(RichText::new(label).color(PURPLE).monospace());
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
                .color(DIM)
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
    ui.label(RichText::new(title).color(DIM).monospace());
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
            ui.label(RichText::new(last_region).color(ACCENT).small().monospace());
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
        RichText::new(c.list_label()).color(PURPLE).monospace(),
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
        ui.label(RichText::new("priority").color(DIM).monospace());
        let combo = egui::ComboBox::from_id_salt("chan_prio_pick")
            .selected_text(RichText::new(&selected).color(ORANGE).monospace())
            .width(120.0)
            .show_ui(ui, |ui| {
                for level in levels {
                    let row = ui.selectable_label(
                        selected == level,
                        RichText::new(level).color(ORANGE).monospace(),
                    );
                    hover_tip(
                        &row,
                        match level {
                            "routine" => "Default TTL 3 hops",
                            "priority" => "Faster relays, TTL 4 — or prefix a line with !",
                            "emergency" => "Double TX on RF, TTL 5 — or prefix !!",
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

fn mode_color(m: Mode) -> Color32 {
    match m {
        Mode::Internet => Color32::from_rgb(0, 229, 255),
        Mode::InternetRadio => GREEN,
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
    let c = mode.map(mode_color).unwrap_or(ACCENT);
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
                        "IP location disagreed — type your Maidenhead square (e.g. IO81UF)".into();
                } else {
                    self.grid_note = "IP location disagreed — kept your grid (verify it)".into();
                }
            }
        }
        self.grid_overwrite = false;
    }

    fn paint_email_nav(&mut self, ui: &mut egui::Ui) {
        if self.callsign.trim().starts_with('~') {
            return;
        }
        let (mode, hub_ok, running, preset_name) = self
            .status
            .as_ref()
            .map(|s| (s.mode, s.hub_ok, true, s.preset.clone()))
            .unwrap_or((Mode::InternetRadio, false, false, String::new()));
        let _ = preset_name;
        let reason = crate::mail::email_block_reason(
            &self.callsign,
            mode,
            &self.mail_gateway_choice(),
            hub_ok,
            running,
        );
        let label = if self.mail_unread > 0 {
            format!("email {}", self.mail_unread)
        } else {
            "email".into()
        };
        if let Some(reason) = reason {
            let resp = nav_link_dim(ui, &label);
            hover_tip(&resp, reason);
        } else if nav_link(ui, &label).clicked() {
            self.center = CenterView::Email;
            self.leave_setup();
        }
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
        module_title(ui, "ON THE AIR", &format!("{} frames", self.traffic.len()));
        ui.label(
            RichText::new(
                "Every frame this station heard or sent, newest first. Read only: to answer a \
                 station, type its callsign in the direct box on live chat.",
            )
            .color(DIM)
            .size(12.0),
        );
        ui.add_space(6.0);
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.traffic.is_empty() {
                    ui.label(
                        RichText::new("Nothing heard or sent since the station started.")
                            .color(DIM),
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
                        "dm" => ACCENT,
                        "bulletin" | "group" => PURPLE,
                        "receipt" => GREEN,
                        "mail" => AMBER,
                        _ => DIM,
                    };
                    let sent = s("dir") == "sent";
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(when).color(DIM).monospace().size(12.0));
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
                                .color(if sent { ORANGE } else { FG })
                                .monospace(),
                        );
                        if let Some(snr) = r["snr"].as_f64() {
                            let c = if snr >= 10.0 {
                                GREEN
                            } else if snr >= 6.0 {
                                AMBER
                            } else {
                                RED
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
                            .color(DIM)
                            .monospace()
                            .size(12.0),
                        );
                    });
                    let text = s("text");
                    if !text.is_empty() {
                        ui.label(RichText::new(text).color(FG));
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
                    let _ = tray.set_tooltip(Some("WeeChat Radio — new mail"));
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
            .frame(chrome(TOPBAR))
            .show(ctx, |ui| {
                ui.set_min_width(420.0);
                ui.label(
                    RichText::new(format!("{}  {}", send.to, send.subject))
                        .color(ACCENT)
                        .monospace(),
                );
                ui.add_space(6.0);
                let color = if bad.is_some() {
                    RED
                } else if step.done && !step.ok {
                    ORANGE
                } else {
                    GREEN
                };
                solid_bar(ui, step.fraction, color);
                ui.add_space(4.0);
                ui.label(RichText::new(&step.label).color(FG).monospace());
                if let Some(st) = &bad {
                    ui.label(RichText::new(&st.reason).color(RED).monospace());
                }
                if step.done {
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.add(hair_btn("OK", ORANGE)).clicked() {
                            close = true;
                        }
                        if bad.as_ref().is_some_and(|st| st.resend)
                            && ui.add(hair_btn("Re-send", ORANGE)).clicked()
                        {
                            resend = true;
                        }
                    });
                } else {
                    ui.label(RichText::new(hold_note).color(DIM).small().monospace());
                    ui.label(
                        RichText::new("Stay on this screen until the send finishes.")
                            .color(DIM)
                            .small()
                            .monospace(),
                    );
                    // QA #365: a long send (big mail on vhf-fast) can stop.
                    if can_cancel {
                        ui.add_space(6.0);
                        if ui.add(hair_btn("Cancel", ORANGE)).clicked() {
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
        .frame(chrome(TOPBAR))
        .show(ctx, |ui| {
            ui.set_min_width(420.0);
            ui.label(
                RichText::new(format!("{}  {}", get.from, get.subject))
                    .color(ACCENT)
                    .monospace(),
            );
            ui.add_space(6.0);
            let color = if step.done && !step.ok { ORANGE } else { GREEN };
            solid_bar(ui, step.fraction, color);
            ui.add_space(4.0);
            ui.label(RichText::new(&step.label).color(FG).monospace());
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if step.done
                    && step.ok
                    && !fetched_id.is_empty()
                    && ui.add(hair_btn("Open", ORANGE)).clicked()
                {
                    open_id = Some(fetched_id.clone());
                }
                if ui
                    .add(hair_btn(if step.done { "OK" } else { "Hide" }, ORANGE))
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
        let mut open = false;
        let mut dismiss = false;
        egui::Area::new(egui::Id::new("mail_new_alert"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::RIGHT_TOP, [-12.0, 44.0])
            .show(ctx, |ui| {
                chrome(TOPBAR).show(ui, |ui| {
                    ui.set_max_width(420.0);
                    ui.horizontal(|ui| {
                        let text = ui
                            .add(
                                egui::Label::new(
                                    RichText::new(new.line()).color(ORANGE).monospace(),
                                )
                                .truncate()
                                .sense(egui::Sense::click()),
                            )
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .on_hover_text("Open this mail");
                        if text.clicked() {
                            open = true;
                        }
                        if ui.add(hair_btn("Open", ORANGE)).clicked() {
                            open = true;
                        }
                        if ui
                            .add(hair_btn("x", DIM))
                            .on_hover_text("Hide this alert")
                            .clicked()
                        {
                            dismiss = true;
                        }
                    });
                });
            });
        if open {
            self.open_mail(&new.id);
        } else if dismiss {
            self.mail_new = None;
        }
    }

    /// The Email screen shows one thing at a time: the folder list, the
    /// opened mail, or the compose form (2026-11-21 email UI review).
    fn paint_email(&mut self, ui: &mut egui::Ui) {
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
        let view = if self.mail_compose {
            MailPane::Compose
        } else if self.mail_open.is_some() {
            MailPane::Read
        } else {
            MailPane::List
        };
        let gear = match view {
            MailPane::List => self.paint_mail_list_bar(ui, mode),
            MailPane::Read => self.paint_mail_read_bar(ui),
            MailPane::Compose => self.paint_mail_compose_bar(ui),
        };
        if let Some(gear) = gear {
            if gear.clicked() {
                self.mail_settings = !self.mail_settings;
            }
            if self.mail_settings {
                self.paint_mail_settings(ui, gear.rect);
            }
        }
        ui.add_space(4.0);
        if !self.mail_toast.is_empty() {
            let color = if self.mail_toast_warn { ORANGE } else { GREEN };
            ui.label(RichText::new(&self.mail_toast).color(color).monospace());
            ui.add_space(4.0);
        }
        match view {
            MailPane::List => self.paint_mail_rows(ui, mode),
            MailPane::Read => {
                if let Some(open) = self.mail_open.clone() {
                    egui::ScrollArea::vertical()
                        .id_salt("mail_read")
                        .auto_shrink([false, false])
                        .show(ui, |ui| self.paint_mail_open(ui, &open, preset));
                }
            }
            MailPane::Compose => self.paint_mail_compose(ui, mode, preset),
        }
        if let Some(confirm) = self.mail_confirm.clone() {
            self.paint_mail_confirm(ui, &confirm, mode, preset);
        }
    }

    /// Folder tabs, Check mail, the address, + New and the settings gear.
    fn paint_mail_list_bar(&mut self, ui: &mut egui::Ui, mode: Mode) -> Option<egui::Response> {
        let addr = crate::mail::wcr_address(&self.callsign);
        ui.horizontal(|ui| {
            for (id, label) in [("inbox", "Inbox"), ("outbox", "Outbox"), ("sent", "Sent")] {
                let on = self.mail_folder == id;
                if ui
                    .selectable_label(on, RichText::new(label).monospace())
                    .clicked()
                {
                    self.mail_folder = id.into();
                    self.mail_open = None;
                    self.mail_toast.clear();
                    // Fetch the new tab's list on the next frame.
                    self.last_mail_poll = Instant::now() - Duration::from_secs(5);
                }
            }
            if mode == Mode::RadioPlus {
                ui.label(
                    RichText::new(format!("waiting {}", self.mail_waiting.len()))
                        .color(DIM)
                        .monospace(),
                );
                if ui.add(hair_btn("Check mail", ORANGE)).clicked() {
                    self.mail_notice.clear();
                    self.mail_toast = "Checking…".into();
                    self.mail_toast_warn = false;
                    let _ = mail_http("POST", "/mail/check", Some("{}"));
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let gear = ui.add(hair_btn("⚙", PURPLE));
                hover_tip(&gear, "Email settings: Copy-to and the mail gateway");
                if ui.add(hair_btn("+ New", GREEN)).clicked() {
                    self.start_compose(String::new(), String::new());
                }
                ui.label(RichText::new(&addr).color(ORANGE).monospace());
                gear
            })
            .inner
        })
        .inner
        .into()
    }

    /// Back to the folder, where this mail is in it, Reply and Delete.
    fn paint_mail_read_bar(&mut self, ui: &mut egui::Ui) -> Option<egui::Response> {
        let open = self.mail_open.clone()?;
        let row = &open.row;
        ui.horizontal(|ui| {
            if ui
                .add(hair_btn(
                    &format!("< {}", folder_name(&self.mail_folder)),
                    PURPLE,
                ))
                .clicked()
            {
                self.mail_open = None;
                self.last_mail_poll = Instant::now() - Duration::from_secs(5);
            }
            if let Some(n) = self.mail_rows.iter().position(|r| r.row.id == row.id) {
                ui.label(
                    RichText::new(format!("{} of {}", n + 1, self.mail_rows.len()))
                        .color(DIM)
                        .monospace(),
                );
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(hair_btn("Delete", RED)).clicked() {
                    self.delete_mail(&row.id);
                }
                if row.folder == "inbox" && ui.add(hair_btn("Reply", ORANGE)).clicked() {
                    self.start_compose(row.from_addr.clone(), reply_subject(&row.subject));
                }
            });
        });
        None
    }

    /// Back to the list (the text stays), the title and the settings gear.
    fn paint_mail_compose_bar(&mut self, ui: &mut egui::Ui) -> Option<egui::Response> {
        ui.horizontal(|ui| {
            if ui.add(hair_btn("< Back", PURPLE)).clicked() && !self.mail_hold {
                self.mail_compose = false;
                self.mail_settings = false;
            }
            let title = if self.mail_subject.starts_with("Re: ") && !self.mail_to.is_empty() {
                "Reply"
            } else {
                "New mail"
            };
            ui.label(
                RichText::new(title)
                    .color(Color32::WHITE)
                    .strong()
                    .monospace(),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let gear = ui.add(hair_btn("⚙", PURPLE));
                hover_tip(&gear, "Email settings: Copy-to and the mail gateway");
                gear
            })
            .inner
        })
        .inner
        .into()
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

    /// The folder's mail, one line each, filling the screen.
    fn paint_mail_rows(&mut self, ui: &mut egui::Ui, mode: Mode) {
        let loading = self.mail_rows_folder != self.mail_folder;
        let rows = if loading {
            Vec::new()
        } else {
            self.mail_rows.clone()
        };
        let waiting = self.mail_folder == "inbox" && mode == Mode::RadioPlus;
        let mut open_id = None;
        let mut delete_id = None;
        egui::ScrollArea::vertical()
            .id_salt("mail_rows")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if rows.is_empty() && !(waiting && !self.mail_waiting.is_empty()) {
                    let empty = if loading { "Loading…" } else { "Nothing here." };
                    ui.label(RichText::new(empty).color(DIM).monospace());
                }
                if waiting {
                    for w in &self.mail_waiting {
                        // Only the header is here; the hub holds the body until Get.
                        let act = mail_list_row(
                            ui,
                            &MailListRow {
                                selected: false,
                                unread: true,
                                when: "",
                                when_full: "Waiting at the hub. Click to Get it.",
                                key: "waiting",
                                label: "Waiting · Get",
                                mark: "",
                                word: &crate::proto::file::human_size(w.bytes),
                                tip: "Only the header is here. Click the line to Get the mail over the radio.",
                                who: &w.from_addr,
                                subject: &w.subject,
                                files: false,
                                can_delete: true,
                            },
                        );
                        if act.opened {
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
                    let who = if outgoing { &row.to_addr } else { &row.from_addr };
                    // The gateway actually used (#275), after the status word.
                    let word = match view.via.last() {
                        Some(v) if outgoing && st.word.is_empty() => format!("via {}", v.gateway),
                        Some(v) if outgoing => format!("{} · via {}", st.word, v.gateway),
                        _ => st.word.clone(),
                    };
                    let act = mail_list_row(
                        ui,
                        &MailListRow {
                            selected: false,
                            unread: row.folder == "inbox" && row.unread,
                            when: &local_short(row.ts),
                            when_full: &local_stamp(row.ts),
                            key: &st.key,
                            label: &st.label,
                            mark: &st.mark,
                            word: &word,
                            tip: &st.reason,
                            who,
                            subject: &row.subject,
                            files: !view.files.is_empty(),
                            can_delete: false,
                        },
                    );
                    if act.opened {
                        open_id = Some(row.id.clone());
                    }
                }
                ui.add_space(8.0);
                ui.label(
                    RichText::new("Click a mail to read it. ● not read yet · 📎 has a file.")
                        .color(DIM)
                        .small()
                        .monospace(),
                );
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
                    self.mail_open = Some(view);
                }
            }
        }
    }

    /// To, Subject, Message, files, the airtime line, Cancel and Send.
    fn paint_mail_compose(&mut self, ui: &mut egui::Ui, mode: Mode, preset: Preset) {
        ui.label(RichText::new("To").color(DIM).monospace());
        ui.add(
            egui::TextEdit::singleline(&mut self.mail_to)
                .desired_width(f32::INFINITY)
                .hint_text(placeholder("name@example.com"))
                .font(FontId::monospace(13.0)),
        );
        ui.label(RichText::new("Subject").color(DIM).monospace());
        ui.add(
            egui::TextEdit::singleline(&mut self.mail_subject)
                .desired_width(f32::INFINITY)
                .font(FontId::monospace(13.0)),
        );
        ui.label(RichText::new("Message").color(DIM).monospace());
        // The message box takes the room the rest leaves.
        let rows = ((ui.available_height() - 120.0) / 18.0).clamp(5.0, 30.0) as usize;
        ui.add(
            egui::TextEdit::multiline(&mut self.mail_body)
                .desired_width(f32::INFINITY)
                .desired_rows(rows)
                .font(FontId::monospace(13.0)),
        );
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
                    "Sending via the hub — To, subject and body stay until the hub answers"
                }
                _ => "On the air — To, subject and body stay until TX finishes",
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
        // The padlock: only Radio+ mail goes over the air.
        if mode == Mode::RadioPlus {
            let (default_on, accepted) = self
                .status
                .as_ref()
                .map_or((false, false), |s| (s.encrypt_default, s.encrypt_accepted));
            let sealed = accepted && self.mail_sealed.unwrap_or(default_on);
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let (label, color) = if sealed {
                    ("\u{1f512} encrypted", ACCENT)
                } else {
                    ("\u{1f513} plain", DIM)
                };
                let lock = ui.add(
                    egui::Button::new(RichText::new(label).color(color).monospace())
                        .fill(Color32::TRANSPARENT)
                        .stroke(hairline(color)),
                );
                if lock.clicked() && !self.mail_hold {
                    if !sealed && !accepted {
                        self.enc_warning = Some(EncAsk::Mail);
                    } else {
                        self.mail_sealed = Some(!sealed);
                    }
                }
                let words = if sealed {
                    crate::mail::seal::words::honest(&gateway)
                } else {
                    "Goes over the radio as plain text.".to_string()
                };
                ui.add(egui::Label::new(RichText::new(words).color(DIM).small()).wrap());
            });
        }
        // Breathing room between the message box and the Send row.
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.add(egui::Label::new(RichText::new(hint).color(DIM).monospace()).truncate());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let send = ui.add_enabled(!blocked, hair_btn("Send", ORANGE));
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
                if ui.add(hair_btn("Cancel", PURPLE)).clicked() && !self.mail_hold {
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

    /// Copy-to and the mail gateway, under the gear, out of the main view.
    fn paint_mail_settings(&mut self, ui: &mut egui::Ui, gear: egui::Rect) {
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
        let mut close = false;
        egui::Area::new(egui::Id::new("mail_settings"))
            .order(egui::Order::Foreground)
            .pivot(egui::Align2::RIGHT_TOP)
            .fixed_pos(gear.right_bottom() + egui::vec2(0.0, 6.0))
            .show(ui.ctx(), |ui| {
                egui::Frame::none()
                    .fill(SHELL)
                    .stroke(hairline(PURPLE))
                    .inner_margin(egui::Margin::same(10.0))
                    .show(ui, |ui| {
                        ui.set_width(440.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("⚙ Email settings").color(PURPLE).monospace());
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.add(hair_btn("x", DIM)).clicked() {
                                        close = true;
                                    }
                                },
                            );
                        });
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new("Copy-to: a copy of every mail you send and get")
                                .color(DIM)
                                .monospace(),
                        );
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.copy_addr)
                                    .desired_width(200.0)
                                    .hint_text(placeholder("address, empty = off"))
                                    .font(FontId::monospace(13.0)),
                            );
                            if ui.add(hair_btn("save", PURPLE)).clicked() && !busy {
                                let body = serde_json::json!({ "address": self.copy_addr.trim() })
                                    .to_string();
                                self.copy_note = "Asking the hub…".into();
                                self.copy_rx = Some(spawn_copy_call(false, body));
                            }
                            ui.add(
                                egui::TextEdit::singleline(&mut self.copy_code)
                                    .desired_width(70.0)
                                    .hint_text(placeholder("code"))
                                    .font(FontId::monospace(13.0)),
                            );
                            if ui.add(hair_btn("confirm", ORANGE)).clicked() && !busy {
                                let body = serde_json::json!({ "code": self.copy_code.trim() })
                                    .to_string();
                                self.copy_note = "Asking the hub…".into();
                                self.copy_rx = Some(spawn_copy_call(true, body));
                            }
                        });
                        if !self.copy_state.is_empty() {
                            ui.label(
                                RichText::new(format!("copy-to: {}", self.copy_state))
                                    .color(DIM)
                                    .small()
                                    .monospace(),
                            );
                        }
                        if !self.copy_note.is_empty() {
                            ui.label(
                                RichText::new(&self.copy_note)
                                    .color(DIM)
                                    .small()
                                    .monospace(),
                            );
                        }
                        if let Some(gw) = &gateway {
                            ui.add_space(6.0);
                            ui.label(RichText::new("Mail gateway").color(DIM).monospace());
                            ui.label(RichText::new(gw).color(FG).monospace());
                            ui.label(
                                RichText::new("Change it in Setup.")
                                    .color(DIM)
                                    .small()
                                    .monospace(),
                            );
                        }
                    });
            });
        if close {
            self.mail_settings = false;
        }
    }

    /// The opened mail: status chip and reason, the time of each hop,
    /// Retry or Re-send when they apply, then the body.
    fn paint_mail_open(&mut self, ui: &mut egui::Ui, open: &crate::mail::MailView, preset: Preset) {
        let row = &open.row;
        let st = &open.status;
        let outgoing = row.folder != "inbox";
        ui.add_space(4.0);
        egui::Grid::new("mail_head")
            .num_columns(2)
            .spacing([14.0, 2.0])
            .show(ui, |ui| {
                for (name, value, strong) in [
                    ("From", row.from_addr.as_str(), false),
                    ("To", row.to_addr.as_str(), false),
                    ("Subject", row.subject.as_str(), true),
                ] {
                    ui.label(RichText::new(name).color(DIM).monospace());
                    let text = RichText::new(value).color(if strong { Color32::WHITE } else { FG });
                    ui.add(
                        egui::Label::new(if strong { text.strong() } else { text }.monospace())
                            .wrap(),
                    );
                    ui.end_row();
                }
                ui.label(
                    RichText::new(if outgoing { "Written" } else { "Received" })
                        .color(DIM)
                        .monospace(),
                );
                let when = ui.label(RichText::new(local_day_time(row.ts)).color(FG).monospace());
                hover_tip(&when, local_stamp(row.ts));
                ui.end_row();
                if st.key != "received" {
                    ui.label(RichText::new("Status").color(DIM).monospace());
                    ui.horizontal_wrapped(|ui| {
                        mail_chip(ui, &st.label, &st.key, &st.mark);
                        let via = open.via.last().map(|v| format!("via {}", v.gateway));
                        let word = [st.word.clone(), via.unwrap_or_default()]
                            .into_iter()
                            .filter(|w| !w.is_empty())
                            .collect::<Vec<_>>()
                            .join(" · ");
                        if !word.is_empty() {
                            ui.label(RichText::new(word).color(DIM).monospace());
                        }
                    });
                    ui.end_row();
                }
            });
        if !st.reason.is_empty() {
            let color = if matches!(st.key.as_str(), "failed" | "bounced" | "spam") {
                ORANGE
            } else {
                DIM
            };
            ui.add(egui::Label::new(RichText::new(&st.reason).color(color).monospace()).wrap());
        }
        // The mail's journey on one line, in local time (outgoing mail only).
        if outgoing && !open.hops.is_empty() {
            let mut times: Vec<(String, i64)> = vec![("written".into(), row.ts)];
            for hop in &open.hops {
                times.push((lower_first(hop_name(&hop.stage, &st.label)), hop.ts));
            }
            times.sort_by_key(|(_, ts)| *ts);
            let line = times
                .iter()
                .map(|(name, ts)| format!("{} {name}", local_clock(*ts)))
                .collect::<Vec<_>>()
                .join(" → ");
            ui.add(egui::Label::new(RichText::new(line).color(DIM).monospace()).wrap());
        }
        ui.add_space(4.0);
        ui.separator();
        if st.retry || st.resend {
            ui.horizontal(|ui| {
                if st.retry && ui.add(hair_btn("Retry", ORANGE)).clicked() {
                    self.retry_mail(row, preset);
                }
                if st.resend && ui.add(hair_btn("Re-send", ORANGE)).clicked() {
                    self.start_compose(row.to_addr.clone(), row.subject.clone());
                    self.mail_body = row.body.clone();
                    self.mail_toast =
                        "Compose has the mail again. Check the address, then press Send.".into();
                    self.mail_toast_warn = false;
                }
            });
        }
        ui.add_space(4.0);
        ui.add(egui::Label::new(RichText::new(&row.body).color(FG).monospace()).wrap());
        for f in &open.files {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let line = format!("📎 {} · {}", f.name, crate::proto::file::human_size(f.size));
                ui.label(RichText::new(line).color(GREEN).monospace());
                if !f.path.is_empty() && ui.add(hair_btn("Open folder", GREEN)).clicked() {
                    let dir = std::path::Path::new(&f.path)
                        .parent()
                        .map(std::path::Path::to_path_buf)
                        .unwrap_or_default();
                    if let Err(e) = open::that(&dir) {
                        self.error = format!("Could not open {}: {e}", dir.display());
                    }
                }
            });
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
        .frame(chrome(TOPBAR))
        .show(ui.ctx(), |ui| {
            ui.label(RichText::new(format!("To  {}", confirm.to)).color(FG).monospace());
            ui.label(
                RichText::new(format!("Subject  {}", confirm.subject))
                    .color(FG)
                    .monospace(),
            );
            ui.label(
                RichText::new(format!("{} / 4096 B", confirm.bytes))
                    .color(DIM)
                    .monospace(),
            );
            if hub {
                ui.label(
                    RichText::new("This goes via the hub. No radio. Usually a few seconds.")
                        .color(FG)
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
                    .color(FG)
                    .monospace(),
                );
                ui.label(
                    RichText::new(
                        "Third-party traffic rules apply to Live Chat. They do not block this mail.",
                    )
                    .color(DIM)
                    .monospace(),
                );
                ui.label(
                    RichText::new(crate::mail::confirm_air_line(&est, preset.as_str()))
                        .color(FG)
                        .monospace(),
                );
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let send = ui.add(hair_btn(if confirm.kind == "get" { "Get" } else { "Send" }, ORANGE));
                let cancel = ui.add(hair_btn("Cancel", PURPLE));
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

/// Chip colour for a mail status key.
fn mail_chip_color(key: &str) -> Color32 {
    match key {
        "delivered" => GREEN,
        "sent" => ACCENT,
        "tx" => ORANGE,
        "gateway" | "waiting" | "keyed" | "locating" => PURPLE,
        "delayed" => AMBER,
        "bounced" | "spam" | "failed" => RED,
        _ => DIM,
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
    ui.painter().rect(
        rect,
        3.0,
        color.gamma_multiply(0.15),
        egui::Stroke::new(1.0_f32, color),
    );
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, color);
    let spoken = format!("{mark} {label}").trim().to_string();
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &spoken));
    resp
}

struct MailListRow<'a> {
    selected: bool,
    unread: bool,
    when: &'a str,
    when_full: &'a str,
    key: &'a str,
    label: &'a str,
    mark: &'a str,
    word: &'a str,
    /// Hover text on the chip: the reason, when there is one.
    tip: &'a str,
    who: &'a str,
    subject: &'a str,
    /// The mail carries files: a clip after the subject.
    files: bool,
    /// A delete button on the line (waiting headers only: a fetched mail
    /// is deleted from its own view).
    can_delete: bool,
}

struct MailRowAct {
    opened: bool,
    deleted: bool,
}

/// One Email list line: unread dot, time, chip, word, sender or recipient
/// and subject (cut to fit, whole on hover), delete.
fn mail_list_row(ui: &mut egui::Ui, r: &MailListRow<'_>) -> MailRowAct {
    let mut act = MailRowAct {
        opened: false,
        deleted: false,
    };
    ui.horizontal(|ui| {
        let dot = ui.label(
            RichText::new(if r.unread { "●" } else { " " })
                .color(ORANGE)
                .monospace(),
        );
        if r.unread {
            hover_tip(&dot, "unread");
        }
        let when = ui.label(
            RichText::new(format!("{:<11}", r.when))
                .color(DIM)
                .monospace(),
        );
        hover_tip(&when, r.when_full);
        // A received mail needs no chip: the Inbox already says so.
        if r.key != "received" {
            let chip = mail_chip(ui, r.label, r.key, r.mark);
            if !r.tip.is_empty() {
                hover_tip(&chip, r.tip);
            }
        }
        let delete_w = if r.can_delete { 64.0 } else { 0.0 };
        let width = (ui.available_width() - delete_w).max(40.0);
        let height = ui.spacing().interact_size.y;
        ui.allocate_ui_with_layout(
            egui::vec2(width, height),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                // Keep delete in one column, whatever the subject's length.
                ui.set_min_width(width);
                let color = if r.selected {
                    ACCENT
                } else if r.unread {
                    Color32::WHITE
                } else {
                    FG
                };
                // The address gets at most 40% of the row and is cut first,
                // so the subject stays readable in a narrow window. A cut
                // label shows its full text on hover by itself.
                let font = egui::TextStyle::Monospace.resolve(ui.style());
                let who = format!("{}  ", r.who);
                let who_full =
                    ui.fonts(|f| f.layout_no_wrap(who.clone(), font.clone(), color).size().x);
                let who_w = who_full.min(width * 0.4);
                let who_resp = ui
                    .allocate_ui_with_layout(
                        egui::vec2(who_w, height),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.set_max_width(who_w);
                            ui.add(
                                egui::Label::new(
                                    RichText::new(who).color(color).font(font.clone()),
                                )
                                .truncate()
                                .sense(egui::Sense::click()),
                            )
                        },
                    )
                    .inner;
                // The word (for example "with Resend") trails the subject.
                let fmt = |color| egui::TextFormat::simple(font.clone(), color);
                let mut text = egui::text::LayoutJob::default();
                text.append(r.subject, 0.0, fmt(color));
                if r.files {
                    text.append("  📎", 0.0, fmt(DIM));
                }
                if !r.word.is_empty() {
                    text.append(&format!("  · {}", r.word), 0.0, fmt(DIM));
                }
                let resp = ui.add(
                    egui::Label::new(text)
                        .truncate()
                        .sense(egui::Sense::click()),
                );
                for resp in [&who_resp, &resp] {
                    if resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if resp.clicked() {
                        act.opened = true;
                    }
                }
            },
        );
        if r.can_delete && ui.add(hair_btn("delete", DIM)).clicked() {
            act.deleted = true;
        }
    });
    act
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
    "Callsign of the internet-radio station that posts your email, e.g. your home Pi.";
const MAIL_GATEWAY_AUTO_HELP: &str =
    "Auto asks which gateways hear you and uses the best two-way link.";
const MAIL_GATEWAY_PIN_HELP: &str = "Mail and Check mail always go to this station.";

/// Setup path for a supported CAT radio ([`crate::radios::Radio::setup_path`]).
const SUPPORTED_CAT: usize = 6;
/// Setup path for modem73 over a radio's Bluetooth audio channel.
const BT_AUDIO: usize = 7;

impl GuiApp {
    /// Pick a supported radio: set the path and fill what the probe can find.
    /// Setup: callsign, mail gateway, grid and GPS.
    fn setup_identity_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.add_space(20.0);
            ui.label(RichText::new("Callsign").color(DIM));
            let edit = egui::TextEdit::singleline(&mut self.callsign)
                .desired_width(160.0)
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
            ui.label(RichText::new("Grid    ").color(DIM));
            ui.add(
                egui::TextEdit::singleline(&mut self.grid)
                    .desired_width(160.0)
                    .hint_text(placeholder("IO81UF")),
            );
            if ui
                .add(
                    egui::Button::new(RichText::new("Detect").color(PURPLE).monospace())
                        .fill(Color32::TRANSPARENT)
                        .stroke(hairline(LINE)),
                )
                .clicked()
            {
                self.grid_note = "detecting from IP…".into();
                self.grid_overwrite = true;
                self.grid_rx = Some(spawn_grid_detect());
            }
        });
        if !self.grid_note.is_empty() {
            ui.horizontal(|ui| {
                ui.add_space(20.0);
                ui.label(
                    RichText::new(&self.grid_note)
                        .color(DIM)
                        .font(FontId::monospace(11.0)),
                );
            });
        }
        ui.horizontal(|ui| {
            ui.add_space(20.0);
            ui.label(RichText::new("GPS     ").color(DIM));
            if let Some(ports) = self.hw.as_ref().map(|h| h.ports.as_slice()) {
                port_combo_ui(ui, ports, &mut self.gps_port, "gps_port");
            }
            ui.add(
                egui::TextEdit::singleline(&mut self.gps_port)
                    .desired_width(160.0)
                    .hint_text(placeholder("empty = no GPS")),
            );
        });
        ui.horizontal(|ui| {
            ui.add_space(20.0);
            ui.label(
                RichText::new("On the move? A USB GPS keeps your grid and map pin current.")
                    .color(DIM)
                    .font(FontId::monospace(11.0)),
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
            ui.label(RichText::new("Mail gateway").color(DIM));
            if ui.radio(self.mail_auto, "Auto").clicked() {
                self.mail_auto = true;
            }
            if ui.radio(!self.mail_auto, "Callsign").clicked() {
                self.mail_auto = false;
            }
            let edit = ui.add_enabled(
                !self.mail_auto,
                egui::TextEdit::singleline(&mut self.mail_gateway)
                    .desired_width(110.0)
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
            ui.horizontal(|ui| {
                ui.add_space(20.0);
                ui.label(RichText::new(line).color(DIM).font(FontId::monospace(11.0)));
            });
        }
        let now = self
            .status
            .as_ref()
            .map(|s| s.mail_gateway.clone())
            .unwrap_or_default();
        if !now.is_empty() {
            ui.horizontal(|ui| {
                ui.add_space(20.0);
                ui.label(
                    RichText::new(format!("Now: {now}"))
                        .color(PURPLE)
                        .font(FontId::monospace(11.0)),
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

    /// Setup: "How you get on the air", the radio list and the other setups.
    fn setup_radio_list_ui(&mut self, ui: &mut egui::Ui) {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.add_space(20.0);
            ui.label(RichText::new("How you get on the air").color(DIM));
        });
        ui.horizontal(|ui| {
            ui.add_space(20.0);
            if ui.radio(self.path == 0, "Internet only").clicked() {
                self.path = 0;
                self.radio = None;
            }
        });
        setup_group_label(ui, "Supported radios");
        for (i, r) in RADIOS.iter().enumerate() {
            let mut clicked = false;
            ui.horizontal(|ui| {
                ui.add_space(20.0);
                clicked = ui.radio(self.radio == Some(i), r.name).clicked();
            });
            if !r.note.is_empty() {
                ui.horizontal(|ui| {
                    ui.add_space(44.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new(r.note)
                                .color(DIM)
                                .font(FontId::monospace(11.0)),
                        )
                        .wrap(),
                    );
                });
            }
            if clicked {
                self.choose_radio(i);
            }
        }
        // The generic setups fold away so the radio list fits a laptop screen (#232).
        // The modem73 layout always starts with them open (Tobias, rc8).
        let other_open = self.layout == modem73::Layout::Modem73
            || (self.radio.is_none() && matches!(self.path, 1 | 2 | 3 | 5));
        egui::CollapsingHeader::new(RichText::new("Other setups").color(DIM).monospace())
            .id_salt("setup_other")
            .default_open(other_open)
            .show(ui, |ui| {
                for (id, label) in [
                    (1, "Handheld + Digirig"),
                    (2, "Audio cable (VOX)"),
                    (3, "HF rig through rigctld (any Hamlib radio)"),
                    (5, "KISS TNC on a serial port"),
                ] {
                    ui.horizontal(|ui| {
                        ui.add_space(20.0);
                        if ui
                            .radio(self.radio.is_none() && self.path == id, label)
                            .clicked()
                        {
                            self.path = id;
                            self.radio = None;
                        }
                    });
                }
            });
    }

    /// Setup: what the chosen radio or setup needs (ports, Bluetooth, audio).
    fn setup_details_ui(&mut self, ui: &mut egui::Ui) {
        if let Some(r) = self.radio.map(|i| &RADIOS[i]) {
            ui.horizontal(|ui| {
                ui.add_space(20.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("On the radio: {}", r.radio_side))
                            .color(DIM)
                            .font(FontId::monospace(11.0)),
                    )
                    .wrap(),
                );
            });
            if !r.cable.is_empty() {
                ui.horizontal(|ui| {
                    ui.add_space(20.0);
                    ui.label(
                        RichText::new("Cable:")
                            .color(DIM)
                            .font(FontId::monospace(11.0)),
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
                            ui.label(
                                RichText::new(r.cable)
                                    .color(DIM)
                                    .font(FontId::monospace(11.0)),
                            );
                        }
                    }
                });
            }
        }
        if self.path == SUPPORTED_CAT {
            ui.horizontal(|ui| {
                ui.add_space(20.0);
                ui.label(RichText::new("CAT    ").color(DIM));
                if let Some(ports) = self.hw.as_ref().map(|h| h.ports.as_slice()) {
                    port_combo_ui(ui, ports, &mut self.cat_port, "cat_port");
                }
                ui.add(
                    egui::TextEdit::singleline(&mut self.cat_port)
                        .desired_width(120.0)
                        .hint_text(placeholder("COM5")),
                );
            });
        }
        if self.path == 1 {
            ui.horizontal(|ui| {
                ui.add_space(20.0);
                ui.label(RichText::new("Serial").color(DIM));
                if let Some(ports) = self.hw.as_ref().map(|h| h.ports.as_slice()) {
                    port_combo_ui(ui, ports, &mut self.com_port, "digirig_port");
                }
                ui.add(
                    egui::TextEdit::singleline(&mut self.com_port)
                        .desired_width(120.0)
                        .hint_text(placeholder("COM5")),
                );
            });
        }
        if self.path == 3 {
            ui.horizontal(|ui| {
                ui.add_space(20.0);
                ui.label(RichText::new("CAT    ").color(DIM));
                if let Some(hw) = &self.hw {
                    if !hw.rigctld.is_empty() {
                        egui::ComboBox::from_id_salt("rigctl_pick")
                            .selected_text(self.rigctl.as_str())
                            .width(200.0)
                            .show_ui(ui, |ui| {
                                for h in &hw.rigctld {
                                    ui.selectable_value(&mut self.rigctl, h.clone(), h);
                                }
                            });
                    }
                }
                ui.add(
                    egui::TextEdit::singleline(&mut self.rigctl)
                        .desired_width(160.0)
                        .hint_text(placeholder("127.0.0.1:4532")),
                );
            });
        }
        if matches!(self.path, 4 | BT_AUDIO) {
            self.bluetooth_setup_ui(ui);
        }
        if self.path == BT_AUDIO {
            ui.horizontal(|ui| {
                ui.add_space(20.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(crate::setup::bt_audio_sound_note())
                            .color(DIM)
                            .font(FontId::monospace(11.0)),
                    )
                    .wrap(),
                );
            });
        }
        if self.path == 2 {
            ui.horizontal(|ui| {
                ui.add_space(20.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(crate::setup::vox_radio_note().replace('\n', " "))
                            .color(DIM)
                            .font(FontId::monospace(11.0)),
                    )
                    .wrap(),
                );
            });
        }
        if self.path == 5 {
            ui.horizontal(|ui| {
                ui.add_space(20.0);
                ui.label(RichText::new("Port  ").color(DIM));
                if let Some(ports) = self.hw.as_ref().map(|h| h.ports.as_slice()) {
                    port_combo_ui(ui, ports, &mut self.serial_path, "tnc_port");
                }
                ui.add(
                    egui::TextEdit::singleline(&mut self.serial_path)
                        .desired_width(160.0)
                        .hint_text(placeholder("COM7 or /dev/rfcomm0")),
                );
            });
            ui.horizontal(|ui| {
                ui.add_space(20.0);
                ui.label(
                    RichText::new(
                        "Any KISS TNC: Mobilinkd, a Bluetooth COM port, or rfcomm bind on Linux.",
                    )
                    .color(DIM)
                    .font(FontId::monospace(11.0)),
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
                "In     ",
                "decode — radio speaker",
                &mut self.audio_input,
                ins,
                "audio_in",
            );
            audio_device_row(
                ui,
                "Out    ",
                "transmit — radio mic",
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
    egui::ComboBox::from_id_salt(id)
        .selected_text(current)
        .width(220.0)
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
            ui.label(RichText::new("Radio ").color(DIM));
            ui.add(
                egui::TextEdit::singleline(&mut self.bt_name)
                    .desired_width(120.0)
                    .hint_text(placeholder("VR-N76")),
            );
            let busy = self.bt_rx.is_some();
            let label = if busy { "Searching…" } else { "Find radio" };
            if ui
                .add_enabled(
                    !busy,
                    egui::Button::new(RichText::new(label).color(PURPLE).monospace())
                        .fill(Color32::TRANSPARENT)
                        .stroke(hairline(LINE)),
                )
                .clicked()
            {
                self.start_find_radio();
            }
            if cfg!(windows)
                && ui
                    .add(
                        egui::Button::new(
                            RichText::new("Bluetooth settings").color(DIM).monospace(),
                        )
                        .fill(Color32::TRANSPARENT)
                        .stroke(hairline(LINE)),
                    )
                    .clicked()
            {
                let _ = open::that("ms-settings:bluetooth");
            }
        });
        if let Some(dev) = &self.bt_found {
            ui.horizontal(|ui| {
                ui.add_space(20.0);
                ui.label(
                    RichText::new(format!("● {}", dev.label()))
                        .color(GREEN)
                        .font(FontId::monospace(11.0)),
                );
            });
        }
        if !self.bt_note.is_empty() {
            ui.horizontal(|ui| {
                ui.add_space(20.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(&self.bt_note)
                            .color(DIM)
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
        ui.horizontal(|ui| {
            ui.add_space(20.0);
            ui.add(
                egui::Label::new(
                    RichText::new(if self.path == BT_AUDIO {
                        "On the radio: squelch 0, KISS TNC and Digital Mode off. Close the HT phone app — the radio takes one Bluetooth client at a time."
                    } else {
                        "On the radio: General Settings → KISS TNC → Enable, Digital Mode off. Close the HT phone app — the radio takes one Bluetooth client at a time."
                    })
                    .color(DIM)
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
                        .color(FG)
                        .monospace(),
                ),
                None => ui.label(
                    RichText::new(format!("✗ Not attached: {}", pick.refused))
                        .color(ORANGE)
                        .monospace(),
                ),
            };
            if ui.add(hair_btn("remove", PURPLE)).clicked() {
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
            .color(DIM)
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
                    "local IRC stream clone failed — retrying".into(),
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
        let _ = events.send(IrcEvent::Status("disconnected — retrying".into()));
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
    let max_h = row_h * INPUT_MAX_ROWS as f32 + 2.0 * INPUT_MARGIN.top + 2.0;
    let tall = chat_input_rows(ui, draft, width, &font) > INPUT_MAX_ROWS;
    let edit = egui::TextEdit::multiline(draft)
        .id(id)
        .desired_rows(1)
        .desired_width(width)
        .return_key(egui::KeyboardShortcut::new(
            egui::Modifiers::SHIFT,
            egui::Key::Enter,
        ))
        .hint_text(hint)
        .margin(INPUT_MARGIN)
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
    rows as f32 * ui.fonts(|f| f.row_height(font)) + 2.0 * INPUT_MARGIN.top + 4.0
}

/// Wrapped rows of `draft` in the chat input at `width`.
fn chat_input_rows(ui: &egui::Ui, draft: &str, width: f32, font: &FontId) -> usize {
    let wrap = (width - 2.0 * INPUT_MARGIN.left).max(40.0);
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

fn mark_key(ui: &mut egui::Ui) {
    egui::Grid::new("mark_key")
        .num_columns(2)
        .spacing([12.0, 1.0])
        .show(ui, |ui| {
            for (mark, meaning) in MARK_KEY {
                ui.label(
                    RichText::new(*mark)
                        .color(PURPLE)
                        .font(FontId::monospace(11.0)),
                );
                ui.label(
                    RichText::new(*meaning)
                        .color(DIM)
                        .font(FontId::monospace(11.0)),
                );
                ui.end_row();
            }
        });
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

fn tick_color(ticks: &str) -> Color32 {
    if ticks == "[ok]" || ticks == "[all]" {
        GREEN
    } else {
        DIM
    }
}

fn via_color(via: &str) -> Color32 {
    match crate::store::normalize_via(Some(via)) {
        Some("rf") => ORANGE,
        _ => ACCENT,
    }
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
        ("OFF", DIM)
    } else if hub_ok {
        ("UP", GREEN)
    } else {
        ("DOWN", ORANGE)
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
        "RF plaintext (unsigned HF)"
    } else {
        "RF plaintext"
    });
    (access, bits.join(" · "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat_line::*;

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
        assert_eq!(hub_row(Mode::Radio, false), ("OFF", DIM));
        assert_eq!(hub_row(Mode::RadioPlus, false), ("OFF", DIM));
        assert_eq!(hub_row(Mode::Internet, false), ("DOWN", ORANGE));
        assert_eq!(hub_row(Mode::InternetRadio, false), ("DOWN", ORANGE));
        assert_eq!(hub_row(Mode::InternetRadio, true), ("UP", GREEN));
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
    fn dark_visuals_keep_text_fields_dark() {
        let v = dark_visuals();
        assert!(v.dark_mode);
        assert!(v.extreme_bg_color.r() < 40);
        assert!(v.widgets.inactive.bg_fill.r() < 40);
        assert!(v.widgets.open.bg_fill.r() < 40);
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
