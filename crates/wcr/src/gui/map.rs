//! SPDX-License-Identifier: Apache-2.0
//! The station map inside the app (Tobias 2026-12-04), in place of opening
//! the website: the same CARTO map tiles and hub stations as the website's
//! map and the Android app, plus the stations this radio heard with their
//! locator. Drag to move, scroll or the + and − buttons to zoom. The list
//! beside it opens a direct chat. The 24-hour replay and the stats stay on
//! the website, one link away.

use super::icons::{self, Icon};
use super::{hair_btn, hairline, look, pal, CenterView, GuiApp};
use crate::status::StatusSnapshot;
use eframe::egui::{self, Color32, FontId, Pos2, Rect, RichText, Sense, Stroke, TextureHandle};
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// One map tile is 256 points; the @2x tiles stay sharp on Retina.
const TILE: f64 = 256.0;
/// A whole country to a few streets.
const MIN_ZOOM: u8 = 3;
const MAX_ZOOM: u8 = 16;
/// The zoom the map opens at on our own locator.
const HOME_ZOOM: u8 = 8;
/// The CARTO basemaps key the website's map uses (CARTO_KEY in web/app.js,
/// and the Android app's MapScreens.kt). Change all three together.
const CARTO_KEY: &str = "cb1_3nxz_1_dba340f0a1c8450af09da179";
/// A tile address with `{s}` (light or dark), `{z}`, `{x}` and `{y}` in
/// place of CARTO's, for tests without the internet and for own tiles.
const TILES_ENV: &str = "WCR_MAP_TILES";
/// Stations the network map shows: seen in the last 48 hours, as the website.
const NET_HOLD_S: i64 = 48 * 3600;
/// How often the network map's stations are read while the map is open.
const NET_EVERY: Duration = Duration::from_secs(60);
/// Heard by this radio this recently: a line from us to it, as the website.
const LIVE_S: i64 = 30 * 60;
/// Tiles fetched at once.
const TILE_WORKERS: usize = 4;
/// Tiles kept before the oldest are let go.
const MAX_TILES: usize = 400;
/// A tile that did not load is asked for again after this long.
const TILE_RETRY: Duration = Duration::from_secs(30);
/// The station list beside the map.
const LIST_W: f32 = 300.0;
/// Below this width the list goes and the map takes the pane.
const LIST_MIN_PANE_W: f32 = 760.0;
/// Scroll needed for one zoom step.
const SCROLL_STEP: f32 = 60.0;

type TileKey = (bool, u8, u32, u32);

/// One station on the map.
#[derive(Clone, Debug, PartialEq)]
struct Station {
    call: String,
    lat: f64,
    lon: f64,
    mode: String,
    grid: String,
    /// Unix seconds.
    last: i64,
    snr: Option<f32>,
    /// Heard by this radio (not only on the network map).
    by_radio: bool,
}

impl Station {
    fn live(&self, now: i64) -> bool {
        self.by_radio && now - self.last < LIVE_S
    }
}

#[derive(Default)]
struct Net {
    stations: Vec<Station>,
    /// Why the network map could not be read, if it could not.
    problem: String,
    busy: bool,
}

#[derive(Default)]
struct Tiles {
    ready: HashMap<TileKey, egui::ColorImage>,
    failed: HashMap<TileKey, Instant>,
}

/// What the map keeps between frames.
#[derive(Default)]
pub(super) struct MapState {
    /// Latitude and longitude in the middle of the map.
    center: Option<(f64, f64)>,
    zoom: u8,
    selected: Option<String>,
    scroll: f32,
    asked: HashSet<TileKey>,
    textures: HashMap<TileKey, TextureHandle>,
    tiles: Arc<Mutex<Tiles>>,
    jobs: Option<Sender<(TileKey, egui::Context)>>,
    net: Arc<Mutex<Net>>,
    net_asked: Option<Instant>,
    /// Stations heard with a locator, kept after the station's own
    /// ten-minute heard list lets them go.
    air: HashMap<String, Station>,
}

impl MapState {
    /// Note every station the radio heard with a locator.
    fn note_heard(&mut self, status: Option<&StatusSnapshot>) {
        let Some(s) = status else { return };
        for h in &s.heard {
            let Ok((lat, lon)) = crate::grid::to_lat_lon(&h.grid) else {
                continue;
            };
            let by_radio = h.medium != "inet" && h.medium != "lan";
            let call = h.callsign.trim().to_ascii_uppercase();
            self.air.insert(
                call.clone(),
                Station {
                    call,
                    lat,
                    lon,
                    mode: h.mode.clone(),
                    grid: h.grid.trim().to_ascii_uppercase(),
                    last: h.last_heard as i64,
                    snr: h.snr,
                    by_radio,
                },
            );
        }
    }

    /// Read the network map's stations from the hub once a minute.
    fn refresh_net(&mut self, ctx: &egui::Context) {
        if self.net_asked.is_some_and(|t| t.elapsed() < NET_EVERY) {
            return;
        }
        {
            let mut n = self.net.lock().unwrap_or_else(|e| e.into_inner());
            if n.busy {
                return;
            }
            n.busy = true;
        }
        self.net_asked = Some(Instant::now());
        let net = self.net.clone();
        let ctx = ctx.clone();
        let base = hub_api();
        std::thread::spawn(move || {
            let got = fetch_net(&base);
            let mut n = net.lock().unwrap_or_else(|e| e.into_inner());
            n.busy = false;
            match got {
                Ok(list) => {
                    n.stations = list;
                    n.problem.clear();
                }
                Err(e) => n.problem = e,
            }
            ctx.request_repaint();
        });
    }

