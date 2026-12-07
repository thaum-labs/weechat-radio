//! SPDX-License-Identifier: Apache-2.0
//! The macOS look's own pieces (2026-12 Mac polish, Tobias approved the
//! mockups): the toolbar in the title bar row with capsule buttons, the
//! one-line room note, and the chat's actions in the toolbar.

use super::icons::{self, Icon};
use super::native::{button, primary, words};
use super::*;

/// Height of the macOS toolbar, which shares its row with the window's
/// own close, minimise and zoom buttons.
pub(super) const MAC_TOOLBAR_H: f32 = 52.0;
/// Height of a toolbar capsule (HIG: large toolbar controls).
const CAP_H: f32 = 30.0;
/// Room the window's own buttons take at the top of the sidebar.
pub(super) const TRAFFIC_LIGHTS_H: f32 = 26.0;

/// On a Mac, a look with its own toolbar (modem73, or elementary and
/// Windows 11 if picked) gets a plain title bar row of its own, since the
/// window's title bar is see-through: the window's buttons sit on it and
/// it drags the window. Elsewhere the system title bar is used.
pub(super) fn title_strip(ctx: &egui::Context, fill: Color32, ink: Color32) {
    if !cfg!(target_os = "macos") {
        return;
    }
    egui::TopBottomPanel::top("mac_title_strip")
        .exact_height(28.0)
        .frame(egui::Frame::none().fill(fill))
        .show(ctx, |ui| {
            let r = ui.max_rect();
            let back = ui.interact(r, ui.id().with("drag"), egui::Sense::click_and_drag());
            if back.drag_started() {
                ctx.send_viewport_cmd(ViewportCommand::StartDrag);
            }
            ui.painter().text(
                r.center(),
                egui::Align2::CENTER_CENTER,
                app_window_title(),
                FontId::proportional(12.0),
                ink,
            );
        });
}

/// The tall title bar is on (2), off (1) or not set yet (0).
static TALL_TITLE_BAR: AtomicU8 = AtomicU8::new(0);

/// macOS look: the window's own close, minimise and zoom buttons sit
/// inside the floating sidebar, level with the 52 pt toolbar. macOS only
/// puts them there (about 20 pt in and down) when the window has a
/// toolbar, so the window gets an empty one, as winit's unified title
/// bar and Electron's `hiddenInset` do. Without it they sat on the
/// sidebar's top-left corner (Tobias, rc10). Other looks keep the plain
/// 28 pt title bar row.
pub(super) fn tall_title_bar(frame: &eframe::Frame, tall: bool) {
    let want = if tall { 2 } else { 1 };
    if TALL_TITLE_BAR.load(Ordering::Relaxed) != want && set_title_bar(frame, tall) {
        TALL_TITLE_BAR.store(want, Ordering::Relaxed);
    }
}

#[cfg(target_os = "macos")]
fn set_title_bar(frame: &eframe::Frame, tall: bool) -> bool {
    use objc::runtime::{Object, BOOL, NO};
    use objc::{class, msg_send, sel, sel_impl};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let Ok(handle) = frame.window_handle() else {
        return false;
    };
    let RawWindowHandle::AppKit(h) = handle.as_raw() else {
        return false;
    };
    unsafe {
        let view = h.ns_view.as_ptr() as *mut Object;
        let window: *mut Object = msg_send![view, window];
        if window.is_null() {
            return false;
        }
        // macOS 11 and later; older Macs keep the plain title bar.
        let modern: BOOL = msg_send![window, respondsToSelector: sel!(setToolbarStyle:)];
        if modern == NO {
            return true;
        }
        let none: *mut Object = std::ptr::null_mut();
        if !tall {
            let _: () = msg_send![window, setToolbar: none];
            return true;
        }
        let have: *mut Object = msg_send![window, toolbar];
        if have.is_null() {
            let name: *mut Object = msg_send![class!(NSString),
                stringWithUTF8String: b"wcr.title-bar\0".as_ptr()];
            let bar: *mut Object = msg_send![class!(NSToolbar), alloc];
            let bar: *mut Object = msg_send![bar, initWithIdentifier: name];
            if bar.is_null() {
                return false;
            }
            let _: () = msg_send![bar, setShowsBaselineSeparator: NO];
            let _: () = msg_send![window, setToolbar: bar];
            // The window keeps its own reference.
            let _: () = msg_send![bar, release];
        }
        // NSWindowToolbarStyleUnified: the 52 pt title bar.
        let _: () = msg_send![window, setToolbarStyle: 3isize];
        true
    }
}

#[cfg(not(target_os = "macos"))]
fn set_title_bar(_frame: &eframe::Frame, _tall: bool) -> bool {
    true
}

/// One part of a toolbar capsule: an icon, words, or both.
pub(super) struct Cap<'a> {
    pub icon: Option<Icon>,
    pub label: &'a str,
    pub color: Color32,
    pub tip: &'a str,
}

impl<'a> Cap<'a> {
    pub fn new(icon: Icon, label: &'a str, tip: &'a str) -> Self {
        Self {
            icon: Some(icon),
            label,
            color: pal().fg,
            tip,
        }
    }

    pub fn color(mut self, c: Color32) -> Self {
        self.color = c;
        self
    }
}

/// A soft shadow and a hairline edge under a raised control, as AppKit
/// draws its buttons.
pub(super) fn raised(painter: &egui::Painter, rect: egui::Rect, r: f32, fill: Color32) {
    painter.extend(raised_shapes(rect, r, fill));
}

/// The shapes of [`raised`], for a box drawn under something already laid.
pub(super) fn raised_shapes(rect: egui::Rect, r: f32, fill: Color32) -> Vec<egui::Shape> {
    let p = pal();
    let shadow = egui::epaint::Shadow {
        offset: egui::vec2(0.0, 1.0),
        blur: 3.0,
        spread: 0.0,
        color: Color32::from_black_alpha(if p.dark { 90 } else { 22 }),
    };
    vec![
        shadow.as_shape(rect, r).into(),
        egui::Shape::rect_filled(rect, r, fill),
        egui::Shape::rect_stroke(rect, r, hairline(edge())),
    ]
}

/// The same blue mark, 16 points square, centred on `c`.
pub(super) fn popup_mark(painter: &egui::Painter, c: egui::Pos2) {
    paint_popup_mark(
        painter,
        egui::Rect::from_center_size(c, egui::vec2(16.0, 16.0)),
    );
}

