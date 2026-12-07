//! SPDX-License-Identifier: Apache-2.0
//! The native layout (2026-12 themes), drawn in this computer's own look:
//! macOS, elementary or Windows 11, light or dark (`gui/look.rs`).
//!
//! Left to right: a sidebar (station, Live chat / Email / On air / Setup,
//! rooms and direct chats), the work area under a toolbar, and on Live chat
//! and On air an inspector with the station's settings and signal. Every
//! action is the same one modem73 and the old classic window call.

use super::icons::{self, Icon};
use super::*;
use look::Tone;

const SIDEBAR_W: f32 = 236.0;
pub(super) const INSPECTOR_W: f32 = 360.0;
/// Height of one station inspector row.
const INSPECTOR_ROW_H: f32 = 22.0;
/// Gap round the floating macOS sidebar.
const SIDEBAR_FLOAT: f32 = 8.0;
/// The file bar: fixed, so a long file never stretches the row.
const FILE_BAR_W: f32 = 140.0;
/// One block per piece of a long message.
const BLOCK: f32 = 10.0;

pub(super) fn words(t: impl Into<String>, color: Color32) -> RichText {
    RichText::new(t).color(color)
}

/// A plain button in the look: its own fill and edge, text in `color`.
pub(super) fn button(label: &str, color: Color32) -> egui::Button<'_> {
    egui::Button::new(words(label, color))
        .fill(pal().control)
        .stroke(hairline(pal().line))
}

/// A toolbar button: on macOS 26 toolbar items are capsules (HIG
/// Toolbars); the other looks use their plain button.
fn tool_button(label: &str, color: Color32) -> egui::Button<'_> {
    let b = button(label, color);
    if look::look() == look::Look::MacOs {
        b.rounding(egui::Rounding::same(14.0))
            .min_size(egui::vec2(0.0, 28.0))
    } else {
        b
    }
}

/// A quiet toolbar action (Map, Quit): words only, a soft box on hover.
fn quiet_tool_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.scope(|ui| {
        let hover = pal().control;
        let w = &mut ui.visuals_mut().widgets;
        for state in [&mut w.inactive, &mut w.hovered, &mut w.active] {
            state.weak_bg_fill = Color32::TRANSPARENT;
            state.bg_stroke = Stroke::NONE;
            state.expansion = 0.0;
        }
        w.hovered.weak_bg_fill = hover;
        w.active.weak_bg_fill = hover;
        let b = egui::Button::new(words(label, pal().dim));
        ui.add(if look::look() == look::Look::MacOs {
            b.rounding(egui::Rounding::same(14.0))
                .min_size(egui::vec2(0.0, 28.0))
        } else {
            b
        })
    })
    .inner
}

/// The toolbar's one weighty action, Stop station or Start station: the
/// look's toolbar button tinted and edged in `color` (red for Stop), so
/// it cannot be taken for Map or Quit beside it.
fn weighty_tool_button(label: &str, color: Color32) -> egui::Button<'_> {
    let tint = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 36);
    tool_button(label, color)
        .fill(tint)
        .stroke(Stroke::new(1.0_f32, color))
}

/// The one strong button of a screen (Send).
pub(super) fn primary(label: &str) -> egui::Button<'_> {
    egui::Button::new(words(label, pal().on_accent).strong())
        .fill(pal().accent)
        .stroke(Stroke::NONE)
}

/// A rounded pill with a count, as on the sidebar rows.
fn badge(ui: &egui::Ui, right_center: egui::Pos2, n: u64, color: Color32) {
    let text = n.to_string();
    let font = FontId::proportional(11.0);
    let galley = ui.fonts(|f| f.layout_no_wrap(text, font, pal().on_accent));
    let w = (galley.size().x + 12.0).max(20.0);
    let rect =
        egui::Rect::from_center_size(right_center - egui::vec2(w / 2.0, 0.0), egui::vec2(w, 18.0));
    ui.painter().rect_filled(rect, 9.0, color);
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, pal().on_accent);
}

/// A section heading in the sidebar or inspector.
/// The sidebar's New room and Callsign boxes, and the one size both
/// their buttons (Create, Open) share so the two rows line up.
const SIDE_BOX_W: f32 = SIDEBAR_W - 114.0;
fn side_button_size(ui: &egui::Ui) -> egui::Vec2 {
    egui::vec2(74.0, ui.spacing().interact_size.y)
}

fn heading(ui: &mut egui::Ui, t: &str) {
    ui.add_space(10.0);
    ui.label(words(t, pal().dim).size(11.5).strong());
    ui.add_space(2.0);
}

/// A sidebar heading. macOS: a small + at its right end opens the box
/// to add one (a popover, so the sidebar stays a plain list); returns it.
fn side_heading(ui: &mut egui::Ui, t: &str) -> Option<egui::Response> {
    if !look::mac() {
        heading(ui, t);
        return None;
    }
    mac_side_heading(ui, t, true)
}

/// The macOS sidebar heading: small grey words, with a + when `plus`.
fn mac_side_heading(ui: &mut egui::Ui, t: &str, plus: bool) -> Option<egui::Response> {
    let p = pal();
    ui.add_space(10.0);
    let (row, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 22.0), egui::Sense::hover());
    ui.painter().text(
        row.left_center() + egui::vec2(8.0, 0.0),
        egui::Align2::LEFT_CENTER,
        t,
        FontId::proportional(11.0),
        p.dim,
    );
    if !plus {
        ui.add_space(2.0);
        return None;
    }
    let plus = egui::Rect::from_center_size(
        row.right_center() - egui::vec2(14.0, 0.0),
        egui::vec2(20.0, 20.0),
    );
    let resp = ui.interact(plus, ui.id().with(("plus", t)), egui::Sense::click());
    if resp.hovered() {
        ui.painter()
            .rect_filled(plus, 5.0, p.fg.gamma_multiply(0.07));
    }
    icons::paint(ui.painter(), plus.shrink(4.0), Icon::Plus, p.dim);
    ui.add_space(2.0);
    Some(resp.on_hover_cursor(egui::CursorIcon::PointingHand))
}

/// A popover under a sidebar heading's +.
fn side_popover(
    ui: &mut egui::Ui,
    id: &str,
    plus: &egui::Response,
    add: impl FnOnce(&mut egui::Ui),
) {
    let pop = ui.id().with(id);
    if plus.clicked() {
        ui.memory_mut(|m| m.toggle_popup(pop));
    }
    egui::popup::popup_below_widget(
        ui,
        pop,
        plus,
        egui::PopupCloseBehavior::CloseOnClickOutside,
        |ui| {
            ui.set_min_width(240.0);
            ui.spacing_mut().item_spacing.y = 8.0;
            add(ui);
        },
    );
}

/// Two letters of a callsign in a filled circle.
fn avatar(ui: &mut egui::Ui, call: &str, color: Color32, size: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), size / 2.0, color);
    let letters: String = call
        .trim_start_matches(['~', '#', '&'])
        .chars()
        .take(2)
        .collect::<String>()
        .to_uppercase();
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        letters,
        FontId::proportional(size * 0.36),
        Color32::WHITE,
    );
}

/// One clickable row in the sidebar.
/// The icon of a direct chat that is encrypted: [`side_row`] draws it
/// as a padlock.
const SIDE_LOCK: &str = "lock";

