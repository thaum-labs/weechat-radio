//! SPDX-License-Identifier: Apache-2.0
//! Live Chat for the web page. `wcr web` is one more IRC client on the
//! station's own loopback IRC server, exactly as the desktop app is: a line
//! from the browser goes out as the same `PRIVMSG` the desktop app sends,
//! and the station's delivery marks come back to this connection because it
//! sent the line. The marks are applied with the desktop app's own code
//! ([`crate::chat_line`]), so they mean the same thing in both.
//!
//! Open pages follow along over Server-Sent Events: a snapshot on connect,
//! then each new or changed line.

use crate::chat_line::{self, ChatLine};
use parking_lot::Mutex;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::sync::{broadcast, mpsc};

/// Lines kept per conversation for the page.
const LINES_PER_CONV: usize = 200;
/// Conversations kept; the quietest goes first.
const MAX_CONVS: usize = 40;
const BULLETIN: &str = "#bulletin";

/// One line as the page draws it. `seq` is stable, so a later mark on the
/// same line replaces it in place.
#[derive(Clone, Debug, Serialize)]
pub struct LineView {
    pub seq: u64,
    pub conv: String,
    pub nick: String,
    pub text: String,
    pub sys: bool,
    pub mine: bool,
    pub ticks: String,
    pub tries: u32,
    pub via: String,
    pub when: String,
    pub snr: Option<f32>,
    /// File transfer bar, such as `[████░░░░] 3/15`; empty otherwise.
    pub progress: String,
    /// The line's message id: a file line's Cancel names it (QA #365 rc13).
    pub msgid: String,
    /// A long message received or sent as pieces (#365): its `1/3` badge,
    /// footer line and tone (`progress`, `done`, `missing`). Empty otherwise.
    pub parts_badge: String,
    pub parts_footer: String,
    pub parts_tone: String,
    /// While pieces are still coming: when (unix seconds) the page should
    /// show the line as incomplete, and the footer it then reads.
    pub parts_late_at: u64,
    pub parts_late_footer: String,
    /// Our own long message (#403): one letter per piece, in order. `q` not
    /// on the air yet, `s` on the air, `a` its receipt is back, `f` failed.
    pub parts_blocks: String,
    /// Our own line still waiting for its receipt (#403).
    pub pending: bool,
}

struct Conv {
    id: String,
    lines: VecDeque<ChatLine>,
    /// The page's id for each line in `lines`.
    seqs: VecDeque<u64>,
}

impl Conv {
    fn new(id: &str) -> Self {
        Self {
            id: id.to_string(),
            lines: VecDeque::new(),
            seqs: VecDeque::new(),
        }
    }

    fn views(&self, me: &str) -> Vec<LineView> {
        self.lines
            .iter()
            .zip(&self.seqs)
            .map(|(l, &seq)| view(me, &self.id, seq, l))
            .collect()
    }
}

struct State {
    me: String,
    /// True while connected to the station's IRC server.
    up: bool,
    next_seq: u64,
    /// Most recently active first.
    convs: Vec<Conv>,
    /// Channels this page has joined; kept across restarts.
    joined: Vec<String>,
    /// The direct chat that sent a file or asked for a signal report: the
    /// station's answer ("file not sent: …", "sending …") is shown there.
    answer_to: Option<String>,
}

pub struct Chat {
    state: Mutex<State>,
    events: broadcast::Sender<Value>,
    out: mpsc::UnboundedSender<String>,
    joined_path: PathBuf,
}