fn paint_popup_mark(painter: &egui::Painter, b: egui::Rect) {
    let p = pal();
    painter.rect_filled(b, 4.0, p.accent);
    let c = b.center();
    let st = Stroke::new(1.5_f32, Color32::WHITE);
    painter.add(egui::Shape::line(
        vec![
            egui::pos2(c.x - 2.8, c.y - 1.4),
            egui::pos2(c.x, c.y - 4.0),
            egui::pos2(c.x + 2.8, c.y - 1.4),
        ],
        st,
    ));
    painter.add(egui::Shape::line(
        vec![
            egui::pos2(c.x - 2.8, c.y + 1.4),
            egui::pos2(c.x, c.y + 4.0),
            egui::pos2(c.x + 2.8, c.y + 1.4),
        ],
        st,
    ));
}

/// `c` laid over `bg` at strength `t`, as one solid colour. See-through
/// fills came out far brighter than planned in the dark look, so the Mac
/// pieces mix their tints themselves.
pub(super) fn tint(bg: Color32, c: Color32, t: f32) -> Color32 {
    let m = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
    Color32::from_rgb(m(bg.r(), c.r()), m(bg.g(), c.g()), m(bg.b(), c.b()))
}

/// The fine edge round a raised control or a grouped box.
pub(super) fn edge() -> Color32 {
    if pal().dark {
        // Solid: see-through white strokes came out far too bright on
        // the dark fills.
        Color32::from_rgb(0x48, 0x48, 0x4b)
    } else {
        Color32::from_black_alpha(34)
    }
}

/// A row of toolbar parts in one capsule, split by hairlines, all 30
/// points tall with room round their words. `tint` fills the capsule
/// (Stop station). Returns one response per part, left to right.
pub(super) fn cap_group(
    ui: &mut egui::Ui,
    id: &str,
    items: &[Cap],
    tint: Option<Color32>,
) -> Vec<egui::Response> {
    let p = pal();
    let font = FontId::proportional(13.0);
    let galleys: Vec<_> = items
        .iter()
        .map(|c| ui.fonts(|f| f.layout_no_wrap(c.label.to_string(), font.clone(), c.color)))
        .collect();
    let widths: Vec<f32> = items
        .iter()
        .zip(&galleys)
        .map(|(c, g)| {
            if c.label.is_empty() {
                36.0
            } else {
                let icon = if c.icon.is_some() { 16.0 + 6.0 } else { 0.0 };
                12.0 + icon + g.size().x + 12.0
            }
        })
        .collect();
    let total: f32 = widths.iter().sum();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(total, CAP_H), egui::Sense::hover());
    let r = CAP_H / 2.0;
    raised(ui.painter(), rect, r, tint.unwrap_or(p.control));
    let n = items.len();
    let mut out = Vec::with_capacity(n);
    let mut left = rect.left();
    for (i, ((c, g), w)) in items.iter().zip(galleys).zip(&widths).enumerate() {
        let cell = egui::Rect::from_min_size(egui::pos2(left, rect.top()), egui::vec2(*w, CAP_H));
        left += w;
        let resp = ui.interact(cell, ui.id().with((id, i)), egui::Sense::click());
        if resp.hovered() || resp.is_pointer_button_down_on() {
            let a = if resp.is_pointer_button_down_on() {
                0.12
            } else {
                0.06
            };
            let round = egui::Rounding {
                nw: if i == 0 { r } else { 0.0 },
                sw: if i == 0 { r } else { 0.0 },
                ne: if i + 1 == n { r } else { 0.0 },
                se: if i + 1 == n { r } else { 0.0 },
            };
            ui.painter()
                .rect_filled(cell.shrink(0.5), round, p.fg.gamma_multiply(a));
        }
        if i > 0 {
            ui.painter()
                .vline(cell.left(), cell.y_range().shrink(7.0), hairline(p.line));
        }
        let mut x = if c.label.is_empty() {
            cell.center().x - 8.0
        } else {
            cell.left() + 12.0
        };
        if let Some(icon) = c.icon {
            let ir = egui::Rect::from_min_size(
                egui::pos2(x, cell.center().y - 8.0),
                egui::vec2(16.0, 16.0),
            );
            icons::paint(ui.painter(), ir, icon, c.color);
            x += 22.0;
        }
        if !c.label.is_empty() {
            ui.painter().galley(
                egui::pos2(x, cell.center().y - g.size().y / 2.0),
                g,
                c.color,
            );
        }
        let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
        out.push(if c.tip.is_empty() {
            resp
        } else {
            resp.on_hover_text(c.tip)
        });
    }
    out
}

/// A thin upright line between toolbar groups.
fn tool_divider(ui: &mut egui::Ui) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(9.0, 20.0), egui::Sense::hover());
    ui.painter()
        .vline(r.center().x, r.y_range(), hairline(edge()));
}

/// One plain row of a toolbar menu.
fn menu_row(ui: &mut egui::Ui, label: &str, color: Color32) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(label).color(color))
            .frame(false)
            .min_size(egui::vec2(ui.available_width(), 24.0)),
    )
}

/// The new mail alert as a macOS notification card: the envelope, who it
/// is from and the subject, and Open, floating over the bottom right of
/// the content (never over the toolbar). Returns (open, dismiss).
pub(super) fn mail_toast(
    ctx: &egui::Context,
    from: &str,
    subject: &str,
    offset: egui::Vec2,
) -> (bool, bool) {
    let p = pal();
    let mut open = false;
    let mut dismiss = false;
    let subject = if subject.trim().is_empty() {
        "(no subject)"
    } else {
        subject.trim()
    };
    egui::Area::new(egui::Id::new("mail_new_alert"))
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::RIGHT_BOTTOM, offset)
        .show(ctx, |ui| {
            let fill = if p.dark {
                Color32::from_rgb(0x2c, 0x2c, 0x2e)
            } else {
                Color32::WHITE
            };
            let frame = egui::Frame::none()
                .fill(fill)
                .stroke(hairline(edge()))
                .rounding(12.0)
                .shadow(egui::epaint::Shadow {
                    offset: egui::vec2(0.0, 6.0),
                    blur: 24.0,
                    spread: 0.0,
                    color: Color32::from_black_alpha(if p.dark { 120 } else { 40 }),
                })
                .inner_margin(egui::Margin::symmetric(12.0, 10.0));
            let card = frame.show(ui, |ui| {
                ui.set_width(330.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    let (r, _) =
                        ui.allocate_exact_size(egui::vec2(30.0, 30.0), egui::Sense::hover());
                    ui.painter().rect_filled(r, 8.0, p.accent);
                    icons::paint(ui.painter(), r.shrink(7.0), Icon::Mail, Color32::WHITE);
                    let room = ui.available_width() - 64.0;
                    ui.vertical(|ui| {
                        ui.set_width(room);
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.add(
                            egui::Label::new(
                                words(format!("New mail from {from}"), p.fg)
                                    .size(12.0)
                                    .strong(),
                            )
                            .truncate(),
                        );
                        ui.add(egui::Label::new(words(subject, p.dim).size(12.0)).truncate());
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add(button("Open", p.fg).min_size(egui::vec2(54.0, 24.0)))
                            .clicked()
                        {
                            open = true;
                        }
                    });
                });
            });
            let r = card.response.rect;
            // A small close mark at the card's top left corner, as macOS
            // notifications show on hover.
            if ui.rect_contains_pointer(r.expand(8.0)) {
                let c = egui::Rect::from_center_size(
                    r.left_top() + egui::vec2(2.0, 2.0),
                    egui::vec2(18.0, 18.0),
                );
                let resp = ui.interact(c, ui.id().with("toast_close"), egui::Sense::click());
                ui.painter().circle(c.center(), 9.0, fill, hairline(edge()));
                icons::paint(ui.painter(), c.shrink(5.0), Icon::Close, p.dim);
                if resp.on_hover_text("Hide this alert").clicked() {
                    dismiss = true;
                }
            }
            if card.response.interact(egui::Sense::click()).clicked() && !dismiss {
                open = true;
            }
        });
    (open, dismiss)
}

