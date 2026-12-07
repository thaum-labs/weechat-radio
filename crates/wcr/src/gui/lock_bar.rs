//! SPDX-License-Identifier: Apache-2.0
//! The lock bar (Tobias 2026-12-07, option A): while keys swap with the
//! other station, it takes the place of the message box in a direct chat.
//! Asking, waiting, proven (the padlock clicks shut, then the chat
//! unlocks) and no answer (Try again or Turn off padlock).

use super::look::pal;
use super::native::{button, words};
use crate::sealing::SwapView;
use crate::status::StatusSnapshot;
use eframe::egui;
use egui::{Color32, FontId, Rect, Stroke};

/// What the user pressed on the bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LockAct {
    None,
    /// Stop the swap: the padlock goes off.
    Cancel,
    Retry,
}

/// The swap with `peer` the bar shows, if any.
pub(crate) fn swap_for<'a>(s: Option<&'a StatusSnapshot>, peer: &str) -> Option<&'a SwapView> {
    s?.encrypt_swaps.get(&peer.to_ascii_uppercase())
}

/// No answer to the swap: the chat's padlock reads "No answer".
pub(crate) fn failed(v: Option<&SwapView>) -> bool {
    v.is_some_and(|v| v.state == "failed")
}

/// Asking or waiting: the chat's padlock reads "Encrypting…".
pub(crate) fn busy(v: Option<&SwapView>) -> bool {
    v.is_some_and(|v| v.state == "asking" || v.state == "waiting")
}

/// The IRC line for what was pressed.
pub(crate) fn command(act: LockAct, peer: &str) -> Option<String> {
    match act {
        LockAct::None => None,
        LockAct::Cancel => Some(format!("RADIO encrypt {peer} off")),
        LockAct::Retry => Some(format!("RADIO encrypt {peer} retry")),
    }
}

fn unix_now() -> u32 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as u32)
}

/// "0:42".
fn clock(secs: u32) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// Badge letters: the first two of a callsign ("M7", "G4").
fn badge(call: &str) -> String {
    call.chars()
        .take(2)
        .collect::<String>()
        .to_ascii_uppercase()
}

/// The two lines of words for a state.
pub(crate) fn texts(v: &SwapView, peer: &str, now: u32) -> (String, String) {
    let left = v.next_at.saturating_sub(now);
    match v.state.as_str() {
        "asking" => (
            format!("Asking {peer} for its key"),
            format!("Waiting for a clear channel · try {} of {}", v.tries, v.of),
        ),
        "waiting" => (
            format!("Waiting for {peer} to answer"),
            if v.tries >= v.of {
                format!("Last try · giving up in {}", clock(left))
            } else {
                format!("Next try in {} · try {} of {}", clock(left), v.tries, v.of)
            },
        ),
        "proven" => (
            format!("Keys swapped with {peer}"),
            "Encryption proven. The chat unlocks now.".to_string(),
        ),
        _ => (
            format!("No answer from {peer}"),
            format!(
                "Tried {} times. They may be out of range, or not updated yet.",
                v.tries.max(1)
            ),
        ),
    }
}

/// How far the top line is filled (0 to 1), or None while it slides.
fn progress(v: &SwapView, now: u32) -> Option<f32> {
    match v.state.as_str() {
        "waiting" if v.next_at > v.since => {
            let span = (v.next_at - v.since) as f32;
            Some((now.saturating_sub(v.since) as f32 / span).clamp(0.0, 1.0))
        }
        "asking" => None,
        _ => Some(1.0),
    }
}

/// Track width: two badges with the key's path between them.
const TRACK_W: f32 = 104.0;
const BADGE_R: f32 = 13.0;

