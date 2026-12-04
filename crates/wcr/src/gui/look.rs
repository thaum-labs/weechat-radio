//! SPDX-License-Identifier: Apache-2.0
//! The desktop app's looks (2026-12 themes): each platform's own native
//! look in light and dark (macOS, elementary, Windows 11), and modem73.
//!
//! Every colour the shared screens draw with comes from [`pal`], so one
//! switch recolours the whole window. modem73 keeps the old dark palette
//! ([`CLASSIC`]) for the screens it shares, so it looks exactly as before.

use eframe::egui::{self, Color32};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

/// Which family of colours, corners and fonts the window uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Look {
    /// The old dark palette, kept only for the screens modem73 shares.
    Classic,
    MacOs,
    Elementary,
    Windows,
}

impl Look {
    fn index(self) -> u8 {
        match self {
            Self::Classic => 0,
            Self::MacOs => 1,
            Self::Elementary => 2,
            Self::Windows => 3,
        }
    }

    fn from_index(i: u8) -> Self {
        match i {
            1 => Self::MacOs,
            2 => Self::Elementary,
            3 => Self::Windows,
            _ => Self::Classic,
        }
    }

    /// `[ui] look`: `auto` (or anything unknown) is this computer's own look.
    pub(crate) fn parse(name: &str) -> Self {
        match name.trim().to_ascii_lowercase().as_str() {
            "macos" | "mac" => Self::MacOs,
            "elementary" | "linux" => Self::Elementary,
            "windows" | "windows11" => Self::Windows,
            _ => Self::native(),
        }
    }

    /// This computer's own look.
    pub(crate) fn native() -> Self {
        if cfg!(target_os = "macos") {
            Self::MacOs
        } else if cfg!(windows) {
            Self::Windows
        } else {
            Self::Elementary
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Classic => "Classic",
            Self::MacOs => "macOS",
            Self::Elementary => "elementary",
            Self::Windows => "Windows 11",
        }
    }

    /// Corner radius of buttons, boxes and fields.
    pub(crate) fn control_radius(self) -> f32 {
        match self {
            Self::Classic => 0.0,
            Self::MacOs => 6.0,
            Self::Elementary => 3.0,
            Self::Windows => 4.0,
        }
    }

    /// Corner radius of windows, cards and popups.
    pub(crate) fn window_radius(self) -> f32 {
        match self {
            Self::Classic => 0.0,
            Self::MacOs => 10.0,
            Self::Elementary => 6.0,
            Self::Windows => 8.0,
        }
    }
}

/// `[ui] appearance`: follow the computer, or always light or dark.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Appearance {
    System,
    Light,
    Dark,
}

impl Appearance {
    pub(crate) fn parse(name: &str) -> Self {
        match name.trim().to_ascii_lowercase().as_str() {
            "light" => Self::Light,
            "dark" => Self::Dark,
            _ => Self::System,
        }
    }

    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::System => "Same as this computer",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }

    pub(crate) fn preference(self) -> egui::ThemePreference {
        match self {
            Self::System => egui::ThemePreference::System,
            Self::Light => egui::ThemePreference::Light,
            Self::Dark => egui::ThemePreference::Dark,
        }
    }
}

