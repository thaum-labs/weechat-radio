//! SPDX-License-Identifier: Apache-2.0
//! WeeChat-like terminal client talking to the local IRC server.

use crate::config::Config;
use crate::error::Result;
use crate::presets::{self, Preset};
use crate::status::StatusSnapshot;
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::terminal::{disable_raw_mode, enable_raw_mode};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::symbols::border;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, List, ListItem, Paragraph, Wrap};
use ratatui::Frame;
use std::collections::VecDeque;
use std::io::Write;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::sync::mpsc;

const ASCII_BORDERS: border::Set = border::Set {
    top_left: "+",
    top_right: "+",
    bottom_left: "+",
    bottom_right: "+",
    vertical_left: "|",
    vertical_right: "|",
    horizontal_top: "-",
    horizontal_bottom: "-",
};

const BOOT_LINES: &[&str] = &[
    "WEECHAT RADIO",
    "BOOT SEQUENCE",
    "> load theme ………… OK",
    "> irc bind ………… OK",
    "> status link …… OK",
    "READY.",
];

#[derive(Clone)]
struct ChatLine {
    from: String,
    text: String,
    ticks: String,
    via: String,
    tries: u32,
    when: String,
    emergency: bool,
    /// A long message received as pieces: one entry, updated in place (#365).
    parts: Option<crate::chat_parts::Parts>,
    /// A long message we send as pieces: how far each piece got.
    sending: Option<crate::chat_line::Sending>,
}

struct Buffer {
    name: String,
    lines: VecDeque<ChatLine>,
    nicks: Vec<String>,
}

struct App {
    buffers: Vec<Buffer>,
    current: usize,
    input: String,
    status: String,
    theme: Theme,
    theme_name: String,
    show_nicks: bool,
    show_activity: bool,
    mode_picker: bool,
    confirm_radio: bool,
    nick: String,
    unicode: bool,
    preset: Preset,
    heard: Vec<String>,
    banner: String,
    running: bool,
    snapshot: Option<StatusSnapshot>,
    boot_until: Instant,
}

#[derive(Clone, Copy)]
struct Theme {
    bg: Color,
    fg: Color,
    accent: Color,
    warn: Color,
    border: Color,
    title: Color,
    dim: Color,
}

impl Theme {
    fn tron() -> Self {
        Self {
            bg: Color::Rgb(7, 7, 10),
            fg: Color::Rgb(216, 208, 232),
            accent: Color::Rgb(125, 155, 255),
            warn: Color::Rgb(255, 122, 61),
            border: Color::Rgb(55, 68, 112),
            title: Color::Rgb(125, 155, 255),
            dim: Color::Rgb(122, 115, 136),
        }
    }
    fn hacker() -> Self {
        Self {
            bg: Color::Rgb(5, 8, 7),
            fg: Color::Rgb(57, 255, 20),
            accent: Color::Rgb(0, 229, 255),
            warn: Color::Rgb(255, 191, 0),
            border: Color::Rgb(26, 46, 28),
            title: Color::Rgb(0, 229, 255),
            dim: Color::Rgb(40, 80, 45),
        }
    }
    fn terminal() -> Self {
        Self {
            bg: Color::Reset,
            fg: Color::Reset,
            accent: Color::Cyan,
            warn: Color::Yellow,
            border: Color::DarkGray,
            title: Color::Cyan,
            dim: Color::DarkGray,
        }
    }
    fn from_name(name: &str) -> Self {
        match name {
            "terminal" => Self::terminal(),
            "hacker" => Self::hacker(),
            _ => Self::tron(),
        }
    }
}

impl App {
    fn new(nick: String, cfg: &Config) -> Self {
        let theme_name = cfg.ui.theme.clone();
        let boot_ms = if cfg.ui.boot && theme_name != "terminal" && theme_name != "hacker" {
            900
        } else {
            0
        };
        Self {
            buffers: vec![Buffer {
                name: "#bulletin".into(),
                lines: VecDeque::new(),
                nicks: vec![nick.clone()],
            }],
            current: 0,
            input: String::new(),
            status: "connecting…".into(),
            theme: Theme::from_name(&theme_name),
            theme_name,
            show_nicks: true,
            show_activity: cfg.ui.activity_panel,
            mode_picker: false,
            confirm_radio: false,
            nick,
            unicode: cfg.ui.unicode,
            preset: Preset::VhfFm,
            heard: Vec::new(),
            banner: String::new(),
            running: true,
            snapshot: None,
            boot_until: Instant::now() + Duration::from_millis(boot_ms),
        }
    }

    fn cur(&self) -> &Buffer {
        &self.buffers[self.current]
    }

    fn cur_mut(&mut self) -> &mut Buffer {
        &mut self.buffers[self.current]
    }

    fn open_channel(&mut self, name: &str) {
        let name = crate::slash::normalize_channel(name);
        if let Some(i) = self
            .buffers
            .iter()
            .position(|b| b.name.eq_ignore_ascii_case(&name))
        {
            self.current = i;
            return;
        }
        self.buffers.push(Buffer {
            name,
            lines: VecDeque::new(),
            nicks: vec![self.nick.clone()],
        });
        self.current = self.buffers.len() - 1;
    }

    fn close_channel(&mut self, name: &str) {
        let name = crate::slash::normalize_channel(name);
        if crate::slash::is_bulletin(&name) {
            return;
        }
        let was_current = self
            .buffers
            .get(self.current)
            .map(|b| b.name.eq_ignore_ascii_case(&name))
            .unwrap_or(false);
        self.buffers.retain(|b| !b.name.eq_ignore_ascii_case(&name));
        if self.buffers.is_empty() {
            self.buffers.push(Buffer {
                name: "#bulletin".into(),
                lines: VecDeque::new(),
                nicks: vec![self.nick.clone()],
            });
        }
        if was_current || self.current >= self.buffers.len() {
            self.current = self
                .buffers
                .iter()
                .position(|b| crate::slash::is_bulletin(&b.name))
                .unwrap_or(0);
        }
    }

    fn airtime(&self) -> String {
        let n = self.input.len();
        if self
            .snapshot
            .as_ref()
            .map(|s| s.mode == crate::modes::Mode::Internet)
            .unwrap_or(false)
        {
            return format!("{n} B");
        }
        let secs = presets::airtime_secs(self.preset, n, 0);
        format!("{n} B ~{secs:.1} s @ {}", self.preset.as_str())
    }

    fn booting(&self) -> bool {
        Instant::now() < self.boot_until
    }
}