impl Chat {
    /// Start the IRC client. It keeps trying while the station is down.
    pub fn start(irc_addr: String, me: String, joined_path: PathBuf) -> Arc<Self> {
        let (out, out_rx) = mpsc::unbounded_channel();
        let (events, _) = broadcast::channel(256);
        let joined = load_joined(&joined_path);
        let chat = Arc::new(Self {
            state: Mutex::new(State {
                me: me.to_ascii_uppercase(),
                up: false,
                next_seq: 1,
                convs: joined.iter().map(|id| Conv::new(id)).collect(),
                joined,
                answer_to: None,
            }),
            events,
            out,
            joined_path,
        });
        tokio::spawn(chat.clone().run(irc_addr, out_rx));
        chat
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Value> {
        self.events.subscribe()
    }

    /// Everything the page needs to draw from scratch.
    pub fn snapshot(&self) -> Value {
        let st = self.state.lock();
        let convs: Vec<Value> = st
            .convs
            .iter()
            .map(|c| json!({ "id": c.id, "lines": c.views(&st.me) }))
            .collect();
        json!({ "type": "hello", "me": st.me, "up": st.up, "convs": convs })
    }

    /// Change the station's mode, preset or levels with the same commands the
    /// desktop app sends (`/mode X`, `/preset X`, #226; `/level rx|tx X`,
    /// #241; `/freq X`, #334). Nothing else is accepted, so the page cannot run other commands.
    pub fn radio_setting(&self, what: &str, value: &str) -> Result<(), String> {
        let cmd = match what {
            "mode" => {
                let mode: crate::modes::Mode = value.parse()?;
                // The page asks first, as the desktop app does.
                if mode == crate::modes::Mode::Radio {
                    "/mode radio confirm".to_string()
                } else {
                    format!("/mode {}", mode.as_str())
                }
            }
            "preset" => {
                let p = crate::presets::Preset::parse(value)
                    .ok_or_else(|| format!("unknown preset {value}"))?;
                format!("/preset {}", p.as_str())
            }
            // The level sliders (#241): the same /level the desktop app sends.
            "rx_gain" | "tx_level" => {
                let db: f32 = value
                    .trim()
                    .parse()
                    .ok()
                    .filter(|d: &f32| d.is_finite())
                    .ok_or_else(|| format!("{value} is not a number of dB"))?;
                let knob = if what == "rx_gain" { "rx" } else { "tx" };
                format!("/level {knob} {db:.1}")
            }
            // The gateway's chat-and-mail / mail-only switch (#272). The
            // page saves it in wcr.toml first; this tells the running
            // station to use it now.
            "gateway_mode" => {
                let mut g = crate::config::GatewayConfig::default();
                g.set_mode(value)?;
                format!("/gateway {}", g.mode_name())
            }
            // How a chat file goes out (QA #365): the same /filesend.
            "file_send" => {
                let mut rf = crate::config::RfConfig::default();
                rf.set_file_send(value)?;
                format!("/filesend {}", rf.file_send)
            }
            // Experimental vhf-fast over Bluetooth (QA #392): the same /btfast.
            "bt_vhf_fast" => {
                let on = crate::config::parse_on_off(value)?;
                format!("/btfast {}", if on { "on" } else { "off" })
            }
            // Radio type (QA #365): the same /duty.
            "duty" => {
                let mut rf = crate::config::RfConfig::default();
                rf.set_duty(value)?;
                format!("/duty {}", rf.duty)
            }
            // The dial (#334): the same /freq the desktop app sends. The page
            // saves it in wcr.toml first; this tells the running station.
            "freq" => {
                let khz = crate::band::parse_mhz(value)
                    .ok_or_else(|| format!("{value} is not a frequency"))?;
                format!("/freq {}", crate::band::fmt_mhz(khz))
            }
            // The padlock and the encryption setting (2026-12).
            "encrypt" => return self.encrypt(value),
            _ => return Err(
                "only mode, preset, dial, levels, file send, Bluetooth vhf-fast and gateway mode can be changed here"
                    .into(),
            ),
        };
        if !self.state.lock().up {
            return Err("the station is not running".into());
        }
        for wire in crate::slash::to_wire(&cmd, "#bulletin") {
            let _ = self.out.send(wire);
        }
        Ok(())
    }

    /// The padlock and the encryption setting, as the desktop app's
    /// `/encrypt`: `accept` (the licence warning), `default on|off`, or
    /// `CALL on|off` for one direct chat. The station answers in that chat.
    fn encrypt(&self, value: &str) -> Result<(), String> {
        let words: Vec<String> = value
            .split_whitespace()
            .map(|w| w.to_ascii_lowercase())
            .collect();
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        let (line, chat) = match words.as_slice() {
            ["accept"] => ("accept".to_string(), None),
            ["default", on @ ("on" | "off")] => (format!("default {on}"), None),
            [call, on @ ("on" | "off" | "retry")]
                if crate::proto::Callsign::parse(call).is_ok() =>
            {
                let call = call.to_ascii_uppercase();
                (format!("{call} {on}"), Some(call))
            }
            _ => return Err("encrypt takes accept, default on|off, or CALL on|off|retry".into()),
        };
        if !self.state.lock().up {
            return Err("the station is not running".into());
        }
        if chat.is_some() {
            self.state.lock().answer_to = chat;
        }
        let _ = self.out.send(format!("RADIO encrypt {line}"));
        Ok(())
    }

    /// Send what was typed into `to` (`#channel` or a callsign), through the
    /// same steps as the desktop app's compose box.
    pub fn send(&self, to: &str, text: &str) -> Result<(), String> {
        let text = text.trim();
        if text.is_empty() {
            return Err("nothing to send".into());
        }
        let to = conv_id(to);
        if to.is_empty() {
            return Err("need a channel name or callsign".into());
        }
        if text.starts_with('/') {
            return Err("slash commands are for the desktop app".into());
        }
        if let Some(err) = crate::slash::line_error(text, &to) {
            return Err(err);
        }
        if !self.state.lock().up {
            return Err("the station is not running".into());
        }
        // One line, however long: the station cuts it into tagged pieces
        // and the page shows it as one message with a progress bar (#365).
        let text = text.replace(['\r', '\n'], " ");
        for chunk in [text] {
            let wires = crate::slash::to_wire(&chunk, &to);
            if wires.is_empty() {
                return Err("need a channel name or callsign".into());
            }
            let me = self.state.lock().me.clone();
            let mut line = ChatLine::user(me, chunk.clone(), to.clone());
            line.ticks = crate::store::Delivery::Queued.ticks_bracket().into();
            self.push(&to, line);
            for wire in wires {
                let _ = self.out.send(wire);
            }
        }
        Ok(())
    }

    /// Ask one station how well it hears us (`/report CALL`). Its answer, the
    /// SNR it heard, comes back as a private line in that chat.
    pub fn ask_report(&self, to: &str) -> Result<(), String> {
        let to = conv_id(to);
        if to.starts_with(['#', '&']) || crate::proto::Callsign::parse(&to).is_err() {
            return Err("a signal report is asked of one station, in a direct chat".into());
        }
        if !self.state.lock().up {
            return Err("the station is not running".into());
        }
        self.state.lock().answer_to = Some(to.clone());
        let _ = self.out.send(format!("RADIO report {to}"));
        Ok(())
    }

    /// Stop sending the file whose line is `msgid` (`/radio filecancel`).
    pub fn cancel_file(&self, msgid: &str) -> Result<(), String> {
        let id = msgid.trim();
        if id.is_empty() || !id.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err("not a file line".into());
        }
        if !self.state.lock().up {
            return Err("the station is not running".into());
        }
        let _ = self.out.send(format!("RADIO filecancel {id}"));
        Ok(())
    }

