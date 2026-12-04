//! SPDX-License-Identifier: Apache-2.0
//! Slash-command catalogue for the desktop GUI picker.

#[derive(Clone, Copy)]
struct Cmd {
    name: &'static str,
    usage: &'static str,
    summary: &'static str,
    args: &'static [Arg],
    send_bare: bool,
}

#[derive(Clone, Copy)]
struct Arg {
    value: &'static str,
    hint: &'static str,
}

#[derive(Debug, Clone)]
pub struct Suggestion {
    pub label: String,
    pub hint: String,
    pub insert: String,
    pub send_now: bool,
    /// The word the picker types after `insert` and selects, so the user
    /// can type over it (`CALLSIGN`, `#room`). None for no placeholder.
    pub fill: Option<&'static str>,
    /// The argument is a callsign: in a direct chat it is filled with that
    /// chat's station instead of `fill` (Tobias 2026-12-04).
    pub call: bool,
}

/// What the picker types after a command name: a placeholder, and whether
/// the argument is a callsign. Only commands whose argument is free text;
/// the ones with a list of choices show that list instead.
fn fill_for(name: &str) -> (Option<&'static str>, bool) {
    match name {
        "invite" | "mute" | "rangetest" => (Some("CALLSIGN"), true),
        // CALL is optional here: filled only in a direct chat.
        "report" | "wx" => (None, true),
        "join" => (Some("#room"), false),
        _ => (None, false),
    }
}

const MODE_ARGS: &[Arg] = &[
    Arg {
        value: "internet",
        hint: "Chat with no radio. This computer talks to the hub.",
    },
    Arg {
        value: "internet-radio",
        hint: "Radio plus the hub. This computer is a gateway.",
    },
    Arg {
        value: "radio",
        hint: "Radio chat only. A gateway must leave it on the radio. Asks to confirm.",
    },
    Arg {
        value: "radio-plus",
        hint: "Radio chat only. A gateway that hears you may forward it.",
    },
];

const PRESET_ARGS: &[Arg] = &[
    Arg {
        value: "vhf-fm",
        hint: "VHF/UHF FM, clean local links",
    },
    Arg {
        value: "vhf-fast",
        hint: "VHF/UHF FM, strong local links (QAM16)",
    },
    Arg {
        value: "hf-good",
        hint: "Good HF SSB path",
    },
    Arg {
        value: "hf-poor",
        hint: "Fading HF / NVIS",
    },
    Arg {
        value: "hf-weak",
        hint: "Very weak HF (RDM-300S)",
    },
    Arg {
        value: "hf-deep",
        hint: "Deep-fade HF backup (MFSK-32R)",
    },
    Arg {
        value: "vox-safe",
        hint: "VOX audio cable: RDM-600S + long lead",
    },
    Arg {
        value: "afsk-1200",
        hint: "Radio's own KISS TNC (VR-N76, UV-PRO), fixed",
    },
];

const PTT_ARGS: &[Arg] = &[
    Arg {
        value: "vox",
        hint: "Radio VOX keys from PC audio",
    },
    Arg {
        value: "digirig",
        hint: "Digirig serial PTT (RTS)",
    },
    Arg {
        value: "cm108",
        hint: "CM108 GPIO PTT",
    },
    Arg {
        value: "rigctl",
        hint: "Hamlib rigctld CAT PTT",
    },
    Arg {
        value: "hamlib",
        hint: "CAT PTT straight to the radio (supported radios)",
    },
    Arg {
        value: "none",
        hint: "Do not key a radio",
    },
];

const THEME_ARGS: &[Arg] = &[
    Arg {
        value: "tron",
        hint: "Indigo / orange (default)",
    },
    Arg {
        value: "hacker",
        hint: "Green terminal",
    },
    Arg {
        value: "terminal",
        hint: "Plain terminal colours",
    },
];

const GROUP_ARGS: &[Arg] = &[
    Arg {
        value: "list",
        hint: "Show groups",
    },
    Arg {
        value: "create",
        hint: "create <name> <CALLSIGN…>",
    },
    Arg {
        value: "invite",
        hint: "invite <name> <CALLSIGN>",
    },
    Arg {
        value: "members",
        hint: "members <name>",
    },
    Arg {
        value: "leave",
        hint: "leave <name>",
    },
];

const PRIO_ARGS: &[Arg] = &[
    Arg {
        value: "routine",
        hint: "Normal traffic (TTL 3)",
    },
    Arg {
        value: "priority",
        hint: "Faster relays (TTL 4)",
    },
    Arg {
        value: "emergency",
        hint: "Highest: double TX on RF (TTL 5)",
    },
];