    /// Every station but us: heard by this radio first, then the network
    /// map's, as the Android app lists them.
    fn stations(&self, me: &str, now: i64) -> Vec<Station> {
        let me = me.trim().to_ascii_uppercase();
        let mut list: Vec<Station> = self
            .air
            .values()
            .filter(|s| s.call != me)
            .cloned()
            .collect();
        let heard: HashSet<String> = list.iter().map(|s| s.call.clone()).collect();
        let net = self.net.lock().unwrap_or_else(|e| e.into_inner());
        list.extend(
            net.stations
                .iter()
                .filter(|s| s.call != me && !heard.contains(&s.call))
                .cloned(),
        );
        list.sort_by(|a, b| {
            (b.live(now), b.by_radio, b.last).cmp(&(a.live(now), a.by_radio, a.last))
        });
        list
    }

    /// The tile's texture, asking for it when it is not here yet.
    fn texture(&mut self, ctx: &egui::Context, key: TileKey) -> Option<egui::TextureId> {
        if let Some(t) = self.textures.get(&key) {
            return Some(t.id());
        }
        let image = {
            let mut t = self.tiles.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(at) = t.failed.get(&key) {
                if at.elapsed() < TILE_RETRY {
                    return None;
                }
                t.failed.remove(&key);
                self.asked.remove(&key);
            }
            t.ready.remove(&key)
        };
        if let Some(image) = image {
            if self.textures.len() >= MAX_TILES {
                self.textures.clear();
                self.asked.clear();
            }
            let name = format!("map-{}-{}-{}-{}", key.0, key.1, key.2, key.3);
            let tex = ctx.load_texture(name, image, egui::TextureOptions::LINEAR);
            let id = tex.id();
            self.textures.insert(key, tex);
            return Some(id);
        }
        if self.asked.insert(key) {
            let jobs = self
                .jobs
                .get_or_insert_with(|| start_tile_workers(self.tiles.clone()));
            let _ = jobs.send((key, ctx.clone()));
        }
        None
    }

    /// True when every tile asked for so far failed: likely offline.
    fn tiles_failing(&self) -> bool {
        let t = self.tiles.lock().unwrap_or_else(|e| e.into_inner());
        !t.failed.is_empty() && self.textures.is_empty()
    }
}

/// Fetch tiles on a few threads, so a screen of them comes in together.
fn start_tile_workers(tiles: Arc<Mutex<Tiles>>) -> Sender<(TileKey, egui::Context)> {
    let (tx, rx) = channel::<(TileKey, egui::Context)>();
    let rx: Arc<Mutex<Receiver<(TileKey, egui::Context)>>> = Arc::new(Mutex::new(rx));
    for _ in 0..TILE_WORKERS {
        let rx = rx.clone();
        let tiles = tiles.clone();
        std::thread::spawn(move || {
            let client = reqwest::blocking::Client::builder()
                .timeout(Duration::from_secs(8))
                .user_agent("weechat-radio-desktop")
                .build()
                .ok();
            loop {
                let job = rx.lock().unwrap_or_else(|e| e.into_inner()).recv();
                let Ok((key, ctx)) = job else { return };
                let got = client.as_ref().and_then(|c| fetch_tile(c, key));
                let mut t = tiles.lock().unwrap_or_else(|e| e.into_inner());
                match got {
                    Some(img) => {
                        t.ready.insert(key, img);
                    }
                    None => {
                        t.failed.insert(key, Instant::now());
                    }
                }
                drop(t);
                ctx.request_repaint();
            }
        });
    }
    tx
}

fn tile_url(key: TileKey) -> String {
    let (dark, z, x, y) = key;
    let style = if dark { "dark" } else { "light" };
    match std::env::var(TILES_ENV) {
        Ok(t) if !t.trim().is_empty() => t
            .replace("{s}", style)
            .replace("{z}", &z.to_string())
            .replace("{x}", &x.to_string())
            .replace("{y}", &y.to_string()),
        _ => {
            format!("https://basemaps.cartocdn.com/{style}_all/{z}/{x}/{y}@2x.png?key={CARTO_KEY}")
        }
    }
}

fn fetch_tile(client: &reqwest::blocking::Client, key: TileKey) -> Option<egui::ColorImage> {
    let bytes = client
        .get(tile_url(key))
        // The key belongs to the website: ask as the website's map does.
        .header("Referer", "https://weechatradio.com/")
        .send()
        .ok()?
        .error_for_status()
        .ok()?
        .bytes()
        .ok()?;
    let img = image::load_from_memory(&bytes).ok()?.to_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    Some(egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw()))
}

/// The hub the map reads: the one in wcr.toml, else the public one.
fn hub_api() -> String {
    let url = crate::config::Config::load(&crate::config::Config::active_path())
        .map(|c| c.hub.url)
        .unwrap_or_default();
    let url = if url.trim().is_empty() {
        crate::config::PUBLIC_HUB.to_string()
    } else {
        url
    };
    crate::mail::http_base_from_hub(&url)
}