    /// Send a file the page uploaded to one station (`/file`). The bytes
    /// are written beside the station's data first; the station reads them
    /// from there, checks the preset and says why not if it cannot send.
    pub fn send_file(
        &self,
        to: &str,
        name: &str,
        data: &[u8],
        dir: &std::path::Path,
    ) -> Result<(), String> {
        let to = conv_id(to);
        if to.is_empty() || to.starts_with(['#', '&']) {
            return Err("files go in a direct chat, to one station".into());
        }
        if data.is_empty() {
            return Err("the file is empty".into());
        }
        if data.len() > crate::proto::file::PICTURE_MAX_BYTES {
            return Err(format!(
                "the file is {}; the limit is {}",
                crate::proto::file::human_size(data.len()),
                crate::proto::file::human_size(crate::proto::file::PICTURE_MAX_BYTES)
            ));
        }
        if !self.state.lock().up {
            return Err("the station is not running".into());
        }
        // One folder per upload keeps the file's own name for the air.
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let folder = dir.join("outgoing").join(stamp.to_string());
        let path = folder.join(crate::proto::file::clean_name(name));
        std::fs::create_dir_all(&folder)
            .and_then(|_| std::fs::write(&path, data))
            .map_err(|e| format!("could not store the upload: {e}"))?;
        self.state.lock().answer_to = Some(to.clone());
        let _ = self.out.send(format!(
            "RADIO file {} {}",
            to.to_ascii_uppercase(),
            path.display()
        ));
        Ok(())
    }

    /// Open a channel: join it on the station (its history follows).
    pub fn join(&self, channel: &str) -> Result<String, String> {
        let ch = crate::slash::normalize_channel(channel);
        if let Some(err) = crate::slash::channel_limit_error(&ch) {
            return Err(err);
        }
        if ch.len() < 3 {
            return Err("channel name is too short".into());
        }
        self.remember_join(&ch);
        let _ = self.out.send(format!("JOIN {ch}"));
        Ok(ch)
    }

    /// Take a conversation off the list (the Pi's "Leave group" and
    /// "Delete chat"). A group is left with the same PART the desktop app's
    /// "leave room" sends: the station tells the other members and drops the
    /// group's stored lines. A direct chat has nobody to tell, so its stored
    /// lines are cleared with the desktop app's `/clear`. #bulletin is
    /// public and stays.
    pub fn remove(&self, conv: &str) -> Result<String, String> {
        let id = conv_id(conv);
        if id.is_empty() {
            return Err("need a channel name or callsign".into());
        }
        if crate::slash::is_bulletin(&id) {
            return Err("#bulletin is public, it cannot be left or deleted".into());
        }
        if !self.state.lock().up {
            return Err("the station is not running".into());
        }
        let group = id.starts_with('#') || id.starts_with('&');
        let wire = if group {
            format!("PART {id}")
        } else {
            format!("RADIO clear {id}")
        };
        let _ = self.out.send(wire);
        {
            let mut st = self.state.lock();
            st.convs.retain(|c| !c.id.eq_ignore_ascii_case(&id));
            if group {
                st.joined.retain(|c| !c.eq_ignore_ascii_case(&id));
                save_joined(&self.joined_path, &st.joined);
            }
        }
        // Every open page drops it, not only the one that asked.
        let _ = self.events.send(json!({ "type": "gone", "conv": id }));
        Ok(id)
    }

    /// Empty a conversation but keep it on the list (the phone app's "Clear
    /// chat"): the desktop app's `/clear` drops its stored lines on the
    /// station, so they do not come back on the next start. Works on
    /// #bulletin and groups too; a group is not left.
    pub fn clear(&self, conv: &str) -> Result<String, String> {
        let id = conv_id(conv);
        if id.is_empty() {
            return Err("need a channel name or callsign".into());
        }
        if !self.state.lock().up {
            return Err("the station is not running".into());
        }
        let _ = self.out.send(format!("RADIO clear {id}"));
        {
            let mut st = self.state.lock();
            if let Some(c) = st.convs.iter_mut().find(|c| c.id.eq_ignore_ascii_case(&id)) {
                c.lines.clear();
                c.seqs.clear();
            }
        }
        let _ = self.events.send(json!({ "type": "reset", "conv": id }));
        Ok(id)
    }

    fn remember_join(&self, ch: &str) {
        let mut st = self.state.lock();
        if !st.joined.iter().any(|c| c.eq_ignore_ascii_case(ch)) {
            st.joined.push(ch.to_string());
            save_joined(&self.joined_path, &st.joined);
        }
        conv_mut(&mut st, ch);
    }

    fn set_up(&self, up: bool) {
        let me = {
            let mut st = self.state.lock();
            if st.up == up {
                return;
            }
            st.up = up;
            st.me.clone()
        };
        let _ = self
            .events
            .send(json!({ "type": "link", "up": up, "me": me }));
    }

    /// Add a line and tell the pages.
    fn push(&self, conv: &str, mut line: ChatLine) {
        let v = {
            let mut st = self.state.lock();
            // History replays on every reconnect; a line seen already is skipped.
            if !line.msgid.is_empty() {
                let dup = st.convs.iter().any(|c| {
                    c.id.eq_ignore_ascii_case(conv)
                        && c.lines.iter().any(|l| chat_line::has_msgid(l, &line.msgid))
                });
                if dup {
                    return;
                }
            }
            // A piece of a long message updates its message's line in place
            // (#365); other lines never land inside it.
            if line.piece.is_some() {
                let me = st.me.clone();
                let c = conv_mut(&mut st, conv);
                line.channel = c.id.clone();
                for l in c.lines.iter_mut() {
                    l.channel = c.id.clone();
                }
                if let Some(k) = chat_line::group_into(c.lines.make_contiguous(), &mut line) {
                    let v = view(&me, &c.id, c.seqs[k], &c.lines[k]);
                    drop(st);
                    let _ = self.events.send(json!({ "type": "line", "line": v }));
                    return;
                }
            }
            let seq = st.next_seq;
            st.next_seq += 1;
            let me = st.me.clone();
            let c = conv_mut(&mut st, conv);
            if c.lines.len() >= LINES_PER_CONV {
                c.lines.pop_front();
                c.seqs.pop_front();
            }
            let v = view(&me, &c.id, seq, &line);
            c.lines.push_back(line);
            c.seqs.push_back(seq);
            v
        };
        let _ = self.events.send(json!({ "type": "line", "line": v }));
    }