fn side_row(
    ui: &mut egui::Ui,
    icon: &str,
    label: &str,
    on: bool,
    enabled: bool,
    count: u64,
) -> egui::Response {
    let p = pal();
    let (rect, resp) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), 28.0),
        if enabled {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    let r = look::look().control_radius().max(5.0);
    if on {
        ui.painter().rect_filled(rect, r, p.select);
    } else if enabled && resp.hovered() {
        ui.painter().rect_filled(rect, r, p.fg.gamma_multiply(0.06));
    }
    let fg = if enabled { p.fg } else { p.dim };
    let tone = if on { p.accent } else { p.dim };
    // macOS: line icons in the accent colour, as Finder and Mail draw
    // their sidebars (Mac polish 2026-12).
    let line_icon = match icon {
        "💬" => Some(Icon::Chat),
        "✉" => Some(Icon::Mail),
        "📶" => Some(Icon::Antenna),
        "⚙" => Some(Icon::Gear),
        "👤" => Some(Icon::Person),
        SIDE_LOCK => Some(Icon::Lock),
        _ => None,
    };
    if look::mac() {
        let ink = if enabled { p.accent } else { p.dim };
        match line_icon {
            Some(i) => icons::paint(
                ui.painter(),
                egui::Rect::from_center_size(
                    rect.left_center() + egui::vec2(16.0, 0.0),
                    egui::vec2(16.0, 16.0),
                ),
                i,
                ink,
            ),
            None => {
                ui.painter().text(
                    rect.left_center() + egui::vec2(16.0, 0.0),
                    egui::Align2::CENTER_CENTER,
                    icon,
                    FontId::proportional(14.0),
                    ink,
                );
            }
        }
    } else if icon == SIDE_LOCK {
        // A drawn padlock: the emoji one is a blur in the UI fonts.
        paint_padlock(
            ui.painter(),
            rect.left_center() + egui::vec2(15.0, 0.0),
            12.0,
            false,
            tone,
        );
    } else {
        ui.painter().text(
            rect.left_center() + egui::vec2(10.0, 0.0),
            egui::Align2::LEFT_CENTER,
            icon,
            FontId::proportional(13.0),
            tone,
        );
    }
    ui.painter().text(
        rect.left_center() + egui::vec2(32.0, 0.0),
        egui::Align2::LEFT_CENTER,
        label,
        FontId::proportional(13.0),
        fg,
    );
    if count > 0 {
        badge(
            ui,
            rect.right_center() - egui::vec2(8.0, 0.0),
            count,
            p.accent,
        );
    }
    if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    }
}

/// The words and tone of a file line's bar, from its progress text and
/// marks (status guide): orange while the burst is on the air, amber while
/// waiting or resending, green once delivered, red when it failed.
fn file_step(progress: &str, ticks: &str, mine: bool) -> (f32, String, Tone) {
    let (bar, step) = progress.split_once(" · ").unwrap_or((progress, ""));
    let (have, count) = bar
        .rsplit_once(' ')
        .and_then(|(_, n)| n.split_once('/'))
        .and_then(|(a, b)| Some((a.trim().parse::<f32>().ok()?, b.trim().parse::<f32>().ok()?)))
        .unwrap_or((0.0, 1.0));
    let frac = (have / count.max(1.0)).clamp(0.0, 1.0);
    let pieces = format!("{} of {} pieces", have as u32, count as u32);
    if ticks.contains("[no]") {
        return (frac, format!("Not delivered · {pieces}"), Tone::Red);
    }
    if !mine {
        if step == "complete" || frac >= 1.0 {
            return (1.0, "Received".into(), Tone::Green);
        }
        return (frac, format!("Receiving · {pieces}"), Tone::Amber);
    }
    if ticks.contains("[ok]") || ticks.contains("[all]") || step == "complete" {
        return (1.0, "Delivered".into(), Tone::Green);
    }
    match step {
        "burst keyed" => (frac, format!("On the air · {pieces}"), Tone::Orange),
        "burst keyed, waiting for report" => (
            frac,
            "Waiting for the far station's report".into(),
            Tone::Amber,
        ),
        s if s.ends_with("missing, resending") || s.contains("piece by piece") => {
            let left = s.split(' ').next().unwrap_or("");
            (
                frac,
                format!(
                    "{} of {} confirmed, resending {left}",
                    have as u32, count as u32
                ),
                Tone::Amber,
            )
        }
        _ => (frac, format!("Sending · {pieces}"), Tone::Orange),
    }
}

/// A fixed-width progress bar.
fn bar(ui: &mut egui::Ui, frac: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(FILE_BAR_W, 6.0), egui::Sense::hover());
    let p = pal();
    let trough = if p.dark {
        Color32::from_white_alpha(30)
    } else {
        Color32::from_black_alpha(22)
    };
    ui.painter().rect_filled(rect, 3.0, trough);
    if frac > 0.0 {
        let mut fill = rect;
        fill.set_width(rect.width() * frac.clamp(0.0, 1.0));
        ui.painter().rect_filled(fill, 3.0, color);
    }
}

/// The blocks of our long message, one per piece (#403): hollow not sent
/// yet, amber on the air, green confirmed, red failed.
fn blocks(ui: &mut egui::Ui, line: &ChatLine) {
    use crate::chat_line::PartBlock;
    let list = crate::chat_line::part_blocks(line);
    if list.is_empty() {
        return;
    }
    let p = pal();
    let w = list.len() as f32 * (BLOCK + 2.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, BLOCK), egui::Sense::hover());
    for (i, b) in list.iter().enumerate() {
        let r = egui::Rect::from_min_size(
            rect.min + egui::vec2(i as f32 * (BLOCK + 2.0), 0.0),
            egui::vec2(BLOCK, BLOCK),
        );
        match b {
            PartBlock::Queued => {
                ui.painter()
                    .rect_stroke(r.shrink(0.75), 2.0, Stroke::new(1.5_f32, p.dim));
            }
            PartBlock::Sending => {
                ui.painter().rect_filled(r, 2.0, p.amber);
            }
            PartBlock::Confirmed => {
                ui.painter().rect_filled(r, 2.0, p.green);
            }
            PartBlock::Failed => {
                ui.painter().rect_filled(r, 2.0, p.red);
            }
        }
    }
}

/// A status in words, in its tone, with a small leading mark.
fn status_words(ui: &mut egui::Ui, mark: &str, t: &str, tone: Tone) -> egui::Response {
    ui.label(
        words(format!("{mark} {t}").trim().to_string(), tone.color())
            .size(12.0)
            .strong(),
    )
}

fn tone_mark(tone: Tone) -> &'static str {
    match tone {
        Tone::Grey => "○",
        Tone::Orange => "↑",
        Tone::Amber => "…",
        Tone::Purple => "→",
        Tone::Green => "✓",
        Tone::Red => "⚠",
    }
}

impl GuiApp {
    pub(super) fn update_native(
        &mut self,
        ctx: &egui::Context,
        suggestions: &[crate::slash::Suggestion],
        enter: bool,
    ) {
        // macOS: the sidebar runs the full window height and the toolbar
        // sits over the content only, as in Mail and Messages (HIG
        // Sidebars). The other looks keep a toolbar across the top.
        let mac = look::look() == look::Look::MacOs;
        if !mac {
            self.n_toolbar(ctx);
        } else if !self.configured() {
            self.mac_toolbar(ctx, enter);
        }
        self.software.window(ctx);
        let setup = !self.configured() || self.show_setup;
        if self.configured() {
            self.n_sidebar(ctx, enter);
            if mac {
                self.mac_toolbar(ctx, enter);
            }
        }
        if setup {
            self.paint_setup(ctx, pal().bg);
            self.sync_tray();
            return;
        }
        // Email and the map take the whole width, like the Pi's.
        if !matches!(self.center, CenterView::Email | CenterView::Map) {
            self.n_inspector(ctx);
        }
        self.paint_mail_send(ctx);
        self.paint_mail_get(ctx);
        self.paint_mail_new(ctx);
        self.paint_confirm_radio(ctx);
        self.paint_chat_ask(
            ctx,
            AskLook {
                bg: pal().bg,
                fg: pal().fg,
                dim: pal().dim,
                go: pal().accent,
                size: 13.0,
            },
        );
        let frame = egui::Frame::none()
            .fill(pal().bg)
            .inner_margin(egui::Margin::symmetric(16.0, 12.0));
        // macOS: Email, On air and the map run edge to edge under the
        // toolbar, their panes split by hairlines (Mac polish 2026-12).
        let flat = egui::Frame::none().fill(pal().bg);
        let frame = if mac { flat } else { frame };
        match self.center {
            CenterView::Email => {
                egui::CentralPanel::default()
                    .frame(frame)
                    .show(ctx, |ui| self.paint_email(ui));
            }
            CenterView::Traffic => {
                egui::CentralPanel::default()
                    .frame(frame)
                    .show(ctx, |ui| self.paint_traffic(ui));
            }
            CenterView::Map => {
                egui::CentralPanel::default()
                    .frame(frame)
                    .show(ctx, |ui| self.paint_map(ui));
            }
            CenterView::Chat => self.n_chat(ctx, suggestions, enter),
        }
        self.sync_tray();
    }