impl GuiApp {
    /// The macOS toolbar: the screen's title on the left, then its own
    /// actions, Map, Stop station and Quit as capsules on the right. The
    /// empty part drags the window, as a title bar does.
    pub(super) fn mac_toolbar(&mut self, ctx: &egui::Context, enter: bool) {
        let p = pal();
        egui::TopBottomPanel::top("n_toolbar")
            .exact_height(MAC_TOOLBAR_H)
            .frame(
                egui::Frame::none()
                    .fill(p.bg)
                    .stroke(hairline(p.line))
                    .inner_margin(egui::Margin {
                        // Without the sidebar (first run) the window's own
                        // buttons sit at the toolbar's left end.
                        left: if self.configured() { 20.0 } else { 84.0 },
                        right: 12.0,
                        top: 0.0,
                        bottom: 0.0,
                    }),
            )
            .show(ctx, |ui| {
                let back = ui.interact(
                    ui.max_rect(),
                    ui.id().with("toolbar_drag"),
                    egui::Sense::click_and_drag(),
                );
                if back.drag_started() {
                    ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                }
                if back.double_clicked() {
                    let zoomed = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                    ctx.send_viewport_cmd(ViewportCommand::Maximized(!zoomed));
                }
                ui.horizontal_centered(|ui| {
                    let (title, sub) = self.mac_title();
                    let max_w = ui.available_width() * 0.45;
                    let lay = |t: String, size: f32, c: Color32| {
                        let mut job = egui::text::LayoutJob::simple_singleline(
                            t,
                            FontId::proportional(size),
                            c,
                        );
                        job.wrap = egui::text::TextWrapping::truncate_at_width(max_w);
                        ui.fonts(|f| f.layout_job(job))
                    };
                    let t = lay(title, 15.0, p.fg);
                    let sb = lay(sub, 11.0, p.dim);
                    let gap = 1.0;
                    let h = t.size().y
                        + if sb.is_empty() {
                            0.0
                        } else {
                            gap + sb.size().y
                        };
                    let w = t.size().x.max(sb.size().x);
                    let (r, _) =
                        ui.allocate_exact_size(egui::vec2(w, MAC_TOOLBAR_H), egui::Sense::hover());
                    let top = r.center().y - h / 2.0;
                    // Twice, a hair apart: the UI font has no bold here.
                    ui.painter()
                        .galley(egui::pos2(r.left(), top), t.clone(), p.fg);
                    ui.painter()
                        .galley(egui::pos2(r.left() + 0.5, top), t.clone(), p.fg);
                    if !sb.is_empty() {
                        ui.painter().galley(
                            egui::pos2(r.left(), top + t.size().y + gap),
                            sb,
                            p.dim,
                        );
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let quit = cap_group(
                            ui,
                            "quit",
                            &[Cap::new(
                                Icon::Power,
                                "",
                                "Quit: stop the station and close the app.",
                            )],
                            None,
                        );
                        if quit[0].clicked() {
                            self.quit_app(ctx);
                        }
                        if self.configured() {
                            if self.status.is_some() {
                                let red = p.red;
                                let tint =
                                    Color32::from_rgba_unmultiplied(red.r(), red.g(), red.b(), 30);
                                let stop = cap_group(
                                    ui,
                                    "stop",
                                    &[Cap::new(
                                        Icon::Stop,
                                        "Stop station",
                                        "Stop the station: nothing is sent or heard.",
                                    )
                                    .color(red)],
                                    Some(tint),
                                );
                                if stop[0].clicked() {
                                    self.stop_station();
                                }
                            } else {
                                let start = cap_group(
                                    ui,
                                    "start",
                                    &[Cap::new(Icon::Play, "Start station", "Start the station.")
                                        .color(p.green)],
                                    None,
                                );
                                if start[0].clicked() {
                                    self.start_station();
                                }
                            }
                        }
                        let map = cap_group(
                            ui,
                            "map",
                            &[Cap::new(
                                Icon::Map,
                                "Map",
                                "The station map: who this radio heard, and the network.",
                            )],
                            None,
                        );
                        if map[0].clicked() {
                            self.open_map();
                        }
                        if self.configured() && !self.show_setup {
                            match self.center {
                                CenterView::Chat => self.mac_chat_tools(ui, enter),
                                CenterView::Email => self.mac_mail_tools(ui),
                                _ => {}
                            }
                        }
                        self.software.top_link(ui);
                    });
                });
            });
    }

    /// The toolbar title and the plain line under it.
    fn mac_title(&self) -> (String, String) {
        if !self.configured() {
            return ("Welcome".into(), "Set up your station".into());
        }
        if self.show_setup {
            return (
                "Setup".into(),
                "Changes apply when you press Save and restart.".into(),
            );
        }
        let s = self.status.as_ref();
        match self.center {
            CenterView::Email => {
                let mut sub = Vec::new();
                if self.mail_unread > 0 {
                    sub.push(format!("{} unread", self.mail_unread));
                }
                if s.is_some_and(|s| s.mode == Mode::RadioPlus) {
                    sub.push(format!("Mail gateway: {}", self.mail_gateway_line()));
                }
                (folder_name(&self.mail_folder).to_string(), sub.join(" · "))
            }
            CenterView::Traffic => (
                "On the air".into(),
                "Every frame this station heard or sent, newest first. Read only.".into(),
            ),
            CenterView::Map => (
                "Map".into(),
                "Stations heard by this radio and on the network map".into(),
            ),
            CenterView::Chat => {
                let ch = &self.active_channel;
                let kind = if crate::chat_line::is_direct(ch) {
                    "Direct chat"
                } else if crate::slash::is_bulletin(ch) {
                    "Public room"
                } else {
                    "Closed room"
                };
                let mut sub = vec![kind.to_string()];
                if crate::chat_line::is_direct(ch) {
                    let sealed = s.is_some_and(|s| s.sealed_for(ch));
                    sub.push(if sealed { "Encrypted" } else { "Unencrypted" }.into());
                }
                if let Some(s) = s {
                    sub.push(
                        match s.mode {
                            Mode::Internet => "By internet",
                            Mode::InternetRadio => "By internet and radio",
                            Mode::Radio | Mode::RadioPlus => "By radio",
                        }
                        .into(),
                    );
                }
                (ch.clone(), sub.join(" · "))
            }
        }
    }

    /// The open chat's actions: the padlock and received files for a
    /// direct chat, and a ··· menu with the rest (Close, Clear, Invite,
    /// Priority, Leave). Laid right to left.
    fn mac_chat_tools(&mut self, ui: &mut egui::Ui, enter: bool) {
        let p = pal();
        tool_divider(ui);
        let ch = self.active_channel.clone();
        let direct = crate::chat_line::is_direct(&ch);
        let (sealed, accepted) = self
            .status
            .as_ref()
            .map_or((false, false), |s| (s.sealed_for(&ch), s.encrypt_accepted));
        let swap = super::lock_bar::swap_for(self.status.as_ref(), &ch);
        let swapping = super::lock_bar::busy(swap);
        let resp = if direct {
            let (icon, label, color, tip) = if swapping {
                (
                    Icon::Lock,
                    "Encrypting…",
                    p.amber,
                    "Swapping keys with this station. Click to stop and send unencrypted instead.",
                )
            } else if super::lock_bar::failed(swap) {
                (
                    Icon::Lock,
                    "No answer",
                    p.red,
                    "This station did not answer the key swap. Click to turn the padlock off.",
                )
            } else if sealed {
                (
                    Icon::Lock,
                    "Encrypted",
                    p.green,
                    "Messages and files to this station are encrypted. Click to send them unencrypted instead.",
                )
            } else {
                (
                    Icon::LockOpen,
                    "Unencrypted",
                    p.dim,
                    "Click to encrypt messages and files to this station. Keys swap over the air by themselves on the first message.",
                )
            };
            let files_tip = format!(
                "Received files. To send a file, drag it onto this window (up to {}, vhf-fm, vhf-fast or afsk-1200 only; pictures on vhf-fast only, shrunk to fit 8 KB).",
                crate::proto::file::human_size(crate::proto::file::FILE_MAX_BYTES)
            );
            let r = cap_group(
                ui,
                "chat_tools",
                &[
                    Cap::new(icon, label, tip).color(color),
                    Cap::new(Icon::Tray, "", &files_tip),
                    Cap::new(Icon::More, "", "Close or clear this chat"),
                ],
                None,
            );
            if r[0].clicked() {
                if !sealed && !accepted {
                    self.enc_warning = Some(EncAsk::Chat(ch.clone()));
                } else {
                    self.send_cmd(if sealed {
                        "/encrypt off"
                    } else {
                        "/encrypt on"
                    });
                }
            }
            if r[1].clicked() {
                self.open_received_files();
            }
            r[2].clone()
        } else {
            let tip = if crate::slash::is_bulletin(&ch) {
                "Clear this room's chat"
            } else {
                "Invite, priority, leave or clear this room"
            };
            cap_group(ui, "chat_tools", &[Cap::new(Icon::More, "", tip)], None)[0].clone()
        };
        let menu = ui.id().with("mac_chat_menu");
        if resp.clicked() {
            ui.memory_mut(|m| m.toggle_popup(menu));
        }
        let mut prio_cmd = None;
        egui::popup::popup_below_widget(
            ui,
            menu,
            &resp,
            egui::PopupCloseBehavior::CloseOnClickOutside,
            |ui| {
                ui.set_min_width(200.0);
                if direct {
                    if menu_row(ui, "Close chat", p.red)
                        .on_hover_text("Take this direct chat off the list. A new message from them opens it again.")
                        .clicked()
                    {
                        self.close_direct();
                        ui.memory_mut(|m| m.close_popup());
                    }
                } else if !crate::slash::is_bulletin(&ch) {
                    ui.horizontal(|ui| {
                        let typed = ui.add(
                            egui::TextEdit::singleline(&mut self.invite_draft)
                                .margin(field_margin(ui))
                                .desired_width(120.0)
                                .hint_text(words("Callsign", p.dim)),
                        );
                        if ui.add(button("Invite", p.fg)).clicked() || (enter && typed.has_focus())
                        {
                            self.invite_to_current();
                        }
                    });
                    let current = self
                        .status
                        .as_ref()
                        .map(|s| s.prio_for_channel(&ch).to_string())
                        .unwrap_or_else(|| "routine".into());
                    if let Some(next) = prio_pick(ui, &current) {
                        prio_cmd = Some(format!("/prio {next}"));
                    }
                    ui.separator();
                    if menu_row(ui, "Leave room", p.red)
                        .on_hover_text("Remove this room on this computer and tell the others you left. The room stays for anyone still in it.")
                        .clicked()
                    {
                        self.leave_current();
                        ui.memory_mut(|m| m.close_popup());
                    }
                }
                if menu_row(ui, "Clear chat", p.fg)
                    .on_hover_text("Remove this room's chat from this computer only. Other stations keep their copy.")
                    .clicked()
                {
                    self.clear_active_chat();
                    ui.memory_mut(|m| m.close_popup());
                }
            },
        );
        if let Some(cmd) = prio_cmd {
            self.send_cmd(&cmd);
        }
    }

    /// Email's actions in the toolbar: New mail and Check mail, and for
    /// an open mail Reply and Delete.
    fn mac_mail_tools(&mut self, ui: &mut egui::Ui) {
        let p = pal();
        tool_divider(ui);
        if let Some(open) = self.mail_open.clone() {
            let row = &open.row;
            let reply = row.folder == "inbox";
            let mut items = Vec::new();
            if reply {
                items.push(Cap::new(Icon::Reply, "", "Reply"));
            }
            items.push(Cap::new(Icon::Trash, "", "Delete this mail").color(p.red));
            let r = cap_group(ui, "mail_open", &items, None);
            if reply && r[0].clicked() {
                self.start_compose(row.from_addr.clone(), reply_subject(&row.subject));
            }
            if r[r.len() - 1].clicked() {
                self.delete_mail(&row.id);
            }
        }
        let mode = self.status.as_ref().map(|s| s.mode);
        let check = mode == Some(Mode::RadioPlus) && self.mail_folder == "inbox";
        let mut items = vec![Cap::new(Icon::Compose, "New mail", "Write a new mail")];
        if check {
            items.push(Cap::new(
                Icon::Refresh,
                "Check mail",
                "Ask the mail gateway over the radio which mail waits for you. Only the headers come back; Get pulls a mail in.",
            ));
        }
        let r = cap_group(ui, "mail_new", &items, None);
        if r[0].clicked() {
            self.start_compose(String::new(), String::new());
        }
        if check && r[1].clicked() {
            self.mail_notice.clear();
            self.mail_toast = "Checking…".into();
            self.mail_toast_warn = false;
            let _ = mail_http("POST", "/mail/check", Some("{}"));
        }
    }

    /// The macOS room note: one quiet line under the toolbar that says
    /// who can read the room, with a close button.
    pub(super) fn mac_hint(&mut self, ui: &mut egui::Ui, in_direct: bool) {
        let p = pal();
        let ch = self.active_channel.clone();
        if self.hint_closed.contains(&ch.to_ascii_lowercase()) {
            return;
        }
        let sealed = in_direct && self.status.as_ref().is_some_and(|s| s.sealed_for(&ch));
        let mut note = if in_direct {
            if sealed {
                format!("Only {ch} is addressed, and this chat is encrypted on the air.")
            } else {
                format!("Only {ch} is addressed. Amateur radio cannot hide message text unless it is encrypted.")
            }
        } else if crate::slash::is_bulletin(&ch) {
            format!("Public room: anyone on the network can read {ch}. Amateur radio cannot hide message text.")
        } else {
            "Closed room: an invite list. Amateur radio cannot hide message text.".to_string()
        };
        let people = self.members.get(&ch).cloned().unwrap_or_default();
        if !people.is_empty() {
            note.push_str(&format!(" Members: {}.", people.join(", ")));
        }
        let mut close = false;
        egui::Frame::none()
            .stroke(Stroke::NONE)
            .inner_margin(egui::Margin::symmetric(20.0, 7.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if in_direct {
                        let icon = if sealed { Icon::Lock } else { Icon::LockOpen };
                        icons::show(ui, icon, 13.0, if sealed { p.green } else { p.dim });
                    } else {
                        icons::show(ui, Icon::Info, 13.0, p.dim);
                    }
                    let room = ui.available_width() - 24.0;
                    ui.scope(|ui| {
                        ui.set_max_width(room);
                        ui.add(egui::Label::new(words(note, p.dim).size(12.0)).wrap());
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let (r, resp) =
                            ui.allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::click());
                        if resp.hovered() {
                            ui.painter().rect_filled(r, 4.0, p.fg.gamma_multiply(0.06));
                        }
                        icons::paint(ui.painter(), r.shrink(3.0), Icon::Close, p.dim);
                        if resp.on_hover_text("Hide this note").clicked() {
                            close = true;
                        }
                    });
                });
            });
        let r = ui.min_rect();
        ui.painter()
            .hline(r.x_range(), ui.cursor().top(), hairline(p.line));
        if close {
            self.hint_closed.insert(ch.to_ascii_lowercase());
        }
    }
}