    /// A delivery mark from the station, applied as the desktop app does.
    /// Move the bar on the file line `msgid`, wherever it is.
    fn file_progress(&self, msgid: &str, bar: &str) {
        let changed: Vec<LineView> = {
            let mut st = self.state.lock();
            let me = st.me.clone();
            let mut out = Vec::new();
            for conv in st.convs.iter_mut() {
                for j in 0..conv.lines.len() {
                    let l = &mut conv.lines[j];
                    if l.msgid.eq_ignore_ascii_case(msgid)
                        && l.progress != bar
                        && !crate::chat_line::file_line_settled(l)
                    {
                        l.progress = bar.to_string();
                        out.push(view(&me, &conv.id, conv.seqs[j], &conv.lines[j]));
                    }
                }
            }
            out
        };
        for v in changed {
            let _ = self.events.send(json!({ "type": "line", "line": v }));
        }
    }

    fn mark(
        &self,
        msgid: &str,
        state: &str,
        tries: u32,
        via: Option<&str>,
        parts: Option<chat_line::Sending>,
    ) {
        let changed: Vec<LineView> = {
            let mut st = self.state.lock();
            let me = st.me.clone();
            let mut out = Vec::new();
            // The mark belongs to one of our own lines. Look for its id
            // first, then let the shared code stamp the newest unmarked one.
            let pos = st.convs.iter().position(|c| {
                !msgid.is_empty() && c.lines.iter().any(|l| l.msgid.eq_ignore_ascii_case(msgid))
            });
            if let Some(i) = pos.or_else(|| newest_unmarked(&st.convs, &me)) {
                let conv = &mut st.convs[i];
                let before: Vec<_> = conv.lines.iter().map(marks).collect();
                chat_line::apply_delivery_to(
                    conv.lines.make_contiguous(),
                    &me,
                    msgid,
                    state,
                    tries,
                );
                if let Some(via) = via {
                    chat_line::apply_receipt_via(conv.lines.make_contiguous(), msgid, via);
                }
                if let Some(p) = parts {
                    chat_line::apply_sending(conv.lines.make_contiguous(), msgid, p);
                }
                for (j, was) in before.into_iter().enumerate() {
                    if marks(&conv.lines[j]) != was {
                        out.push(view(&me, &conv.id, conv.seqs[j], &conv.lines[j]));
                    }
                }
            }
            out
        };
        for v in changed {
            let _ = self.events.send(json!({ "type": "line", "line": v }));
        }
    }

    /// The station replays a channel's history after JOIN: start it clean.
    fn joined(&self, ch: &str) {
        let ch = crate::slash::normalize_channel(ch);
        {
            let mut st = self.state.lock();
            // As the desktop app does: the replay that follows is the
            // channel's history, our own lines included.
            let c = conv_mut(&mut st, &ch);
            c.lines.clear();
            c.seqs.clear();
        }
        let _ = self.events.send(json!({ "type": "reset", "conv": ch }));
    }

    fn handle(&self, raw: &str) {
        let me = self.state.lock().me.clone();
        if let Some((msgid, bar)) = chat_line::parse_file_progress(raw) {
            self.file_progress(&msgid, &bar);
        } else if let Some((msgid, state, tries)) = chat_line::parse_delivery(raw) {
            let via = chat_line::delivery_via(raw);
            self.mark(
                &msgid,
                &state,
                tries,
                via.as_deref(),
                chat_line::delivery_parts(raw),
            );
        } else if let Some((from, ch)) = chat_line::parse_invite(raw) {
            let ch = crate::slash::normalize_channel(&ch);
            if !crate::slash::is_bulletin(&ch) && ch.len() >= 3 {
                self.remember_join(&ch);
                let _ = self.out.send(format!("JOIN {ch}"));
                self.push(
                    &ch,
                    ChatLine::sys(format!("{from} invited you to {ch}"), &ch),
                );
            }
        } else if let Some((nick, ch)) = chat_line::parse_part(raw) {
            if !nick.eq_ignore_ascii_case(&me) {
                self.push(&ch, ChatLine::sys(format!("{nick} left {ch}"), &ch));
            }
        } else if let Some(ch) = chat_line::parse_join(raw) {
            self.joined(&ch);
        } else if let Some(line) = chat_line::parse_privmsg(raw) {
            let conv = match chat_line::dm_target(raw) {
                // A direct line: the conversation is the other station.
                Some(to) if line.nick.eq_ignore_ascii_case(&me) => to,
                Some(_) => line.nick.to_ascii_uppercase(),
                None => line.channel.clone(),
            };
            self.push(&conv, line);
        } else if let Some((peer, text)) = chat_line::parse_peer_notice(raw) {
            // Key swaps and key changes, filed inside that direct chat.
            self.push(&peer, ChatLine::sys(text.clone(), &peer));
            let _ = self.events.send(json!({ "type": "notice", "text": text }));
        } else if let Some(note) = chat_line::parse_notice(raw) {
            tracing::info!("station said: {note}");
            if is_command_answer(&note) {
                let conv = self.state.lock().answer_to.take();
                if let Some(conv) = conv {
                    let text = chat_line::encrypt_answer(&note)
                        .unwrap_or_else(|| note.replace("protocol: ", ""));
                    self.push(&conv, ChatLine::sys(text, &conv));
                }
            }
            let _ = self.events.send(json!({ "type": "notice", "text": note }));
        }
    }

