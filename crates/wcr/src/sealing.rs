//! SPDX-License-Identifier: Apache-2.0
//! Bookkeeping for sealed (encrypted) direct chats: lines waiting for the
//! other station's key, sealed lines not yet answered, and when we last sent
//! each station a key frame. The air work lives in `node.rs`; the crypto in
//! [`crate::proto::seal`].

use crate::proto::seal::SealKeys;
use crate::proto::MsgId;
use parking_lot::Mutex;
use std::collections::{HashMap, HashSet};

/// Key asks sent to a station before its waiting lines are given up.
pub const KEY_ASKS: u8 = 3;
/// Least gap between two key frames we send one station, so a burst of
/// lines we cannot open, or a burst of asks, is answered once.
pub const KEY_FRAME_GAP_S: u32 = 20;

/// A line typed while we had no key for its station.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitingLine {
    /// The chat window that typed it, so its marks land on its line.
    pub client: u64,
    pub text: String,
}

#[derive(Debug, Default)]
struct Wait {
    lines: Vec<WaitingLine>,
    asks: u8,
    next_ask: u32,
}

/// A sealed line we sent, kept until it is answered, so it can go again
/// sealed with a new key if the far station's key changes.
#[derive(Debug, Clone)]
struct Sent {
    peer: String,
    text: String,
    client: u64,
    at: u32,
}

/// A sealed line to send again with a new key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unanswered {
    /// The ids it went under (one per piece of a long line).
    pub ids: Vec<MsgId>,
    pub text: String,
    /// The chat window that typed it.
    pub client: u64,
}

/// What to do about a station's waiting lines this tick.
#[derive(Debug, PartialEq, Eq)]
pub enum WaitStep {
    /// Send another key ask now (this is ask number `n`, from 1).
    Ask(u8),
    /// Every ask went unanswered: these lines are not sent.
    GiveUp(Vec<WaitingLine>),
}

pub struct SealState {
    pub keys: SealKeys,
    waits: Mutex<HashMap<String, Wait>>,
    sent: Mutex<HashMap<MsgId, Sent>>,
    key_sent: Mutex<HashMap<String, u32>>,
    /// Stations already told "your replies go plain" this run.
    told_plain: Mutex<HashSet<String>>,
}

impl SealState {
    pub fn new(keys: SealKeys) -> Self {
        Self {
            keys,
            waits: Mutex::new(HashMap::new()),
            sent: Mutex::new(HashMap::new()),
            key_sent: Mutex::new(HashMap::new()),
            told_plain: Mutex::new(HashSet::new()),
        }
    }

    /// True the first time this run an encrypted line from `peer` arrives
    /// while our own replies to it go plain: say so once, not on every line.
    pub fn tell_plain_once(&self, peer: &str) -> bool {
        self.told_plain.lock().insert(peer.to_ascii_uppercase())
    }

    /// Our padlock for `peer` was closed: tell again if it opens later.
    pub fn forget_plain(&self, peer: &str) {
        self.told_plain.lock().remove(&peer.to_ascii_uppercase());
    }

    /// Hold `line` until `peer` sends its key. True when this is the first
    /// line waiting for that station, so the caller sends the first ask.
    pub fn hold(&self, peer: &str, line: WaitingLine) -> bool {
        let mut g = self.waits.lock();
        let w = g.entry(peer.to_ascii_uppercase()).or_default();
        let first = w.lines.is_empty();
        w.lines.push(line);
        first
    }

    pub fn is_waiting(&self, peer: &str) -> bool {
        self.waits
            .lock()
            .get(&peer.to_ascii_uppercase())
            .is_some_and(|w| !w.lines.is_empty())
    }

    /// `peer`'s key arrived: the lines that waited for it, in typed order.
    pub fn release(&self, peer: &str) -> Vec<WaitingLine> {
        self.waits
            .lock()
            .remove(&peer.to_ascii_uppercase())
            .map(|w| w.lines)
            .unwrap_or_default()
    }

    /// Note that ask number `n` went to `peer`; the next one is due at `next`.
    pub fn asked(&self, peer: &str, next: u32) {
        let mut g = self.waits.lock();
        if let Some(w) = g.get_mut(&peer.to_ascii_uppercase()) {
            w.asks = w.asks.saturating_add(1);
            w.next_ask = next;
        }
    }