/// One look's colours. The names are the old palette's, so a shared screen
/// reads the same in every look: `dim` is secondary text, `shell` the side
/// panel, `code` a text field, and so on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Palette {
    pub(crate) dark: bool,
    /// The main pane.
    pub(crate) bg: Color32,
    /// Title bar, toolbar and other deep fills.
    pub(crate) topbar: Color32,
    /// Side panel.
    pub(crate) shell: Color32,
    pub(crate) fg: Color32,
    /// Links, selection and the primary button.
    pub(crate) accent: Color32,
    /// Our own transmitter: on the air now, TX (status guide).
    pub(crate) orange: Color32,
    /// Passed on: at a gateway, with the hub or Resend.
    pub(crate) purple: Color32,
    /// Secondary text, and grey statuses (not sent yet).
    pub(crate) dim: Color32,
    /// Our own line still waiting for its receipt (#403).
    pub(crate) pending: Color32,
    /// Separators and field edges.
    pub(crate) line: Color32,
    /// Done: delivered, complete.
    pub(crate) green: Color32,
    /// Waiting to hear back.
    pub(crate) amber: Color32,
    /// Needs you: not delivered, failed.
    pub(crate) red: Color32,
    /// Another station's callsign where it needs to stand out (#365).
    pub(crate) call_cyan: Color32,
    /// Text field and code background.
    pub(crate) code: Color32,
    /// Selected row and accent tints.
    pub(crate) select: Color32,
    /// Fill of a plain button.
    pub(crate) control: Color32,
    /// Text on the accent (primary button, badge).
    pub(crate) on_accent: Color32,
}

const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

/// The old dark palette (weechatradio.com :root). modem73 shares screens
/// drawn with it, so these values must not change.
pub(crate) const CLASSIC: Palette = Palette {
    dark: true,
    bg: rgb(7, 7, 10),
    topbar: rgb(5, 5, 8),
    shell: rgb(21, 21, 30),
    fg: rgb(216, 208, 232),
    accent: rgb(125, 155, 255),
    orange: rgb(255, 122, 61),
    purple: rgb(196, 181, 253),
    dim: rgb(122, 115, 136),
    pending: rgb(0xe3, 0xcf, 0x96),
    line: rgb(33, 40, 64),
    green: rgb(57, 255, 20),
    amber: rgb(255, 196, 61),
    red: rgb(255, 77, 109),
    call_cyan: rgb(0, 208, 208),
    code: rgb(18, 18, 24),
    select: rgb(40, 52, 96),
    control: rgb(18, 18, 24),
    on_accent: rgb(7, 7, 10),
};

/// modem73's own colours (the `M_` constants in `modem73.rs`), for the
/// Email screen it draws flat on its wine-black ground (Tobias
/// 2026-12-04: keep it close to modem73's colour scheme).
pub(crate) const MODEM73: Palette = Palette {
    dark: true,
    bg: rgb(0x10, 0x00, 0x08),
    topbar: rgb(0x10, 0x00, 0x08),
    shell: rgb(0x10, 0x00, 0x08),
    fg: rgb(0xe8, 0xe0, 0xe4),
    accent: rgb(0x7d, 0x9b, 0xff),
    orange: rgb(0xff, 0x7a, 0x3d),
    purple: rgb(0xc8, 0xb4, 0xf0),
    dim: rgb(0x8a, 0x82, 0x86),
    pending: rgb(0xe3, 0xcf, 0x96),
    line: rgb(0x3a, 0x32, 0x36),
    green: rgb(0x18, 0xfc, 0x7c),
    amber: rgb(0xe6, 0xb8, 0x00),
    red: rgb(0xff, 0x4d, 0x4d),
    call_cyan: rgb(0x00, 0xd0, 0xd0),
    code: rgb(0x10, 0x00, 0x08),
    select: rgb(0x2a, 0x10, 0x30),
    control: rgb(0x0a, 0x00, 0x05),
    on_accent: rgb(0x10, 0x00, 0x08),
};