    /// The title of what is on screen and a short line under it.
    fn n_title(&self) -> (String, String) {
        if !self.configured() {
            return ("Welcome".into(), "Set up your station".into());
        }
        if self.show_setup {
            return ("Setup".into(), version_label());
        }
        match self.center {
            CenterView::Email => ("Email".into(), String::new()),
            CenterView::Traffic => (
                "On the air".into(),
                "Every frame this station heard or sent".into(),
            ),
            CenterView::Map => (
                "Map".into(),
                "Stations heard by this radio and on the network map".into(),
            ),
            CenterView::Chat => {
                let (access, crypto) = self.n_security();
                (self.active_channel.clone(), format!("{access} · {crypto}"))
            }
        }
    }

    /// The open room's kind and privacy, in plain words.
    fn n_security(&self) -> (String, String) {
        let s = self.status.as_ref();
        let (_, crypto) = channel_security(
            &self.active_channel,
            s.map(|s| s.mode),
            s.map(|s| s.preset.as_str()).unwrap_or(""),
            s.map(|s| s.hub_ok).unwrap_or(false),
        );
        let kind = if crate::chat_line::is_direct(&self.active_channel) {
            "Direct chat"
        } else if crate::slash::is_bulletin(&self.active_channel) {
            "Public room"
        } else {
            "Closed room"
        };
        (kind.to_string(), crypto.to_lowercase())
    }