const COMMANDS: &[Cmd] = &[
    Cmd {
        name: "help",
        usage: "/help",
        summary: "List station commands",
        args: &[],
        send_bare: true,
    },
    Cmd {
        name: "status",
        usage: "/status",
        summary: "Mode, audio, queue, hub",
        args: &[],
        send_bare: true,
    },
    Cmd {
        name: "mode",
        usage: "/mode internet|internet-radio|radio|radio-plus",
        summary: "How this station sends",
        args: MODE_ARGS,
        send_bare: false,
    },
    Cmd {
        name: "tower",
        usage: "/tower on|off",
        summary: "Map pin as a tower (internet-radio)",
        args: &[
            Arg {
                value: "on",
                hint: "Tower and frequency on the public map",
            },
            Arg {
                value: "off",
                hint: "Normal station mark",
            },
        ],
        send_bare: false,
    },
    Cmd {
        name: "duty",
        usage: "/duty handheld|mobile|base",
        summary: "Rests between long blocks of TX, for the radio type",
        args: &[
            Arg {
                value: "handheld",
                hint: "20 s rest after each 2 min mail block (default)",
            },
            Arg {
                value: "mobile",
                hint: "10 s rest after each block",
            },
            Arg {
                value: "base",
                hint: "No rests, for a cooled rig",
            },
        ],
        send_bare: false,
    },
    Cmd {
        name: "btfast",
        usage: "/btfast on|off",
        summary: "Experimental: offer vhf-fast on a Bluetooth audio radio",
        args: &[
            Arg {
                value: "on",
                hint: "Untested over Bluetooth; may fall back to slower modes",
            },
            Arg {
                value: "off",
                hint: "As before: vhf-fast refused over Bluetooth (default)",
            },
        ],
        send_bare: true,
    },
    Cmd {
        name: "filesend",
        usage: "/filesend auto|burst|pieces",
        summary: "How a file in a direct chat goes out",
        args: &[
            Arg {
                value: "auto",
                hint: "Burst on vhf-fast, pieces elsewhere",
            },
            Arg {
                value: "burst",
                hint: "Every piece back to back, one report",
            },
            Arg {
                value: "pieces",
                hint: "One piece at a time, weak links",
            },
        ],
        send_bare: true,
    },
    Cmd {
        name: "gateway",
        usage: "/gateway chat-and-mail|mail-only",
        summary: "What this gateway keys for other stations (internet-radio)",
        args: &[
            Arg {
                value: "chat-and-mail",
                hint: "Relay chat and mail over the air",
            },
            Arg {
                value: "mail-only",
                hint: "Hear and show chat, key only mail",
            },
        ],
        send_bare: true,
    },
    Cmd {
        name: "preset",
        usage: "/preset vhf-fm|vhf-fast|hf-good|hf-poor|hf-weak|hf-deep|vox-safe|afsk-1200",
        summary: "Modem waveform",
        args: PRESET_ARGS,
        send_bare: false,
    },
    Cmd {
        name: "traffic",
        usage: "/traffic [N]",
        summary: "Every frame heard or sent on air (read only)",
        args: &[],
        send_bare: true,
    },
    Cmd {
        name: "level",
        usage: "/level [rx|tx <dB>]",
        summary: "Receive gain and transmit level",
        args: &[
            Arg {
                value: "rx",
                hint: "RX gain in dB: the sound card's mixer, or Bluetooth audio",
            },
            Arg {
                value: "tx",
                hint: "TX level in dB, down to -40 (-26 on Windows); only turns down",
            },
        ],
        send_bare: true,
    },
    Cmd {
        name: "ptt",
        usage: "/ptt vox|digirig|cm108|rigctl|none",
        summary: "How the radio is keyed",
        args: PTT_ARGS,
        send_bare: false,
    },
    Cmd {
        name: "queue",
        usage: "/queue",
        summary: "Messages waiting to send",
        args: &[],
        send_bare: true,
    },
    Cmd {
        name: "net",
        usage: "/net",
        summary: "Who checked in",
        args: &[],
        send_bare: true,
    },
    Cmd {
        name: "form",
        usage: "/form ics213|radiogram <target> key=value …",
        summary: "Send ICS-213 or radiogram form",
        args: &[],
        send_bare: false,
    },
    Cmd {
        name: "report",
        usage: "/report [CALL] | /report auto on|off",
        summary: "Signal report: how well CALL (or this private tab) hears you (not weather)",
        args: &[],
        send_bare: false,
    },
    Cmd {
        name: "rangetest",
        usage: "/rangetest CALL [seconds] | off",
        summary: "Range test: probe CALL every 30 s (or 30-600 s) and log GPS position and signal both ways",
        args: &[Arg {
            value: "off",
            hint: "Stop the range test and keep its log",
        }],
        send_bare: false,
    },
    Cmd {
        name: "file",
        usage: "/file [CALL] path",
        summary: "Send a small file to one station, VHF/UHF only (4 KB; a picture is shrunk to 8 KB on vhf-fast)",
        args: &[],
        send_bare: false,
    },
    Cmd {
        name: "wx",
        usage: "/wx [CALL]",
        summary: "Weather for your grid (not a signal report); CALL gets it privately",
        args: &[],
        send_bare: true,
    },
    Cmd {
        name: "snr",
        usage: "/snr on|off",
        summary: "SNR next to radio lines",
        args: &[
            Arg {
                value: "on",
                hint: "Show the SNR each radio line was decoded at",
            },
            Arg {
                value: "off",
                hint: "Hide it",
            },
        ],
        send_bare: false,
    },
    Cmd {
        name: "checkin",
        usage: "/checkin [note]",
        summary: "Mark yourself present",
        args: &[],
        send_bare: true,
    },
    Cmd {
        name: "freq",
        usage: "/freq [MHz or kHz]",
        summary: "Show or set this station's frequency",
        args: &[],
        send_bare: true,
    },
    Cmd {
        name: "prio",
        usage: "/prio [routine|priority|emergency]",
        summary: "Channel default priority (synced)",
        args: PRIO_ARGS,
        send_bare: true,
    },
    Cmd {
        name: "qsy",
        usage: "/qsy [MHz]",
        summary: "Change frequency (CAT if available)",
        args: &[],
        send_bare: true,
    },
    Cmd {
        name: "join",
        usage: "/join #channel",
        summary: "Open or create a chat channel",
        args: &[],
        send_bare: false,
    },
    Cmd {
        name: "invite",
        usage: "/invite CALLSIGN",
        summary: "Invite a station to this channel",
        args: &[],
        send_bare: false,
    },
    Cmd {
        name: "part",
        usage: "/part",
        summary: "Leave this channel (this computer only)",
        args: &[],
        send_bare: true,
    },
    Cmd {
        name: "leave",
        usage: "/leave",
        summary: "Leave this channel (this computer only)",
        args: &[],
        send_bare: true,
    },
    Cmd {
        name: "group",
        usage: "/group list|create|members|invite|leave",
        summary: "Named callsign lists",
        args: GROUP_ARGS,
        send_bare: false,
    },
    Cmd {
        name: "trace",
        usage: "/trace <msgid>",
        summary: "Where a message travelled",
        args: &[],
        send_bare: false,
    },
    Cmd {
        name: "clear",
        usage: "/clear",
        summary: "Clear this channel on this computer",
        args: &[],
        send_bare: true,
    },
    Cmd {
        name: "history",
        usage: "/history purge [target]",
        summary: "Delete stored messages",
        args: &[Arg {
            value: "purge",
            hint: "purge [callsign]",
        }],
        send_bare: false,
    },
    Cmd {
        name: "mute",
        usage: "/mute <callsign>",
        summary: "Hide a station",
        args: &[],
        send_bare: false,
    },
    Cmd {
        name: "theme",
        usage: "/theme tron|hacker|terminal",
        summary: "TUI colours (GUI stays indigo)",
        args: THEME_ARGS,
        send_bare: false,
    },
    Cmd {
        name: "modem",
        usage: "/modem",
        summary: "KISS address",
        args: &[],
        send_bare: true,
    },
    Cmd {
        name: "update",
        usage: "/update",
        summary: "How to apply a software update",
        args: &[],
        send_bare: true,
    },
];