/// The bar for the native looks (macOS, Windows 11, elementary), as wide
/// as the message box it replaces.
pub(crate) fn paint(ui: &mut egui::Ui, our: &str, peer: &str, v: &SwapView) -> LockAct {
    let p = pal();
    let now = unix_now();
    let t = ui.input(|i| i.time) as f32;
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(33));
    let failed = v.state == "failed";
    let proven = v.state == "proven";
    let tone = if failed {
        p.red
    } else if proven {
        p.green
    } else {
        p.accent
    };
    let h = if failed { 104.0 } else { 64.0 };
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), h), egui::Sense::hover());
    let painter = ui.painter_at(rect.expand(2.0));
    painter.rect_filled(
        rect,
        8.0,
        tone.gamma_multiply(if p.dark { 0.16 } else { 0.09 }),
    );
    // The thin line along the top, inside the rounded corners: slides
    // while asking, fills while waiting.
    let line_y = rect.top() + 1.0;
    let (l, r) = (rect.left() + 8.0, rect.right() - 8.0);
    let span = r - l;
    let (a, b) = match progress(v, now) {
        Some(f) => (l, l + span * f),
        None => {
            let seg = span * 0.28;
            let x0 = l - seg + (span + seg) * (t / 1.4).fract();
            (x0.max(l), (x0 + seg).min(r))
        }
    };
    if b > a {
        painter.line_segment(
            [egui::pos2(a, line_y), egui::pos2(b, line_y)],
            Stroke::new(2.0_f32, tone),
        );
    }
    // The track: our badge, the key's path, their badge.
    let row_mid = rect.top() + 32.0;
    let tx = rect.left() + 16.0;
    let ours = egui::pos2(tx + BADGE_R, row_mid);
    let theirs = egui::pos2(tx + TRACK_W - BADGE_R, row_mid);
    paint_track(&painter, ours, theirs, v, t, tone);
    painter.circle_filled(ours, BADGE_R, p.accent);
    painter.text(
        ours,
        egui::Align2::CENTER_CENTER,
        badge(our),
        FontId::proportional(10.5),
        ink_on(p.accent),
    );
    painter.circle(
        theirs,
        BADGE_R,
        p.bg,
        Stroke::new(1.2_f32, if failed { p.red } else { p.dim }),
    );
    painter.text(
        theirs,
        egui::Align2::CENTER_CENTER,
        badge(peer),
        FontId::proportional(10.5),
        if failed { p.red } else { p.fg },
    );
    // Words, then the buttons on the right.
    let (title, sub) = texts(v, peer, now);
    let text_x = tx + TRACK_W + 16.0;
    let mut act = LockAct::None;
    let btn_h = 28.0;
    let mut right = rect.right() - 14.0;
    if !failed && !proven {
        let r = Rect::from_min_size(
            egui::pos2(right - 76.0, row_mid - btn_h / 2.0),
            egui::vec2(76.0, btn_h),
        );
        right = r.left() - 12.0;
        if ui
            .put(r, button("Cancel", p.fg))
            .on_hover_text("Stop the key swap and turn the padlock off.")
            .clicked()
        {
            act = LockAct::Cancel;
        }
    }
    let wrap = (right - text_x).max(80.0);
    let title_g = ui.fonts(|f| f.layout(title, FontId::proportional(14.0), p.fg, wrap));
    let sub_g = ui.fonts(|f| f.layout(sub, FontId::proportional(12.0), p.dim, wrap));
    let block_h = title_g.size().y + 3.0 + sub_g.size().y;
    let top = row_mid - block_h / 2.0;
    painter.galley(egui::pos2(text_x, top), title_g.clone(), p.fg);
    painter.galley(
        egui::pos2(text_x, top + title_g.size().y + 3.0),
        sub_g,
        p.dim,
    );
    if failed {
        // Second row, right-aligned: Turn off padlock, Try again.
        let y = rect.bottom() - 14.0 - btn_h;
        let again = Rect::from_min_size(
            egui::pos2(rect.right() - 14.0 - 96.0, y),
            egui::vec2(96.0, btn_h),
        );
        let off = Rect::from_min_size(
            egui::pos2(again.left() - 10.0 - 136.0, y),
            egui::vec2(136.0, btn_h),
        );
        if ui
            .put(off, button("Turn off padlock", p.fg))
            .on_hover_text("Send to this station unencrypted instead.")
            .clicked()
        {
            act = LockAct::Cancel;
        }
        if ui
            .put(
                again,
                egui::Button::new(words("Try again", ink_on(p.accent)))
                    .fill(p.accent)
                    .stroke(Stroke::NONE),
            )
            .on_hover_text("Ask for the key again, three more tries.")
            .clicked()
        {
            act = LockAct::Retry;
        }
    }
    act
}