pub async fn run(cfg: &Config) -> Result<()> {
    let _log_guard = tui_log_guard();
    let nick = if cfg.callsign.is_empty() {
        "guest".into()
    } else {
        cfg.callsign.clone()
    };
    let stream = match TcpStream::connect(&cfg.irc.bind).await {
        Ok(s) => s,
        Err(_) => {
            // Start a node in-process, then retry.
            let cfg_n = cfg.clone();
            let bind = cfg.irc.bind.clone();
            let node = tokio::spawn(async move { crate::node::run_node(cfg_n, false).await });
            tokio::time::sleep(Duration::from_millis(400)).await;
            match TcpStream::connect(&bind).await {
                Ok(s) => s,
                Err(e) => {
                    if let Ok(joined) = tokio::time::timeout(Duration::from_millis(200), node).await
                    {
                        if let Ok(Err(node_err)) = joined {
                            return Err(node_err);
                        }
                    }
                    return Err(crate::error::Error::Msg(format!(
                        "IRC port {bind} is not available ({e})"
                    )));
                }
            }
        }
    };
    stream.set_nodelay(true)?;
    let (read, mut write) = stream.into_split();
    write
        .write_all(format!("CAP LS\r\nNICK {nick}\r\nUSER {nick} 0 * :wcr tui\r\nCAP REQ :message-tags echo-message server-time msgid\r\nCAP END\r\nJOIN #bulletin\r\n").as_bytes())
        .await?;

    let (tx_in, mut rx_in) = mpsc::unbounded_channel::<String>();
    tokio::spawn(async move {
        let mut lines = BufReader::new(read).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if tx_in.send(line).is_err() {
                break;
            }
        }
    });

    let status_url = format!("http://{}/status", cfg.status.bind);
    let (tx_st, mut rx_st) = mpsc::unbounded_channel::<StatusSnapshot>();
    tokio::spawn(async move {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_millis(800))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        loop {
            if let Ok(res) = client.get(&status_url).send().await {
                if let Ok(snap) = res.json::<StatusSnapshot>().await {
                    if tx_st.send(snap).is_err() {
                        break;
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    });

    enable_raw_mode()?;
    let mut terminal = ratatui::init();
    let mut app = App::new(nick.clone(), cfg);
    app.preset = Preset::parse(&cfg.modem.preset).unwrap_or(Preset::VhfFm);
    let mut out = write;

    let res = loop {
        while let Ok(line) = rx_in.try_recv() {
            handle_irc(&mut app, &line);
        }
        while let Ok(snap) = rx_st.try_recv() {
            // The preset modem73 really runs (#365 rc4); the station's
            // "restarting modem…" / "now running" notices say when it moves.
            if !snap.preset_live().is_empty() {
                if let Some(p) = Preset::parse(snap.preset_live()) {
                    app.preset = p;
                }
            }
            if !snap.hub_banner.is_empty() {
                app.banner = if snap.hub_ok {
                    String::new()
                } else {
                    snap.hub_banner.clone()
                };
            } else if snap.hub_ok {
                app.banner.clear();
            }
            app.show_activity = snap.activity_panel;
            app.snapshot = Some(snap);
        }
        terminal.draw(|f| draw(f, &app))?;
        if event::poll(Duration::from_millis(80))? {
            if let Event::Key(k) = event::read()? {
                if k.kind != KeyEventKind::Press {
                    continue;
                }
                if app.booting() {
                    app.boot_until = Instant::now();
                    continue;
                }
                if app.mode_picker {
                    match k.code {
                        KeyCode::Esc => app.mode_picker = false,
                        KeyCode::Char('1') => send_mode(&mut out, &mut app, "internet").await?,
                        KeyCode::Char('2') => {
                            send_mode(&mut out, &mut app, "internet-radio").await?
                        }
                        KeyCode::Char('3') => {
                            app.confirm_radio = true;
                            app.mode_picker = false;
                        }
                        KeyCode::Char('4') => send_mode(&mut out, &mut app, "radio-plus").await?,
                        _ => {}
                    }
                    continue;
                }
                if app.confirm_radio {
                    match k.code {
                        KeyCode::Char('y') | KeyCode::Char('Y') => {
                            send_mode(&mut out, &mut app, "radio confirm").await?;
                            app.confirm_radio = false;
                        }
                        _ => app.confirm_radio = false,
                    }
                    continue;
                }
                match k.code {
                    KeyCode::F(2) => app.mode_picker = true,
                    KeyCode::Esc | KeyCode::Char('c')
                        if k.modifiers.contains(KeyModifiers::CONTROL) =>
                    {
                        app.running = false;
                    }
                    KeyCode::Char('u') | KeyCode::Char('U')
                        if k.modifiers.contains(KeyModifiers::CONTROL) =>
                    {
                        app.input.clear();
                    }
                    KeyCode::Enter => {
                        let line = std::mem::take(&mut app.input);
                        if !line.is_empty() {
                            if line.contains("/radio") && !line.trim_start().starts_with('/') {
                                app.cur_mut().lines.push_back(ChatLine {
                                    from: "*".into(),
                                    text:
                                        "Put /radio at the start of the line (Ctrl-U clears input)"
                                            .into(),
                                    ticks: String::new(),
                                    via: String::new(),
                                    tries: 0,
                                    when: crate::store::chat_stamp(None),
                                    emergency: false,
                                    parts: None,
                                    sending: None,
                                });
                                continue;
                            }
                            if let Some(cmd) = line.strip_prefix('/') {
                                let cmd = cmd.trim();
                                if cmd.eq_ignore_ascii_case("clear")
                                    || cmd.to_ascii_lowercase().starts_with("clear ")
                                {
                                    let target = cmd
                                        .split_once(char::is_whitespace)
                                        .map(|(_, t)| t.trim().to_string())
                                        .filter(|t| !t.is_empty())
                                        .unwrap_or_else(|| app.cur().name.clone());
                                    app.cur_mut().lines.clear();
                                    out.write_all(format!("RADIO clear {target}\r\n").as_bytes())
                                        .await?;
                                } else if cmd.eq_ignore_ascii_case("part")
                                    || cmd.eq_ignore_ascii_case("leave")
                                    || cmd.to_ascii_lowercase().starts_with("part ")
                                    || cmd.to_ascii_lowercase().starts_with("leave ")
                                {
                                    let target = cmd
                                        .split_once(char::is_whitespace)
                                        .map(|(_, t)| t.trim().to_string())
                                        .filter(|t| !t.is_empty())
                                        .unwrap_or_else(|| app.cur().name.clone());
                                    if crate::slash::is_bulletin(&target) {
                                        app.cur_mut().lines.push_back(ChatLine {
                                            from: "*".into(),
                                            text: "#bulletin is public, so you cannot leave it"
                                                .into(),
                                            ticks: String::new(),
                                            via: String::new(),
                                            tries: 0,
                                            when: crate::store::chat_stamp(None),
                                            emergency: false,
                                            parts: None,
                                            sending: None,
                                        });
                                    } else {
                                        out.write_all(format!("PART {target}\r\n").as_bytes())
                                            .await?;
                                        app.close_channel(&target);
                                    }
                                } else if cmd.eq_ignore_ascii_case("help") {
                                    out.write_all(b"RADIO help\r\n").await?;
                                    app.cur_mut().lines.push_back(ChatLine {
                                        from: "*".into(),
                                        text: "Requested RADIO help (see lines above)".into(),
                                        ticks: String::new(),
                                        via: String::new(),
                                        tries: 0,
                                        when: crate::store::chat_stamp(None),
                                        emergency: false,
                                        parts: None,
                                        sending: None,
                                    });
                                } else if cmd.eq_ignore_ascii_case("radio")
                                    || cmd.to_ascii_lowercase().starts_with("radio ")
                                {
                                    let rest =
                                        cmd.strip_prefix("radio").unwrap_or(cmd).trim_start();
                                    out.write_all(format!("RADIO {rest}\r\n").as_bytes())
                                        .await?;
                                } else {
                                    out.write_all(format!("{cmd}\r\n").as_bytes()).await?;
                                }
                            } else {
                                let target = app.cur().name.clone();
                                let nick = app.nick.clone();
                                let ticks = if app.unicode {
                                    "·"
                                } else {
                                    crate::store::Delivery::Queued.ticks_bracket()
                                };
                                out.write_all(format!("PRIVMSG {target} :{line}\r\n").as_bytes())
                                    .await?;
                                app.cur_mut().lines.push_back(ChatLine {
                                    from: nick,
                                    text: line,
                                    ticks: ticks.into(),
                                    via: String::new(),
                                    tries: 0,
                                    when: crate::store::chat_stamp(None),
                                    emergency: false,
                                    parts: None,
                                    sending: None,
                                });
                            }
                        }
                    }
                    KeyCode::Backspace => {
                        app.input.pop();
                    }
                    KeyCode::Tab => {
                        if let Some(prefix) = app.input.split_whitespace().last() {
                            let from_heard = tagged_heard(&app, Some(&app.cur().name));
                            let hit = from_heard
                                .iter()
                                .map(|(c, _)| c.as_str())
                                .chain(app.cur().nicks.iter().map(|s| s.as_str()))
                                .find(|n| n.starts_with(prefix));
                            if let Some(n) = hit {
                                let p = prefix.to_string();
                                app.input = app.input.replacen(&p, n, 1);
                            }
                        }
                    }
                    KeyCode::Char(d)
                        if k.modifiers.contains(KeyModifiers::ALT) && d.is_ascii_digit() =>
                    {
                        if let Some(i) = d.to_digit(10) {
                            let i = i as usize;
                            if i >= 1 && i <= app.buffers.len() {
                                app.current = i - 1;
                            }
                        }
                    }
                    KeyCode::Char(c) => app.input.push(c),
                    _ => {}
                }
            }
        }
        if !app.running {
            break Ok(());
        }
    };

    disable_raw_mode()?;
    ratatui::restore();
    let _ = std::io::stdout().flush();
    res
}

async fn send_mode(
    out: &mut tokio::net::tcp::OwnedWriteHalf,
    app: &mut App,
    mode: &str,
) -> Result<()> {
    out.write_all(format!("RADIO mode {mode}\r\n").as_bytes())
        .await?;
    app.mode_picker = false;
    Ok(())
}

fn irc_tries(line: &str) -> u32 {
    line.split("radio/tries=")
        .nth(1)
        .and_then(|rest| rest.split([';', ' ']).next())
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}

fn irc_time(line: &str) -> String {
    let raw = line
        .split("server-time=")
        .nth(1)
        .and_then(|rest| rest.split([';', ' ']).next());
    crate::store::chat_stamp(raw)
}

/// Parse `:nick PRIVMSG target [:]text` (IRC trailing param optional).
fn parse_privmsg_payload(payload: &str) -> Option<(String, String, String)> {
    let rest = payload.strip_prefix(':')?;
    let (nick_part, cmd) = rest.split_once(' ')?;
    let nick = nick_part.split('!').next()?.to_string();
    let cmd = cmd.trim_start();
    let body = cmd
        .strip_prefix("PRIVMSG ")
        .or_else(|| cmd.strip_prefix("privmsg "))?;
    let (target, text) = if let Some((t, msg)) = body.split_once(" :") {
        (t.trim().to_string(), msg.to_string())
    } else {
        let mut parts = body.split_whitespace();
        let target = parts.next()?.to_string();
        let text = parts.collect::<Vec<_>>().join(" ");
        (target, text)
    };
    Some((nick, target, text))
}

fn parse_tui_part(line: &str) -> Option<(String, String)> {
    let rest = if let Some(tagged) = line.strip_prefix('@') {
        tagged.find(" :").map(|i| &tagged[i + 1..]).unwrap_or(line)
    } else {
        line
    };
    let rest = rest.strip_prefix(':')?;
    let (prefix, cmd) = rest.split_once(' ')?;
    let rest = cmd.strip_prefix("PART ")?;
    let ch = crate::slash::normalize_channel(rest.split_whitespace().next()?);
    if ch.len() < 3 {
        return None;
    }
    let nick = prefix.split('!').next().unwrap_or(prefix).to_string();
    Some((nick, ch))
}

/// Paint a delivery mark on the newest line this station sent.
///
/// TAGMSG does not name a channel. Matching the last line of the current
/// buffer put `[ok]` on someone else's bulletin reply instead of ours.
fn apply_own_delivery(app: &mut App, state: &str, tries: u32) {
    if state.starts_with("retry") {
        apply_own_retry(app, tries);
        return;
    }
    let Some(mark) = tui_delivery_mark(state, app.unicode) else {
        return;
    };
    let nick = app.nick.clone();
    for buf in app.buffers.iter_mut().rev() {
        for line in buf.lines.iter_mut().rev() {
            if !line.from.eq_ignore_ascii_case(&nick) {
                continue;
            }
            if state == "relayed"
                && !line.ticks.contains("[rl]")
                && !line.ticks.contains("[no]")
                && (line.ticks.contains("[ok]")
                    || line.ticks.contains("[all]")
                    || line.ticks.contains("VV"))
            {
                line.ticks = format!("[rl] {}", line.ticks);
                return;
            }
            if state == "failed" && !line.ticks.contains("[all]") && line.ticks != "VVV" {
                line.ticks = "[no]".into();
                return;
            }
            if state == "waiting" && !line.ticks.contains("[all]") && line.ticks != "VVV" {
                line.ticks = "waiting on acks".into();
                return;
            }
            if !tui_mark_advances(&line.ticks, &mark) {
                return;
            }
            let had_rl = line.ticks.contains("[rl]");
            line.ticks = if had_rl && mark != "[rl]" && mark != "vv" {
                format!("[rl] {mark}")
            } else {
                mark
            };
            if tries > 0 {
                line.tries = tries;
            }
            return;
        }
    }
}

/// A retry is another copy of a line already marked sent or relayed.
/// Mapping it to the queued mark made `[tx]` refuse the update, so `[xN]` stuck.
fn apply_own_retry(app: &mut App, tries: u32) {
    let nick = app.nick.clone();
    let sent = if app.unicode {
        crate::store::Delivery::Sent.ticks(true)
    } else {
        crate::store::Delivery::Sent.ticks_bracket()
    };
    for buf in app.buffers.iter_mut().rev() {
        for line in buf.lines.iter_mut().rev() {
            if !line.from.eq_ignore_ascii_case(&nick) {
                continue;
            }
            if matches!(
                line.ticks.as_str(),
                "[ok]" | "VV" | "[all]" | "VVV" | "[no]"
            ) {
                return;
            }
            if tries > 0 {
                line.tries = tries;
            }
            if line.ticks.is_empty() || matches!(line.ticks.as_str(), "·" | "-" | "[..]") {
                line.ticks = sent.to_string();
            }
            return;
        }
    }
}

fn tui_delivery_mark(state: &str, unicode: bool) -> Option<String> {
    let text = match state {
        "failed" => "[no]",
        "queued" | "sent" | "relayed" | "gateway" | "delivered" | "all" => {
            let d = crate::store::Delivery::parse(state);
            if unicode {
                d.ticks(true)
            } else {
                d.ticks_bracket()
            }
        }
        s if s.starts_with("retry") => {
            if unicode {
                "·"
            } else {
                crate::store::Delivery::Queued.ticks_bracket()
            }
        }
        _ => return None,
    };
    Some(text.to_string())
}

fn tui_mark_rank(ticks: &str) -> u8 {
    match ticks {
        "[ok]" | "VV" | "[all]" | "VVV" => 5,
        "[no]" => 4,
        "[gw]" => 3,
        "[rl]" | "vv" => 2,
        "[tx]" | "v" => 1,
        _ => 0,
    }
}

/// `[ok]` and `[all]` stay put. A later retry must not walk the mark backwards.
fn tui_mark_advances(current: &str, next: &str) -> bool {
    if matches!(current, "[all]" | "VVV") || current.contains("[all]") {
        return matches!(next, "[all]" | "VVV") || next.contains("[all]");
    }
    if matches!(current, "[ok]" | "VV") || current.contains("[ok]") {
        return matches!(next, "[ok]" | "VV" | "[all]" | "VVV" | "[no]")
            || next.contains("[ok]")
            || next.contains("[all]");
    }
    if current == "[no]" {
        return matches!(next, "[ok]" | "VV" | "[all]" | "VVV" | "[no]");
    }
    tui_mark_rank(next) >= tui_mark_rank(current)
}

fn irc_via(line: &str) -> String {
    line.split("radio/via=")
        .nth(1)
        .and_then(|rest| rest.split([';', ' ']).next())
        .and_then(|v| crate::store::normalize_via(Some(v)))
        .unwrap_or("")
        .to_string()
}

fn irc_payload(line: &str) -> &str {
    if let Some(tagged) = line.strip_prefix('@') {
        tagged.find(" :").map(|i| &tagged[i + 1..]).unwrap_or(line)
    } else {
        line
    }
}

fn tui_log_guard() -> tracing::subscriber::DefaultGuard {
    use tracing_subscriber::filter::LevelFilter;
    use tracing_subscriber::util::SubscriberInitExt;
    tracing_subscriber::fmt()
        .with_writer(std::io::sink)
        .with_ansi(false)
        .with_max_level(LevelFilter::ERROR)
        .set_default()
}

fn handle_irc(app: &mut App, line: &str) {
    if line.starts_with("PING") {
        return;
    }
    let payload = irc_payload(line);
    if !payload.contains("PRIVMSG") && !payload.contains("TAGMSG") {
        app.status = payload.chars().take(18).collect();
    }
    if let Some((from, ch)) = crate::slash::parse_irc_invite(line) {
        app.open_channel(&ch);
        app.cur_mut().lines.push_back(ChatLine {
            from: from.clone(),
            text: format!("invited you to {ch}"),
            ticks: String::new(),
            via: String::new(),
            tries: 0,
            when: crate::store::chat_stamp(None),
            emergency: false,
            parts: None,
            sending: None,
        });
        notify("WeeChat Radio", &format!("{from} invited you to {ch}"));
        return;
    }
    if let Some((nick, ch)) =
        crate::slash::parse_peer_left_notice(line.split(" :").nth(1).unwrap_or(""))
    {
        if line.contains(" NOTICE ") {
            if nick.eq_ignore_ascii_case(&app.nick) {
                app.close_channel(&ch);
            } else if let Some(buf) = app
                .buffers
                .iter_mut()
                .find(|b| b.name.eq_ignore_ascii_case(&ch))
            {
                buf.lines.push_back(ChatLine {
                    from: nick,
                    text: format!("left {ch}"),
                    ticks: String::new(),
                    via: String::new(),
                    tries: 0,
                    when: crate::store::chat_stamp(None),
                    emergency: false,
                    parts: None,
                    sending: None,
                });
            }
            return;
        }
    }
    if let Some((nick, ch)) = parse_tui_part(line) {
        if nick.eq_ignore_ascii_case(&app.nick) {
            app.close_channel(&ch);
        } else if let Some(buf) = app
            .buffers
            .iter_mut()
            .find(|b| b.name.eq_ignore_ascii_case(&ch))
        {
            buf.lines.push_back(ChatLine {
                from: nick,
                text: format!("left {ch}"),
                ticks: String::new(),
                via: String::new(),
                tries: 0,
                when: crate::store::chat_stamp(None),
                emergency: false,
                parts: None,
                sending: None,
            });
        }
        return;
    }
    if payload.contains("PRIVMSG") {
        if let Some((from, to, text)) = parse_privmsg_payload(payload) {
            let emergency = text.starts_with("!!");
            if !app.heard.contains(&from) && from != app.nick {
                app.heard.push(from.clone());
            }
            let ch = crate::slash::normalize_channel(&to);
            // A piece of a long message joins its message's one entry
            // (#365); other lines never land inside it.
            let (piece, body) = match crate::chat_parts::read(&text) {
                crate::chat_parts::Body::Piece { i, n, text } => (Some((i, n)), text.to_string()),
                crate::chat_parts::Body::Whole(t) => (None, t.to_string()),
            };
            let text = body;
            let now = crate::chat_parts::unix_now();
            let mut parts = None;
            if let Some((i, n)) = piece {
                let lines = match app
                    .buffers
                    .iter_mut()
                    .find(|b| b.name.eq_ignore_ascii_case(&ch))
                {
                    Some(b) => &mut b.lines,
                    None => &mut app.cur_mut().lines,
                };
                let found = crate::chat_parts::find_group(
                    lines
                        .iter()
                        .enumerate()
                        .map(|(k, l)| (k, l.from.as_str(), l.parts.as_ref())),
                    &from,
                    i,
                    n,
                );
                if let Some(k) = found {
                    let entry = &mut lines[k];
                    if let Some(p) = entry.parts.as_mut() {
                        p.add(i, n, &text, now);
                        entry.text = p.text();
                    }
                    return;
                }
                let mut p = crate::chat_parts::Parts::new(n, now);
                p.add(i, n, &text, now);
                parts = Some(p);
            }
            let row = ChatLine {
                from: from.clone(),
                text: parts
                    .as_ref()
                    .map(|p| p.text())
                    .unwrap_or_else(|| text.clone()),
                ticks: String::new(),
                via: irc_via(line),
                tries: irc_tries(line),
                when: irc_time(line),
                emergency,
                parts,
                sending: None,
            };
            if let Some(buf) = app
                .buffers
                .iter_mut()
                .find(|b| b.name.eq_ignore_ascii_case(&ch))
            {
                buf.lines.push_back(row);
                if buf.lines.len() > 500 {
                    buf.lines.pop_front();
                }
            } else {
                app.cur_mut().lines.push_back(row);
            }
            if should_notify(&app, &from, &text, &to) {
                // Cut on a character, never inside an emoji (#365).
                let preview = if text.chars().count() > 120 {
                    format!("{}…", text.chars().take(120).collect::<String>())
                } else {
                    text.clone()
                };
                notify(&format!("WeeChat Radio: {from}"), &preview);
            }
        }
    }
    if line.contains("radio/delivery=") {
        if let Some(rest) = line.split("radio/delivery=").nth(1) {
            let state = rest.split([';', ' ']).next().unwrap_or("");
            let tries = irc_tries(line);
            apply_own_delivery(app, state, tries);
        }
        if let Some(p) = crate::chat_line::delivery_parts(line) {
            let nick = app.nick.clone();
            if let Some(l) = app
                .buffers
                .iter_mut()
                .rev()
                .flat_map(|b| b.lines.iter_mut().rev())
                .find(|l| l.from.eq_ignore_ascii_case(&nick))
            {
                l.sending = Some(p);
            }
        }
    }
    if line.contains("Internet down") {
        app.banner = "Internet down, radio only".into();
    }
}

const TUI_AMBER: Color = Color::Rgb(255, 196, 61);

/// The progress of a long message (#365), and its colour; shown after
/// the line's marks since rc4.
fn tui_group_footer(l: &ChatLine, now: u64) -> Option<(String, Color)> {
    use crate::chat_parts::Status;
    if let Some(p) = &l.parts {
        let c = match p.status(now) {
            Status::Arriving => TUI_AMBER,
            Status::Complete => Color::Green,
            Status::Incomplete => Color::Red,
        };
        return Some((p.footer(now), c));
    }
    // One block per piece (#403): ■ on the air or answered, □ not yet; the
    // words say how many have their own receipt.
    let s = l.sending.as_ref()?;
    let (_, footer, tone) = crate::chat_line::sending_footer(s, &l.ticks);
    let blocks: String = crate::chat_line::sending_blocks(s, &l.ticks)
        .iter()
        .map(|b| match b {
            crate::chat_line::PartBlock::Queued => '□',
            _ => '■',
        })
        .collect();
    let c = match tone {
        crate::chat_line::FooterTone::InProgress => TUI_AMBER,
        crate::chat_line::FooterTone::Done => Color::Green,
        crate::chat_line::FooterTone::Missing => Color::Red,
    };
    Some((format!("{blocks}  {footer}"), c))
}

fn panel<'a>(title: &'a str, meta: &'a str, app: &App) -> Block<'a> {
    let t = app.theme;
    let mut b = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(t.border))
        .title(Span::styled(
            title,
            Style::default().fg(t.title).add_modifier(Modifier::BOLD),
        ))
        .title(Line::from(Span::styled(meta, Style::default().fg(t.dim))).right_aligned())
        .style(Style::default().bg(t.bg).fg(t.fg));
    if !app.unicode {
        b = b.border_set(ASCII_BORDERS);
    }
    b
}

fn kv_lines(app: &App, rows: &[(&str, String)]) -> Vec<Line<'static>> {
    let t = app.theme;
    rows.iter()
        .map(|(k, v)| {
            Line::from(vec![
                Span::styled(format!("{k:<8} "), Style::default().fg(t.dim)),
                Span::styled(v.clone(), Style::default().fg(t.fg)),
            ])
        })
        .collect()
}