/// Width of a sheet such as Email settings.
const SHEET_W: f32 = 480.0;
/// Height of one row in a sheet's grouped box.
const SHEET_ROW_H: f32 = 40.0;
/// The label column of a sheet's grouped box.
const SHEET_LABEL_W: f32 = 112.0;
/// Width of the buttons at a sheet's foot and in its rows.
const SHEET_BTN_W: f32 = 84.0;

/// The fill of a sheet or other floating card.
fn card_fill() -> Color32 {
    if pal().dark {
        Color32::from_rgb(0x2c, 0x2c, 0x2e)
    } else {
        Color32::WHITE
    }
}

/// One row of a sheet's grouped box: the label on the shared column, then
/// what `add` lays out, centred in the row. Rows after the first get a
/// hairline above them.
fn sheet_row(ui: &mut egui::Ui, label: &str, first: bool, add: impl FnOnce(&mut egui::Ui)) {
    let p = pal();
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, SHEET_ROW_H), egui::Sense::hover());
    if !first {
        ui.painter()
            .hline(rect.x_range(), rect.top(), hairline(edge()));
    }
    let inner = rect.shrink2(egui::vec2(12.0, 0.0));
    ui.painter().text(
        egui::pos2(inner.left(), inner.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(13.0),
        p.fg,
    );
    let rest = egui::Rect::from_min_max(
        egui::pos2(inner.left() + SHEET_LABEL_W, inner.top()),
        inner.max,
    );
    ui.allocate_new_ui(
        egui::UiBuilder::new()
            .max_rect(rest)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
        add,
    );
}