    fn n_toolbar(&mut self, ctx: &egui::Context) {
        let p = pal();
        // macOS 26: the toolbar is one surface with the content below it.
        let fill = if look::look() == look::Look::MacOs {
            p.bg
        } else {
            p.topbar
        };
        egui::TopBottomPanel::top("n_toolbar")
            .exact_height(48.0)
            .frame(
                egui::Frame::none()
                    .fill(fill)
                    .stroke(hairline(p.line))
                    .inner_margin(egui::Margin::symmetric(14.0, 6.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    let (title, sub) = self.n_title();
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.label(words(title, p.fg).size(14.0).strong());
                        if !sub.is_empty() {
                            ui.label(words(sub, p.dim).size(11.0));
                        }
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        // Map and Quit are quiet; Stop station is the one
                        // red action, set apart by a line (Tobias 2026-12-04).
                        ui.spacing_mut().item_spacing.x = 4.0;
                        if quiet_tool_button(ui, "Quit")
                            .on_hover_text("Stop the station and close the app.")
                            .clicked()
                        {
                            self.quit_app(ctx);
                        }
                        if quiet_tool_button(ui, "Map")
                            .on_hover_text(
                                "The station map: who this radio heard, and the network.",
                            )
                            .clicked()
                        {
                            self.open_map();
                        }
                        if self.configured() {
                            ui.add_space(6.0);
                            let (line, _) =
                                ui.allocate_exact_size(egui::vec2(1.0, 26.0), egui::Sense::hover());
                            ui.painter().vline(
                                line.center().x,
                                line.y_range(),
                                Stroke::new(1.0_f32, p.line),
                            );
                            ui.add_space(10.0);
                            if self.status.is_some() {
                                if ui
                                    .add(weighty_tool_button("■ Stop station", p.red))
                                    .on_hover_text("Stop the station: nothing is sent or heard.")
                                    .clicked()
                                {
                                    self.stop_station();
                                }
                            } else if ui
                                .add(weighty_tool_button("▶ Start station", p.green))
                                .on_hover_text("Start the station.")
                                .clicked()
                            {
                                self.start_station();
                            }
                            ui.add_space(4.0);
                        }
                        self.software.top_link(ui);
                    });
                });
            });
    }

    fn n_sidebar(&mut self, ctx: &egui::Context, enter: bool) {
        let p = pal();
        // macOS 26 draws the sidebar as a rounded pane floating inside the
        // window (HIG Sidebars, Liquid Glass); the others sit flush.
        let float = if look::look() == look::Look::MacOs {
            SIDEBAR_FLOAT
        } else {
            0.0
        };
        if float > 0.0 {
            // The window shows round the floating sidebar.
            ctx.layer_painter(egui::LayerId::background()).rect_filled(
                ctx.screen_rect(),
                0.0,
                p.bg,
            );
        }
        // The floating gap is the panel's own (clear) margin, with the
        // rounded pane drawn inside it. egui's panel does not count a
        // frame's outer margin, so an outer margin got clipped and the
        // pane lost its right-hand corners and edge.
        let pane = egui::Frame::none()
            .fill(p.shell)
            .stroke(hairline(p.line))
            .rounding(if float > 0.0 { 12.0 } else { 0.0 })
            .inner_margin(egui::Margin::symmetric(10.0, 12.0));
        egui::SidePanel::left("n_sidebar")
            .exact_width(SIDEBAR_W + 2.0 * float)
            .resizable(false)
            .show_separator_line(float == 0.0)
            .frame(egui::Frame::none().inner_margin(egui::Margin::same(float)))
            .show(ctx, |ui| {
                pane.show(ui, |ui| self.n_sidebar_body(ui, float, enter));
            });
    }

    fn n_sidebar_body(&mut self, ui: &mut egui::Ui, float: f32, enter: bool) {
        let p = pal();
        ui.spacing_mut().item_spacing.y = 2.0;
        if float > 0.0 {
            // The window's own close, minimise and zoom buttons
            // sit here, inside the sidebar (macOS 26).
            ui.add_space(super::mac::TRAFFIC_LIGHTS_H);
        }
        self.n_station_card(ui);
        ui.add_space(10.0);
        self.n_nav(ui);
        // Footer first so the lists can take the rest.
        egui::TopBottomPanel::bottom("n_side_foot")
            .frame(egui::Frame::none().inner_margin(egui::Margin::symmetric(4.0, 6.0)))
            .show_inside(ui, |ui| {
                // Hub state on the left, version and a round help button
                // on the right (Tobias 2026-12-04: the old three bits of
                // small text read as one line).
                ui.horizontal(|ui| {
                    if let Some(st) = &self.status {
                        let (hub, color) = hub_row(st.mode, st.hub_ok);
                        let r = ui
                            .horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                let (dot, _) = ui.allocate_exact_size(
                                    egui::vec2(7.0, 7.0),
                                    egui::Sense::hover(),
                                );
                                ui.painter().circle_filled(dot.center(), 3.5, color);
                                let word = match hub {
                                    "UP" => "Hub connected",
                                    "DOWN" => "Hub not reachable",
                                    _ => "Hub not used",
                                };
                                ui.label(words(word, p.dim).size(11.5));
                            })
                            .response;
                        hover_tip(
                            &ui.interact(r.rect, ui.id().with("hub_foot"), egui::Sense::hover()),
                            "The internet hub links you to the map and to internet stations. Radio and Radio+ do not use it.",
                        );
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if help_button(ui, self.help_open)
                            .on_hover_text(if self.help_open {
                                "Hide keys and commands"
                            } else {
                                "Keys and commands"
                            })
                            .clicked()
                        {
                            self.help_open = !self.help_open;
                            self.center = CenterView::Chat;
                            self.leave_setup();
                        }
                        ui.add_space(2.0);
                        let v = ui
                            .add(
                                egui::Label::new(words(version_label(), p.dim).size(11.5))
                                    .sense(egui::Sense::click()),
                            )
                            .on_hover_text("Software: updates and restarts");
                        if v.clicked() {
                            self.software.open = true;
                        }
                    });
                });
            });
        egui::ScrollArea::vertical()
            .id_salt("n_side_lists")
            .auto_shrink([false, false])
            .show(ui, |ui| self.n_lists(ui, enter));
    }

    fn n_station_card(&mut self, ui: &mut egui::Ui) {
        let p = pal();
        let call = self.callsign.trim().to_string();
        ui.horizontal(|ui| {
            avatar(ui, &call, p.accent, 38.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.label(words(&call, p.fg).size(15.0).strong());
                // What the station is doing lives in the state bar on the
                // right only; this card just names the station.
                match &self.status {
                    Some(s) => {
                        let khz = self.freq_pending.unwrap_or(s.freq_khz);
                        let sub = if khz > 0 && s.mode != Mode::Internet {
                            format!("{} · {} MHz", s.mode.as_str(), crate::band::fmt_mhz(khz))
                        } else {
                            s.mode.as_str().to_string()
                        };
                        ui.label(words(sub, p.dim).size(11.0));
                    }
                    None => {
                        ui.label(words("Stopped", Tone::Grey.color()).size(11.0));
                    }
                }
            });
        });
    }

    fn n_nav(&mut self, ui: &mut egui::Ui) {
        let setup = self.show_setup;
        let chat_unread = self.direct_unread_total() as u64;
        if side_row(
            ui,
            "💬",
            "Live chat",
            !setup && self.center == CenterView::Chat,
            true,
            chat_unread,
        )
        .clicked()
        {
            self.center = CenterView::Chat;
            self.leave_setup();
        }
        let block = self.m73_email_block();
        let email = side_row(
            ui,
            "✉",
            "Email",
            !setup && self.center == CenterView::Email,
            block.is_none(),
            self.mail_unread,
        );
        if let Some(why) = &block {
            hover_tip(&email, why.as_str());
        }
        if email.clicked() {
            self.center = CenterView::Email;
            self.leave_setup();
        }
        if side_row(
            ui,
            "📶",
            "On air",
            !setup && self.center == CenterView::Traffic,
            true,
            0,
        )
        .clicked()
        {
            self.center = CenterView::Traffic;
            self.last_traffic_poll = Instant::now() - Duration::from_secs(5);
            self.leave_setup();
        }
        if side_row(ui, "⚙", "Setup", setup, true, 0).clicked() {
            self.error.clear();
            if setup {
                self.leave_setup();
            } else {
                self.show_setup = true;
                self.hw = None;
                self.hw_rx = None;
            }
        }
    }

    /// Rooms and direct chats, and the boxes to open new ones. `enter`:
    /// Enter was pressed this frame (the window takes it before the boxes
    /// see it, so a box checks it has focus).
    fn n_lists(&mut self, ui: &mut egui::Ui, enter: bool) {
        let p = pal();
        let in_chat = !self.show_setup && self.center == CenterView::Chat;
        let mut switch_to = None;
        let mut open_direct = None;
        let rooms_plus = side_heading(ui, "Rooms");
        for ch in self.joined.clone() {
            let on = in_chat && ch.eq_ignore_ascii_case(&self.active_channel);
            let shown = ch.trim_start_matches(['#', '&']).to_string();
            if side_row(ui, "#", &shown, on, true, 0).clicked() {
                switch_to = Some(ch);
            }
        }
        if let Some(plus) = rooms_plus {
            side_popover(ui, "rooms_pop", &plus, |ui| {
                ui.label(words("New room", p.fg).strong());
                self.room_box(ui, enter, 150.0);
            });
        } else {
            // A gap between the list and its box, so the box does not sit
            // on the last row (Tobias 2026-12-03).
            ui.add_space(6.0);
            self.room_box(ui, enter, SIDE_BOX_W);
        }
        let direct_plus = side_heading(ui, "Direct chats");
        for peer in self.direct.clone() {
            let n = self.direct_unread.get(&peer).copied().unwrap_or(0) as u64;
            let on = in_chat && peer.eq_ignore_ascii_case(&self.active_channel);
            let sealed = self
                .status
                .as_ref()
                .map(|s| s.sealed_for(&peer))
                .unwrap_or(false);
            if side_row(
                ui,
                if sealed { SIDE_LOCK } else { "👤" },
                &peer,
                on,
                true,
                n,
            )
            .clicked()
            {
                open_direct = Some(peer);
            }
        }
        if let Some(plus) = direct_plus {
            side_popover(ui, "direct_pop", &plus, |ui| {
                ui.label(words("New direct chat", p.fg).strong());
                if let Some(peer) = self.direct_box(ui, enter, 150.0) {
                    open_direct = Some(peer);
                }
            });
        } else {
            // A gap between the list and its box, so the box does not sit
            // on the last row (Tobias 2026-12-03).
            ui.add_space(6.0);
            if let Some(peer) = self.direct_box(ui, enter, SIDE_BOX_W) {
                open_direct = Some(peer);
            }
        }
        // macOS: the stations heard sit here, under the chats (Tobias
        // 2026-12-04), not in the station panel.
        let mut heard_call = None;
        if look::mac() {
            if let Some(s) = self.status.clone().filter(|s| !s.heard.is_empty()) {
                mac_side_heading(ui, "Heard", false);
                let now = crate::status::unix_now_f64() as i64;
                for h in s.heard.iter().take(30) {
                    if heard_row(ui, &h.callsign, &heard_note(h, now)).clicked() {
                        heard_call = Some(h.callsign.clone());
                    }
                }
            }
        }
        if let Some(call) = heard_call {
            self.heard_clicked(&call);
        }
        if let Some(ch) = switch_to {
            self.center = CenterView::Chat;
            self.leave_setup();
            self.switch_channel(ch);
        }
        if let Some(peer) = open_direct {
            self.direct_new.clear();
            self.center = CenterView::Chat;
            self.leave_setup();
            self.open_direct(&peer);
        }
    }

    /// The New room box and Create.
    fn room_box(&mut self, ui: &mut egui::Ui, enter: bool, w: f32) {
        let p = pal();
        ui.horizontal(|ui| {
            let typed = ui.add(
                egui::TextEdit::singleline(&mut self.chan_new)
                    .margin(field_margin(ui))
                    .desired_width(w)
                    .hint_text(words("New room", p.dim)),
            );
            if ui
                .add_sized(side_button_size(ui), button("Create", p.fg))
                .on_hover_text("Make a closed room of up to 8 letters and invite people to it.")
                .clicked()
                || (enter && typed.has_focus())
            {
                self.create_channel();
                ui.memory_mut(|m| m.close_popup());
            }
        });
    }

    /// The Callsign box and Open: the callsign to open a chat with.
    fn direct_box(&mut self, ui: &mut egui::Ui, enter: bool, w: f32) -> Option<String> {
        let p = pal();
        let mut out = None;
        ui.horizontal(|ui| {
            let typed = ui.add(
                egui::TextEdit::singleline(&mut self.direct_new)
                    .margin(field_margin(ui))
                    .desired_width(w)
                    .hint_text(words("Callsign", p.dim)),
            );
            let enter = enter && typed.has_focus();
            if ui
                .add_sized(side_button_size(ui), button("Open", p.fg))
                .on_hover_text("Start a direct chat with this callsign.")
                .clicked()
                || enter
            {
                let peer = self.direct_new.trim().to_string();
                if !peer.is_empty() {
                    out = Some(peer);
                    ui.memory_mut(|m| m.close_popup());
                }
            }
        });
        out
    }

    fn n_inspector(&mut self, ctx: &egui::Context) {
        let p = pal();
        egui::SidePanel::right("n_inspector")
            .exact_width(INSPECTOR_W)
            .resizable(false)
            .frame(
                egui::Frame::none()
                    .fill(p.bg)
                    .stroke(hairline(p.line))
                    .inner_margin(egui::Margin::symmetric(14.0, 12.0)),
            )
            .show(ctx, |ui| {
                // Inspector rows are tighter than a settings form (HIG: 22 pt
                // regular controls on macOS), so the whole station fits on a
                // 13-inch laptop without scrolling (Tobias 2026-12-04). The
                // outer scroll only shows in a window shorter than that.
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.spacing_mut().interact_size.y = INSPECTOR_ROW_H;
                egui::ScrollArea::vertical()
                    .id_salt("n_inspector")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        self.station_panel(ui);
                        if let Some(s) = self.status.clone() {
                            // Heard only shows when it fits under the
                            // station, so it never makes the panel scroll.
                            let fits = ui.clip_rect().bottom() - ui.cursor().top()
                                >= 34.0 + INSPECTOR_ROW_H;
                            // macOS shows Heard in the sidebar instead.
                            if !s.heard.is_empty() && fits && !look::mac() {
                                inspector_group(ui, "Heard");
                                // Heard takes the room left below the
                                // station and scrolls on its own.
                                let room = (ui.clip_rect().bottom() - ui.cursor().top())
                                    .max(INSPECTOR_ROW_H + 2.0);
                                egui::ScrollArea::vertical()
                                    .id_salt("n_heard")
                                    .max_height(room)
                                    .auto_shrink([false, true])
                                    .show(ui, |ui| {
                                        let mut clicked = None;
                                        let now = crate::status::unix_now_f64() as i64;
                                        for h in s.heard.iter().take(30) {
                                            let row = ui.horizontal(|ui| {
                                                let r = ui.add(
                                                    egui::Label::new(words(&h.callsign, p.fg))
                                                        .sense(egui::Sense::click()),
                                                );
                                                ui.with_layout(
                                                    egui::Layout::right_to_left(
                                                        egui::Align::Center,
                                                    ),
                                                    |ui| {
                                                        ui.label(
                                                            words(heard_note(h, now), p.dim)
                                                                .size(11.5),
                                                        );
                                                    },
                                                );
                                                r
                                            });
                                            if row
                                                .inner
                                                .on_hover_text("Click to open a direct chat")
                                                .clicked()
                                            {
                                                clicked = Some(h.callsign.clone());
                                            }
                                        }
                                        if let Some(call) = clicked {
                                            self.heard_clicked(&call);
                                        }
                                    });
                            }
                        }
                    });
            });
    }

    fn n_chat(
        &mut self,
        ctx: &egui::Context,
        suggestions: &[crate::slash::Suggestion],
        enter: bool,
    ) {
        let p = pal();
        let palette_h = if suggestions.is_empty() {
            0.0
        } else {
            (suggestions.len().min(8) as f32) * 28.0 + 28.0
        };
        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(p.bg))
            .show(ctx, |ui| {
                let in_direct = crate::chat_line::is_direct(&self.active_channel);
                if in_direct {
                    self.direct_unread.remove(&self.active_channel);
                }
                if look::mac() {
                    self.mac_hint(ui, in_direct);
                } else {
                    self.n_banner(ui, in_direct, enter);
                }
                let panel_top = ui.max_rect().top();
                let mut input_rect = None;
                ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                    egui::Frame::none()
                        .fill(p.bg)
                        .stroke(hairline(p.line))
                        .inner_margin(egui::Margin::symmetric(14.0, 10.0))
                        .show(ui, |ui| {
                            // Keys swapping: the lock bar stands in for
                            // the message box until the swap is proven.
                            let peer = self.active_channel.clone();
                            let swap = in_direct
                                .then(|| {
                                    super::lock_bar::swap_for(self.status.as_ref(), &peer).cloned()
                                })
                                .flatten();
                            if let Some(v) = swap {
                                let our = self
                                    .status
                                    .as_ref()
                                    .map(|s| s.callsign.clone())
                                    .unwrap_or_default();
                                let act = super::lock_bar::paint(ui, &our, &peer, &v);
                                if let Some(cmd) = super::lock_bar::command(act, &peer) {
                                    self.send_irc(&cmd);
                                }
                                return;
                            }
                            let sealed = in_direct
                                && self.status.as_ref().is_some_and(|s| s.sealed_for(&peer));
                            let font = FontId::proportional(14.0);
                            let row_h = chat_input_height(
                                ui,
                                &self.draft,
                                ui.available_width() - 90.0,
                                &font,
                            )
                            .max(28.0);
                            ui.allocate_ui_with_layout(
                                egui::vec2(ui.available_width(), row_h),
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    // macOS: a Messages-style rounded field
                                    // with a round send arrow beside it.
                                    let mac = look::look() == look::Look::MacOs;
                                    let width = ui.available_width()
                                        - if mac { SEND_DOT + 8.0 } else { 80.0 };
                                    let hint = if sealed {
                                        format!("Encrypted message to {}", self.active_channel)
                                    } else if in_direct {
                                        format!("Message {}", self.active_channel)
                                    } else {
                                        format!(
                                            "Message {}, or /join /invite /part",
                                            self.active_channel
                                        )
                                    };
                                    let resp = ui
                                        .scope(|ui| {
                                            if mac {
                                                let v = &mut ui.visuals_mut().widgets;
                                                for w in [
                                                    &mut v.inactive,
                                                    &mut v.hovered,
                                                    &mut v.active,
                                                    &mut v.open,
                                                    &mut v.noninteractive,
                                                ] {
                                                    w.rounding = egui::Rounding::same(14.0);
                                                }
                                            }
                                            chat_input(
                                                ui,
                                                &mut self.draft,
                                                width,
                                                words(hint, p.dim),
                                                font,
                                                true,
                                            )
                                        })
                                        .inner;
                                    if enter {
                                        resp.request_focus();
                                    }
                                    input_rect = Some(resp.rect + INPUT_MARGIN);
                                    let send = if mac {
                                        send_dot(ui, !self.draft.trim().is_empty())
                                    } else {
                                        ui.add(primary("Send").min_size(egui::vec2(68.0, 28.0)))
                                    };
                                    if send.clicked() {
                                        self.send_chat();
                                        resp.request_focus();
                                    }
                                },
                            );
                        });
                    ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                        egui::Frame::none()
                            .inner_margin(egui::Margin::symmetric(16.0, 8.0))
                            .show(ui, |ui| self.n_log(ui));
                    });
                });
                self.paint_slash_palette(ui, input_rect, panel_top, suggestions, palette_h);
            });
    }

    /// The note on what this room is, and its tools.
    fn n_banner(&mut self, ui: &mut egui::Ui, in_direct: bool, enter: bool) {
        let p = pal();
        let note = if in_direct {
            format!(
                "Direct chat with {}. Only this station is addressed, and amateur radio cannot hide message text unless it is encrypted.",
                self.active_channel
            )
        } else if crate::slash::is_bulletin(&self.active_channel) {
            format!(
                "Public room. Anyone on the network can read {}, and amateur radio cannot hide message text.",
                self.active_channel
            )
        } else {
            "Closed room: an invite list. Amateur radio cannot hide message text.".to_string()
        };
        let mut prio_cmd = None;
        egui::Frame::none()
            .fill(p.accent.gamma_multiply(if p.dark { 0.16 } else { 0.10 }))
            .stroke(hairline(p.line))
            .inner_margin(egui::Margin::symmetric(16.0, 8.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.label(words(format!("ℹ  {note}"), p.fg).size(12.5));
                });
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    if in_direct {
                        let peer = self.active_channel.clone();
                        let (sealed, accepted) = self
                            .status
                            .as_ref()
                            .map_or((false, false), |s| (s.sealed_for(&peer), s.encrypt_accepted));
                        let swap = super::lock_bar::swap_for(self.status.as_ref(), &peer);
                        let (label, color) = if super::lock_bar::busy(swap) {
                            ("Encrypting…", p.amber)
                        } else if super::lock_bar::failed(swap) {
                            ("No answer", p.red)
                        } else if sealed {
                            ("Encrypted", p.green)
                        } else {
                            ("Unencrypted", p.dim)
                        };
                        let lock = lock_button(ui, label, !sealed, color, |l| {
                            egui::Button::new(words(l, color))
                                .fill(pal().control)
                                .stroke(hairline(pal().line))
                        })
                        .on_hover_text(if sealed {
                            "Messages and files to this station are encrypted. Click to send them unencrypted instead."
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
                        let files = ui.add(button("Received files", p.fg)).on_hover_text(format!(
                            "To send a file, drag it onto this window (up to {}, vhf-fm, vhf-fast or afsk-1200 only; pictures on vhf-fast only, shrunk to fit 8 KB). Click to open the folder where received files are saved.",
                            crate::proto::file::human_size(crate::proto::file::FILE_MAX_BYTES)
                        ));
                        if files.clicked() {
                            self.open_received_files();
                        }
                        if ui
                            .add(button("Close chat", p.red))
                            .on_hover_text("Take this direct chat off the list. A new message from them opens it again.")
                            .clicked()
                        {
                            self.close_direct();
                        }
                    } else if !crate::slash::is_bulletin(&self.active_channel) {
                        let typed = ui.add(
                            egui::TextEdit::singleline(&mut self.invite_draft)
.margin(field_margin(ui))
                                .desired_width(110.0)
                                .hint_text(words("Callsign", p.dim)),
                        );
                        if ui.add(button("Invite", p.fg)).clicked() || (enter && typed.has_focus()) {
                            self.invite_to_current();
                        }
                        let current = self
                            .status
                            .as_ref()
                            .map(|s| s.prio_for_channel(&self.active_channel).to_string())
                            .unwrap_or_else(|| "routine".into());
                        if let Some(next) = prio_pick(ui, &current) {
                            prio_cmd = Some(format!("/prio {next}"));
                        }
                        if ui
                            .add(button("Leave room", p.red))
                            .on_hover_text("Remove this room on this computer and tell the others you left. The room stays for anyone still in it.")
                            .clicked()
                        {
                            self.leave_current();
                        }
                    }
                    if ui
                        .add(button("Clear chat", p.fg))
                        .on_hover_text("Remove this room's chat from this computer only. Other stations keep their copy.")
                        .clicked()
                    {
                        self.clear_active_chat();
                    }
                });
                let people = self
                    .members
                    .get(&self.active_channel)
                    .cloned()
                    .unwrap_or_default();
                if !people.is_empty() {
                    ui.label(words(format!("Members: {}", people.join(", ")), p.dim).size(11.5));
                }
            });
        if let Some(cmd) = prio_cmd {
            self.send_cmd(&cmd);
        }
    }

    fn n_log(&mut self, ui: &mut egui::Ui) {
        let active = self.active_channel.clone();
        let show_snr = self.status.as_ref().map(|s| s.show_snr).unwrap_or(true);
        let mut open_folder_of: Option<String> = None;
        let mut cancel_file: Option<String> = None;
        let mut heard_click: Option<String> = None;
        egui::ScrollArea::vertical()
            .stick_to_bottom(true)
            .auto_shrink([false, false])
            .drag_to_scroll(false)
            .show(ui, |ui| {
                ui.style_mut().interaction.selectable_labels = true;
                ui.spacing_mut().item_spacing.y = 2.0;
                if self.help_open {
                    ui.add_space(8.0);
                    if help_card(ui) {
                        self.help_open = false;
                    }
                    ui.add_space(12.0);
                }
                for line in &self.chat {
                    if !line.channel.is_empty() && !line.channel.eq_ignore_ascii_case(&active) {
                        continue;
                    }
                    if line.sys {
                        ui.add_space(4.0);
                        ui.vertical_centered(|ui| match split_lock(&line.text) {
                            // A line about keys leads with a drawn padlock.
                            Some((open, rest)) => {
                                let tone = if open { pal().dim } else { pal().green };
                                lock_label(ui, rest, 11.5, open, tone, pal().dim);
                            }
                            None => {
                                ui.label(words(&line.text, pal().dim).size(11.5));
                            }
                        });
                        ui.add_space(4.0);
                        continue;
                    }
                    let mine = line.nick.eq_ignore_ascii_case(&self.callsign);
                    let actions = self.n_line(ui, line, mine, show_snr);
                    if let Some(path) = actions.open_folder {
                        open_folder_of = Some(path);
                    }
                    if actions.cancel {
                        cancel_file = Some(line.msgid.clone());
                    }
                    if actions.nick && !mine {
                        heard_click = Some(line.nick.clone());
                    }
                }
            });
        if let Some(path) = open_folder_of {
            if let Some(dir) = std::path::Path::new(&path).parent() {
                let _ = open::that(dir);
            }
        }
        if let Some(id) = cancel_file {
            self.send_cmd(&format!("/radio filecancel {id}"));
        }
        if let Some(call) = heard_click {
            self.heard_clicked(&call);
        }
    }

    /// One message as a chat bubble (iMessage-like, as in the mockups):
    /// ours on the right in the accent colour, theirs on the left in grey
    /// with the callsign above in a room. Under each bubble: what happened
    /// to it (status guide) and the time.
    fn n_line(
        &self,
        ui: &mut egui::Ui,
        line: &ChatLine,
        mine: bool,
        show_snr: bool,
    ) -> LineActions {
        let p = pal();
        let mut out = LineActions::default();
        let in_room = self.active_channel.starts_with(['#', '&']);
        let max_w = (ui.available_width() * 0.7).clamp(160.0, 560.0);
        let align = if mine {
            egui::Align::Max
        } else {
            egui::Align::Min
        };
        ui.add_space(6.0);
        ui.with_layout(egui::Layout::top_down(align), |ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            if !mine && in_room {
                let name = ui.add(
                    egui::Label::new(words(&line.nick, p.dim).size(11.5))
                        .sense(egui::Sense::click()),
                );
                if name.on_hover_text("Click to open a direct chat").clicked() {
                    out.nick = true;
                }
            }
            let pending = crate::chat_line::unconfirmed(line, &self.callsign);
            let (fill, ink) = if mine {
                let fill = if pending {
                    my_bubble(p).gamma_multiply(0.55)
                } else {
                    my_bubble(p)
                };
                (fill, Color32::WHITE)
            } else {
                (their_bubble(p), p.fg)
            };
            match crate::chat_line::saved_file(&line.text) {
                Some((lead, path)) => {
                    let name = std::path::Path::new(path)
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| path.to_string());
                    let text = format!("{} 📎 {name}", lead.trim_end());
                    if bubble(ui, &text, fill, ink, max_w, true, mine)
                        .on_hover_text(format!("{path}\nOpen the folder it is in"))
                        .clicked()
                    {
                        out.open_folder = Some(path.to_string());
                    }
                }
                None => {
                    bubble(
                        ui,
                        &shown_text(ui, &line.text),
                        fill,
                        ink,
                        max_w,
                        false,
                        mine,
                    );
                }
            }
            if !line.progress.is_empty() {
                let (frac, label, tone) = file_step(&line.progress, &line.ticks, mine);
                let stop = file_cancellable(line, mine);
                under_bubble(ui, mine, |ui, first| {
                    if first {
                        bar(ui, frac, tone.color());
                    } else if stop
                        && ui
                            .add(button("Stop", p.fg).small())
                            .on_hover_text(FILE_CANCEL_HINT)
                            .clicked()
                    {
                        out.cancel = true;
                    }
                });
                status_words(ui, tone_mark(tone), &label, tone);
            }
            let footer = crate::chat_line::group_footer(line, crate::chat_parts::unix_now());
            if let Some((_, text, tone)) = &footer {
                let tone = match tone {
                    crate::chat_line::FooterTone::InProgress => Tone::Amber,
                    crate::chat_line::FooterTone::Done => Tone::Green,
                    crate::chat_line::FooterTone::Missing => Tone::Red,
                };
                under_bubble(ui, mine, |ui, first| {
                    if first {
                        blocks(ui, line);
                    } else {
                        let shown = text.split(" · ").next().unwrap_or(text);
                        status_words(ui, "", &capital(shown), tone).on_hover_text(text.as_str());
                    }
                });
                if tone == Tone::Amber {
                    ui.ctx().request_repaint_after(Duration::from_secs(5));
                }
            }
            // The status line: what happened to it, then the time.
            let time = if line.when.is_empty() {
                String::new()
            } else {
                let short = line.when.rsplit(' ').next().unwrap_or(&line.when);
                short.get(..5).unwrap_or(short).to_string()
            };
            let mut status: Option<(String, Tone)> = None;
            let mut info = String::new();
            if mine {
                if line.progress.is_empty() && footer.is_none() {
                    status = look::chat_status(&line.ticks, line.tries, &line.via)
                        .map(|(t, tone)| (format!("{} {t}", tone_mark(tone)), tone));
                }
            } else {
                info = look::heard_by(&line.via).to_string();
                if let Some(db) = line.snr.filter(|_| show_snr) {
                    if info.is_empty() {
                        info = format!("{db:.0} dB");
                    } else {
                        info = format!("{info} · {db:.0} dB");
                    }
                }
            }
            if status.is_some() || !info.is_empty() || !time.is_empty() {
                let when = line.when.clone();
                under_bubble(ui, mine, |ui, first| {
                    if first {
                        if let Some((t, tone)) = &status {
                            ui.label(words(t.trim(), tone.color()).size(11.5).strong())
                                .on_hover_text(tick_hint(&line.ticks));
                        } else if !info.is_empty() {
                            ui.label(words(&info, p.dim).size(11.5))
                                .on_hover_text(SNR_HINT);
                        }
                    } else if !time.is_empty() {
                        let lead = if status.is_some() || !info.is_empty() {
                            "· "
                        } else {
                            ""
                        };
                        ui.label(words(format!("{lead}{time}"), p.dim).size(11.5))
                            .on_hover_text(format!("received {when}"));
                    }
                });
            }
        });
        ui.add_space(2.0);
        out
    }
}