fn tui_audio_meter(db: f32, live: bool) -> String {
    const W: usize = 10;
    if !live || crate::presets::audio_level_idle(db) {
        return format!("[{}] —", "-".repeat(W));
    }
    let n = (crate::presets::audio_level_frac(db) * W as f32).round() as usize;
    let n = n.min(W);
    format!("[{}{}] {:.0}", "=".repeat(n), "-".repeat(W - n), db)
}

fn draw(f: &mut Frame, app: &App) {
    let t = app.theme;
    f.render_widget(
        Block::default().style(Style::default().bg(t.bg).fg(t.fg)),
        f.area(),
    );
    if app.booting() {
        draw_boot(f, app);
        return;
    }

    let banner_h = if app.banner.is_empty() { 0 } else { 1 };
    let chunks = Layout::vertical([
        Constraint::Length(banner_h),
        Constraint::Length(1),
        Constraint::Min(3),
        Constraint::Length(3),
    ])
    .split(f.area());

    if !app.banner.is_empty() {
        f.render_widget(
            Paragraph::new(app.banner.as_str()).style(Style::default().bg(t.warn).fg(Color::Black)),
            chunks[0],
        );
    }

    let snap = app.snapshot.as_ref();
    let mode = snap
        .map(|s| s.mode.as_str().to_ascii_uppercase())
        .unwrap_or_else(|| "MODE".into());
    let hub = match snap {
        Some(s) if s.hub_ok => "HUB UP",
        Some(_) => "HUB DOWN",
        None => "HUB …",
    };
    let clock = chrono::Utc::now().format("%H:%M:%S").to_string();
    let ident = snap
        .map(|s| {
            format!(
                "{} {}",
                if s.callsign.is_empty() {
                    app.nick.as_str()
                } else {
                    s.callsign.as_str()
                },
                s.grid
            )
        })
        .unwrap_or_else(|| app.nick.clone());
    let clk = snap
        .map(|s| s.clock_warn)
        .unwrap_or(false)
        .then_some(" │  ⚠ CLOCK")
        .unwrap_or_default();
    let top = format!(" {clock} UTC  │  {ident}  │  {mode}  │  {hub}{clk} ");
    f.render_widget(
        Paragraph::new(top).style(Style::default().fg(t.accent).bg(t.bg)),
        chunks[1],
    );

    let right_w = if app.show_nicks { 22 } else { 0 };
    let body = Layout::horizontal([
        Constraint::Length(24),
        Constraint::Min(20),
        Constraint::Length(right_w),
    ])
    .split(chunks[2]);

    let left = Layout::vertical([
        Constraint::Length(8),
        Constraint::Length(15),
        Constraint::Min(4),
    ])
    .split(body[0]);

    let items: Vec<ListItem> = app
        .buffers
        .iter()
        .enumerate()
        .map(|(i, b)| {
            let style = if i == app.current {
                Style::default().add_modifier(Modifier::BOLD).fg(t.accent)
            } else {
                Style::default().fg(t.fg)
            };
            ListItem::new(b.name.clone()).style(style)
        })
        .collect();
    f.render_widget(
        List::new(items).block(panel("BUFFERS", &format!("{}", app.buffers.len()), app)),
        left[0],
    );

    let ptt = snap
        .map(|s| {
            if s.ptt_on {
                "TX".into()
            } else if s.deferred {
                "wait".into()
            } else {
                s.channel.clone()
            }
        })
        .unwrap_or_else(|| "idle".into());
    let station_rows = [
        ("ver", crate::update::current_version().to_string()),
        ("preset", app.preset.as_str().into()),
        ("ptt", ptt),
        (
            "snr",
            snap.map(|s| format!("{:.0}", s.snr))
                .unwrap_or_else(|| "—".into()),
        ),
        (
            "tx",
            snap.map(|s| {
                if s.tx_rung.is_empty() {
                    "—".into()
                } else {
                    s.tx_rung.clone()
                }
            })
            .unwrap_or_else(|| "—".into()),
        ),
        (
            "retry",
            snap.map(|s| format!("{}", s.retries))
                .unwrap_or_else(|| "—".into()),
        ),
        (
            "occ",
            snap.map(|s| format!("{}%", s.occupancy_pct))
                .unwrap_or_else(|| "—".into()),
        ),
        (
            "in",
            snap.map(|s| {
                tui_audio_meter(
                    s.audio_in_db,
                    crate::presets::audio_meter_live(&s.audio_label),
                )
            })
            .unwrap_or_else(|| "[----------] —".into()),
        ),
        (
            "out",
            snap.map(|s| {
                tui_audio_meter(
                    s.audio_out_db,
                    crate::presets::audio_meter_live(&s.audio_label),
                )
            })
            .unwrap_or_else(|| "[----------] —".into()),
        ),
        (
            "queue",
            snap.map(|s| match s.send_warning() {
                // QA #402: modem down, a station not answering, a long queue.
                Some(w) => format!("{} air {} · {w}", s.queue_out, s.queue_air),
                None => format!("{} air {}", s.queue_out, s.queue_air),
            })
            .unwrap_or_else(|| "—".into()),
        ),
        (
            "beacon",
            snap.map(|s| s.beacon_lane(crate::status::unix_now_f64()).label)
                .unwrap_or_else(|| "—".into()),
        ),
        (
            "hold",
            snap.map(|s| s.hold_lane(crate::status::unix_now_f64()).label)
                .unwrap_or_else(|| "—".into()),
        ),
        (
            "tower",
            snap.map(|s| {
                if !s.mode.is_gateway() {
                    "—".into()
                } else if s.tower {
                    "on".into()
                } else {
                    "off".into()
                }
            })
            .unwrap_or_else(|| "—".into()),
        ),
    ];
    f.render_widget(
        Paragraph::new(kv_lines(app, &station_rows)).block(panel("STATION", &app.nick, app)),
        left[1],
    );

    let heard_rows = tagged_heard(app, None);
    let heard: Vec<ListItem> = if heard_rows.is_empty() {
        vec![ListItem::new("—")]
    } else {
        heard_rows
            .iter()
            .map(|(_, d)| ListItem::new(d.clone()))
            .collect()
    };
    f.render_widget(
        List::new(heard).block(panel("HEARD", &format!("{}", heard_rows.len()), app)),
        left[2],
    );

    let now = crate::chat_parts::unix_now();
    let mut chat: Vec<Line> = Vec::new();
    for l in app.cur().lines.iter() {
        let style = if l.emergency {
            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(t.fg)
        };
        let via = crate::store::via_bracket(&l.via);
        let tries = crate::store::tries_bracket(l.tries);
        let mine = l.from.eq_ignore_ascii_case(&app.nick);
        // #365 colours: grey time, cyan callsigns, amber while a long
        // message is coming or going out, green when done, red when a piece
        // is missing.
        let footer = tui_group_footer(l, now);
        let mark = match (&l.parts, footer.as_ref().map(|f| f.1)) {
            (Some(_), Some(c)) if c == TUI_AMBER => {
                Some(Span::styled("⋯ ", Style::default().fg(c)))
            }
            (Some(_), Some(c)) if c == Color::Red => {
                Some(Span::styled("⚠ ", Style::default().fg(c)))
            }
            _ => None,
        };
        let mut spans = vec![
            Span::styled(
                if l.when.is_empty() {
                    String::new()
                } else {
                    format!("{} ", l.when)
                },
                Style::default().fg(t.dim),
            ),
            Span::styled(
                format!("{:<8} ", l.from),
                Style::default().fg(if mine { t.accent } else { Color::Cyan }),
            ),
        ];
        spans.extend(mark);
        spans.extend([
            Span::styled(l.text.clone(), style),
            Span::raw(" "),
            Span::styled(
                via.to_string(),
                Style::default().fg(if l.via == "rf" {
                    Color::Rgb(255, 122, 61)
                } else {
                    t.accent
                }),
            ),
            Span::raw(if via.is_empty() { "" } else { " " }),
            Span::styled(l.ticks.clone(), Style::default().fg(t.accent)),
            Span::raw(if tries.is_empty() { "" } else { " " }),
            Span::styled(tries, Style::default().fg(t.dim)),
        ]);
        // On the marks line, after them (#365 rc4), not on a line of its own.
        if let Some((text, colour)) = footer {
            spans.push(Span::raw(" "));
            spans.push(Span::styled(
                text.trim().to_string(),
                Style::default().fg(colour),
            ));
        }
        chat.push(Line::from(spans));
    }
    // Wide characters (emoji) count two columns; keep the newest lines in
    // view, each wrapped to the panel width.
    let inner_w = body[1].width.saturating_sub(2).max(1) as usize;
    let inner_h = body[1].height.saturating_sub(2) as usize;
    let mut used = 0usize;
    let mut first = chat.len();
    while first > 0 {
        let h = chat[first - 1].width().max(1).div_ceil(inner_w);
        if used + h > inner_h {
            break;
        }
        used += h;
        first -= 1;
    }
    let chat: Vec<Line> = chat.split_off(first);
    let hint = if app.mode_picker {
        "F2 1/2/3/4"
    } else if app.confirm_radio {
        "RADIO-ONLY? y/N"
    } else {
        "F2 MODE"
    };
    f.render_widget(
        Paragraph::new(chat)
            .wrap(Wrap { trim: false })
            .block(panel("TERMINAL", hint, app)),
        body[1],
    );

    if app.show_nicks {
        let right = Layout::vertical([Constraint::Min(4), Constraint::Length(9)]).split(body[2]);
        let nick_rows = tagged_heard(app, Some(&app.cur().name));
        let nicks: Vec<ListItem> = if nick_rows.is_empty() {
            app.cur()
                .nicks
                .iter()
                .map(|n| ListItem::new(n.clone()))
                .collect()
        } else {
            nick_rows
                .iter()
                .map(|(_, d)| ListItem::new(d.clone()))
                .collect()
        };
        f.render_widget(
            List::new(nicks).block(panel(
                "NICKS",
                &format!(
                    "{}",
                    if nick_rows.is_empty() {
                        app.cur().nicks.len()
                    } else {
                        nick_rows.len()
                    }
                ),
                app,
            )),
            right[0],
        );
        let net_rows = [
            (
                "hub",
                snap.map(|s| if s.hub_ok { "up".into() } else { "down".into() })
                    .unwrap_or_else(|| "…".into()),
            ),
            (
                "lan",
                snap.map(|s| format!("{}", s.lan_peers))
                    .unwrap_or_else(|| "—".into()),
            ),
            (
                "freq",
                snap.map(|s| {
                    if s.freq_khz == 0 {
                        s.preset_live().to_string()
                    } else {
                        format!(
                            "{} {} ({})",
                            crate::band::fmt_mhz(s.freq_khz),
                            if s.band.is_empty() {
                                "?"
                            } else {
                                s.band.as_str()
                            },
                            if s.freq_source.is_empty() {
                                "manual"
                            } else {
                                s.freq_source.as_str()
                            }
                        )
                    }
                })
                .unwrap_or_else(|| app.preset.as_str().into()),
            ),
            ("irc", app.status.chars().take(18).collect::<String>()),
        ];
        f.render_widget(
            Paragraph::new(kv_lines(app, &net_rows)).block(panel("NETWORK", &app.theme_name, app)),
            right[1],
        );
    }

    let over = app.input.len() > 300;
    let frag = app.input.len() > 170;
    let color = if over {
        Color::Red
    } else if frag {
        t.warn
    } else {
        t.fg
    };
    let prompt = if app.unicode { "▸ " } else { "> " };
    let input = format!("{prompt}{}   {}", app.input, app.airtime());
    f.render_widget(
        Paragraph::new(input)
            .style(Style::default().fg(color))
            .block(panel("INPUT", "ENTER SEND", app)),
        chunks[3],
    );
}

