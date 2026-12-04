//! SPDX-License-Identifier: Apache-2.0
//! Line icons for the macOS look (2026-12 polish): thin strokes on a
//! 16-point grid, in the style of SF Symbols, drawn by hand because the
//! desktop fonts have no such glyphs (the emoji ones blur).

use eframe::egui::{self, Color32, Pos2, Stroke};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Icon {
    Chat,
    Mail,
    Antenna,
    Gear,
    Map,
    Power,
    Tray,
    More,
    Plus,
    Minus,
    Compose,
    Reply,
    Trash,
    Refresh,
    Person,
    Close,
    Info,
    Warning,
    Locate,
    External,
    Stop,
    Play,
    Lock,
    LockOpen,
}

/// A point on the 16-point grid inside `r`.
fn at(r: egui::Rect, x: f32, y: f32) -> Pos2 {
    let s = r.width().min(r.height()) / 16.0;
    let o = r.center() - egui::vec2(8.0 * s, 8.0 * s);
    egui::pos2(o.x + x * s, o.y + y * s)
}

/// Points round an arc on the grid, angles in degrees (0 = right,
/// counting clockwise on screen).
fn arc(r: egui::Rect, cx: f32, cy: f32, rad: f32, from: f32, to: f32) -> Vec<Pos2> {
    let n = (((to - from).abs() / 15.0).ceil() as usize).max(2);
    (0..=n)
        .map(|i| {
            let a = (from + (to - from) * i as f32 / n as f32).to_radians();
            at(r, cx + rad * a.cos(), cy + rad * a.sin())
        })
        .collect()
}