/// The path between the badges: dots with a key travelling (asking),
/// ripples round their badge (waiting), a shut padlock (proven), or a
/// broken line (no answer). The line leaves a gap where its sign sits.
fn paint_track(
    painter: &egui::Painter,
    ours: egui::Pos2,
    theirs: egui::Pos2,
    v: &SwapView,
    t: f32,
    tone: Color32,
) {
    let p = pal();
    let x0 = ours.x + BADGE_R + 5.0;
    let x1 = theirs.x - BADGE_R - 5.0;
    let y = ours.y;
    let mid = (x0 + x1) / 2.0;
    // Where the sign sits on the line, and how wide a gap it needs.
    let (sign_x, gap) = match v.state.as_str() {
        "proven" => (mid, 9.0),
        "failed" => (mid, 6.0),
        "waiting" => (x0 + 9.0, 8.0),
        _ => {
            let f = (t / 1.6).fract();
            let ease = f * f * (3.0 - 2.0 * f);
            let (a, b) = (x0 + 6.0, x1 - 6.0);
            (a + (b - a) * ease, 8.0)
        }
    };
    let clear = |x: f32| (x - sign_x).abs() > gap;
    match v.state.as_str() {
        "proven" => {
            let s = Stroke::new(1.5_f32, tone);
            painter.line_segment([egui::pos2(x0, y), egui::pos2(sign_x - gap, y)], s);
            painter.line_segment([egui::pos2(sign_x + gap, y), egui::pos2(x1, y)], s);
            super::paint_padlock(painter, egui::pos2(sign_x, y), 13.0, false, tone);
        }
        "failed" => {
            let mut x = x0;
            while x < x1 {
                let e = (x + 4.0).min(x1);
                if clear(x) && clear(e) {
                    painter.line_segment(
                        [egui::pos2(x, y), egui::pos2(e, y)],
                        Stroke::new(1.2_f32, p.red),
                    );
                }
                x += 7.0;
            }
            let c = egui::pos2(sign_x, y);
            let d = 3.5;
            let s = Stroke::new(1.6_f32, p.red);
            painter.line_segment([c + egui::vec2(-d, -d), c + egui::vec2(d, d)], s);
            painter.line_segment([c + egui::vec2(-d, d), c + egui::vec2(d, -d)], s);
        }
        state => {
            let mut x = x0;
            while x <= x1 {
                if clear(x) {
                    painter.circle_filled(egui::pos2(x, y), 1.1, p.dim);
                }
                x += 5.0;
            }
            if state == "waiting" {
                for k in 0..2 {
                    let f = ((t / 1.6) + k as f32 * 0.5).fract();
                    painter.circle_stroke(
                        theirs,
                        BADGE_R + 2.0 + f * 9.0,
                        Stroke::new(1.2_f32, tone.gamma_multiply(1.0 - f)),
                    );
                }
            }
            paint_key(painter, egui::pos2(sign_x, y), tone);
        }
    }
}

/// A small key lying on its side, centred on `c`.
fn paint_key(painter: &egui::Painter, c: egui::Pos2, color: Color32) {
    let bow = c + egui::vec2(-4.0, 0.0);
    let s = Stroke::new(1.5_f32, color);
    painter.circle_stroke(bow, 2.6, s);
    painter.line_segment([bow + egui::vec2(2.6, 0.0), c + egui::vec2(6.0, 0.0)], s);
    painter.line_segment([c + egui::vec2(3.0, 0.0), c + egui::vec2(3.0, 2.6)], s);
    painter.line_segment([c + egui::vec2(5.5, 0.0), c + egui::vec2(5.5, 2.2)], s);
}

/// Words on a fill of `fill`: dark on a pale fill, white on a deep one.
fn ink_on(fill: Color32) -> Color32 {
    let l = 0.2126 * fill.r() as f32 + 0.7152 * fill.g() as f32 + 0.0722 * fill.b() as f32;
    if l > 150.0 {
        Color32::from_rgb(0x10, 0x14, 0x1a)
    } else {
        Color32::WHITE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(state: &str, tries: u8, next_at: u32, since: u32) -> SwapView {
        SwapView {
            state: state.into(),
            tries,
            of: 3,
            next_at,
            since,
        }
    }

    #[test]
    fn the_bar_says_where_the_swap_is() {
        let (t, s) = texts(&view("asking", 1, 0, 0), "G4QAX", 100);
        assert_eq!(t, "Asking G4QAX for its key");
        assert_eq!(s, "Waiting for a clear channel · try 1 of 3");
        let (t, s) = texts(&view("waiting", 2, 142, 100), "G4QAX", 100);
        assert_eq!(t, "Waiting for G4QAX to answer");
        assert_eq!(s, "Next try in 0:42 · try 2 of 3");
        let (_, s) = texts(&view("waiting", 3, 160, 100), "G4QAX", 100);
        assert_eq!(s, "Last try · giving up in 1:00");
        let (t, _) = texts(&view("failed", 3, 0, 0), "G4QAX", 100);
        assert_eq!(t, "No answer from G4QAX");
        assert_eq!(progress(&view("waiting", 1, 160, 100), 130), Some(0.5));
        assert_eq!(progress(&view("asking", 1, 0, 0), 130), None);
    }

    #[test]
    fn the_buttons_send_the_padlock_commands() {
        assert_eq!(
            command(LockAct::Cancel, "G4QAX").as_deref(),
            Some("RADIO encrypt G4QAX off")
        );
        assert_eq!(
            command(LockAct::Retry, "G4QAX").as_deref(),
            Some("RADIO encrypt G4QAX retry")
        );
        assert_eq!(command(LockAct::None, "G4QAX"), None);
    }
}