/// The fill of our own bubble, which always carries white words (Tobias
/// 2026-12-04): the accent, except Windows dark, whose light-blue accent
/// is too pale for white, so it takes Windows' own deeper blue.
fn my_bubble(p: look::Palette) -> Color32 {
    if look::look() == look::Look::Windows && p.dark {
        Color32::from_rgb(0x00, 0x67, 0xc0)
    } else {
        p.accent
    }
}

/// A bubble's corners. Windows 11 draws rounded squares with one tighter
/// corner on the speaker's side, as in the Windows mock-ups (Tobias
/// 2026-12-04); macOS and elementary keep the round iMessage bubble.
fn bubble_rounding(height: f32, mine: bool) -> egui::Rounding {
    if look::look() == look::Look::Windows {
        let (big, small) = (8.0, 3.0);
        if mine {
            egui::Rounding {
                nw: big,
                ne: small,
                sw: big,
                se: big,
            }
        } else {
            egui::Rounding {
                nw: small,
                ne: big,
                sw: big,
                se: big,
            }
        }
    } else {
        egui::Rounding::same((height / 2.0).min(17.0))
    }
}

/// The grey of another station's bubble (iMessage's received grey).
fn their_bubble(p: look::Palette) -> Color32 {
    if p.dark {
        Color32::from_rgb(0x3a, 0x3a, 0x3c)
    } else {
        Color32::from_rgb(0xe9, 0xe9, 0xeb)
    }
}