/// Draws `icon` in `color`, filling the square `r` (16 points is the
/// usual size).
pub(crate) fn paint(p: &egui::Painter, r: egui::Rect, icon: Icon, color: Color32) {
    let s = r.width().min(r.height()) / 16.0;
    let st = Stroke::new((1.4 * s).max(1.0), color);
    let line = |pts: Vec<Pos2>| {
        p.add(egui::Shape::line(pts, st));
    };
    let closed = |pts: Vec<Pos2>| {
        p.add(egui::Shape::closed_line(pts, st));
    };
    let g = |x: f32, y: f32| at(r, x, y);
    match icon {
        Icon::Chat => {
            closed(vec![
                g(2.5, 3.5),
                g(13.5, 3.5),
                g(14.5, 4.5),
                g(14.5, 10.5),
                g(13.5, 11.5),
                g(7.5, 11.5),
                g(4.5, 14.0),
                g(4.5, 11.5),
                g(2.5, 11.5),
                g(1.5, 10.5),
                g(1.5, 4.5),
            ]);
        }
        Icon::Mail => {
            closed(vec![g(1.5, 3.5), g(14.5, 3.5), g(14.5, 12.5), g(1.5, 12.5)]);
            line(vec![g(2.0, 4.3), g(8.0, 8.8), g(14.0, 4.3)]);
        }
        Icon::Antenna => {
            line(vec![g(8.0, 9.0), g(8.0, 14.5)]);
            p.circle_filled(g(8.0, 7.5), 1.3 * s, color);
            line(arc(r, 8.0, 7.5, 3.6, 135.0, 225.0));
            line(arc(r, 8.0, 7.5, 3.6, -45.0, 45.0));
            line(arc(r, 8.0, 7.5, 6.4, 135.0, 225.0));
            line(arc(r, 8.0, 7.5, 6.4, -45.0, 45.0));
        }
        Icon::Gear => {
            p.circle_stroke(g(8.0, 8.0), 2.3 * s, st);
            p.circle_stroke(g(8.0, 8.0), 4.8 * s, st);
            for i in 0..8 {
                let a = (i as f32 * 45.0).to_radians();
                line(vec![
                    g(8.0 + 4.8 * a.cos(), 8.0 + 4.8 * a.sin()),
                    g(8.0 + 6.6 * a.cos(), 8.0 + 6.6 * a.sin()),
                ]);
            }
        }
        Icon::Map => {
            closed(vec![
                g(1.5, 4.0),
                g(5.5, 2.5),
                g(10.5, 4.0),
                g(14.5, 2.5),
                g(14.5, 12.0),
                g(10.5, 13.5),
                g(5.5, 12.0),
                g(1.5, 13.5),
            ]);
            line(vec![g(5.5, 2.5), g(5.5, 12.0)]);
            line(vec![g(10.5, 4.0), g(10.5, 13.5)]);
        }
        Icon::Power => {
            line(vec![g(8.0, 1.8), g(8.0, 7.4)]);
            line(arc(r, 8.0, 8.8, 5.4, -50.0, 230.0));
        }
        Icon::Tray => {
            closed(vec![
                g(1.5, 9.5),
                g(3.5, 3.0),
                g(12.5, 3.0),
                g(14.5, 9.5),
                g(14.5, 13.5),
                g(1.5, 13.5),
            ]);
            line(vec![
                g(1.5, 9.5),
                g(5.5, 9.5),
                g(6.5, 11.0),
                g(9.5, 11.0),
                g(10.5, 9.5),
                g(14.5, 9.5),
            ]);
        }
        Icon::More => {
            for x in [3.5, 8.0, 12.5] {
                p.circle_filled(g(x, 8.0), 1.2 * s, color);
            }
        }
        Icon::Plus => {
            line(vec![g(8.0, 3.0), g(8.0, 13.0)]);
            line(vec![g(3.0, 8.0), g(13.0, 8.0)]);
        }
        Icon::Minus => line(vec![g(3.0, 8.0), g(13.0, 8.0)]),
        Icon::Compose => {
            line(vec![
                g(13.5, 8.5),
                g(13.5, 14.5),
                g(1.5, 14.5),
                g(1.5, 2.5),
                g(7.5, 2.5),
            ]);
            closed(vec![
                g(11.8, 1.8),
                g(14.2, 4.2),
                g(8.0, 10.4),
                g(5.0, 11.0),
                g(5.6, 8.0),
            ]);
        }
        Icon::Reply => {
            line(vec![g(6.0, 3.5), g(1.5, 8.0), g(6.0, 12.5)]);
            let mut pts = vec![g(1.8, 8.0), g(10.0, 8.0)];
            pts.extend(arc(r, 10.0, 12.5, 4.5, -90.0, 0.0).into_iter().skip(1));
            line(pts);
        }
        Icon::Trash => {
            line(vec![g(2.5, 4.0), g(13.5, 4.0)]);
            line(vec![g(6.0, 4.0), g(6.0, 2.5), g(10.0, 2.5), g(10.0, 4.0)]);
            line(vec![g(3.8, 4.0), g(4.5, 14.0), g(11.5, 14.0), g(12.2, 4.0)]);
        }
        Icon::Refresh => {
            line(arc(r, 8.0, 8.0, 5.5, -40.0, 270.0));
            line(vec![g(12.5, 1.8), g(12.4, 4.6), g(9.6, 4.5)]);
        }
        Icon::Person => {
            p.circle_stroke(g(8.0, 5.3), 2.8 * s, st);
            line(arc(r, 8.0, 14.5, 5.5, 180.0, 360.0));
        }
        Icon::Close => {
            line(vec![g(4.0, 4.0), g(12.0, 12.0)]);
            line(vec![g(12.0, 4.0), g(4.0, 12.0)]);
        }
        Icon::Info => {
            p.circle_stroke(g(8.0, 8.0), 6.2 * s, st);
            line(vec![g(8.0, 7.2), g(8.0, 11.5)]);
            p.circle_filled(g(8.0, 4.8), 0.9 * s, color);
        }
        Icon::Warning => {
            closed(vec![g(8.0, 1.8), g(15.0, 14.0), g(1.0, 14.0)]);
            line(vec![g(8.0, 6.3), g(8.0, 10.0)]);
            p.circle_filled(g(8.0, 12.0), 0.9 * s, color);
        }
        Icon::Locate => {
            p.circle_stroke(g(8.0, 8.0), 2.5 * s, st);
            p.circle_stroke(g(8.0, 8.0), 5.8 * s, st);
            for (a, b) in [
                ((8.0, 0.8), (8.0, 2.4)),
                ((8.0, 13.6), (8.0, 15.2)),
                ((0.8, 8.0), (2.4, 8.0)),
                ((13.6, 8.0), (15.2, 8.0)),
            ] {
                line(vec![g(a.0, a.1), g(b.0, b.1)]);
            }
        }
        Icon::External => {
            line(vec![g(9.5, 2.5), g(13.5, 2.5), g(13.5, 6.5)]);
            line(vec![g(13.5, 2.5), g(7.5, 8.5)]);
            line(vec![
                g(11.5, 9.5),
                g(11.5, 13.5),
                g(2.5, 13.5),
                g(2.5, 4.5),
                g(6.5, 4.5),
            ]);
        }
        Icon::Play => {
            p.add(egui::Shape::convex_polygon(
                vec![g(4.5, 2.8), g(13.0, 8.0), g(4.5, 13.2)],
                color,
                Stroke::NONE,
            ));
        }
        Icon::Lock | Icon::LockOpen => {
            closed(vec![g(3.0, 7.0), g(13.0, 7.0), g(13.0, 14.5), g(3.0, 14.5)]);
            let lift = if icon == Icon::LockOpen { 1.6 } else { 0.0 };
            let mut pts = vec![g(5.2, 7.0 - lift)];
            pts.extend(arc(r, 8.0, 5.0 - lift, 2.8, 180.0, 360.0));
            pts.push(g(
                10.8,
                if icon == Icon::LockOpen {
                    5.0 - lift
                } else {
                    7.0
                },
            ));
            line(pts);
        }
        Icon::Stop => {
            let q = egui::Rect::from_center_size(g(8.0, 8.0), egui::vec2(9.0 * s, 9.0 * s));
            p.rect_filled(q, 2.2 * s, color);
        }
    }
}

/// Allocates a `size` square and draws `icon` in it.
pub(crate) fn show(ui: &mut egui::Ui, icon: Icon, size: f32, color: Color32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    paint(ui.painter(), rect, icon, color);
    resp
}