    /// The stations whose waiting lines need something done at `now`.
    pub fn due(&self, now: u32) -> Vec<(String, WaitStep)> {
        let mut g = self.waits.lock();
        let mut out = Vec::new();
        let mut gone = Vec::new();
        for (peer, w) in g.iter() {
            if w.lines.is_empty() || now < w.next_ask {
                continue;
            }
            if w.asks >= KEY_ASKS {
                gone.push(peer.clone());
            } else {
                out.push((peer.clone(), WaitStep::Ask(w.asks + 1)));
            }
        }
        for peer in gone {
            if let Some(w) = g.remove(&peer) {
                out.push((peer, WaitStep::GiveUp(w.lines)));
            }
        }
        out
    }

    /// May we send `peer` a key frame now? Notes the time when we may.
    pub fn may_send_key(&self, peer: &str, now: u32) -> bool {
        let mut g = self.key_sent.lock();
        let peer = peer.to_ascii_uppercase();
        if g.get(&peer)
            .is_some_and(|t| now.saturating_sub(*t) < KEY_FRAME_GAP_S)
        {
            return false;
        }
        g.insert(peer, now);
        true
    }

    /// Remember a sealed line we keyed, until it is answered.
    pub fn sent(&self, id: MsgId, peer: &str, text: &str, client: u64, now: u32) {
        let mut g = self.sent.lock();
        // Lines older than a day are long given up.
        g.retain(|_, s| now.saturating_sub(s.at) < 86_400);
        g.insert(
            id,
            Sent {
                peer: peer.to_ascii_uppercase(),
                text: text.to_string(),
                client,
                at: now,
            },
        );
    }

    /// The line was answered (or given up): nothing to resend.
    pub fn done(&self, id: &MsgId) {
        self.sent.lock().remove(id);
    }

    /// `peer`'s key changed: the sealed lines still waiting for an answer,
    /// to send again with the new key. Each text once, in the order keyed.
    pub fn take_unanswered(&self, peer: &str) -> Vec<Unanswered> {
        let peer = peer.to_ascii_uppercase();
        let mut g = self.sent.lock();
        let mut mine: Vec<(MsgId, Sent)> = g
            .iter()
            .filter(|(_, s)| s.peer == peer)
            .map(|(id, s)| (*id, s.clone()))
            .collect();
        for (id, _) in &mine {
            g.remove(id);
        }
        mine.sort_by_key(|(id, s)| (s.at, id.0));
        let mut out: Vec<Unanswered> = Vec::new();
        for (id, s) in mine {
            match out.iter_mut().find(|u| u.text == s.text) {
                Some(u) => u.ids.push(id),
                None => out.push(Unanswered {
                    ids: vec![id],
                    text: s.text,
                    client: s.client,
                }),
            }
        }
        out
    }
}

/// Words shown in the direct chat. One place, so the desktop app, the Pi
/// page, Android and WeeChat all say the same thing.
pub mod words {
    pub fn swapping(peer: &str) -> String {
        format!("\u{1f512} Swapping encryption keys with {peer}. Your message goes as soon as {peer} answers.")
    }

    pub fn swapped(peer: &str) -> String {
        format!("\u{1f512} Keys swapped with {peer}. Direct messages are now encrypted.")
    }

    pub fn gave_up(peer: &str, lines: usize) -> String {
        let what = if lines == 1 { "Message" } else { "Messages" };
        format!(
            "{what} not sent: {peer} didn't answer the key swap (out of range, or not updated yet). \
             Turn off the padlock to send without encryption."
        )
    }

    pub fn changed(peer: &str) -> String {
        format!("\u{1f511} {peer}'s encryption key changed (a new install or a new device).")
    }

    pub fn resent(peer: &str) -> String {
        format!("\u{1f512} Sending your unanswered messages to {peer} again with the new key.")
    }

    pub fn unopened(peer: &str) -> String {
        format!("\u{1f512} A message from {peer} could not be opened. Swapping keys again; it will come through on {peer}'s next try.")
    }