impl GuiApp {
    /// Email settings as a macOS sheet: the window behind goes dim, the
    /// card sits in the middle with its fields in one grouped box, and
    /// Close and Save at its foot. Save sends the address, then the sheet
    /// stays up for the code the hub mails back.
    pub(super) fn mac_mail_sheet(
        &mut self,
        ctx: &egui::Context,
        busy: bool,
        gateway: Option<String>,
    ) {
        let p = pal();
        let screen = ctx.screen_rect();
        let mut close = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        egui::Area::new(egui::Id::new("mail_sheet_dim"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                // Takes the clicks too, so nothing behind reacts.
                ui.allocate_rect(screen, egui::Sense::click());
                let a = if p.dark { 110 } else { 50 };
                ui.painter()
                    .rect_filled(screen, 0.0, Color32::from_black_alpha(a));
            });
        let id = egui::Id::new("mail_sheet");
        ctx.move_to_top(egui::LayerId::new(egui::Order::Foreground, id));
        egui::Area::new(id)
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                egui::Frame::none()
                    .fill(card_fill())
                    .stroke(hairline(edge()))
                    .rounding(12.0)
                    .shadow(egui::epaint::Shadow {
                        offset: egui::vec2(0.0, 12.0),
                        blur: 40.0,
                        spread: 0.0,
                        color: Color32::from_black_alpha(if p.dark { 140 } else { 60 }),
                    })
                    .inner_margin(egui::Margin::same(20.0))
                    .show(ui, |ui| {
                        ui.set_width(SHEET_W - 40.0);
                        ui.spacing_mut().item_spacing = egui::vec2(8.0, 4.0);
                        ui.label(words("Email settings", p.fg).size(15.0).strong());
                        ui.add(
                            egui::Label::new(
                                words(
                                    "A copy of every mail you send and get can go to another address. Leave it empty to turn copies off.",
                                    p.dim,
                                )
                                .size(12.0),
                            )
                            .wrap(),
                        );
                        ui.add_space(10.0);
                        // The box is a shade off the card: grey on white, a
                        // touch lighter in dark.
                        let group = if p.dark {
                            Color32::from_rgb(0x34, 0x34, 0x37)
                        } else {
                            p.shell
                        };
                        egui::Frame::none()
                            .fill(group)
                            .stroke(hairline(edge()))
                            .rounding(9.0)
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 0.0;
                                sheet_row(ui, "Copy to", true, |ui| {
                                    ui.add(
                                        egui::TextEdit::singleline(&mut self.copy_addr)
                                            .margin(field_margin(ui))
                                            .desired_width(ui.available_width() - field_margin(ui).sum().x)
                                            .hint_text(placeholder("name@example.com")),
                                    );
                                });
                                sheet_row(ui, "Code", false, |ui| {
                                    let w = ui.available_width() - SHEET_BTN_W - 8.0 - field_margin(ui).sum().x;
                                    ui.add(
                                        egui::TextEdit::singleline(&mut self.copy_code)
                                            .margin(field_margin(ui))
                                            .desired_width(w)
                                            .hint_text(placeholder("From the mail the hub sends")),
                                    );
                                    let size = egui::vec2(SHEET_BTN_W, ui.spacing().interact_size.y);
                                    if ui.add_sized(size, button("Confirm", p.fg)).clicked() && !busy {
                                        let body = serde_json::json!({ "code": self.copy_code.trim() })
                                            .to_string();
                                        self.copy_note = "Asking the hub…".into();
                                        self.copy_rx = Some(spawn_copy_call(true, body));
                                    }
                                });
                                if let Some(gw) = &gateway {
                                    sheet_row(ui, "Mail gateway", false, |ui| {
                                        ui.label(words(gw, p.fg));
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| ui.label(words("Change in Setup", p.dim)),
                                        );
                                    });
                                }
                            });
                        let state = if self.copy_state.is_empty() {
                            String::new()
                        } else {
                            format!("Copy-to is {}.", self.copy_state)
                        };
                        let note: Vec<String> = [state, self.copy_note.clone()]
                            .into_iter()
                            .filter(|l| !l.is_empty())
                            .collect();
                        if !note.is_empty() {
                            ui.add_space(6.0);
                            ui.add(
                                egui::Label::new(words(note.join(" "), p.dim).size(12.0)).wrap(),
                            );
                        }
                        ui.add_space(16.0);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let size = egui::vec2(SHEET_BTN_W, 28.0);
                            if ui.add_sized(size, primary("Save")).clicked() && !busy {
                                let body = serde_json::json!({ "address": self.copy_addr.trim() })
                                    .to_string();
                                self.copy_note = "Asking the hub…".into();
                                self.copy_rx = Some(spawn_copy_call(false, body));
                            }
                            if ui.add_sized(size, button("Close", p.fg)).clicked() {
                                close = true;
                            }
                        });
                    });
            });
        if close {
            self.mail_settings = false;
        }
    }
}