fn tagged_heard(app: &App, channel: Option<&str>) -> Vec<(String, String)> {
    let Some(s) = app.snapshot.as_ref() else {
        return Vec::new();
    };
    let ch = channel.unwrap_or("");
    let ch_buf = ch.starts_with('#') || ch.starts_with('&');
    let mut rows: Vec<(String, String)> = s
        .heard
        .iter()
        .filter(|h| {
            if channel.is_none() || ch.is_empty() {
                true
            } else if ch_buf {
                h.channels.iter().any(|c| c.eq_ignore_ascii_case(ch)) || h.channels.is_empty()
            } else {
                h.callsign.eq_ignore_ascii_case(ch)
            }
        })
        .map(|h| {
            let badge = if h.welfare.is_empty() {
                String::new()
            } else {
                format!(" {}", h.welfare)
            };
            (
                h.callsign.clone(),
                format!("{} [{}]{}", h.callsign, h.band_tag(), badge),
            )
        })
        .collect();
    if rows.is_empty() && channel.is_some() {
        rows = s
            .heard
            .iter()
            .map(|h| {
                let badge = if h.welfare.is_empty() {
                    String::new()
                } else {
                    format!(" {}", h.welfare)
                };
                (
                    h.callsign.clone(),
                    format!("{} [{}]{}", h.callsign, h.band_tag(), badge),
                )
            })
            .collect();
    }
    rows
}