/// Turn a typed `/…` line into the IRC `RADIO` argument string.
pub fn to_radio_args(raw: &str) -> Option<String> {
    let t = raw.trim();
    if !t.starts_with('/') {
        return None;
    }
    let rest = t[1..].trim();
    let rest = rest
        .strip_prefix("radio ")
        .or_else(|| rest.strip_prefix("RADIO "))
        .unwrap_or(rest);
    if rest.is_empty() || rest.eq_ignore_ascii_case("radio") {
        return Some("help".into());
    }
    let head = rest
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if matches!(
        head.as_str(),
        "join" | "j" | "part" | "leave" | "invite" | "prio" | "priority"
    ) {
        return None;
    }
    Some(rest.to_string())
}

/// Packed group dest is 8 characters (same as a callsign). Longer names
/// silently became a different room on the air (`compatriots` → `compatri`).
pub const CHANNEL_NAME_MAX: usize = 8;

/// Letters, digits, and `-`, lowercased, without a length cut.
pub fn channel_stem(raw: &str) -> String {
    raw.trim()
        .trim_start_matches('#')
        .trim_start_matches('&')
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect::<String>()
        .to_ascii_lowercase()
}

/// Packed group dests are 8 characters. A longer name used to be cut on the
/// air, so receivers were sitting in a different room.
pub fn channel_limit_error(raw: &str) -> Option<String> {
    let stem = channel_stem(raw);
    if stem.len() > CHANNEL_NAME_MAX {
        Some(format!(
            "Group names are at most {CHANNEL_NAME_MAX} characters ({stem} is {}).",
            stem.len()
        ))
    } else {
        None
    }
}

/// A line of `members` stations needs `members - 1` hops to reach the far end.
pub fn group_hop_warning(members: usize, hops: u8) -> Option<String> {
    if members >= 2 && members - 1 > hops as usize {
        Some(format!(
            "This group lists {members} stations and only travels {hops} hops, so the far end of a line may not hear it."
        ))
    } else {
        None
    }
}