/// The On air table's columns: heading and width. Text takes the rest.
const TRAFFIC_COLS: [(&str, f32); 4] = [
    ("Time", 78.0),
    ("Kind", 80.0),
    ("From → To", 170.0),
    ("Route", 112.0),
];
/// Below this pane width On air leaves out its Route column.
const TRAFFIC_NARROW_W: f32 = 640.0;
/// Height of one On air row.
const TRAFFIC_ROW_H: f32 = 30.0;
/// The On air filter's parts.
const TRAFFIC_FILTERS: [&str; 4] = ["All", "Chat", "Beacons", "Mail"];

/// Whether a frame of `kind` shows under the On air filter `filter`.
fn traffic_shown(filter: usize, kind: &str) -> bool {
    match filter {
        1 => matches!(kind, "dm" | "bulletin" | "group" | "receipt"),
        2 => matches!(kind, "beacon" | "status" | "checkin" | "ping"),
        3 => kind == "mail",
        _ => true,
    }
}

/// A macOS segmented control of equal parts. Returns the part clicked.
fn segments(
    ui: &mut egui::Ui,
    id: &str,
    parts: &[&str],
    current: usize,
    part_w: f32,
    bg: Color32,
) -> Option<usize> {
    let p = pal();
    let font = egui::FontId::proportional(12.5);
    let size = egui::vec2(part_w * parts.len() as f32, 26.0);
    // Equal parts, unless a word would not fit its part: then each part
    // is its word plus an equal share of the room left over.
    let text_w: Vec<f32> = parts
        .iter()
        .map(|w| ui.fonts(|f| f.layout_no_wrap(w.to_string(), font.clone(), p.fg).size().x) + 16.0)
        .collect();
    let widths: Vec<f32> = if text_w.iter().all(|w| *w <= part_w) {
        vec![part_w; parts.len()]
    } else {
        let spare = (size.x - text_w.iter().sum::<f32>()).max(0.0) / parts.len() as f32;
        text_w.iter().map(|w| w + spare).collect()
    };
    let size = egui::vec2(size.x.max(widths.iter().sum()), size.y);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let painter = ui.painter().clone();
    painter.rect_filled(rect, 7.0, tint(bg, p.fg, if p.dark { 0.10 } else { 0.08 }));
    let mut picked = None;
    let mut x = rect.left();
    for (i, word) in parts.iter().enumerate() {
        let cell =
            egui::Rect::from_min_size(egui::pos2(x, rect.top()), egui::vec2(widths[i], size.y));
        x += widths[i];
        let resp = ui.interact(cell, egui::Id::new((id, i)), egui::Sense::click());
        if i == current {
            let fill = if p.dark {
                Color32::from_rgb(0x63, 0x63, 0x66)
            } else {
                Color32::WHITE
            };
            raised(&painter, cell.shrink(2.0), 5.0, fill);
        } else if i > 0 && i != current + 1 {
            painter.vline(cell.left(), cell.y_range().shrink(6.0), hairline(edge()));
        }
        let ink = if i == current || resp.hovered() {
            p.fg
        } else {
            p.dim
        };
        painter.text(
            cell.center(),
            egui::Align2::CENTER_CENTER,
            *word,
            font.clone(),
            ink,
        );
        if resp.clicked() {
            picked = Some(i);
        }
    }
    picked
}