fn draw_boot(f: &mut Frame, app: &App) {
    let t = app.theme;
    let elapsed = app
        .boot_until
        .saturating_duration_since(Instant::now())
        .as_millis();
    let shown = BOOT_LINES
        .len()
        .saturating_sub((elapsed / 140) as usize)
        .max(2);
    let text: Vec<Line> = BOOT_LINES
        .iter()
        .take(shown.min(BOOT_LINES.len()))
        .map(|l| Line::from(Span::styled(*l, Style::default().fg(t.fg))))
        .collect();
    let area = centered(f.area(), 40, 10);
    f.render_widget(Paragraph::new(text).block(panel("BOOT", "TRON", app)), area);
}

fn centered(area: Rect, w: u16, h: u16) -> Rect {
    let x = area.x + area.width.saturating_sub(w) / 2;
    let y = area.y + area.height.saturating_sub(h) / 2;
    Rect {
        x,
        y,
        width: w.min(area.width),
        height: h.min(area.height),
    }
}

pub fn notify(title: &str, body: &str) {
    let title = title.to_string();
    let body = body.to_string();
    std::thread::spawn(move || {
        #[cfg(target_os = "macos")]
        {
            // notify-rust looks up a bundle ID with AppleScript, which opens a
            // modal inside the GUI event loop and aborts winit. `display
            // notification` is enough for a CLI binary.
            let script = format!(
                "display notification \"{}\" with title \"{}\"",
                applescript_escape(&body),
                applescript_escape(&title)
            );
            let _ = std::process::Command::new("osascript")
                .args(["-e", &script])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = notify_rust::Notification::new()
                .summary(&title)
                .body(&body)
                .show();
        }
    });
}