// Apple HIG (developer.apple.com/design/human-interface-guidelines/color,
// macOS 26): systemBlue for the accent and our own bubbles; AppKit's
// dynamic colours for the rest: labelColor (85% black / white),
// secondaryLabelColor (50% / 55%), separatorColor (10%),
// controlBackgroundColor and textBackgroundColor. Status words keep the
// HIG's accessible shades so they stay readable as text.
const MAC_LIGHT: Palette = Palette {
    dark: false,
    bg: rgb(255, 255, 255),
    topbar: rgb(246, 246, 246),
    shell: rgb(238, 238, 240),
    fg: rgb(38, 38, 38),
    accent: rgb(0x00, 0x88, 0xff),
    orange: rgb(0xc5, 0x53, 0x00),
    purple: rgb(0xb0, 0x2f, 0xc2),
    dim: rgb(128, 128, 128),
    pending: rgb(0xa1, 0x6a, 0x00),
    line: rgb(229, 229, 229),
    green: rgb(0x00, 0x89, 0x32),
    amber: rgb(0xa1, 0x6a, 0x00),
    red: rgb(0xe9, 0x15, 0x2d),
    call_cyan: rgb(0x00, 0x71, 0xa4),
    code: rgb(255, 255, 255),
    select: rgb(0xd4, 0xe8, 0xff),
    control: rgb(255, 255, 255),
    on_accent: rgb(255, 255, 255),
};

const MAC_DARK: Palette = Palette {
    dark: true,
    bg: rgb(0x1e, 0x1e, 0x1e),
    topbar: rgb(0x26, 0x26, 0x26),
    shell: rgb(0x2b, 0x2b, 0x2d),
    fg: rgb(0xdf, 0xdf, 0xdf),
    accent: rgb(0x00, 0x91, 0xff),
    orange: rgb(0xff, 0x92, 0x30),
    purple: rgb(0xdb, 0x34, 0xf2),
    dim: rgb(0x98, 0x98, 0x98),
    pending: rgb(0xf5, 0xd7, 0x7a),
    line: rgb(0x36, 0x36, 0x36),
    green: rgb(0x30, 0xd1, 0x58),
    amber: rgb(0xff, 0xd6, 0x00),
    red: rgb(0xff, 0x42, 0x45),
    call_cyan: rgb(0x5a, 0xc8, 0xf5),
    code: rgb(0x2a, 0x2a, 0x2a),
    select: rgb(0x0b, 0x3d, 0x6b),
    control: rgb(0x46, 0x46, 0x48),
    on_accent: rgb(255, 255, 255),
};

// elementary/stylesheet 8 (bg levels) and its palette (Blueberry accent).
const EOS_LIGHT: Palette = Palette {
    dark: false,
    bg: rgb(0xfa, 0xfa, 0xfa),
    topbar: rgb(0xdf, 0xdf, 0xdf),
    shell: rgb(0xf1, 0xf1, 0xf1),
    fg: rgb(0x33, 0x33, 0x33),
    accent: rgb(0x24, 0x6e, 0xd2),
    orange: rgb(0xcc, 0x3b, 0x02),
    purple: rgb(0x8c, 0x53, 0xcb),
    dim: rgb(0x85, 0x85, 0x85),
    pending: rgb(0xa8, 0x6a, 0x00),
    line: rgb(0xd6, 0xd6, 0xd6),
    green: rgb(0x2d, 0x7e, 0x02),
    amber: rgb(0xa8, 0x6a, 0x00),
    red: rgb(0xc6, 0x26, 0x2e),
    call_cyan: rgb(0x0e, 0x7c, 0x86),
    code: rgb(255, 255, 255),
    select: rgb(0xd5, 0xe8, 0xfd),
    control: rgb(0xf4, 0xf4, 0xf4),
    on_accent: rgb(255, 255, 255),
};

const EOS_DARK: Palette = Palette {
    dark: true,
    bg: rgb(0x33, 0x33, 0x33),
    topbar: rgb(0x2a, 0x2a, 0x2a),
    shell: rgb(0x30, 0x30, 0x30),
    fg: rgb(0xf2, 0xf2, 0xf2),
    accent: rgb(0x5f, 0xab, 0xf3),
    orange: rgb(0xf6, 0x7f, 0x34),
    purple: rgb(0xb9, 0x86, 0xec),
    dim: rgb(0xa0, 0xa0, 0xa0),
    pending: rgb(0xf5, 0xd7, 0x7a),
    line: rgb(0x24, 0x24, 0x24),
    green: rgb(0x68, 0xb7, 0x23),
    amber: rgb(0xf9, 0xc4, 0x40),
    red: rgb(0xf6, 0x70, 0x6a),
    call_cyan: rgb(0x43, 0xd6, 0xb5),
    code: rgb(0x40, 0x40, 0x40),
    select: rgb(0x2f, 0x52, 0x74),
    control: rgb(0x48, 0x48, 0x48),
    on_accent: rgb(255, 255, 255),
};