/// A small coloured tag naming a frame's kind.
fn kind_tag(painter: &egui::Painter, left_center: egui::Pos2, kind: &str, color: Color32) {
    let p = pal();
    let font = egui::FontId::proportional(11.5);
    let galley = painter.layout_no_wrap(kind.to_string(), font, color);
    let r = egui::Rect::from_min_size(
        left_center - egui::vec2(0.0, 9.0),
        egui::vec2(galley.size().x + 14.0, 18.0),
    );
    painter.rect_filled(r, 5.0, tint(p.bg, color, if p.dark { 0.22 } else { 0.13 }));
    painter.galley(r.center() - galley.size() / 2.0, galley, color);
}

impl GuiApp {
    /// On air in the macOS look: a filter bar, then every frame as one row
    /// of a table under column headings, edge to edge, newest first.
    pub(super) fn mac_traffic(&mut self, ui: &mut egui::Ui) {
        let p = pal();
        let full = ui.available_rect_before_wrap();
        let pad = 16.0;
        let rows: Vec<&serde_json::Value> = self
            .traffic
            .iter()
            .rev()
            .filter(|r| traffic_shown(self.traffic_filter, r["kind"].as_str().unwrap_or("")))
            .collect();
        // The filter bar.
        let bar = egui::Rect::from_min_size(full.min, egui::vec2(full.width(), 46.0));
        let mut pick = None;
        in_rect(ui, bar.shrink2(egui::vec2(pad, 10.0)), |ui| {
            ui.horizontal_centered(|ui| {
                pick = segments(
                    ui,
                    "traffic_filter",
                    &TRAFFIC_FILTERS,
                    self.traffic_filter,
                    76.0,
                    p.bg,
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let n = rows.len();
                    let word = if n == 1 { "frame" } else { "frames" };
                    ui.label(words(format!("{n} {word}"), p.dim).size(12.0));
                });
            });
        });
        // Column headings.
        let head = egui::Rect::from_min_size(
            egui::pos2(full.left(), bar.bottom()),
            egui::vec2(full.width(), 28.0),
        );
        let painter = ui.painter().clone();
        painter.hline(full.x_range(), head.top(), hairline(p.line));
        painter.hline(full.x_range(), head.bottom(), hairline(p.line));
        let mut x = full.left() + pad;
        let mut col_x = Vec::new();
        // A narrow pane (a small laptop with the inspector open) drops the
        // Route column so the text keeps room.
        let narrow = full.width() < TRAFFIC_NARROW_W;
        let mut cols = TRAFFIC_COLS;
        if narrow {
            cols[2].1 = 150.0;
            cols[3].1 = 0.0;
        }
        for (name, w) in cols {
            if w == 0.0 {
                col_x.push(x);
                continue;
            }
            col_x.push(x);
            painter.text(
                egui::pos2(x, head.center().y),
                egui::Align2::LEFT_CENTER,
                name,
                egui::FontId::proportional(12.0),
                p.dim,
            );
            x += w;
        }
        let text_x = x;
        painter.text(
            egui::pos2(text_x, head.center().y),
            egui::Align2::LEFT_CENTER,
            "Text",
            egui::FontId::proportional(12.0),
            p.dim,
        );
        let body = egui::Rect::from_min_max(egui::pos2(full.left(), head.bottom() + 1.0), full.max);
        ui.advance_cursor_after_rect(full);
        if rows.is_empty() {
            let what = if self.traffic.is_empty() {
                "Nothing heard or sent since the station started."
            } else {
                "No frames of this kind yet."
            };
            painter.text(
                body.center(),
                egui::Align2::CENTER_CENTER,
                what,
                egui::FontId::proportional(13.0),
                p.dim,
            );
        } else {
            let stripe = tint(p.bg, p.fg, if p.dark { 0.035 } else { 0.03 });
            in_rect(ui, body, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show_rows(ui, TRAFFIC_ROW_H, rows.len(), |ui, range| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for i in range {
                            let r = rows[i];
                            let (rect, resp) = ui.allocate_exact_size(
                                egui::vec2(ui.available_width(), TRAFFIC_ROW_H),
                                egui::Sense::hover(),
                            );
                            let painter = ui.painter();
                            if i % 2 == 1 {
                                painter.rect_filled(rect, 0.0, stripe);
                            }
                            let y = rect.center().y;
                            let s = |k: &str| r[k].as_str().unwrap_or("").to_string();
                            let font = egui::FontId::proportional(13.0);
                            let cell = |x: f32, w: f32, text: String, color: Color32| {
                                // One line, cut with an ellipsis to its column.
                                let mut job = egui::text::LayoutJob::simple_singleline(
                                    text,
                                    font.clone(),
                                    color,
                                );
                                job.wrap = egui::text::TextWrapping::truncate_at_width(w - 10.0);
                                let g = painter.layout_job(job);
                                painter.galley(egui::pos2(x, y - g.size().y / 2.0), g, color);
                            };
                            let ts = r["ts"].as_i64().unwrap_or(0);
                            let when = chrono::DateTime::from_timestamp(ts, 0)
                                .map(|d| {
                                    d.with_timezone(&chrono::Local)
                                        .format("%H:%M:%S")
                                        .to_string()
                                })
                                .unwrap_or_default();
                            cell(col_x[0], cols[0].1, when, p.dim);
                            let kind = s("kind");
                            let kind_color = match kind.as_str() {
                                "dm" => p.accent,
                                "bulletin" | "group" => p.purple,
                                "receipt" => p.green,
                                "mail" => p.orange,
                                _ => p.dim,
                            };
                            kind_tag(painter, egui::pos2(col_x[1], y), &kind, kind_color);
                            // A beacon goes to everyone: no "→ BEACON".
                            let to = match s("to").as_str() {
                                "BEACON" => String::new(),
                                "BULLETIN" => "#bulletin".to_string(),
                                to => to.to_string(),
                            };
                            let who = if to.is_empty() {
                                s("from")
                            } else {
                                format!("{} → {to}", s("from"))
                            };
                            cell(col_x[2], cols[2].1, who, p.fg);
                            let sent = s("dir") == "sent";
                            let (route, route_color) = if sent {
                                let word = if r["relayed"].as_bool() == Some(true) {
                                    "Relayed"
                                } else {
                                    "Sent"
                                };
                                (word.to_string(), p.orange)
                            } else {
                                match s("via").as_str() {
                                    "inet" => ("Internet".to_string(), p.dim),
                                    "lan" => ("LAN".to_string(), p.dim),
                                    _ => match r["snr"].as_f64() {
                                        Some(snr) => (format!("Radio {snr:.0} dB"), p.dim),
                                        None => ("Radio".to_string(), p.dim),
                                    },
                                }
                            };
                            if !narrow {
                                cell(col_x[3], cols[3].1, route, route_color);
                            }
                            let text = s("text");
                            let room = rect.right() - text_x - pad;
                            cell(text_x, room + 10.0, text.clone(), p.fg);
                            if !text.is_empty() && resp.hovered() {
                                resp.on_hover_text(text);
                            }
                        }
                    });
            });
        }
        if let Some(i) = pick {
            self.traffic_filter = i;
        }
    }
}