/// Eight-character form used only to fold rows written before names were refused.
pub fn legacy_packed_name(raw: &str) -> String {
    channel_stem(raw).chars().take(CHANNEL_NAME_MAX).collect()
}

pub fn legacy_packed_dest(raw: &str) -> String {
    legacy_packed_name(raw).to_ascii_uppercase()
}

/// Shown by the GUI before a line is turned into IRC.
pub fn line_error(raw: &str, channel: &str) -> Option<String> {
    let t = raw.trim();
    if t.is_empty() {
        return None;
    }
    if !t.starts_with('/') {
        return channel_limit_error(channel);
    }
    let rest = t[1..].trim();
    let rest = rest
        .strip_prefix("radio ")
        .or_else(|| rest.strip_prefix("RADIO "))
        .unwrap_or(rest);
    let (head, tail) = match rest.split_once(char::is_whitespace) {
        Some((h, a)) => (h.to_ascii_lowercase(), a.trim().to_string()),
        None => (rest.to_ascii_lowercase(), String::new()),
    };
    match head.as_str() {
        "join" | "j" => channel_limit_error(&tail),
        "invite" | "prio" | "priority" | "part" | "leave" => channel_limit_error(channel),
        "report" => report_error(&tail, channel),
        "rangetest" => rangetest_error(&tail),
        _ => None,
    }
}

const REPORT_USAGE: &str =
    "/report CALL asks that station for a signal report (in a private tab, /report alone asks that station). /report auto on|off";
const RANGETEST_USAGE: &str =
    "/rangetest CALL [seconds] probes CALL every 30 s (or 30-600 s). /rangetest off stops it";

fn is_private_tab(channel: &str) -> bool {
    !channel.is_empty() && !channel.starts_with(['#', '&'])
}

fn not_a_callsign(word: &str) -> bool {
    word.starts_with(['#', '&']) || crate::proto::Callsign::parse(word).is_err()
}

/// `/report` needs a station: a callsign, or a private tab to ask.
fn report_error(tail: &str, channel: &str) -> Option<String> {
    let mut words = tail.split_whitespace();
    match words.next() {
        None if is_private_tab(channel) => None,
        None => Some(format!("who to ask? {REPORT_USAGE}")),
        Some(a) if a.eq_ignore_ascii_case("auto") => match words.next() {
            Some(v) if v.eq_ignore_ascii_case("on") || v.eq_ignore_ascii_case("off") => None,
            _ => Some(format!("on or off? {REPORT_USAGE}")),
        },
        Some(call) if not_a_callsign(call) => {
            Some(format!("{call} is not a callsign. {REPORT_USAGE}"))
        }
        Some(_) => None,
    }
}

/// `/rangetest CALL [seconds]` needs a callsign and a gap of 30-600 s.
/// Bare `/rangetest` only shows the running test, so it may go.
fn rangetest_error(tail: &str) -> Option<String> {
    let mut words = tail.split_whitespace();
    let call = words.next()?;
    if call.eq_ignore_ascii_case("off") || call.eq_ignore_ascii_case("stop") {
        return None;
    }
    if not_a_callsign(call) {
        return Some(format!("{call} is not a callsign. {RANGETEST_USAGE}"));
    }
    let secs = words.next()?;
    crate::range_test::parse_every(secs).err()
}

pub fn normalize_channel(raw: &str) -> String {
    format!("#{}", channel_stem(raw))
}

/// Wire dest for a `#channel` (uppercase, at most [`CHANNEL_NAME_MAX`]).
pub fn channel_dest(raw: &str) -> String {
    normalize_channel(raw)
        .trim_start_matches('#')
        .to_ascii_uppercase()
}

/// Store / membership key: packed dest, lowercase, no `#`.
pub fn group_name(raw: &str) -> String {
    channel_dest(raw).to_ascii_lowercase()
}

pub fn is_bulletin(channel: &str) -> bool {
    channel.eq_ignore_ascii_case("#bulletin") || channel.eq_ignore_ascii_case("bulletin")
}

/// IRC channel mode. `#bulletin` is public (`+`). Every other channel is a
/// closed invite list (`+i`). Clients cannot change this.
pub fn channel_mode(channel: &str) -> &'static str {
    if is_bulletin(channel) {
        "+"
    } else {
        "+i"
    }
}

/// What `/invite` tells the sender about the notice.
/// `radio` is whether this station keys RF. `sent` is whether `send_chat` accepted it.
pub fn invite_over_air_reply(channel: &str, nick: &str, radio: bool, sent: bool) -> String {
    let ch = normalize_channel(channel);
    if is_bulletin(&ch) {
        return format!("{ch} is public. No over-air invite is sent.");
    }
    if !sent {
        return format!("no over-air notice sent to {nick} for {ch}");
    }
    if radio {
        format!("over-air notice sent to {nick} for {ch}")
    } else {
        format!("notice sent to {nick} for {ch} on the internet path (radio is off)")
    }
}