/// The network map's stations, as the website's map reads them.
fn fetch_net(base: &str) -> Result<Vec<Station>, String> {
    let since = crate::status::unix_now_f64() as i64 - NET_HOLD_S;
    let url = format!("{base}/api/v1/nodes?heard_since={since}");
    let body: serde_json::Value = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(8))
        .user_agent("weechat-radio-desktop")
        .build()
        .map_err(|e| e.to_string())?
        .get(&url)
        .send()
        .map_err(|_| "the hub did not answer".to_string())?
        .error_for_status()
        .map_err(|e| format!("the hub answered {}", e.status().map_or(0, |s| s.as_u16())))?
        .json()
        .map_err(|_| "the hub's answer could not be read".to_string())?;
    Ok(net_stations(&body))
}

/// Stations with a place from the hub's `/api/v1/nodes` answer.
fn net_stations(body: &serde_json::Value) -> Vec<Station> {
    let nodes = body.get("nodes").and_then(|n| n.as_array());
    nodes
        .into_iter()
        .flatten()
        .filter_map(|n| {
            let call = n.get("callsign")?.as_str()?.trim().to_ascii_uppercase();
            if call.is_empty() {
                return None;
            }
            let grid = n
                .get("grid")
                .and_then(|g| g.as_str())
                .unwrap_or("")
                .trim()
                .to_ascii_uppercase();
            let at = match (
                n.get("lat").and_then(|v| v.as_f64()),
                n.get("lon").and_then(|v| v.as_f64()),
            ) {
                (Some(lat), Some(lon)) => Some((lat, lon)),
                _ => crate::grid::to_lat_lon(&grid).ok(),
            };
            let (lat, lon) = at.filter(|(a, b)| a.is_finite() && b.is_finite())?;
            Some(Station {
                call,
                lat,
                lon,
                mode: n
                    .get("mode")
                    .and_then(|m| m.as_str())
                    .unwrap_or("internet")
                    .to_string(),
                grid,
                last: n.get("last_seen").and_then(|v| v.as_i64()).unwrap_or(0),
                snr: None,
                by_radio: false,
            })
        })
        .collect()
}

fn world_x(lon: f64, z: u8) -> f64 {
    (lon + 180.0) / 360.0 * 2f64.powi(z as i32) * TILE
}

fn world_y(lat: f64, z: u8) -> f64 {
    let lat = lat.clamp(-85.0, 85.0).to_radians();
    (1.0 - (lat.tan() + 1.0 / lat.cos()).ln() / std::f64::consts::PI) / 2.0
        * 2f64.powi(z as i32)
        * TILE
}

fn lon_of(x: f64, z: u8) -> f64 {
    x / (2f64.powi(z as i32) * TILE) * 360.0 - 180.0
}

fn lat_of(y: f64, z: u8) -> f64 {
    let n = std::f64::consts::PI * (1.0 - 2.0 * y / (2f64.powi(z as i32) * TILE));
    n.sinh().atan().to_degrees()
}

/// Straight-line distance in whole km.
fn distance_km(a: (f64, f64), b: (f64, f64)) -> u32 {
    let (la1, lo1) = (a.0.to_radians(), a.1.to_radians());
    let (la2, lo2) = (b.0.to_radians(), b.1.to_radians());
    let h = ((la2 - la1) / 2.0).sin().powi(2)
        + la1.cos() * la2.cos() * ((lo2 - lo1) / 2.0).sin().powi(2);
    (2.0 * 6371.0 * h.sqrt().asin()).round() as u32
}