/// Setup's Look and Light or dark rows as macOS segmented controls.
pub(super) fn appearance_rows(
    ui: &mut egui::Ui,
    native: &str,
    layout: &mut modem73::Layout,
    appearance: &mut look::Appearance,
) {
    ui.horizontal(|ui| {
        ui.add_space(20.0);
        setup_key(ui, "Look");
        let looks = [modem73::Layout::Native, modem73::Layout::Modem73];
        let now = looks.iter().position(|l| l == layout).unwrap_or(0);
        let w = ui.available_width() / 2.0;
        if let Some(i) = segments(ui, "setup_look", &[native, "modem73"], now, w, pal().shell) {
            *layout = looks[i];
        }
    });
    if *layout == modem73::Layout::Native {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.add_space(20.0);
            setup_key(ui, "Light or dark");
            let kinds = [
                look::Appearance::System,
                look::Appearance::Light,
                look::Appearance::Dark,
            ];
            let now = kinds.iter().position(|a| a == appearance).unwrap_or(0);
            let w = ui.available_width() / 3.0;
            if let Some(i) = segments(
                ui,
                "setup_appearance",
                &["System", "Light", "Dark"],
                now,
                w,
                pal().shell,
            ) {
                *appearance = kinds[i];
            }
        });
    }
}

/// A Setup group on a Mac: a grouped box whose rows keep their own
/// 20-point lead, so the box adds room only on the right and above and
/// below.
fn setup_box(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::none()
        .fill(pal().shell)
        .stroke(hairline(edge()))
        .rounding(9.0)
        .inner_margin(egui::Margin {
            left: -6.0,
            right: 14.0,
            top: 10.0,
            bottom: 10.0,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 8.0;
            add(ui)
        });
}

/// Space between Setup's two columns.
const SETUP_GUTTER: f32 = 24.0;
/// Setup's margin on the left, from the edge of its pane.
const SETUP_SIDE: f32 = 20.0;
/// Extra margin on the right. The floating sidebar leaves a clear strip
/// beside it, so the left side already looks this much wider; with this
/// the space is the same on both sides (Tobias 2026-12-04).
const SETUP_SIDE_EXTRA: f32 = 8.0;

impl GuiApp {
    /// Setup in the macOS look: Station, Appearance and Radio as grouped
    /// boxes under small headings, Back and Save and start at the bottom
    /// right.
    pub(super) fn mac_setup(&mut self, ctx: &egui::Context, reopened: bool) {
        let p = pal();
        egui::TopBottomPanel::bottom("setup_actions")
            .frame(egui::Frame::none().fill(p.bg).inner_margin(egui::Margin {
                left: SETUP_SIDE,
                right: SETUP_SIDE + SETUP_SIDE_EXTRA,
                top: 12.0,
                bottom: 12.0,
            }))
            .show_separator_line(true)
            .show(ctx, |ui| {
                if !self.error.is_empty() {
                    ui.add(egui::Label::new(words(&self.error, p.orange)).wrap());
                    ui.add_space(6.0);
                }
                ui.horizontal(|ui| {
                    let meta = if reopened { "STATION" } else { "FIRST RUN" };
                    let save = if reopened {
                        "Save and restart"
                    } else {
                        "Save and start"
                    };
                    ui.label(words(format!("{meta} · {}", version_label()), p.dim).size(12.0));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().button_padding = egui::vec2(16.0, 5.0);
                        if ui
                            .add(primary(save).min_size(egui::vec2(0.0, 28.0)))
                            .clicked()
                        {
                            self.save_and_start(reopened);
                        }
                        if reopened
                            && ui
                                .add(button("Back", p.fg).min_size(egui::vec2(0.0, 28.0)))
                                .clicked()
                        {
                            self.error.clear();
                            self.leave_setup();
                        }
                    });
                });
            });
        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(p.bg).inner_margin(egui::Margin {
                left: SETUP_SIDE,
                right: SETUP_SIDE + SETUP_SIDE_EXTRA,
                top: 8.0,
                bottom: 8.0,
            }))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("setup_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let two = ui.available_width() >= SETUP_TWO_COLUMNS_PX;
                        // One column: Web page last. Two: under the
                        // shorter column (web_page_goes_left).
                        let web_left = two && self.web_page_goes_left();
                        let web = |app: &mut Self, ui: &mut egui::Ui| {
                            inspector_group(ui, "Web page");
                            setup_box(ui, |ui| app.setup_web_page_ui(ui));
                        };
                        let left = |app: &mut Self, ui: &mut egui::Ui| {
                            inspector_group(ui, "Station");
                            setup_box(ui, |ui| app.setup_identity_ui(ui));
                            inspector_group(ui, "Appearance");
                            setup_box(ui, |ui| app.setup_appearance_ui(ui));
                            if web_left {
                                web(app, ui);
                            }
                        };
                        let right = |app: &mut Self, ui: &mut egui::Ui| {
                            inspector_group(ui, "Radio");
                            setup_box(ui, |ui| {
                                app.setup_radio_list_ui(ui);
                                app.setup_details_ui(ui);
                            });
                            if !web_left {
                                web(app, ui);
                            }
                        };
                        if two {
                            // A clear gutter between the two columns
                            // (Tobias 2026-12-04).
                            let gap = ui.spacing().item_spacing.x;
                            ui.spacing_mut().item_spacing.x = SETUP_GUTTER;
                            ui.columns(2, |cols| {
                                for col in cols.iter_mut() {
                                    // Back to the usual gap inside a column.
                                    col.spacing_mut().item_spacing = egui::vec2(gap, 6.0);
                                }
                                left(self, &mut cols[0]);
                                right(self, &mut cols[1]);
                            });
                        } else {
                            left(self, ui);
                            right(self, ui);
                        }
                        ui.add_space(12.0);
                    });
            });
    }
}
