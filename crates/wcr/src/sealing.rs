//! SPDX-License-Identifier: Apache-2.0
//! Bookkeeping for sealed (encrypted) direct chats: lines waiting for the
//! other station's key, sealed lines not yet answered, and when we last sent
//! each station a key frame. The air work lives in `node.rs`; the crypto in
//! [`crate::proto::seal`].

use crate::proto::seal::SealKeys;
use crate::proto::MsgId;
use parking_lot::Mutex;
use std::collections::{BTreeMap, HashMap, HashSet};

/// Key asks sent to a station before its waiting lines are given up.
pub const KEY_ASKS: u8 = 3;
/// Least gap between two key frames we send one station, so a burst of
/// lines we cannot open, or a burst of asks, is answered once.
pub const KEY_FRAME_GAP_S: u32 = 20;
/// How long the apps show "keys swapped" before the chat unlocks.
pub const PROVEN_SHOWN_S: u32 = 3;

/// A line typed while we had no key for its station.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitingLine {
    /// The chat window that typed it, so its marks land on its line.
    pub client: u64,
    pub text: String,
}

/// A key swap under way: started by the padlock, or by a line typed
/// before we had the other station's key.
#[derive(Debug, Default)]
struct Wait {
    lines: Vec<WaitingLine>,
    asks: u8,
    next_ask: u32,
    /// The last ask we sent, to tell "asking" (still going out) from
    /// "waiting" (on the air, waiting for the answer).
    ask_id: Option<MsgId>,
    /// When the last ask was sent.
    asked_at: u32,
}

/// Where a key swap with one station stands, for the apps' lock bar.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SwapView {
    /// `asking` (our ask is going out), `waiting` (sent, no answer yet),
    /// `proven` (their key came, the chat unlocks) or `failed`.
    pub state: String,
    /// The try under way (1 to `of`), or the tries made once failed.
    pub tries: u8,
    pub of: u8,
    /// When the next try goes, while waiting (unix seconds).
    pub next_at: u32,
    /// When this state began (unix seconds): for `waiting`, when the last
    /// ask went.
    pub since: u32,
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
    /// Swaps that got no answer, and when they ended. The chat stays
    /// locked until Try again or the padlock goes off.
    failed: Mutex<HashMap<String, (u8, u32)>>,
    /// Swaps that just worked, and when, so the apps can show it.
    proven: Mutex<HashMap<String, u32>>,
    /// Lines dropped when the padlock went off, still to be told.
    dropped: Mutex<HashMap<String, usize>>,
}