/// The website's mode colours, a shade deeper on the light map so they
/// still read on its pale ground.
fn mode_color(mode: &str, dark: bool) -> Color32 {
    let (d, l) = match mode {
        "internet" => (0x00e5ff, 0x0097b2),
        "internet-radio" => (0x39ff14, 0x1f9e0a),
        "radio" => (0xffbf00, 0xc98a00),
        "radio-plus" => (0xff4dff, 0xc22ec2),
        _ => (0x7d9bff, 0x4a6ae0),
    };
    let c = if dark { d } else { l };
    Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

fn mode_name(mode: &str) -> &str {
    match mode {
        "internet" => "Internet",
        "internet-radio" => "Internet radio",
        "radio" => "Radio",
        "radio-plus" => "Radio+",
        "" => "Unknown",
        m => m,
    }
}

fn ago(secs: i64) -> String {
    let s = secs.max(0);
    match s {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", s / 60),
        3600..=86_399 => format!("{} h ago", s / 3600),
        _ => format!("{} d ago", s / 86_400),
    }
}

/// The corner of the map and its list: square in modem73, like its boxes.
fn map_radius() -> f32 {
    // macOS: the map runs edge to edge under the toolbar (Mac polish).
    if super::m73() || look::mac() {
        0.0
    } else {
        look::look().control_radius().max(4.0) + 2.0
    }
}

/// The ground under the tiles while they load, as the Android map.
fn map_ground(dark: bool) -> Color32 {
    if dark {
        Color32::from_rgb(0x13, 0x1b, 0x27)
    } else {
        Color32::from_rgb(0xe9, 0xe7, 0xe2)
    }
}

impl GuiApp {
    /// The Map screen: the map, and the station list beside it.
    pub(super) fn paint_map(&mut self, ui: &mut egui::Ui) {
        let now = crate::status::unix_now_f64() as i64;
        self.map.note_heard(self.status.as_ref());
        self.map.refresh_net(ui.ctx());
        let me = crate::grid::to_lat_lon(&self.grid).ok();
        let stations = self.map.stations(&self.callsign, now);
        if self.map.center.is_none() {
            self.map.center = Some(me.unwrap_or((54.0, -2.5)));
            self.map.zoom = if me.is_some() { HOME_ZOOM } else { 5 };
        }
        let full = ui.available_rect_before_wrap();
        let gap = if look::mac() { 0.0 } else { 12.0 };
        let list = full.width() >= LIST_MIN_PANE_W;
        let map_rect = if list {
            Rect::from_min_max(
                full.min,
                egui::pos2(full.right() - LIST_W - gap, full.bottom()),
            )
        } else {
            full
        };
        self.paint_map_area(ui, map_rect, me, &stations, now);
        let mut chat = None;
        if list {
            let list_rect =
                Rect::from_min_max(egui::pos2(full.right() - LIST_W, full.top()), full.max);
            chat = ui
                .allocate_new_ui(
                    egui::UiBuilder::new()
                        .max_rect(list_rect)
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                    |ui| self.paint_station_list(ui, me, &stations, now),
                )
                .inner;
        }
        ui.allocate_rect(full, Sense::hover());
        if let Some(call) = chat {
            self.heard_clicked(&call);
        }
    }

    fn paint_map_area(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        me: Option<(f64, f64)>,
        stations: &[Station],
        now: i64,
    ) {
        let p = pal();
        let dark = p.dark;
        let m = &mut self.map;
        let resp = ui.interact(rect, ui.id().with("station_map"), Sense::click_and_drag());
        let (lat, lon) = m.center.unwrap_or((54.0, -2.5));
        let mut z = m.zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        let mut cx = world_x(lon, z);
        let mut cy = world_y(lat, z);
        if resp.dragged() {
            let d = resp.drag_delta();
            cx -= d.x as f64;
            cy -= d.y as f64;
        }
        // Scroll zooms one step about the pointer; a double click zooms in.
        let mut step = 0i32;
        if resp.hovered() {
            m.scroll += ui.input(|i| i.smooth_scroll_delta.y);
            if m.scroll >= SCROLL_STEP {
                step = 1;
                m.scroll = 0.0;
            } else if m.scroll <= -SCROLL_STEP {
                step = -1;
                m.scroll = 0.0;
            }
        }
        if resp.double_clicked() {
            step = 1;
        }
        let pointer = resp.hover_pos().unwrap_or(rect.center());
        let zoom_about = |cx: &mut f64, cy: &mut f64, z: &mut u8, step: i32, at: Pos2| {
            let next = (*z as i32 + step).clamp(MIN_ZOOM as i32, MAX_ZOOM as i32) as u8;
            if next == *z {
                return;
            }
            let ux = *cx + (at.x - rect.center().x) as f64;
            let uy = *cy + (at.y - rect.center().y) as f64;
            let f = 2f64.powi(next as i32 - *z as i32);
            *cx = ux * f - (at.x - rect.center().x) as f64;
            *cy = uy * f - (at.y - rect.center().y) as f64;
            *z = next;
        };
        if step != 0 {
            zoom_about(&mut cx, &mut cy, &mut z, step, pointer);
        }

        // Buttons in the top right corner: zoom and back to our station.
        // macOS: one floating group of three, split by hairlines.
        let mac = look::mac();
        let bw = if mac { 34.0 } else { 30.0 };
        let pad = if mac { 14.0 } else { 10.0 };
        let step_y = if mac { bw } else { bw + 6.0 };
        let button = |i: usize| {
            Rect::from_min_size(
                egui::pos2(
                    rect.right() - pad - bw,
                    rect.top() + pad + i as f32 * step_y,
                ),
                egui::vec2(bw, bw),
            )
        };
        let mut home = false;
        let controls = [
            ("+", "Zoom in"),
            ("−", "Zoom out"),
            ("◎", "Back to your station"),
        ];
        let mut clicked = None;
        for (i, (_, tip)) in controls.iter().enumerate() {
            if i == 2 && me.is_none() {
                continue;
            }
            let r = button(i);
            let b = ui
                .interact(r, ui.id().with(("map_btn", i)), Sense::click())
                .on_hover_text(*tip);
            if b.clicked() {
                clicked = Some(i);
            }
        }
        match clicked {
            Some(0) => zoom_about(&mut cx, &mut cy, &mut z, 1, rect.center()),
            Some(1) => zoom_about(&mut cx, &mut cy, &mut z, -1, rect.center()),
            Some(2) => home = true,
            _ => {}
        }
        if home {
            if let Some((la, lo)) = me {
                z = HOME_ZOOM;
                cx = world_x(lo, z);
                cy = world_y(la, z);
            }
        }
        let world = 2f64.powi(z as i32) * TILE;
        cy = cy.clamp(0.0, world);
        m.zoom = z;
        m.center = Some((lat_of(cy, z), lon_of(cx, z)));

        // Tiles.
        let painter = ui.painter_at(rect);
        let r = map_radius();
        painter.rect_filled(rect, r, map_ground(dark));
        let left = cx - rect.width() as f64 / 2.0;
        let top = cy - rect.height() as f64 / 2.0;
        let n = 2u32.pow(z as u32) as i64;
        let x0 = (left / TILE).floor() as i64;
        let x1 = ((left + rect.width() as f64) / TILE).floor() as i64;
        let y0 = ((top / TILE).floor() as i64).max(0);
        let y1 = (((top + rect.height() as f64) / TILE).floor() as i64).min(n - 1);
        let ctx = ui.ctx().clone();
        for ty in y0..=y1 {
            for tx in x0..=x1 {
                let key = (dark, z, tx.rem_euclid(n) as u32, ty as u32);
                let at = egui::pos2(
                    rect.left() + (tx as f64 * TILE - left) as f32,
                    rect.top() + (ty as f64 * TILE - top) as f32,
                );
                let tile = Rect::from_min_size(at, egui::vec2(TILE as f32, TILE as f32));
                match m.texture(&ctx, key) {
                    Some(id) => {
                        painter.image(
                            id,
                            tile,
                            Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    }
                    None => {
                        painter.rect_stroke(
                            tile,
                            0.0,
                            Stroke::new(1.0_f32, p.line.gamma_multiply(0.5)),
                        );
                    }
                }
            }
        }
        let project = |la: f64, lo: f64| -> Pos2 {
            // The copy of the world nearest the middle of the map.
            let mut x = world_x(lo, z) - left;
            let w = world;
            while x < -w / 2.0 + rect.width() as f64 / 2.0 {
                x += w;
            }
            while x > w / 2.0 + rect.width() as f64 / 2.0 {
                x -= w;
            }
            egui::pos2(
                rect.left() + x as f32,
                rect.top() + (world_y(la, z) - top) as f32,
            )
        };

        // A line to each station this radio heard in the last half hour.
        let ring = if dark {
            Color32::from_rgb(0x0b, 0x0f, 0x17)
        } else {
            Color32::WHITE
        };
        if let Some((la, lo)) = me {
            let home = project(la, lo);
            for s in stations.iter().filter(|s| s.live(now)) {
                let c = mode_color(&s.mode, dark);
                let to = project(s.lat, s.lon);
                painter.line_segment([home, to], Stroke::new(6.0_f32, c.gamma_multiply(0.22)));
                painter.line_segment([home, to], Stroke::new(2.0_f32, c.gamma_multiply(0.9)));
            }
            painter.circle_filled(home, 13.0, p.orange.gamma_multiply(0.3));
            painter.circle(home, 8.0, p.orange, Stroke::new(2.0_f32, ring));
        }
        // Stations, the picked one larger, with its call beside it.
        let mut hovered: Option<(&Station, f32)> = None;
        let mut dots: Vec<(Pos2, f32, bool, &str)> = Vec::new();
        let pointer_at = resp.hover_pos();
        for s in stations {
            let at = project(s.lat, s.lon);
            if !rect.expand(20.0).contains(at) {
                continue;
            }
            let picked = m.selected.as_deref() == Some(s.call.as_str());
            let radius = if picked { 8.0 } else { 6.0 };
            let faded = s.by_radio && !s.live(now);
            let c = mode_color(&s.mode, dark);
            painter.circle(
                at,
                radius,
                if faded { c.gamma_multiply(0.55) } else { c },
                Stroke::new(2.0_f32, ring),
            );
            if let Some(ptr) = pointer_at {
                let d = ptr.distance(at);
                if d <= 12.0 && hovered.is_none_or(|(_, best)| d < best) {
                    hovered = Some((s, d));
                }
            }
            dots.push((at, radius, picked, s.call.as_str()));
        }
        // Calls beside the dots: the picked one first, then the list's
        // order, each only where it does not cover one already written.
        dots.sort_by_key(|d| !d.2);
        let mut taken: Vec<Rect> = Vec::new();
        for (at, radius, picked, call) in dots {
            if z < 6 && !picked {
                continue;
            }
            let at = at + egui::vec2(radius + 4.0, 0.0);
            let tag = call_tag_rect(&painter, at, call, picked);
            if taken.iter().any(|t| t.intersects(tag)) {
                continue;
            }
            taken.push(tag);
            call_tag(&painter, at, call, dark, picked);
        }
        if let Some((s, _)) = hovered {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            let line = station_line(s, me, now);
            resp.clone()
                .on_hover_text_at_pointer(format!("{}\n{line}", s.call));
            if resp.clicked() {
                m.selected = Some(s.call.clone());
            }
        } else if resp.clicked() {
            m.selected = None;
        }

        // The buttons, drawn over the map.
        if mac {
            let n = if me.is_some() { 3 } else { 2 };
            let group = button(0).union(button(n - 1));
            mac_float(&painter, group);
            let icons = [Icon::Plus, Icon::Minus, Icon::Locate];
            for (i, icon) in icons.iter().enumerate().take(n) {
                let b = button(i);
                if i > 0 {
                    painter.hline(
                        b.x_range().shrink(6.0),
                        b.top(),
                        hairline(super::mac::edge()),
                    );
                }
                icons::paint(&painter, b.shrink(9.0), *icon, p.fg);
            }
            mac_legend(&painter, rect, dark);
        }
        for (i, (word, _)) in controls.iter().enumerate() {
            if mac {
                break;
            }
            if i == 2 && me.is_none() {
                continue;
            }
            let b = button(i);
            painter.rect(b, r, p.bg, hairline(p.line));
            painter.text(
                b.center(),
                egui::Align2::CENTER_CENTER,
                *word,
                FontId::proportional(if i == 2 { 15.0 } else { 18.0 }),
                p.fg,
            );
        }
        // Credit the map data, as the tiles' licence asks.
        let credit = "© OpenStreetMap © CARTO";
        let g = ui.fonts(|f| f.layout_no_wrap(credit.into(), FontId::proportional(10.0), p.dim));
        // macOS: bottom right, since the legend sits bottom left.
        let x = if mac {
            rect.right() - 8.0 - g.size().x
        } else {
            rect.left() + 8.0
        };
        let at = egui::pos2(x, rect.bottom() - 8.0 - g.size().y);
        painter.rect_filled(
            Rect::from_min_size(at, g.size()).expand2(egui::vec2(5.0, 2.0)),
            3.0,
            p.bg.gamma_multiply(0.85),
        );
        painter.galley(at, g, p.dim);
        if m.tiles_failing() {
            let note = "The map could not load. Check the internet connection.";
            let g = ui.fonts(|f| f.layout_no_wrap(note.into(), FontId::proportional(12.0), p.fg));
            let at = egui::pos2(rect.center().x - g.size().x / 2.0, rect.top() + 14.0);
            painter.rect(
                Rect::from_min_size(at, g.size()).expand2(egui::vec2(10.0, 6.0)),
                r,
                p.bg,
                hairline(p.line),
            );
            painter.galley(at, g, p.fg);
        }
        if !mac {
            painter.rect_stroke(rect, r, hairline(p.line));
        }
    }

    /// The stations beside the map. Returns a call to open a chat with.
    fn paint_station_list(
        &mut self,
        ui: &mut egui::Ui,
        me: Option<(f64, f64)>,
        stations: &[Station],
        now: i64,
    ) -> Option<String> {
        let p = pal();
        let rect = ui.max_rect();
        let r = map_radius();
        if look::mac() {
            // A plain pane beside the map, split from it by a hairline.
            ui.painter().rect_filled(rect, 0.0, p.bg);
            ui.painter()
                .vline(rect.left(), rect.y_range(), hairline(p.line));
        } else {
            ui.painter().rect(rect, r, p.code, hairline(p.line));
        }
        let mut chat = None;
        let inner = if look::mac() {
            rect.shrink2(egui::vec2(16.0, 14.0))
        } else {
            rect.shrink2(egui::vec2(14.0, 12.0))
        };
        ui.allocate_new_ui(
            egui::UiBuilder::new()
                .max_rect(inner)
                .layout(egui::Layout::top_down(egui::Align::Min)),
            |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.label(RichText::new("Stations").size(16.0).strong().color(look::strong()));
                let by_radio = stations.iter().filter(|s| s.by_radio).count();
                let net = stations.len() - by_radio;
                ui.label(
                    RichText::new(format!("{by_radio} heard by this radio · {net} on the network map"))
                        .size(11.5)
                        .color(p.dim),
                );
                let problem = self.map.net.lock().unwrap_or_else(|e| e.into_inner()).problem.clone();
                if !problem.is_empty() {
                    ui.label(
                        RichText::new(format!("Network map not read: {problem}."))
                            .size(11.5)
                            .color(p.orange),
                    );
                }
                ui.add_space(6.0);
                let foot_h = 40.0;
                let list_h = (ui.available_height() - foot_h).max(60.0);
                egui::ScrollArea::vertical()
                    .id_salt("map_stations")
                    .max_height(list_h)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if stations.is_empty() {
                            ui.label(
                                RichText::new(
                                    "No stations yet. A station shows here once this radio hears its locator (its beacon carries it), or once it is on the network map.",
                                )
                                .size(12.0)
                                .color(p.dim),
                            );
                        }
                        for s in stations {
                            if let Some(call) = self.station_row(ui, s, me, now) {
                                chat = Some(call);
                            }
                        }
                    });
                ui.add_space(6.0);
                let site = if look::mac() {
                    egui::Button::new(RichText::new("Replay and stats on the website").color(p.accent))
                        .frame(false)
                } else {
                    hair_btn("Replay and stats on the website", p.accent)
                };
                let link = ui.add(site);
                if look::mac() {
                    // The outward arrow macOS puts on a link that leaves the app.
                    let r = link.rect;
                    let at = egui::Rect::from_min_size(
                        egui::pos2(r.right() + 2.0, r.center().y - 6.5),
                        egui::vec2(13.0, 13.0),
                    );
                    icons::paint(ui.painter(), at, Icon::External, p.accent);
                }
                if link
                    .on_hover_text("The website's map has the 24-hour replay, the bands and the hubs.")
                    .clicked()
                {
                    let _ = open::that(crate::config::PUBLIC_MAP);
                }
            },
        );
        chat
    }

    /// One station in the list. Click to find it on the map; the picked
    /// one offers a direct chat.
    fn station_row(
        &mut self,
        ui: &mut egui::Ui,
        s: &Station,
        me: Option<(f64, f64)>,
        now: i64,
    ) -> Option<String> {
        let p = pal();
        let picked = self.map.selected.as_deref() == Some(s.call.as_str());
        let w = ui.available_width();
        let row_h = if picked { 78.0 } else { 46.0 };
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, row_h), Sense::click());
        let r = look::look().control_radius().max(4.0);
        if picked {
            ui.painter().rect_filled(rect, r, p.select);
        } else if resp.hovered() {
            ui.painter().rect_filled(rect, r, p.control);
        }
        let dark = p.dark;
        let painter = ui.painter_at(rect);
        let top = rect.top() + 8.0;
        painter.circle_filled(
            egui::pos2(rect.left() + 12.0, top + 8.0),
            5.0,
            mode_color(&s.mode, dark),
        );
        let text_left = rect.left() + 26.0;
        painter.text(
            egui::pos2(text_left, top),
            egui::Align2::LEFT_TOP,
            &s.call,
            FontId::proportional(14.0),
            look::strong(),
        );
        let when = if s.last > 0 {
            ago(now - s.last)
        } else {
            String::new()
        };
        painter.text(
            egui::pos2(rect.right() - 8.0, top + 1.0),
            egui::Align2::RIGHT_TOP,
            when,
            FontId::proportional(11.0),
            p.dim,
        );
        let mut bits = Vec::new();
        if !s.grid.is_empty() {
            bits.push(s.grid.clone());
        }
        if let Some(home) = me {
            bits.push(format!("{} km", distance_km(home, (s.lat, s.lon))));
        }
        bits.push(mode_name(&s.mode).to_string());
        let how = match (s.by_radio, s.snr) {
            (true, Some(db)) => format!("radio {db:.0} dB"),
            (true, None) => "radio".to_string(),
            (false, _) => "network".to_string(),
        };
        let how = painter.layout_no_wrap(
            how,
            FontId::proportional(11.0),
            if s.by_radio { p.orange } else { p.accent },
        );
        let how_at = egui::pos2(rect.right() - 8.0 - how.size().x, top + 19.0);
        // The place line stops short of the "radio" or "network" word, so
        // the two never run together in a wide font (modem73's).
        let place = one_line(
            painter.ctx(),
            bits.join(" · "),
            FontId::proportional(11.5),
            p.dim,
            how_at.x - 8.0 - text_left,
        );
        painter.galley(egui::pos2(text_left, top + 19.0), place, p.dim);
        painter.galley(how_at, how, p.dim);
        if resp.clicked() {
            if picked {
                self.map.selected = None;
            } else {
                self.map.selected = Some(s.call.clone());
                self.map.center = Some((s.lat, s.lon));
            }
        }
        let mut chat = None;
        if picked {
            let b = Rect::from_min_size(egui::pos2(text_left, top + 38.0), egui::vec2(110.0, 26.0));
            if ui
                .put(b, hair_btn("Direct chat", p.accent))
                .on_hover_text(format!("Open a direct chat with {}", s.call))
                .clicked()
            {
                chat = Some(s.call.clone());
            }
        }
        chat
    }
}