// WinUI 3 theme resources (Common_themeresources_any.xaml).
const WIN_LIGHT: Palette = Palette {
    dark: false,
    bg: rgb(0xf9, 0xf9, 0xf9),
    topbar: rgb(0xee, 0xf1, 0xf6),
    shell: rgb(0xf3, 0xf3, 0xf3),
    fg: rgb(0x1b, 0x1b, 0x1b),
    accent: rgb(0x00, 0x5f, 0xb8),
    orange: rgb(0xbc, 0x4b, 0x09),
    purple: rgb(0x87, 0x64, 0xb8),
    dim: rgb(0x61, 0x61, 0x61),
    pending: rgb(0x9d, 0x5d, 0x00),
    line: rgb(0xe5, 0xe5, 0xe5),
    green: rgb(0x0f, 0x7b, 0x0f),
    amber: rgb(0x9d, 0x5d, 0x00),
    red: rgb(0xc4, 0x2b, 0x1c),
    call_cyan: rgb(0x03, 0x83, 0x87),
    code: rgb(255, 255, 255),
    select: rgb(0xdc, 0xe9, 0xf6),
    control: rgb(0xfb, 0xfb, 0xfb),
    on_accent: rgb(255, 255, 255),
};

const WIN_DARK: Palette = Palette {
    dark: true,
    bg: rgb(0x27, 0x27, 0x27),
    topbar: rgb(0x20, 0x20, 0x20),
    shell: rgb(0x1c, 0x1c, 0x1c),
    fg: rgb(255, 255, 255),
    accent: rgb(0x60, 0xcd, 0xff),
    orange: rgb(0xf7, 0x89, 0x4a),
    purple: rgb(0xb4, 0xa0, 0xff),
    dim: rgb(0x9d, 0x9d, 0x9d),
    pending: rgb(0xf5, 0xe2, 0x7a),
    line: rgb(0x3a, 0x3a, 0x3a),
    green: rgb(0x6c, 0xcb, 0x5f),
    amber: rgb(0xfc, 0xe1, 0x00),
    red: rgb(0xff, 0x99, 0xa4),
    call_cyan: rgb(0x4c, 0xc2, 0xc4),
    code: rgb(0x2d, 0x2d, 0x2d),
    select: rgb(0x1f, 0x3f, 0x57),
    control: rgb(0x37, 0x37, 0x37),
    on_accent: rgb(0, 0, 0),
};

impl Look {
    pub(crate) fn palette(self, dark: bool) -> Palette {
        match (self, dark) {
            (Self::Classic, _) => CLASSIC,
            (Self::MacOs, false) => MAC_LIGHT,
            (Self::MacOs, true) => MAC_DARK,
            (Self::Elementary, false) => EOS_LIGHT,
            (Self::Elementary, true) => EOS_DARK,
            (Self::Windows, false) => WIN_LIGHT,
            (Self::Windows, true) => WIN_DARK,
        }
    }
}

static LOOK: AtomicU8 = AtomicU8::new(0);
static DARK: AtomicBool = AtomicBool::new(true);
/// Set while modem73 draws its Email screen, which takes [`MODEM73`].
static MODEM73_MAIL: AtomicBool = AtomicBool::new(false);

/// The look the window draws with now.
pub(crate) fn look() -> Look {
    Look::from_index(LOOK.load(Ordering::Relaxed))
}

/// The macOS look is on (the 2026-12 Mac polish draws some screens its
/// own way: toolbar in the title bar, grouped boxes, line icons).
pub(crate) fn mac() -> bool {
    look() == Look::MacOs
}