/// A rounded bubble just wide enough for its words, up to `max_w`, placed
/// by the layout it sits in (right for ours, left for theirs).
fn bubble(
    ui: &mut egui::Ui,
    text: &str,
    fill: Color32,
    ink: Color32,
    max_w: f32,
    link: bool,
    mine: bool,
) -> egui::Response {
    let pad = egui::vec2(12.0, 7.0);
    let galley = ui.fonts(|f| {
        f.layout(
            text.to_owned(),
            FontId::proportional(14.0),
            ink,
            max_w - 2.0 * pad.x,
        )
    });
    let size = galley.size() + 2.0 * pad;
    let sense = if link {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    ui.painter()
        .rect_filled(rect, bubble_rounding(size.y, mine), fill);
    ui.painter().galley(rect.min + pad, galley, ink);
    if link {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    }
}

/// A row of two items under a bubble, on the bubble's side. `add` is
/// called with `true` for the first item in reading order and `false` for
/// the second, so ours line up on the right in the same order.
/// The round send button beside the macOS message field.
const SEND_DOT: f32 = 28.0;

/// Messages' round blue arrow: grey until there is something to send.
fn send_dot(ui: &mut egui::Ui, ready: bool) -> egui::Response {
    let p = pal();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(SEND_DOT, SEND_DOT), egui::Sense::click());
    let fill = if ready { p.accent } else { p.line };
    let fill = if resp.hovered() && ready {
        fill.gamma_multiply(0.9)
    } else {
        fill
    };
    let c = rect.center();
    ui.painter().circle_filled(c, SEND_DOT / 2.0, fill);
    let ink = egui::Stroke::new(2.0_f32, if ready { p.on_accent } else { p.dim });
    let (top, bottom) = (c.y - 6.5, c.y + 6.5);
    ui.painter()
        .line_segment([egui::pos2(c.x, top), egui::pos2(c.x, bottom)], ink);
    ui.painter().line_segment(
        [egui::pos2(c.x - 5.0, top + 5.0), egui::pos2(c.x, top)],
        ink,
    );
    ui.painter().line_segment(
        [egui::pos2(c.x + 5.0, top + 5.0), egui::pos2(c.x, top)],
        ink,
    );
    resp.on_hover_text("Send (Return)")
}