/// Hub-wide destinations: every connected session should receive these.
pub fn is_hub_broadcast(dest: &str) -> bool {
    let n = dest.trim().trim_start_matches('#').trim_start_matches('&');
    n.eq_ignore_ascii_case("BULLETIN") || n.eq_ignore_ascii_case("BEACON")
}

/// Human + wire body for a channel invite (also sent as a 1:1 PRIVMSG).
/// `inviter` is the station sending the invite, not the station being invited.
pub fn invite_notice(channel: &str, inviter: &str) -> String {
    let ch = normalize_channel(channel);
    let inviter = inviter.trim();
    if inviter.is_empty() {
        format!("You are invited to {ch} on WeeChat Radio. Join that channel to talk.")
    } else {
        format!("You are invited to {ch} ({inviter}) on WeeChat Radio. Join that channel to talk.")
    }
}

/// `:from INVITE nick #channel` (optional `@tags`).
pub fn parse_irc_invite(line: &str) -> Option<(String, String)> {
    let rest = if let Some(tagged) = line.strip_prefix('@') {
        tagged.find(" :").map(|i| &tagged[i + 1..]).unwrap_or(line)
    } else {
        line
    };
    let rest = rest.strip_prefix(':')?;
    let (prefix, cmd) = rest.split_once(' ')?;
    let rest = cmd.strip_prefix("INVITE ")?;
    let mut bits = rest.split_whitespace();
    bits.next()?;
    let raw = bits.next()?;
    if channel_limit_error(raw).is_some() {
        return None;
    }
    let ch = normalize_channel(raw);
    if ch.len() < 3 || is_bulletin(&ch) {
        return None;
    }
    let from = prefix.split('!').next().unwrap_or(prefix).to_string();
    Some((from, ch))
}

/// Pull `#channel` out of [`invite_notice`] (and the older wording without a nick).
pub fn parse_invite_text(text: &str) -> Option<String> {
    let mut t = text.trim();
    for prefix in ["[rf] ", "[lan] ", "[inet] ", "[net] "] {
        if let Some(rest) = t.strip_prefix(prefix) {
            t = rest;
            break;
        }
    }
    let rest = t.strip_prefix("You are invited to ")?;
    let raw = rest.split_whitespace().next()?;
    if channel_limit_error(raw).is_some() {
        return None;
    }
    let ch = normalize_channel(raw);
    if ch.len() < 3 || is_bulletin(&ch) {
        return None;
    }
    Some(ch)
}

/// Shown in the channel when a station leaves (not the RF control body).
pub fn leave_notice(channel: &str) -> String {
    format!("left {}", normalize_channel(channel))
}

pub fn parse_leave_text(text: &str) -> Option<String> {
    let mut t = text.trim();
    for prefix in ["[rf] ", "[lan] ", "[inet] ", "[net] "] {
        if let Some(rest) = t.strip_prefix(prefix) {
            t = rest;
            break;
        }
    }
    let rest = t.strip_prefix("left ")?;
    let ch = normalize_channel(rest.split_whitespace().next()?);
    if ch.len() < 3 || is_bulletin(&ch) {
        return None;
    }
    Some(ch)
}

/// Server notice `{CALL} left #channel`.
pub fn parse_peer_left_notice(text: &str) -> Option<(String, String)> {
    let (nick, rest) = text.trim().split_once(" left #")?;
    let nick = nick.trim();
    if nick.is_empty() || nick.contains(' ') {
        return None;
    }
    let ch = normalize_channel(rest);
    if ch.len() < 3 || is_bulletin(&ch) {
        return None;
    }
    Some((nick.to_string(), ch))
}