/// A station's call beside its dot, on a small plate so it reads on any
/// part of the map.
fn call_tag(painter: &egui::Painter, at: Pos2, call: &str, dark: bool, picked: bool) {
    let (plate, ink) = if dark {
        (
            Color32::from_rgba_unmultiplied(0x0b, 0x0f, 0x17, 210),
            Color32::from_rgb(0xe8, 0xec, 0xf2),
        )
    } else {
        (
            Color32::from_rgba_unmultiplied(0xff, 0xff, 0xff, 225),
            Color32::from_rgb(0x1c, 0x1c, 0x1e),
        )
    };
    let font = FontId::proportional(if picked { 12.0 } else { 11.0 });
    let g = painter.layout_no_wrap(call.to_string(), font, ink);
    let min = egui::pos2(at.x, at.y - g.size().y / 2.0);
    painter.rect_filled(
        Rect::from_min_size(min, g.size()).expand2(egui::vec2(4.0, 1.5)),
        3.0,
        plate,
    );
    painter.galley(min, g, ink);
}

/// Text on one line, cut with "…" where it would pass `max_w`.
fn one_line(
    ctx: &egui::Context,
    text: String,
    font: FontId,
    color: Color32,
    max_w: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text, font, color);
    job.wrap = egui::text::TextWrapping {
        max_width: max_w.max(20.0),
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    ctx.fonts(|f| f.layout_job(job))
}