/// Height of the status line under a bubble.
const UNDER_BUBBLE_H: f32 = 16.0;

fn under_bubble(ui: &mut egui::Ui, mine: bool, mut add: impl FnMut(&mut egui::Ui, bool)) {
    if mine {
        // A fixed row height: a bare right-to-left layout would take the
        // whole log's height and centre itself in it.
        let size = egui::vec2(ui.available_width(), UNDER_BUBBLE_H);
        ui.allocate_ui_with_layout(
            size,
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                add(ui, false);
                add(ui, true);
            },
        );
    } else {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            add(ui, true);
            add(ui, false);
        });
    }
}

/// One heard station in the macOS sidebar: an antenna, the callsign, and
/// how it was heard on the right. A click opens a chat with it.
fn heard_row(ui: &mut egui::Ui, call: &str, note: &str) -> egui::Response {
    let p = pal();
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 28.0), egui::Sense::click());
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect, 6.0, p.fg.gamma_multiply(0.06));
    }
    icons::paint(
        ui.painter(),
        egui::Rect::from_center_size(
            rect.left_center() + egui::vec2(16.0, 0.0),
            egui::vec2(16.0, 16.0),
        ),
        Icon::Antenna,
        p.dim,
    );
    let note_g = ui
        .painter()
        .layout_no_wrap(note.to_string(), FontId::proportional(11.0), p.dim);
    let note_w = note_g.size().x;
    ui.painter().galley(
        egui::pos2(
            rect.right() - 8.0 - note_w,
            rect.center().y - note_g.size().y / 2.0,
        ),
        note_g,
        p.dim,
    );
    let mut job = egui::text::LayoutJob::simple_singleline(
        call.to_string(),
        FontId::proportional(13.0),
        p.fg,
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 32.0 - note_w - 16.0);
    let g = ui.painter().layout_job(job);
    ui.painter().galley(
        egui::pos2(rect.left() + 32.0, rect.center().y - g.size().y / 2.0),
        g,
        p.fg,
    );
    resp.on_hover_text("Open a direct chat")
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// `2m · 4 min · 12 dB` for a heard station.
fn heard_note(h: &crate::status::HeardBrief, now: i64) -> String {
    let tag = match h.band_tag() {
        "inet" => "internet",
        tag => tag,
    };
    let mut bits = vec![
        tag.to_string(),
        modem73::ago_short(now - h.last_heard as i64),
    ];
    if let Some(db) = h.snr {
        bits.push(format!("{db:.0} dB"));
    }
    bits.retain(|b| !b.trim().is_empty());
    bits.join(" · ")
}