fn applescript_escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', " ")
        .replace('\r', "")
}

fn should_notify(app: &App, from: &str, text: &str, to: &str) -> bool {
    if from.eq_ignore_ascii_case(&app.nick) || from == "?" {
        return false;
    }
    if text.starts_with("!!") || text.starts_with('!') {
        return true;
    }
    let cur = app.cur().name.as_str();
    if !cur.starts_with('#') && !cur.starts_with('&') && from.eq_ignore_ascii_case(cur) {
        return true;
    }
    if to.eq_ignore_ascii_case(&app.nick)
        || to.starts_with('@') && to[1..].eq_ignore_ascii_case(&app.nick)
    {
        return true;
    }
    text.to_ascii_uppercase()
        .contains(&app.nick.to_ascii_uppercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn irc_via_from_message_tags() {
        assert_eq!(
            irc_via("@msgid=aa;+radio/via=rf :M0XYZ PRIVMSG #bulletin :hi"),
            "rf"
        );
        assert_eq!(
            irc_via("@+radio/via=inet :M0XYZ PRIVMSG #bulletin :hi"),
            "inet"
        );
        assert_eq!(irc_via(":M0XYZ PRIVMSG #bulletin :hi"), "");
        assert_eq!(
            irc_tries("@+radio/tries=3;+radio/delivery=sent TAGMSG *"),
            3
        );
        assert_eq!(irc_tries(":M0XYZ PRIVMSG #bulletin :hi"), 0);
        assert_eq!(
            irc_time("@server-time=2026-09-18T12:00:00Z :M0XYZ PRIVMSG #bulletin :hi"),
            crate::store::chat_stamp(Some("2026-09-18T12:00:00Z"))
        );
    }

    #[test]
    fn parse_privmsg_without_trailing_colon() {
        let (nick, target, text) =
            parse_privmsg_payload(":~QATEST1 PRIVMSG #bulletin QA flood 16").unwrap();
        assert_eq!(nick, "~QATEST1");
        assert_eq!(target, "#bulletin");
        assert_eq!(text, "QA flood 16");
    }

    #[test]
    fn parse_privmsg_with_trailing_colon() {
        let (nick, target, text) =
            parse_privmsg_payload(":M0XYZ PRIVMSG #bulletin :hello world").unwrap();
        assert_eq!(nick, "M0XYZ");
        assert_eq!(target, "#bulletin");
        assert_eq!(text, "hello world");
    }

    #[test]
    fn history_replay_uses_server_time_tag() {
        let cfg = Config::default();
        let mut app = App::new("~TEST".into(), &cfg);
        app.open_channel("#bulletin");
        let line = "@server-time=2026-09-18T14:30:00Z;batch=hist;msgid=abc;+radio/delivery=sent :~QATEST1 PRIVMSG #bulletin QA flood 16";
        handle_irc(&mut app, line);
        let buf = app
            .buffers
            .iter()
            .find(|b| b.name.eq_ignore_ascii_case("#bulletin"))
            .expect("bulletin buffer");
        let last = buf.lines.back().expect("line");
        assert_eq!(last.from, "~QATEST1");
        assert_eq!(last.text, "QA flood 16");
        assert_eq!(
            last.when,
            crate::store::chat_stamp(Some("2026-09-18T14:30:00Z"))
        );
    }

    #[test]
    fn privmsg_sender_with_message_tags() {
        let cfg = Config::default();
        let mut app = App::new("~TEST".into(), &cfg);
        let line =
            "@server-time=2026-09-18T12:00:00Z;msgid=abc :M0XYZ!u@h PRIVMSG #bulletin :hello";
        handle_irc(&mut app, line);
        let last = app.cur().lines.back().expect("line");
        assert_eq!(last.from, "M0XYZ");
        assert_eq!(last.text, "hello");
        assert!(!app.heard.contains(&"?".to_string()));
    }

    #[test]
    fn delivery_mark_lands_on_our_line_not_the_reply() {
        let cfg = Config::default();
        let mut app = App::new("G4ABC".into(), &cfg);
        app.open_channel("#bulletin");
        handle_irc(&mut app, ":G4ABC PRIVMSG #bulletin :bulletin-body");
        handle_irc(&mut app, ":M0XYZ PRIVMSG #bulletin :i copied that");
        handle_irc(
            &mut app,
            "@+radio/delivery=delivered;+radio/msgid=abc TAGMSG *",
        );
        let buf = app
            .buffers
            .iter()
            .find(|b| b.name.eq_ignore_ascii_case("#bulletin"))
            .unwrap();
        let ours = buf.lines.iter().find(|l| l.from == "G4ABC").unwrap();
        let theirs = buf.lines.iter().find(|l| l.from == "M0XYZ").unwrap();
        assert_eq!(ours.ticks, "[ok]");
        assert!(theirs.ticks.is_empty());
        handle_irc(
            &mut app,
            "@+radio/delivery=retry-2/3;+radio/msgid=abc TAGMSG *",
        );
        let ours = app
            .buffers
            .iter()
            .find(|b| b.name.eq_ignore_ascii_case("#bulletin"))
            .unwrap()
            .lines
            .iter()
            .find(|l| l.from == "G4ABC")
            .unwrap();
        assert_eq!(ours.ticks, "[ok]");
    }

    #[test]
    fn retry_updates_try_count_without_demoting_tx() {
        let cfg = Config::default();
        let mut app = App::new("M7TJF".into(), &cfg);
        app.open_channel("#bulletin");
        handle_irc(&mut app, ":M7TJF PRIVMSG #bulletin :radio check");
        handle_irc(
            &mut app,
            "@+radio/delivery=sent;+radio/tries=1;+radio/msgid=abc TAGMSG *",
        );
        handle_irc(
            &mut app,
            "@+radio/delivery=retry-1/3;+radio/tries=2;+radio/msgid=abc TAGMSG *",
        );
        let ours = app
            .buffers
            .iter()
            .find(|b| b.name.eq_ignore_ascii_case("#bulletin"))
            .unwrap()
            .lines
            .iter()
            .find(|l| l.from == "M7TJF")
            .unwrap();
        assert_eq!(ours.ticks, "[tx]");
        assert_eq!(ours.tries, 2);
    }
}