pub(crate) fn set_look(look: Look) {
    LOOK.store(look.index(), Ordering::Relaxed);
}

/// Called at the top of every frame with egui's light or dark choice.
pub(crate) fn set_dark(dark: bool) {
    DARK.store(dark, Ordering::Relaxed);
}

/// The colours to draw with this frame.
pub(crate) fn pal() -> Palette {
    if look() == Look::Classic && MODEM73_MAIL.load(Ordering::Relaxed) {
        return MODEM73;
    }
    look().palette(DARK.load(Ordering::Relaxed))
}

/// modem73's own colours on (around its Email screen) or off.
pub(crate) fn set_modem73_mail(on: bool) {
    MODEM73_MAIL.store(on, Ordering::Relaxed);
}

/// A setting's value or a reading: purple in modem73, plain text in the
/// native looks, where colour is kept for state.
pub(crate) fn value() -> Color32 {
    if look() == Look::Classic {
        pal().purple
    } else {
        pal().fg
    }
}

/// Text that stands out (a title, an unread mail): white in modem73, the
/// main text colour in the native looks, so it reads on light too.
pub(crate) fn strong() -> Color32 {
    if look() == Look::Classic {
        Color32::WHITE
    } else {
        pal().fg
    }
}

/// The highlighted row of a list such as the slash palette.
pub(crate) fn pick() -> Color32 {
    if look() == Look::Classic {
        pal().orange
    } else {
        pal().accent
    }
}

/// One status colour of the status guide: the same meaning in every look.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tone {
    /// Not sent yet.
    Grey,
    /// Our transmitter is keyed now.
    Orange,
    /// Sent, waiting to hear back.
    Amber,
    /// Passed on to a gateway, the hub or Resend.
    Purple,
    /// Done.
    Green,
    /// Needs you.
    Red,
}

impl Tone {
    pub(crate) fn color(self) -> Color32 {
        let p = pal();
        match self {
            Self::Grey => p.dim,
            Self::Orange => p.orange,
            Self::Amber => p.amber,
            Self::Purple => p.purple,
            Self::Green => p.green,
            Self::Red => p.red,
        }
    }
}

/// A mail status key's tone (status guide). Received mail has no chip.
pub(crate) fn mail_tone(key: &str) -> Tone {
    match key {
        "tx" => Tone::Orange,
        "keyed" | "delayed" => Tone::Amber,
        "gateway" | "sent" | "waiting" => Tone::Purple,
        "delivered" => Tone::Green,
        "bounced" | "spam" | "failed" => Tone::Red,
        _ => Tone::Grey,
    }
}

/// The words and tone under our own chat line, from its marks (status
/// guide). `via` is how its receipt came back (`rf`, `inet`, `lan`).
pub(crate) fn chat_status(ticks: &str, tries: u32, via: &str) -> Option<(String, Tone)> {
    use crate::store::Delivery;
    let d = crate::chat_line::ticks_delivery(ticks)?;
    let sent_times = if tries > 1 {
        format!("Sent {tries} times")
    } else {
        "Sent".to_string()
    };
    Some(match d {
        Delivery::Queued if ticks.contains("waiting on acks") => {
            ("Waiting for the last receipts".into(), Tone::Amber)
        }
        Delivery::Queued => ("Queued, waiting for a clear channel".into(), Tone::Grey),
        Delivery::Sent => (format!("{sent_times}, waiting for a receipt"), Tone::Amber),
        Delivery::Relayed => ("Relayed, still waiting for a receipt".into(), Tone::Amber),
        Delivery::Gateway => ("Passed to the hub by a gateway".into(), Tone::Purple),
        Delivery::Delivered => (delivered_by(via), Tone::Green),
        Delivery::All => ("Delivered to everyone".into(), Tone::Green),
        Delivery::Failed if tries > 1 => (format!("Not delivered after {tries} tries"), Tone::Red),
        Delivery::Failed => ("Not delivered".into(), Tone::Red),
    })
}