/// What a click on a chat line asked for.
#[derive(Default)]
struct LineActions {
    open_folder: Option<String>,
    cancel: bool,
    nick: bool,
}

/// `delivered` -> `Delivered`.
fn capital(t: &str) -> String {
    let mut c = t.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

/// The sidebar's round help button: a "?" in a ring, filled while the
/// help card is open (the HIG help button's shape).
fn help_button(ui: &mut egui::Ui, open: bool) -> egui::Response {
    let p = pal();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::click());
    let (fill, fg) = if open {
        (p.accent, egui::Color32::WHITE)
    } else if resp.hovered() {
        (super::mac::tint(p.shell, p.fg, 0.08), p.fg)
    } else {
        (p.shell, p.fg)
    };
    let painter = ui.painter();
    painter.circle(rect.center(), 9.5, fill, hairline(super::mac::edge()));
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        "?",
        egui::FontId::proportional(12.0),
        fg,
    );
    resp
}

/// Keys and commands, as a card at the top of the chat (native looks; the
/// modem73 layout keeps its own one-line cheat sheet). One shared column
/// for the keys, plain words beside them.
fn help_card(ui: &mut egui::Ui) -> bool {
    let p = pal();
    const SECTIONS: &[(&str, &[(&str, &str)])] = &[
        (
            "Chat",
            &[
                ("Return", "Send the line"),
                ("Shift Return", "Start a new line"),
                ("/", "Show the commands. Tab, Space or Return picks one"),
                ("! or !!", "At the start of a line: priority or emergency"),
            ],
        ),
        (
            "Rooms",
            &[
                ("/join #room", "Open or create a room"),
                ("/invite CALLSIGN", "Add a station to this room"),
                ("/part", "Leave this room on this computer"),
                ("/prio", "This room's usual priority"),
            ],
        ),
        (
            "Good to know",
            &[
                ("+", "Beside Direct chats: start a chat with a callsign"),
                (
                    "Padlock",
                    "Direct chats and Radio+ mail can be encrypted. Rooms never are",
                ),
                ("#bulletin", "Open to everyone. Other rooms are by invite"),
                (
                    "Close",
                    "Hides the window. Quit stops the station and its beacons",
                ),
            ],
        ),
    ];
    let mut close = false;
    let width = ui.available_width().min(620.0);
    ui.vertical_centered(|ui| {
        ui.set_max_width(width);
        egui::Frame::none()
            .fill(p.shell)
            .stroke(hairline(super::mac::edge()))
            .rounding(10.0)
            .inner_margin(egui::Margin::symmetric(16.0, 12.0))
            .show(ui, |ui| {
                ui.set_width(width - 32.0);
                ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.horizontal(|ui| {
                        ui.label(words("Keys and commands", p.fg).size(14.0).strong());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            close = ui
                                .add(
                                    egui::Label::new(words("Done", p.accent).size(12.5))
                                        .sense(egui::Sense::click()),
                                )
                                .clicked();
                        });
                    });
                    for (i, (title, rows)) in SECTIONS.iter().enumerate() {
                        ui.add_space(if i == 0 { 6.0 } else { 10.0 });
                        ui.label(words(title.to_uppercase(), p.dim).size(10.5));
                        ui.add_space(2.0);
                        egui::Grid::new(("help_card", i))
                            .num_columns(2)
                            .spacing(egui::vec2(12.0, 6.0))
                            .min_col_width(130.0)
                            .show(ui, |ui| {
                                for (key, what) in rows.iter() {
                                    key_chip(ui, key);
                                    ui.add(egui::Label::new(words(*what, p.fg).size(12.5)).wrap());
                                    ui.end_row();
                                }
                            });
                    }
                });
            });
    });
    close
}

/// A key or command in a small rounded chip, as in the help card.
fn key_chip(ui: &mut egui::Ui, key: &str) {
    let p = pal();
    egui::Frame::none()
        .fill(super::mac::tint(p.shell, p.fg, 0.07))
        .rounding(5.0)
        .inner_margin(egui::Margin::symmetric(6.0, 2.0))
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(key)
                    .font(egui::FontId::monospace(11.5))
                    .color(p.fg),
            );
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_steps_read_like_the_guide() {
        let (f, t, tone) = file_step("[████░░░░░░░░░░░░░░░░] 8/38 · burst keyed", "[tx]", true);
        assert!((f - 8.0 / 38.0).abs() < 1e-4);
        assert_eq!(
            (t.as_str(), tone),
            ("On the air · 8 of 38 pieces", Tone::Orange)
        );
        let (_, t, tone) = file_step("[█] 38/38 · burst keyed, waiting for report", "[tx]", true);
        assert_eq!(
            (t.as_str(), tone),
            ("Waiting for the far station's report", Tone::Amber)
        );
        let (_, t, tone) = file_step("[█] 12/38 · 26 missing, resending", "[tx]", true);
        assert_eq!(
            (t.as_str(), tone),
            ("12 of 38 confirmed, resending 26", Tone::Amber)
        );
        let (f, t, tone) = file_step("[█] 38/38 · complete", "[ok]", true);
        assert_eq!((f, t.as_str(), tone), (1.0, "Delivered", Tone::Green));
        let (_, t, tone) = file_step("[█] 12/38", "[no]", true);
        assert_eq!(
            (t.as_str(), tone),
            ("Not delivered · 12 of 38 pieces", Tone::Red)
        );
        let (_, t, tone) = file_step("[█] 6/16", "", false);
        assert_eq!(
            (t.as_str(), tone),
            ("Receiving · 6 of 16 pieces", Tone::Amber)
        );
    }
}