/// Where [`call_tag`] draws its plate.
fn call_tag_rect(painter: &egui::Painter, at: Pos2, call: &str, picked: bool) -> Rect {
    let font = FontId::proportional(if picked { 12.0 } else { 11.0 });
    let g = painter.layout_no_wrap(call.to_string(), font, Color32::WHITE);
    let min = egui::pos2(at.x, at.y - g.size().y / 2.0);
    Rect::from_min_size(min, g.size()).expand2(egui::vec2(4.0, 1.5))
}

/// The hover line for a station on the map.
fn station_line(s: &Station, me: Option<(f64, f64)>, now: i64) -> String {
    let mut bits = vec![mode_name(&s.mode).to_string()];
    if !s.grid.is_empty() {
        bits.push(s.grid.clone());
    }
    if let Some(home) = me {
        bits.push(format!("{} km", distance_km(home, (s.lat, s.lon))));
    }
    if s.by_radio {
        bits.push(match s.snr {
            Some(db) => format!("heard by this radio at {db:.0} dB"),
            None => "heard by this radio".into(),
        });
    } else {
        bits.push("on the network map".into());
    }
    if s.last > 0 {
        bits.push(ago(now - s.last));
    }
    bits.join(" · ")
}

/// Open the Map screen from the toolbar or modem73's M key.
impl GuiApp {
    pub(super) fn open_map(&mut self) {
        self.center = CenterView::Map;
        self.leave_setup();
    }
}