fn delivered_by(via: &str) -> String {
    match crate::store::normalize_via(Some(via)) {
        Some("rf") => "Delivered by radio".into(),
        Some("inet") => "Delivered by internet".into(),
        Some("lan") => "Delivered on the local network".into(),
        _ => "Delivered".into(),
    }
}

/// How a received line reached us, in words: quiet information, not a status.
pub(crate) fn heard_by(via: &str) -> &'static str {
    match crate::store::normalize_via(Some(via)) {
        Some("rf") => "By radio",
        Some("inet") => "By internet",
        Some("lan") => "On the local network",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classic_palette_is_the_old_one() {
        // modem73 shares screens drawn with these; they must not drift.
        assert_eq!(CLASSIC.bg, Color32::from_rgb(7, 7, 10));
        assert_eq!(CLASSIC.accent, Color32::from_rgb(125, 155, 255));
        assert_eq!(CLASSIC.orange, Color32::from_rgb(255, 122, 61));
        assert_eq!(CLASSIC.green, Color32::from_rgb(57, 255, 20));
        assert_eq!(CLASSIC.pending, Color32::from_rgb(0xe3, 0xcf, 0x96));
        assert_eq!(Look::Classic.palette(false), CLASSIC);
    }

    #[test]
    fn looks_parse_and_default_to_this_computer() {
        assert_eq!(Look::parse("macOS"), Look::MacOs);
        assert_eq!(Look::parse(" elementary "), Look::Elementary);
        assert_eq!(Look::parse("windows"), Look::Windows);
        assert_eq!(Look::parse("auto"), Look::native());
        assert_eq!(Look::parse(""), Look::native());
        assert_eq!(Appearance::parse("Dark"), Appearance::Dark);
        assert_eq!(Appearance::parse("whatever"), Appearance::System);
    }

    #[test]
    fn every_look_has_a_light_and_a_dark_palette() {
        for look in [Look::MacOs, Look::Elementary, Look::Windows] {
            assert!(!look.palette(false).dark);
            assert!(look.palette(true).dark);
            assert_ne!(look.palette(false).bg, look.palette(true).bg);
        }
    }

    #[test]
    fn chat_status_reads_like_the_guide() {
        let s = |t: &str, n: u32, v: &str| chat_status(t, n, v).unwrap();
        assert_eq!(s("[..]", 0, "").0, "Queued, waiting for a clear channel");
        assert_eq!(
            s("[tx]", 1, ""),
            ("Sent, waiting for a receipt".into(), Tone::Amber)
        );
        assert_eq!(s("[tx]", 2, "").0, "Sent 2 times, waiting for a receipt");
        assert_eq!(s("[rl]", 0, "").1, Tone::Amber);
        assert_eq!(s("[gw]", 0, "").1, Tone::Purple);
        assert_eq!(s("[ok]", 1, "rf").0, "Delivered by radio");
        assert_eq!(s("[ok]", 1, "inet").0, "Delivered by internet");
        assert_eq!(s("[all]", 1, "").0, "Delivered to everyone");
        assert_eq!(
            s("[no]", 3, ""),
            ("Not delivered after 3 tries".into(), Tone::Red)
        );
        assert!(chat_status("", 0, "").is_none());
    }

    #[test]
    fn mail_tones_follow_the_guide() {
        assert_eq!(mail_tone("queued"), Tone::Grey);
        assert_eq!(mail_tone("locating"), Tone::Grey);
        assert_eq!(mail_tone("tx"), Tone::Orange);
        assert_eq!(mail_tone("keyed"), Tone::Amber);
        assert_eq!(mail_tone("gateway"), Tone::Purple);
        assert_eq!(mail_tone("sent"), Tone::Purple);
        assert_eq!(mail_tone("delivered"), Tone::Green);
        assert_eq!(mail_tone("bounced"), Tone::Red);
        assert_eq!(mail_tone("no_record"), Tone::Grey);
    }
}