/// Turn a GUI line into one or more IRC commands (no trailing CRLF).
pub fn to_wire(raw: &str, channel: &str) -> Vec<String> {
    let t = raw.trim();
    if t.is_empty() {
        return Vec::new();
    }
    if !t.starts_with('/') {
        if channel_limit_error(channel).is_some() {
            return Vec::new();
        }
        let target = if channel.starts_with('#') || channel.starts_with('&') {
            normalize_channel(channel)
        } else {
            channel.to_string()
        };
        return vec![format!("PRIVMSG {target} :{t}")];
    }
    let rest = t[1..].trim();
    let rest = rest
        .strip_prefix("radio ")
        .or_else(|| rest.strip_prefix("RADIO "))
        .unwrap_or(rest);
    let (head, tail) = match rest.split_once(char::is_whitespace) {
        Some((h, a)) => (h.to_ascii_lowercase(), a.trim().to_string()),
        None => (rest.to_ascii_lowercase(), String::new()),
    };
    match head.as_str() {
        "join" | "j" => {
            if channel_limit_error(&tail).is_some() {
                return Vec::new();
            }
            let ch = normalize_channel(&tail);
            if ch.len() < 2 {
                return Vec::new();
            }
            vec![format!("JOIN {ch}")]
        }
        "clear" => {
            let target = if tail.is_empty() {
                channel.to_string()
            } else {
                let raw = tail.split_whitespace().next().unwrap_or("");
                if raw.starts_with('~') || raw.chars().any(|c| c.is_ascii_digit()) {
                    raw.to_ascii_uppercase()
                } else {
                    normalize_channel(raw)
                }
            };
            if target.is_empty() {
                return Vec::new();
            }
            vec![format!("RADIO clear {target}")]
        }
        "part" | "leave" => {
            if is_bulletin(channel) || channel_limit_error(channel).is_some() {
                return Vec::new();
            }
            vec![format!("PART {}", normalize_channel(channel))]
        }
        "invite" => {
            let nick = tail
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_ascii_uppercase();
            if nick.is_empty() || channel_limit_error(channel).is_some() {
                return Vec::new();
            }
            let ch = normalize_channel(channel);
            let g = group_name(&ch);
            vec![
                format!("RADIO group invite {g} {nick}"),
                format!("INVITE {nick} {ch}"),
            ]
        }
        // `/file path` in a private tab sends to that station; elsewhere,
        // or with a callsign first, `/file CALL path`.
        "file" => {
            let mut words = tail.split_whitespace();
            let first = words.next().unwrap_or("");
            let explicit = crate::proto::is_plausible_callsign(&first.to_ascii_uppercase())
                && words.next().is_some();
            let private = !channel.is_empty() && !channel.starts_with(['#', '&']);
            if tail.is_empty() {
                vec!["RADIO file".to_string()]
            } else if explicit || !private {
                vec![format!("RADIO file {tail}")]
            } else {
                vec![format!(
                    "RADIO file {} {tail}",
                    channel.to_ascii_uppercase()
                )]
            }
        }
        // `/encrypt [on|off]` in a private tab: the padlock on that chat.
        // Elsewhere `/encrypt default on|off` or `/encrypt accept`.
        "encrypt" => {
            let private = !channel.is_empty() && !channel.starts_with(['#', '&']);
            let first = tail
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            let station_wide = matches!(first.as_str(), "default" | "accept" | "status");
            if private && !station_wide {
                let call = channel.to_ascii_uppercase();
                if tail.is_empty() {
                    vec![format!("RADIO encrypt {call}")]
                } else {
                    vec![format!("RADIO encrypt {call} {tail}")]
                }
            } else if tail.is_empty() {
                vec!["RADIO encrypt status".to_string()]
            } else {
                vec![format!("RADIO encrypt {tail}")]
            }
        }
        // Bare `/report` in a private tab asks that station.
        "report" if tail.is_empty() && !channel.is_empty() && !channel.starts_with(['#', '&']) => {
            vec![format!("RADIO report {}", channel.to_ascii_uppercase())]
        }
        "prio" | "priority" => {
            if channel.starts_with('#') || channel.starts_with('&') {
                let ch = normalize_channel(channel);
                if tail.is_empty() {
                    vec![format!("RADIO prio {ch}")]
                } else {
                    vec![format!("RADIO prio {ch} {tail}")]
                }
            } else {
                Vec::new()
            }
        }
        _ => {
            if let Some(args) = to_radio_args(t) {
                vec![format!("RADIO {args}")]
            } else {
                vec![format!("PRIVMSG {channel} :{t}")]
            }
        }
    }
}

pub fn suggestions(draft: &str) -> Vec<Suggestion> {
    let t = draft.trim_start();
    if !t.starts_with('/') {
        return Vec::new();
    }
    let mut rest = t[1..].to_string();
    if let Some(r) = rest
        .strip_prefix("radio ")
        .or_else(|| rest.strip_prefix("RADIO "))
    {
        rest = r.to_string();
    }
    let rest = rest.trim_start();
    if rest.is_empty() {
        return COMMANDS.iter().map(cmd_suggestion).collect();
    }
    let (head, tail) = match rest.split_once(char::is_whitespace) {
        Some((h, a)) => (h.to_ascii_lowercase(), a.trim_start().to_string()),
        None => (rest.to_ascii_lowercase(), String::new()),
    };
    if tail.is_empty() && !draft.ends_with(' ') && !draft.ends_with('\t') {
        return COMMANDS
            .iter()
            .filter(|c| c.name.starts_with(&head) || c.usage.contains(&head))
            .map(cmd_suggestion)
            .collect();
    }
    let Some(cmd) = COMMANDS.iter().find(|c| c.name == head) else {
        return COMMANDS
            .iter()
            .filter(|c| c.name.starts_with(&head))
            .map(cmd_suggestion)
            .collect();
    };
    if cmd.args.is_empty() {
        return vec![cmd_suggestion(cmd)];
    }
    let needle = tail.to_ascii_lowercase();
    cmd.args
        .iter()
        .filter(|a| needle.is_empty() || a.value.starts_with(&needle) || a.hint.contains(&needle))
        .map(|a| {
            let insert = if cmd.name == "mode" && a.value == "radio" {
                "/mode radio confirm".into()
            } else if cmd.name == "group" && a.value == "create" {
                "/group create ".into()
            } else if cmd.name == "group" && a.value == "invite" {
                "/group invite ".into()
            } else if cmd.name == "group" && a.value == "members" {
                "/group members ".into()
            } else if cmd.name == "history" {
                "/history purge ".into()
            } else {
                format!("/{} {}", cmd.name, a.value)
            };
            let send_now = !insert.ends_with(' ');
            Suggestion {
                label: insert.trim().to_string(),
                hint: a.hint.to_string(),
                insert,
                send_now,
                fill: None,
                call: false,
            }
        })
        .collect()
}