/// The macOS map's floating card: white (or dark grey) with a soft shadow.
fn mac_float(painter: &egui::Painter, r: Rect) {
    let p = pal();
    let fill = if p.dark {
        Color32::from_rgb(0x2c, 0x2c, 0x2e)
    } else {
        Color32::WHITE
    };
    let shadow = egui::epaint::Shadow {
        offset: egui::vec2(0.0, 2.0),
        blur: 10.0,
        spread: 0.0,
        color: Color32::from_black_alpha(if p.dark { 110 } else { 36 }),
    };
    let round = (r.width().min(r.height()) / 2.0).min(10.0);
    painter.add(shadow.as_shape(r, round));
    painter.rect(r, round, fill, hairline(super::mac::edge()));
}

/// The macOS map's key to the dot colours, as a pill at the bottom left.
fn mac_legend(painter: &egui::Painter, map: Rect, dark: bool) {
    let p = pal();
    let font = FontId::proportional(12.0);
    let items = ["radio", "radio-plus", "internet-radio", "internet"];
    let galleys: Vec<_> = items
        .iter()
        .map(|m| painter.layout_no_wrap(mode_name(m).to_string(), font.clone(), p.fg))
        .collect();
    let (dot, gap, pad) = (8.0, 14.0, 12.0);
    let w: f32 = galleys.iter().map(|g| dot + 6.0 + g.size().x).sum::<f32>()
        + gap * (items.len() - 1) as f32
        + pad * 2.0;
    let h = 28.0;
    let r = Rect::from_min_size(
        egui::pos2(map.left() + 14.0, map.bottom() - 14.0 - h),
        egui::vec2(w, h),
    );
    mac_float(painter, r);
    let mut x = r.left() + pad;
    for (m, g) in items.iter().zip(galleys) {
        painter.circle_filled(
            egui::pos2(x + dot / 2.0, r.center().y),
            dot / 2.0,
            mode_color(m, dark),
        );
        x += dot + 6.0;
        let gw = g.size().x;
        painter.galley(egui::pos2(x, r.center().y - g.size().y / 2.0), g, p.fg);
        x += gw + gap;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn world_maths_round_trips() {
        for z in [3u8, 8, 14] {
            let (lat, lon) = (51.23, -2.32);
            let back = (lat_of(world_y(lat, z), z), lon_of(world_x(lon, z), z));
            assert!((back.0 - lat).abs() < 1e-9 && (back.1 - lon).abs() < 1e-9);
        }
    }

    #[test]
    fn distance_is_in_whole_km() {
        // Frome to Bath, about 17 km.
        let d = distance_km((51.2308, -2.3207), (51.3811, -2.3590));
        assert!((16..=18).contains(&d), "{d}");
    }

    #[test]
    fn hub_nodes_need_a_place() {
        let body = serde_json::json!({"nodes": [
            {"callsign": "g4abc", "grid": "IO81", "lat": null, "lon": null, "mode": "radio", "last_seen": 10},
            {"callsign": "M0XYZ", "grid": null, "lat": 51.5, "lon": -0.1, "mode": "internet", "last_seen": 20},
            {"callsign": "NOWHERE", "grid": null, "lat": null, "lon": null},
        ]});
        let got = net_stations(&body);
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].call, "G4ABC");
        assert!(got[0].lat > 51.0 && got[0].lat < 52.0);
        assert_eq!(got[1].mode, "internet");
        assert!(!got[1].by_radio);
    }

    #[test]
    fn tiles_follow_the_test_address() {
        std::env::set_var(TILES_ENV, "http://127.0.0.1:1/{s}/{z}/{x}/{y}.png");
        assert_eq!(
            tile_url((true, 8, 127, 85)),
            "http://127.0.0.1:1/dark/8/127/85.png"
        );
        std::env::remove_var(TILES_ENV);
        assert!(tile_url((false, 8, 127, 85))
            .starts_with("https://basemaps.cartocdn.com/light_all/8/127/85@2x.png"));
    }

    #[test]
    fn heard_by_radio_lists_first() {
        let mut m = MapState::default();
        let st = |call: &str, by_radio: bool, last: i64| Station {
            call: call.into(),
            lat: 51.0,
            lon: -2.0,
            mode: "radio".into(),
            grid: "IO81".into(),
            last,
            snr: None,
            by_radio,
        };
        m.air.insert("G4AIR".into(), st("G4AIR", true, 1000));
        m.net.lock().unwrap().stations = vec![
            st("G4NET", false, 2000),
            st("G4AIR", false, 2000),
            st("M7ME", false, 2000),
        ];
        let calls: Vec<String> = m
            .stations("m7me", 1100)
            .into_iter()
            .map(|s| s.call)
            .collect();
        assert_eq!(calls, vec!["G4AIR", "G4NET"]);
    }
}