impl SealState {
    pub fn new(keys: SealKeys) -> Self {
        Self {
            keys,
            waits: Mutex::new(HashMap::new()),
            sent: Mutex::new(HashMap::new()),
            key_sent: Mutex::new(HashMap::new()),
            told_plain: Mutex::new(HashSet::new()),
            failed: Mutex::new(HashMap::new()),
            proven: Mutex::new(HashMap::new()),
            dropped: Mutex::new(HashMap::new()),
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

    /// Start a key swap with `peer` (the padlock went on and we have no
    /// key yet). The first ask goes on the next tick. True when no swap
    /// was under way already.
    pub fn start(&self, peer: &str) -> bool {
        let peer = peer.to_ascii_uppercase();
        self.failed.lock().remove(&peer);
        self.proven.lock().remove(&peer);
        let mut g = self.waits.lock();
        if g.contains_key(&peer) {
            return false;
        }
        g.insert(peer, Wait::default());
        true
    }

    /// Hold `line` until `peer` sends its key. True when no swap with that
    /// station was under way, so the caller says the line waits.
    pub fn hold(&self, peer: &str, line: WaitingLine) -> bool {
        let peer = peer.to_ascii_uppercase();
        self.failed.lock().remove(&peer);
        let mut g = self.waits.lock();
        let first = !g.contains_key(&peer);
        g.entry(peer).or_default().lines.push(line);
        first
    }

    pub fn is_waiting(&self, peer: &str) -> bool {
        self.waits.lock().contains_key(&peer.to_ascii_uppercase())
    }

    /// `peer`'s key arrived. `None` when no swap was under way, otherwise
    /// the lines that waited for it, in typed order.
    pub fn release(&self, peer: &str, now: u32) -> Option<Vec<WaitingLine>> {
        let peer = peer.to_ascii_uppercase();
        let failed = self.failed.lock().remove(&peer).is_some();
        let w = self.waits.lock().remove(&peer);
        if w.is_none() && !failed {
            return None;
        }
        self.proven.lock().insert(peer, now);
        Some(w.map(|w| w.lines).unwrap_or_default())
    }

    /// The padlock went off: stop any swap with `peer`. The lines that
    /// waited for its key, which are not sent.
    pub fn cancel(&self, peer: &str) -> Vec<WaitingLine> {
        let peer = peer.to_ascii_uppercase();
        self.failed.lock().remove(&peer);
        self.proven.lock().remove(&peer);
        self.waits
            .lock()
            .remove(&peer)
            .map(|w| w.lines)
            .unwrap_or_default()
    }

    /// [`Self::cancel`], keeping only how many lines it dropped, for
    /// [`Self::take_dropped`].
    pub fn cancel_keep_count(&self, peer: &str) {
        let n = self.cancel(peer).len();
        if n > 0 {
            self.dropped.lock().insert(peer.to_ascii_uppercase(), n);
        }
    }

    /// How many waiting lines the last cancel for `peer` dropped.
    pub fn take_dropped(&self, peer: &str) -> usize {
        self.dropped
            .lock()
            .remove(&peer.to_ascii_uppercase())
            .unwrap_or(0)
    }

    /// Note that an ask went to `peer` at `now` as frame `id`; the next
    /// one is due at `next`.
    pub fn asked(&self, peer: &str, now: u32, next: u32, id: Option<MsgId>) {
        let mut g = self.waits.lock();
        if let Some(w) = g.get_mut(&peer.to_ascii_uppercase()) {
            w.asks = w.asks.saturating_add(1);
            w.next_ask = next;
            w.ask_id = id;
            w.asked_at = now;
        }
    }

    /// Where every swap stands at `now`, for the apps. `on_its_way` says
    /// whether a frame is still queued for the radio or going out.
    pub fn view(&self, now: u32, on_its_way: impl Fn(MsgId) -> bool) -> BTreeMap<String, SwapView> {
        let mut out = BTreeMap::new();
        for (peer, w) in self.waits.lock().iter() {
            let going = w.asks == 0 || w.ask_id.is_some_and(&on_its_way);
            out.insert(
                peer.clone(),
                SwapView {
                    state: if going { "asking" } else { "waiting" }.into(),
                    tries: if going { w.asks + 1 } else { w.asks }.clamp(1, KEY_ASKS),
                    of: KEY_ASKS,
                    next_at: w.next_ask,
                    since: w.asked_at,
                },
            );
        }
        for (peer, (tries, at)) in self.failed.lock().iter() {
            out.insert(
                peer.clone(),
                SwapView {
                    state: "failed".into(),
                    tries: *tries,
                    of: KEY_ASKS,
                    next_at: 0,
                    since: *at,
                },
            );
        }
        let mut proven = self.proven.lock();
        proven.retain(|_, at| now.saturating_sub(*at) < PROVEN_SHOWN_S);
        for (peer, at) in proven.iter() {
            out.insert(
                peer.clone(),
                SwapView {
                    state: "proven".into(),
                    tries: 0,
                    of: KEY_ASKS,
                    next_at: 0,
                    since: *at,
                },
            );
        }
        out
    }

    /// The stations whose waiting lines need something done at `now`.
    pub fn due(&self, now: u32) -> Vec<(String, WaitStep)> {
        let mut g = self.waits.lock();
        let mut out = Vec::new();
        let mut gone = Vec::new();
        for (peer, w) in g.iter() {
            if now < w.next_ask {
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
                self.failed.lock().insert(peer.clone(), (w.asks, now));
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

    pub fn swapped(peer: &str, code: &str) -> String {
        format!("\u{1f512} Keys swapped with {peer}, key code {code}. Direct messages are now encrypted.")
    }

    /// The padlock went on and keys are not swapped yet.
    pub fn locked(peer: &str) -> String {
        format!(
            "\u{1f512} Encryption on for {peer}. The chat is locked until your keys are swapped."
        )
    }

    /// A swap the padlock started got no answer.
    pub fn no_answer(peer: &str) -> String {
        format!(
            "No answer from {peer} to the key swap after 3 tries (out of range, or not updated yet). \
             Try again, or turn off the padlock to send unencrypted."
        )
    }

    /// The padlock went off while lines waited for the key.
    pub fn dropped(lines: usize) -> String {
        let what = if lines == 1 { "message" } else { "messages" };
        format!("{lines} waiting {what} not sent.")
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
            "\u{1f512} {peer} is sending you encrypted messages. Your replies still go unencrypted: \
             switch on the padlock in this chat to encrypt yours too."
        )
    }

    pub fn padlock(peer: &str, on: bool) -> String {
        if on {
            format!("\u{1f512} Encryption on for {peer}.")
        } else {
            format!("\u{1f513} Encryption off for {peer}. Messages go unencrypted.")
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
        assert_eq!(s.release("G0ABC", 5), Some(vec![line("one"), line("two")]));
        assert!(!s.is_waiting("G0ABC"));
        assert_eq!(s.release("G0ABC", 6), None);
    }

    #[test]
    fn asks_stop_after_three_and_the_lines_are_given_up() {
        let s = state();
        s.hold("G0ABC", line("hi"));
        assert_eq!(s.due(100), vec![("G0ABC".into(), WaitStep::Ask(1))]);
        s.asked("G0ABC", 100, 130, None);
        assert!(s.due(120).is_empty());
        assert_eq!(s.due(130), vec![("G0ABC".into(), WaitStep::Ask(2))]);
        s.asked("G0ABC", 130, 160, None);
        s.asked("G0ABC", 160, 190, None);
        assert_eq!(
            s.due(190),
            vec![("G0ABC".into(), WaitStep::GiveUp(vec![line("hi")]))]
        );
        assert!(!s.is_waiting("G0ABC"));
        assert_eq!(s.view(190, |_| false)["G0ABC"].state, "failed");
    }

    #[test]
    fn the_padlock_starts_a_swap_the_apps_can_follow() {
        let s = state();
        assert!(s.start("g4qax"));
        assert!(!s.start("G4QAX"));
        let v = s.view(100, |_| false);
        assert_eq!((v["G4QAX"].state.as_str(), v["G4QAX"].tries), ("asking", 1));
        // A swap with no lines still asks, and still gives up.
        assert_eq!(s.due(100), vec![("G4QAX".into(), WaitStep::Ask(1))]);
        let ask = MsgId([7; 8]);
        s.asked("G4QAX", 100, 130, Some(ask));
        assert_eq!(s.view(101, |id| id == ask)["G4QAX"].state, "asking");
        let v = s.view(110, |_| false);
        assert_eq!(
            (
                v["G4QAX"].state.as_str(),
                v["G4QAX"].tries,
                v["G4QAX"].next_at
            ),
            ("waiting", 1, 130)
        );
        s.asked("G4QAX", 130, 160, None);
        s.asked("G4QAX", 160, 190, None);
        assert_eq!(s.due(190), vec![("G4QAX".into(), WaitStep::GiveUp(vec![]))]);
        let v = s.view(190, |_| false);
        assert_eq!((v["G4QAX"].state.as_str(), v["G4QAX"].tries), ("failed", 3));
        // Their key turning up late still unlocks the chat.
        assert_eq!(s.release("G4QAX", 200), Some(vec![]));
        assert_eq!(s.view(201, |_| false)["G4QAX"].state, "proven");
        assert!(s.view(200 + PROVEN_SHOWN_S, |_| false).is_empty());
    }

    #[test]
    fn turning_the_padlock_off_stops_the_swap() {
        let s = state();
        s.start("G4QAX");
        s.hold("G4QAX", line("hi"));
        assert_eq!(s.cancel("g4qax"), vec![line("hi")]);
        assert!(s.view(1, |_| false).is_empty());
        assert!(s.due(1).is_empty());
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