fn cmd_suggestion(c: &Cmd) -> Suggestion {
    let (fill, call) = fill_for(c.name);
    Suggestion {
        fill,
        call,
        label: format!("/{}", c.name),
        hint: format!("{}  ·  {}", c.usage, c.summary),
        insert: if c.send_bare {
            format!("/{}", c.name)
        } else {
            format!("/{} ", c.name)
        },
        send_now: c.send_bare,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn radio_prefix_strips() {
        assert_eq!(
            to_radio_args("/radio mode internet").as_deref(),
            Some("mode internet")
        );
        assert_eq!(to_radio_args("/help").as_deref(), Some("help"));
        assert_eq!(to_radio_args("hello"), None);
    }

    #[test]
    fn file_goes_to_the_private_tab_or_the_named_station() {
        assert_eq!(
            to_wire("/file /tmp/notes.txt", "g4abc"),
            vec!["RADIO file G4ABC /tmp/notes.txt"]
        );
        assert_eq!(
            to_wire("/file M0XYZ /tmp/notes.txt", "g4abc"),
            vec!["RADIO file M0XYZ /tmp/notes.txt"]
        );
        assert_eq!(
            to_wire("/file M0XYZ /tmp/notes.txt", "#bulletin"),
            vec!["RADIO file M0XYZ /tmp/notes.txt"]
        );
        assert_eq!(to_wire("/file", "g4abc"), vec!["RADIO file"]);
    }

    #[test]
    fn bare_report_asks_the_private_tab() {
        assert_eq!(to_wire("/report", "g4abc"), vec!["RADIO report G4ABC"]);
        assert_eq!(to_wire("/report", "#bulletin"), vec!["RADIO report"]);
        assert_eq!(
            to_wire("/report M0XYZ", "g4abc"),
            vec!["RADIO report M0XYZ"]
        );
        assert_eq!(
            to_wire("/report auto off", "g4abc"),
            vec!["RADIO report auto off"]
        );
        let s = suggestions("/rep");
        // Picking /report waits for a callsign; Enter in a private tab asks that station.
        assert!(s.iter().any(|x| x.label == "/report" && !x.send_now));
    }

    #[test]
    fn incomplete_report_and_rangetest_are_refused() {
        // /report needs a station.
        assert!(line_error("/report", "#bulletin")
            .unwrap()
            .contains("who to ask"));
        assert!(line_error("/report", "G4ABC").is_none());
        assert!(line_error("/report #net", "#bulletin")
            .unwrap()
            .contains("not a callsign"));
        assert!(line_error("/report auto", "#bulletin")
            .unwrap()
            .contains("on or off"));
        assert!(line_error("/report auto off", "#bulletin").is_none());
        assert!(line_error("/report m0xyz", "#bulletin").is_none());
        assert!(line_error("/radio report", "#bulletin").is_some());
        // /rangetest needs a callsign and at least 30 s.
        assert!(line_error("/rangetest", "#bulletin").is_none());
        assert!(line_error("/rangetest off", "#bulletin").is_none());
        assert!(line_error("/rangetest #x", "#bulletin")
            .unwrap()
            .contains("not a callsign"));
        assert!(line_error("/rangetest M7TJF 20", "#bulletin")
            .unwrap()
            .contains("at least 30 s"));
        assert!(line_error("/rangetest M7TJF ten", "#bulletin").is_some());
        assert!(line_error("/rangetest M7TJF", "#bulletin").is_none());
        assert!(line_error("/rangetest M7TJF 30", "#bulletin").is_none());
        // Picking either from the list waits for the rest of the line.
        for c in ["/rangetest", "/report"] {
            assert!(suggestions(c)
                .iter()
                .any(|x| x.label == c && !x.send_now && x.insert.ends_with(' ')));
        }
    }

    #[test]
    fn slash_lists_commands() {
        let s = suggestions("/");
        assert!(s.iter().any(|x| x.label == "/mode"));
        assert!(s.iter().any(|x| x.label == "/preset"));
    }

    #[test]
    fn mode_args_after_space() {
        let s = suggestions("/mode ");
        assert!(s.iter().any(|x| x.label.contains("internet-radio")));
    }

    #[test]
    fn tower_command_is_a_radio_command() {
        assert_eq!(to_radio_args("/tower on").as_deref(), Some("tower on"));
        assert_eq!(
            to_wire("/tower off", "#bulletin"),
            vec!["RADIO tower off".to_string()]
        );
    }

    #[test]
    fn long_channel_names_are_refused() {
        assert_eq!(normalize_channel("friends"), "#friends");
        assert_eq!(channel_dest("#friends"), "FRIENDS");
        assert_eq!(CHANNEL_NAME_MAX, 8);
        let err = channel_limit_error("#qa85chain").unwrap();
        assert!(err.contains("at most 8"));
        assert!(err.contains("qa85chain"));
        assert!(channel_limit_error("#qa85chai").is_none());
        assert!(group_hop_warning(5, 6).is_none());
        assert!(group_hop_warning(8, 6).unwrap().contains("8 stations"));
    }

    #[test]
    fn join_is_irc_not_radio() {
        assert_eq!(to_radio_args("/join #ops"), None);
        assert_eq!(
            to_wire("/join ops", "#bulletin"),
            vec!["JOIN #ops".to_string()]
        );
        assert!(to_wire("hello", "#ops")[0].starts_with("PRIVMSG #ops"));
        assert!(to_wire("hello", "#qa85chain").is_empty());
        assert!(line_error("hello", "#qa85chain")
            .unwrap()
            .contains("at most 8"));
        assert!(to_wire("/join #qa85chain", "#bulletin").is_empty());
    }

    #[test]
    fn invite_sends_group_and_irc_invite() {
        assert!(to_wire("/invite TF101", "#qa85chain").is_empty());
        let wires = to_wire("/invite TF101", "#qa85chai");
        assert_eq!(
            wires,
            vec![
                "RADIO group invite qa85chai TF101".to_string(),
                "INVITE TF101 #qa85chai".to_string(),
            ]
        );
        assert_eq!(channel_mode("#bulletin"), "+");
        assert_eq!(channel_mode("#ops"), "+i");
        assert!(invite_over_air_reply("#bulletin", "TF101", true, true).contains("public"));
        assert_eq!(
            invite_over_air_reply("#ops", "TF101", true, true),
            "over-air notice sent to TF101 for #ops"
        );
        assert!(invite_over_air_reply("#ops", "TF101", true, false).starts_with("no over-air"));
        assert!(invite_over_air_reply("#ops", "TF101", false, true).contains("internet"));
        assert_eq!(
            parse_invite_text(&invite_notice("#qa85chai", "TF101")).as_deref(),
            Some("#qa85chai")
        );
        assert!(parse_invite_text(
            "You are invited to #qa85chain on WeeChat Radio. Join that channel to talk."
        )
        .is_none());
        assert_eq!(
            parse_invite_text(
                "[rf] You are invited to #ops on WeeChat Radio. Join that channel to talk."
            )
            .as_deref(),
            Some("#ops")
        );
        assert!(parse_invite_text("hello there").is_none());
        assert!(parse_invite_text("You are invited to #bulletin on WeeChat Radio.").is_none());
        assert!(parse_irc_invite(":M7TJF INVITE TF101 #compatriots").is_none());
        let (from, ch) = parse_irc_invite(":M7TJF INVITE TF101 #qa85chai").unwrap();
        assert_eq!(from, "M7TJF");
        assert_eq!(ch, "#qa85chai");
    }

    #[test]
    fn part_and_leave_are_irc_part() {
        assert!(to_wire("/part", "#compatriots").is_empty());
        assert_eq!(
            to_wire("/part", "#qa85chai"),
            vec!["PART #qa85chai".to_string()]
        );
        assert_eq!(to_wire("/leave", "#ops"), vec!["PART #ops"]);
        assert!(to_wire("/part", "#bulletin").is_empty());
        assert_eq!(
            parse_leave_text("left #qa85chai").as_deref(),
            Some("#qa85chai")
        );
        assert_eq!(parse_leave_text("[rf] left #ops").as_deref(), Some("#ops"));
        assert!(parse_leave_text("hello").is_none());
        assert!(parse_leave_text("left #bulletin").is_none());
        let (nick, ch) = parse_peer_left_notice("M7TJF left #qa85chai").unwrap();
        assert_eq!(nick, "M7TJF");
        assert_eq!(ch, "#qa85chai");
        assert!(parse_peer_left_notice("channel default left alone").is_none());
    }

    #[test]
    fn clear_uses_active_channel() {
        assert_eq!(
            to_wire("/clear", "#bulletin"),
            vec!["RADIO clear #bulletin".to_string()]
        );
        assert_eq!(
            to_wire("/clear ops", "#bulletin"),
            vec!["RADIO clear #ops".to_string()]
        );
        assert_eq!(
            to_wire("/clear M0XYZ", "#bulletin"),
            vec!["RADIO clear M0XYZ".to_string()]
        );
    }

    /// The level sliders (desktop app and Pi page) send `/level` (#241).
    #[test]
    fn level_goes_to_the_station() {
        assert_eq!(
            to_wire("/level tx -6", "#bulletin"),
            vec!["RADIO level tx -6".to_string()]
        );
        assert_eq!(
            to_wire("/level rx 4.5", "M0XYZ"),
            vec!["RADIO level rx 4.5".to_string()]
        );
        assert_eq!(line_error("/level rx 4.5", "#bulletin"), None);
    }
}