    pub fn file_needs_keys(peer: &str) -> String {
        format!(
            "this chat is encrypted and keys with {peer} are not swapped yet: send {peer} a message first, then the file"
        )
    }

    /// Shown to the receiver of an encrypted line whose own padlock is off:
    /// encryption is per sender, each operator decides for their own TX.
    pub fn replies_plain(peer: &str) -> String {
        format!(
            "\u{1f512} {peer} is sending you encrypted messages. Your replies still go as plain text: \
             switch on the padlock in this chat to encrypt yours too."
        )
    }

    pub fn padlock(peer: &str, on: bool) -> String {
        if on {
            format!("\u{1f512} Encryption on for {peer}.")
        } else {
            format!("\u{1f513} Encryption off for {peer}. Messages go as plain text.")
        }
    }

    pub const NEEDS_WARNING: &str =
        "Encryption is not switched on for this station yet: accept the warning in Setup first.";

    /// The warning the user must accept before anything seals.
    pub const WARNING: &str = "Encryption may be illegal on your band. Amateur licences in the UK, the US and most \
        countries forbid messages that hide their meaning. Only switch this on where your licence and band \
        rules allow it. You are responsible for how you use it.";
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::IdentityKeys;

    fn state() -> SealState {
        SealState::new(SealKeys::from_identity(&IdentityKeys::generate()))
    }

    fn line(t: &str) -> WaitingLine {
        WaitingLine {
            client: 1,
            text: t.into(),
        }
    }

    #[test]
    fn lines_wait_for_the_key_then_go_in_order() {
        let s = state();
        assert!(s.hold("g0abc", line("one")));
        assert!(!s.hold("G0ABC", line("two")));
        assert!(s.is_waiting("G0ABC"));
        assert_eq!(s.release("G0ABC"), vec![line("one"), line("two")]);
        assert!(!s.is_waiting("G0ABC"));
    }

    #[test]
    fn asks_stop_after_three_and_the_lines_are_given_up() {
        let s = state();
        s.hold("G0ABC", line("hi"));
        assert_eq!(s.due(100), vec![("G0ABC".into(), WaitStep::Ask(1))]);
        s.asked("G0ABC", 130);
        assert!(s.due(120).is_empty());
        assert_eq!(s.due(130), vec![("G0ABC".into(), WaitStep::Ask(2))]);
        s.asked("G0ABC", 160);
        s.asked("G0ABC", 190);
        assert_eq!(
            s.due(190),
            vec![("G0ABC".into(), WaitStep::GiveUp(vec![line("hi")]))]
        );
        assert!(!s.is_waiting("G0ABC"));
    }

    #[test]
    fn the_plain_replies_note_shows_once_per_station() {
        let s = state();
        assert!(s.tell_plain_once("g0abc"));
        assert!(!s.tell_plain_once("G0ABC"));
        assert!(s.tell_plain_once("M7XYZ"));
        s.forget_plain("G0ABC");
        assert!(s.tell_plain_once("G0ABC"));
    }

    #[test]
    fn key_frames_to_one_station_are_spaced() {
        let s = state();
        assert!(s.may_send_key("G0ABC", 100));
        assert!(!s.may_send_key("G0ABC", 110));
        assert!(s.may_send_key("M7XYZ", 110));
        assert!(s.may_send_key("G0ABC", 120));
    }

    #[test]
    fn unanswered_lines_come_back_once_per_text() {
        let s = state();
        let id = |n: u8| MsgId([n; 8]);
        s.sent(id(1), "G0ABC", "first", 4, 10);
        s.sent(id(2), "G0ABC", "second", 4, 11);
        s.sent(id(3), "G0ABC", "second", 4, 11);
        s.sent(id(4), "M7XYZ", "other", 4, 12);
        s.done(&id(1));
        let back = s.take_unanswered("g0abc");
        assert_eq!(
            back,
            vec![Unanswered {
                ids: vec![id(2), id(3)],
                text: "second".to_string(),
                client: 4,
            }]
        );
        assert!(s.take_unanswered("G0ABC").is_empty());
        assert_eq!(s.take_unanswered("M7XYZ").len(), 1);
    }
}