    async fn run(self: Arc<Self>, addr: String, mut out_rx: mpsc::UnboundedReceiver<String>) {
        loop {
            match TcpStream::connect(&addr).await {
                Ok(stream) => {
                    self.session(stream, &mut out_rx).await;
                    self.set_up(false);
                }
                Err(_) => {
                    // Lines typed while the station is down are not kept.
                    while out_rx.try_recv().is_ok() {}
                }
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }

    async fn session(&self, stream: TcpStream, out_rx: &mut mpsc::UnboundedReceiver<String>) {
        let _ = stream.set_nodelay(true);
        let (read, mut write) = stream.into_split();
        let (me, joined) = {
            let st = self.state.lock();
            (st.me.clone(), st.joined.clone())
        };
        let mut hello = format!(
            "CAP LS\r\nNICK {me}\r\nUSER {me} 0 * :WeeChat Radio web\r\n\
             CAP REQ :message-tags server-time msgid\r\nCAP END\r\nJOIN {BULLETIN}\r\n"
        );
        for ch in joined.iter().filter(|c| !crate::slash::is_bulletin(c)) {
            hello.push_str(&format!("JOIN {ch}\r\n"));
        }
        if write.write_all(hello.as_bytes()).await.is_err() {
            return;
        }
        self.set_up(true);
        let mut lines = BufReader::new(read).lines();
        loop {
            tokio::select! {
                next = lines.next_line() => match next {
                    Ok(Some(raw)) => {
                        let raw = raw.trim_end();
                        if let Some(token) = raw.strip_prefix("PING ") {
                            let pong = format!("PONG {}\r\n", token.trim());
                            if write.write_all(pong.as_bytes()).await.is_err() {
                                return;
                            }
                        } else if !raw.contains(" CAP ") {
                            self.handle(raw);
                        }
                    }
                    _ => return,
                },
                Some(msg) = out_rx.recv() => {
                    if !chat_line::irc_command(&msg) {
                        continue;
                    }
                    let line = format!("{}\r\n", msg.trim_end());
                    if write.write_all(line.as_bytes()).await.is_err() {
                        return;
                    }
                }
            }
        }
    }
}

/// What a mark can change on a line.
#[allow(clippy::type_complexity)]
fn marks(l: &ChatLine) -> (String, String, u32, String, Option<chat_line::Sending>) {
    (
        l.msgid.clone(),
        l.ticks.clone(),
        l.tries,
        l.via.clone(),
        l.sending.clone(),
    )
}

fn view(me: &str, conv: &str, seq: u64, l: &ChatLine) -> LineView {
    let now = crate::chat_parts::unix_now();
    let footer = chat_line::group_footer(l, now);
    let late = l
        .parts
        .as_ref()
        .filter(|p| p.status(now) == crate::chat_parts::Status::Arriving)
        .map(|p| {
            let at = p.last_at + crate::chat_parts::INCOMPLETE_AFTER_S;
            (at, p.footer(at))
        });
    LineView {
        seq,
        conv: conv.to_string(),
        nick: l.nick.clone(),
        text: l.text.clone(),
        sys: l.sys,
        mine: !l.sys && l.nick.eq_ignore_ascii_case(me),
        ticks: l.ticks.clone(),
        tries: l.tries,
        via: l.via.clone(),
        when: l.when.clone(),
        snr: l.snr,
        progress: l.progress.clone(),
        msgid: l.msgid.clone(),
        parts_badge: footer.as_ref().map(|f| f.0.clone()).unwrap_or_default(),
        parts_footer: footer.as_ref().map(|f| f.1.clone()).unwrap_or_default(),
        parts_tone: footer
            .map(|f| match f.2 {
                chat_line::FooterTone::InProgress => "progress",
                chat_line::FooterTone::Done => "done",
                chat_line::FooterTone::Missing => "missing",
            })
            .unwrap_or("")
            .to_string(),
        parts_late_at: late.as_ref().map(|x| x.0).unwrap_or(0),
        parts_late_footer: late.map(|x| x.1).unwrap_or_default(),
        parts_blocks: chat_line::part_blocks(l)
            .iter()
            .map(|b| b.letter())
            .collect(),
        pending: chat_line::unconfirmed(l, me),
    }
}

/// The conversation holding our newest line that has no id yet.
fn newest_unmarked(convs: &[Conv], me: &str) -> Option<usize> {
    convs
        .iter()
        .enumerate()
        .filter_map(|(i, c)| {
            c.lines
                .iter()
                .zip(&c.seqs)
                .filter(|(l, _)| !l.sys && l.msgid.is_empty() && l.nick.eq_ignore_ascii_case(me))
                .map(|(_, &seq)| (seq, i))
                .next_back()
        })
        .max()
        .map(|(_, i)| i)
}

/// Find or open a conversation; it moves to the top.
fn conv_mut<'a>(st: &'a mut State, id: &str) -> &'a mut Conv {
    let pos = st.convs.iter().position(|c| c.id.eq_ignore_ascii_case(id));
    let conv = match pos {
        Some(i) => st.convs.remove(i),
        None => Conv::new(id),
    };
    st.convs.insert(0, conv);
    st.convs.truncate(MAX_CONVS);
    &mut st.convs[0]
}

/// `#Net` → `#net`, `m7abc` → `M7ABC`.
/// The station refusing a `/file` or `/report`, as opposed to a notice for
/// everyone (a modem restart, a mode change). A sent file or request shows
/// as its own line already.
fn is_command_answer(note: &str) -> bool {
    [
        "file not sent",
        "usage: /file",
        "report request failed",
        "usage: /report",
        "usage: /encrypt",
        "Encryption is not switched on",
    ]
    .iter()
    .any(|p| note.starts_with(p))
        || chat_line::encrypt_answer(note).is_some()
}

pub fn conv_id(raw: &str) -> String {
    let t = raw.trim();
    if t.starts_with('#') || t.starts_with('&') {
        crate::slash::normalize_channel(t)
    } else {
        t.to_ascii_uppercase()
    }
}

fn load_joined(path: &PathBuf) -> Vec<String> {
    let mut joined: Vec<String> = std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| v["joined"].as_array().cloned())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|v| v.as_str().map(crate::slash::normalize_channel))
        .collect();
    if !joined.iter().any(|c| crate::slash::is_bulletin(c)) {
        joined.insert(0, BULLETIN.into());
    }
    joined
}

fn save_joined(path: &PathBuf, joined: &[String]) {
    let _ = std::fs::write(path, json!({ "joined": joined }).to_string());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat() -> Arc<Chat> {
        let (out, _rx) = mpsc::unbounded_channel();
        let (events, _) = broadcast::channel(16);
        Arc::new(Chat {
            state: Mutex::new(State {
                me: "M7TJF".into(),
                up: true,
                next_seq: 1,
                convs: Vec::new(),
                joined: vec![BULLETIN.into()],
                answer_to: None,
            }),
            events,
            out,
            joined_path: std::env::temp_dir().join("wcr-web-chat-test.json"),
        })
    }

    fn lines(c: &Chat, conv: &str) -> Vec<LineView> {
        let snap = c.snapshot();
        let conv = snap["convs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["id"] == conv)
            .cloned()
            .unwrap();
        serde_json::from_value::<Vec<Value>>(conv["lines"].clone())
            .unwrap()
            .into_iter()
            .map(|v| LineView {
                seq: v["seq"].as_u64().unwrap(),
                conv: v["conv"].as_str().unwrap().into(),
                nick: v["nick"].as_str().unwrap().into(),
                text: v["text"].as_str().unwrap().into(),
                sys: v["sys"].as_bool().unwrap(),
                mine: v["mine"].as_bool().unwrap(),
                ticks: v["ticks"].as_str().unwrap().into(),
                tries: v["tries"].as_u64().unwrap() as u32,
                via: v["via"].as_str().unwrap().into(),
                when: v["when"].as_str().unwrap().into(),
                snr: v["snr"].as_f64().map(|f| f as f32),
                progress: v["progress"].as_str().unwrap_or("").into(),
                msgid: v["msgid"].as_str().unwrap_or("").into(),
                parts_badge: v["parts_badge"].as_str().unwrap_or("").into(),
                parts_footer: v["parts_footer"].as_str().unwrap_or("").into(),
                parts_tone: v["parts_tone"].as_str().unwrap_or("").into(),
                parts_late_at: v["parts_late_at"].as_u64().unwrap_or(0),
                parts_late_footer: v["parts_late_footer"].as_str().unwrap_or("").into(),
                parts_blocks: v["parts_blocks"].as_str().unwrap_or("").into(),
                pending: v["pending"].as_bool().unwrap_or(false),
            })
            .collect()
    }

    #[test]
    fn a_sent_line_takes_the_stations_marks() {
        let c = chat();
        c.send("#bulletin", "hello").unwrap();
        assert_eq!(lines(&c, "#bulletin")[0].ticks, "[..]");
        c.handle("@msgid=ab12;+radio/delivery=sent;+radio/msgid=ab12 TAGMSG #bulletin");
        let l = &lines(&c, "#bulletin")[0];
        assert_eq!(l.ticks, "[tx]");
        assert!(l.mine);
        c.handle("@msgid=ab12;+radio/delivery=delivered;+radio/msgid=ab12 TAGMSG #bulletin");
        assert_eq!(lines(&c, "#bulletin")[0].ticks, "[ok]");
        // A late, lower mark never walks it back.
        c.handle("@msgid=ab12;+radio/delivery=sent;+radio/msgid=ab12 TAGMSG #bulletin");
        assert_eq!(lines(&c, "#bulletin")[0].ticks, "[ok]");
    }

    #[test]
    fn incoming_lines_land_in_their_conversation_once() {
        let c = chat();
        let dm = "@server-time=2026-10-31T22:00:00.000Z;msgid=x1;+radio/via=rf;+radio/snr=-4.0 :G4ABC PRIVMSG M7TJF :hi there";
        c.handle(dm);
        c.handle(dm);
        let l = lines(&c, "G4ABC");
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].via, "rf");
        assert!(!l[0].mine);
        c.handle("@msgid=x2 :G4ABC PRIVMSG #bulletin :cq");
        assert_eq!(lines(&c, "#bulletin")[0].text, "cq");
    }

    #[test]
    fn a_long_message_arrives_as_one_line_with_others_below_it() {
        let c = chat();
        let piece = |id: &str, from: &str, body: &str| {
            format!("@msgid={id};+radio/via=rf;+radio/snr=13.0 :{from} PRIVMSG #bulletin :{body}")
        };
        c.handle(&piece("p1", "M7TJF", "[1/3] Sed ut perspiciatis"));
        let l = lines(&c, "#bulletin");
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].text, "Sed ut perspiciatis …");
        assert_eq!(l[0].parts_badge, "1/3");
        assert_eq!(l[0].parts_footer, "⋯ more coming · 1/3 received");
        assert_eq!(l[0].parts_tone, "progress");
        assert!(l[0].parts_late_footer.contains("parts 2, 3 missing"));
        // Another station speaks between the pieces: it goes below.
        c.handle(&piece("o1", "G4ABC", "other station chat"));
        c.handle(&piece("p2", "M7TJF", "[2/3]  unde omnis 👍🏽"));
        c.handle(&piece("p3", "M7TJF", "[3/3]  iste natus 👨‍👩‍👧"));
        let l = lines(&c, "#bulletin");
        assert_eq!(l.len(), 2, "{l:?}");
        assert_eq!(l[0].text, "Sed ut perspiciatis unde omnis 👍🏽 iste natus 👨‍👩‍👧");
        assert_eq!(l[0].parts_footer, "complete · 3/3");
        assert_eq!(l[0].parts_tone, "done");
        assert_eq!(l[1].nick, "G4ABC");
        // A history replay adds nothing.
        c.handle(&piece("p2", "M7TJF", "[2/3]  unde omnis 👍🏽"));
        assert_eq!(lines(&c, "#bulletin").len(), 2);
        // A typed tag shows as typed.
        c.handle(&piece("t1", "G4ABC", "\\[1/3] of the cake"));
        assert_eq!(lines(&c, "#bulletin")[2].text, "[1/3] of the cake");
    }

    #[test]
    fn a_long_message_we_send_is_one_line_with_one_mark() {
        let c = chat();
        let text = "word ".repeat(150);
        c.send("#bulletin", &text).unwrap();
        assert_eq!(lines(&c, "#bulletin").len(), 1);
        c.handle(
            "@msgid=f1;+radio/delivery=queued;+radio/msgid=f1;+radio/parts=0/3 TAGMSG #bulletin",
        );
        let l = &lines(&c, "#bulletin")[0];
        assert_eq!(l.parts_footer, "sending 0/3 · awaiting receipt");
        assert_eq!(l.parts_blocks, "qqq");
        assert!(l.pending);
        c.handle(
            "@msgid=f1;+radio/delivery=sent;+radio/msgid=f1;+radio/parts=3/3 TAGMSG #bulletin",
        );
        c.handle(
            "@msgid=f1;+radio/delivery=delivered;+radio/msgid=f1;+radio/parts=3/3 TAGMSG #bulletin",
        );
        let l = &lines(&c, "#bulletin")[0];
        assert_eq!(l.ticks, "[ok]");
        assert_eq!(l.parts_footer, "delivered");
        assert_eq!(l.parts_blocks, "aaa");
        assert_eq!(l.parts_tone, "done");
        assert!(!l.pending);
    }

    /// Each piece's own receipt turns its block green, in whatever order
    /// they come; a piece out of retries turns red (#403).
    #[test]
    fn each_piece_of_a_long_message_shows_its_own_receipt() {
        let c = chat();
        c.send("#bulletin", &"word ".repeat(150)).unwrap();
        let mark = |state: &str, parts: &str, acked: &str, letters: &str| {
            format!(
                "@msgid=f1;+radio/delivery={state};+radio/msgid=f1;+radio/parts={parts};\
                 +radio/acked={acked};+radio/part-states={letters} TAGMSG #bulletin"
            )
        };
        c.handle(&mark("sent", "3/3", "0/3", "sss"));
        let l = &lines(&c, "#bulletin")[0];
        assert_eq!(l.parts_blocks, "sss");
        assert_eq!(l.parts_footer, "0 of 3 parts confirmed");
        assert_eq!(l.parts_tone, "progress");
        // Piece 2's receipt comes back before piece 1's.
        c.handle(&mark("sent", "3/3", "1/3", "sas"));
        let l = &lines(&c, "#bulletin")[0];
        assert_eq!(l.parts_blocks, "sas");
        assert_eq!(l.parts_footer, "1 of 3 parts confirmed");
        c.handle(&mark("failed", "3/3", "2/3", "aaf"));
        let l = &lines(&c, "#bulletin")[0];
        assert_eq!(l.parts_blocks, "aaf");
        assert_eq!(
            l.parts_footer,
            "2 of 3 parts confirmed · ⚠ part 3 not delivered"
        );
        assert_eq!(l.parts_tone, "missing");
    }

    #[test]
    fn sends_are_checked_before_they_go() {
        let c = chat();
        assert!(c.send("#bulletin", "  ").is_err());
        assert!(c.send("", "hi").is_err());
        assert!(c.send("#bulletin", "/part").is_err());
        c.state.lock().up = false;
        assert!(c.send("#bulletin", "hi").is_err());
    }

    /// The page's padlock: the same request as `/encrypt`, and the station's
    /// answer and key-swap notes land in that direct chat.
    #[test]
    fn the_padlock_asks_the_station_and_its_notes_land_in_the_chat() {
        let (out, mut rx) = mpsc::unbounded_channel();
        let (events, _) = broadcast::channel(16);
        let c = Chat {
            state: Mutex::new(State {
                me: "M7TJF".into(),
                up: true,
                next_seq: 1,
                convs: Vec::new(),
                joined: vec![BULLETIN.into()],
                answer_to: None,
            }),
            events,
            out,
            joined_path: std::env::temp_dir().join("wcr-web-encrypt-unused.json"),
        };
        c.radio_setting("encrypt", "accept").unwrap();
        assert_eq!(rx.try_recv().unwrap(), "RADIO encrypt accept");
        c.radio_setting("encrypt", "default on").unwrap();
        assert_eq!(rx.try_recv().unwrap(), "RADIO encrypt default on");
        c.radio_setting("encrypt", "g4abc on").unwrap();
        assert_eq!(rx.try_recv().unwrap(), "RADIO encrypt G4ABC on");
        c.radio_setting("encrypt", "g4abc retry").unwrap();
        assert_eq!(rx.try_recv().unwrap(), "RADIO encrypt G4ABC retry");
        assert!(c.radio_setting("encrypt", "status; rm").is_err());
        assert!(c.radio_setting("encrypt", "#net on").is_err());
        c.handle(":wcr.local NOTICE M7TJF :encrypt G4ABC on key ABCD EFGH IJKL mine MNPQ RSTU VWXY · \u{1f512} Encryption on for G4ABC.");
        c.handle(":G4ABC!radio@wcr NOTICE M7TJF :\u{1f512} Keys swapped with G4ABC. Direct messages are now encrypted.");
        let texts: Vec<String> = lines(&c, "G4ABC").into_iter().map(|l| l.text).collect();
        assert_eq!(
            texts,
            vec![
                "\u{1f512} Encryption on for G4ABC. Key codes: G4ABC ABCD EFGH IJKL, yours MNPQ RSTU VWXY."
                    .to_string(),
                "\u{1f512} Keys swapped with G4ABC. Direct messages are now encrypted.".to_string(),
            ]
        );
    }

    /// The phone's Signal report button: the same request as `/report CALL`.
    #[test]
    fn a_signal_report_is_asked_of_one_station() {
        let (out, mut rx) = mpsc::unbounded_channel();
        let (events, _) = broadcast::channel(16);
        let c = Chat {
            state: Mutex::new(State {
                me: "M7TJF/M".into(),
                up: true,
                next_seq: 1,
                convs: Vec::new(),
                joined: vec![BULLETIN.into()],
                answer_to: None,
            }),
            events,
            out,
            joined_path: std::env::temp_dir().join("wcr-web-report-unused.json"),
        };
        c.ask_report("g4abc").unwrap();
        assert_eq!(rx.try_recv().unwrap(), "RADIO report G4ABC");
        assert!(c.ask_report("#bulletin").is_err());
        assert!(c.ask_report("").is_err());
        assert!(rx.try_recv().is_err(), "nothing else was sent");
        c.state.lock().up = false;
        assert!(c.ask_report("G4ABC").is_err());
    }

    /// The phone showed nothing when the station refused a file: its answer
    /// only went to the web page's toast. It now lands in that chat.
    #[test]
    fn a_refused_file_says_why_in_its_chat() {
        let c = chat();
        let dir = std::env::temp_dir().join(format!("wcr-web-refused-{}", std::process::id()));
        c.send_file("g4abc", "photo.jpg", b"not really a picture", &dir)
            .unwrap();
        // A notice for everyone first: it stays out of the chat.
        c.handle(":wcr NOTICE M7TJF :restarting the radio and modem…");
        c.handle(":wcr NOTICE M7TJF :file not sent: protocol: pictures go on vhf-fast only; this station is on vhf-fm");
        // Only the one answer: a later refusal has no chat waiting for it.
        c.handle(":wcr NOTICE M7TJF :file not sent: protocol: the file is empty");
        let l = lines(&c, "G4ABC");
        assert_eq!(l.len(), 1, "{l:?}");
        assert!(l[0].sys);
        assert_eq!(
            l[0].text,
            "file not sent: pictures go on vhf-fast only; this station is on vhf-fm"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_group_is_left_and_a_direct_chat_is_deleted() {
        let (out, mut rx) = mpsc::unbounded_channel();
        let (events, _) = broadcast::channel(16);
        let path = std::env::temp_dir().join(format!("wcr-web-remove-{}.json", std::process::id()));
        let c = Chat {
            state: Mutex::new(State {
                me: "M7TJF".into(),
                up: true,
                next_seq: 1,
                convs: Vec::new(),
                joined: vec![BULLETIN.into()],
                answer_to: None,
            }),
            events,
            out,
            joined_path: path.clone(),
        };
        let mut seen = c.subscribe();
        c.join("#Ops").unwrap();
        assert_eq!(rx.try_recv().unwrap(), "JOIN #ops");
        c.handle("@msgid=g1 :G4ABC PRIVMSG M7TJF :hi");
        assert!(c.remove("#bulletin").is_err());

        assert_eq!(c.remove("#OPS").unwrap(), "#ops");
        assert_eq!(rx.try_recv().unwrap(), "PART #ops");
        assert!(!load_joined(&path).iter().any(|ch| ch == "#ops"));

        assert_eq!(c.remove("g4abc").unwrap(), "G4ABC");
        assert_eq!(rx.try_recv().unwrap(), "RADIO clear G4ABC");

        let left: Vec<String> = c.snapshot()["convs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["id"].as_str().unwrap().to_string())
            .collect();
        assert!(left.is_empty(), "{left:?}");
        let gone: Vec<Value> = std::iter::from_fn(|| seen.try_recv().ok())
            .filter(|e| e["type"] == "gone")
            .collect();
        assert_eq!(gone.len(), 2);

        c.state.lock().up = false;
        c.join("#net").unwrap();
        assert!(c.remove("#net").is_err());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_cleared_chat_stays_on_the_list_with_no_lines() {
        let (out, mut rx) = mpsc::unbounded_channel();
        let (events, _) = broadcast::channel(16);
        let c = Chat {
            state: Mutex::new(State {
                me: "M7TJF".into(),
                up: true,
                next_seq: 1,
                convs: Vec::new(),
                joined: vec![BULLETIN.into()],
                answer_to: None,
            }),
            events,
            out,
            joined_path: std::env::temp_dir().join("wcr-web-clear-unused.json"),
        };
        c.handle("@msgid=c1 :G4ABC PRIVMSG M7TJF :hi");
        c.handle("@msgid=c2 :G4ABC PRIVMSG #bulletin :cq");
        assert_eq!(lines(&c, "G4ABC").len(), 1);

        assert_eq!(c.clear("g4abc").unwrap(), "G4ABC");
        assert_eq!(rx.try_recv().unwrap(), "RADIO clear G4ABC");
        assert!(lines(&c, "G4ABC").is_empty());
        assert_eq!(
            lines(&c, "#bulletin").len(),
            1,
            "other chats keep their lines"
        );

        assert_eq!(c.clear("#bulletin").unwrap(), "#bulletin");
        assert_eq!(rx.try_recv().unwrap(), "RADIO clear #bulletin");
        assert!(lines(&c, "#bulletin").is_empty());

        let ids: Vec<String> = c.snapshot()["convs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["id"].as_str().unwrap().to_string())
            .collect();
        assert!(ids.contains(&"G4ABC".to_string()), "{ids:?}");

        c.state.lock().up = false;
        assert!(c.clear("G4ABC").is_err());
    }

    #[test]
    fn conversation_ids_are_normalised() {
        assert_eq!(conv_id("m7abc"), "M7ABC");
        assert_eq!(conv_id("#bulletin"), "#bulletin");
    }
}
