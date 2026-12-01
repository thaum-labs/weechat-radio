//! SPDX-License-Identifier: Apache-2.0
//! SQLite store: messages, delivery, seen ids, groups, heard stations.
//! WAL + synchronous=FULL so power loss never drops an acknowledged message.

use crate::error::Result;
use crate::proto::{Callsign, Envelope, Flags, MsgId, MsgType};
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

/// What storing a station's sealing key changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerKeyChange {
    /// First key from this station.
    New,
    /// The key we already had.
    Same,
    /// A different key replaced the one we had.
    Changed,
}

const SCHEMA: &str = include_str!("schema.sql");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    Queued,
    Sent,
    Relayed,
    /// A gateway accepted the frame onto the hub. Stored, so a restart still
    /// shows [gw]. Retries go on until an ACK; running out of them, or the
    /// outbound age limit, leaves it at [gw] rather than [no].
    Gateway,
    /// Retries are used up. Terminal, except a real ACK may move it to
    /// [`Delivery::Delivered`].
    Failed,
    Delivered,
    All,
}

impl Delivery {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Sent => "sent",
            Self::Relayed => "relayed",
            Self::Gateway => "gateway",
            Self::Failed => "failed",
            Self::Delivered => "delivered",
            Self::All => "all",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "sent" => Self::Sent,
            "relayed" => Self::Relayed,
            "gateway" => Self::Gateway,
            "failed" => Self::Failed,
            "delivered" => Self::Delivered,
            "all" => Self::All,
            _ => Self::Queued,
        }
    }

    pub fn ticks_bracket(self) -> &'static str {
        match self {
            Self::Queued => "[..]",
            Self::Sent => "[tx]",
            Self::Relayed => "[rl]",
            Self::Gateway => "[gw]",
            Self::Failed => "[no]",
            Self::Delivered => "[ok]",
            Self::All => "[all]",
        }
    }

    pub fn ticks(self, unicode: bool) -> &'static str {
        if unicode {
            match self {
                Self::Queued => "·",
                Self::Sent => "[tx]",
                Self::Relayed => "[rl]",
                Self::Gateway => "[gw]",
                Self::Failed => "[no]",
                Self::Delivered => "[ok]",
                Self::All => "[all]",
            }
        } else {
            match self {
                Self::Queued => "-",
                Self::Sent => "v",
                Self::Relayed => "vv",
                Self::Gateway => "[gw]",
                Self::Failed => "[no]",
                Self::Delivered => "VV",
                Self::All => "VVV",
            }
        }
    }

    pub fn highlight_delivered(self) -> bool {
        matches!(self, Self::Delivered | Self::All)
    }

    pub fn rank(self) -> u8 {
        match self {
            Self::Queued => 0,
            Self::Sent => 1,
            Self::Relayed => 2,
            // Above relayed, so an RF echo cannot paint [rl] over [gw].
            // Below failed, so giving up can still replace [gw].
            Self::Gateway => 3,
            // Above relayed, so an echo cannot walk a failure back to [rl].
            // Below delivered, so a real ACK can still move failed -> delivered.
            Self::Failed => 4,
            Self::Delivered => 5,
            Self::All => 6,
        }
    }

    /// True when `next` is the same state or further along.
    ///
    /// `Failed` and `Delivered` do not move backwards. The one exception is a
    /// real ACK: `Failed` may become `Delivered` (and then `All`).
    pub fn can_advance(self, next: Self) -> bool {
        next.rank() >= self.rank()
    }
}

/// First-hop receive path: radio decode (`rf`), hub (`inet`), or LAN mesh (`lan`).
pub fn normalize_via(medium: Option<&str>) -> Option<&'static str> {
    match medium.map(str::trim).unwrap_or("") {
        "rf" => Some("rf"),
        "lan" => Some("lan"),
        "inet" => Some("inet"),
        "" => None,
        _ => Some("inet"),
    }
}

pub fn via_bracket(medium: &str) -> &'static str {
    match normalize_via(Some(medium)) {
        Some("rf") => "[rf]",
        Some("lan") => "[lan]",
        Some("inet") => "[net]",
        _ => "",
    }
}

/// True when an unacked row has been waiting longer than `max_age_secs`.
/// `0` disables the limit.
pub fn outbound_expired(rx_time: u32, now: u32, max_age_secs: u32) -> bool {
    max_age_secs > 0 && rx_time > 0 && now.saturating_sub(rx_time) >= max_age_secs
}

pub fn tries_bracket(n: u32) -> String {
    if n == 0 {
        String::new()
    } else {
        format!("[x{n}]")
    }
}

fn chat_when(raw: Option<&str>) -> chrono::DateTime<chrono::Local> {
    if let Some(s) = raw.filter(|s| !s.is_empty()) {
        if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(s) {
            return dt.with_timezone(&chrono::Local);
        }
        if let Ok(secs) = s.parse::<i64>() {
            if let Some(dt) = chrono::DateTime::<chrono::Utc>::from_timestamp(secs, 0) {
                return dt.with_timezone(&chrono::Local);
            }
        }
    }
    chrono::Local::now()
}

/// Local date + time to the second, e.g. `2026-09-19 22:46:03`.
pub fn chat_stamp(raw: Option<&str>) -> String {
    chat_when(raw).format("%Y-%m-%d %H:%M:%S").to_string()
}

pub fn via_hint(medium: &str) -> &'static str {
    match normalize_via(Some(medium)) {
        Some("rf") => "received by radio decode",
        Some("lan") => "received on the local network",
        Some("inet") => "received over the internet",
        _ => "",
    }
}

#[derive(Debug, Clone)]
pub struct StoredMsg {
    pub env: Envelope,
    pub rx_time: u32,
    pub delivery: Delivery,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NextHold {
    pub due: u32,
    pub kind: &'static str,
}

#[derive(Debug, Clone)]
pub struct HeardStation {
    pub callsign: String,
    pub last_heard: u32,
    pub snr: Option<f32>,
    pub mode: Option<String>,
    pub grid: Option<String>,
    pub gateway: bool,
    pub medium: String,
    pub freq_khz: u32,
    pub band: Option<String>,
}

pub struct Store {
    conn: Mutex<Connection>,
    max_age_hours: u64,
    max_msgs: u64,
}

impl Store {
    pub fn open(path: &Path, max_age_hours: u64, max_msgs: u64) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.execute_batch(SCHEMA)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "FULL")?;
        Self::migrate(&conn);
        let s = Self {
            conn: Mutex::new(conn),
            max_age_hours,
            max_msgs,
        };
        s.pack_group_names()?;
        s.gc()?;
        Ok(s)
    }

    pub fn open_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        conn.execute_batch(SCHEMA)?;
        Self::migrate(&conn);
        let s = Self {
            conn: Mutex::new(conn),
            max_age_hours: 72,
            max_msgs: 10_000,
        };
        s.pack_group_names()?;
        Ok(s)
    }

    fn migrate(conn: &Connection) {
        let _ = conn.execute(
            "ALTER TABLE heard ADD COLUMN freq_khz INTEGER NOT NULL DEFAULT 0",
            [],
        );
        let _ = conn.execute("ALTER TABLE heard ADD COLUMN band TEXT", []);
        let _ = conn.execute(
            "ALTER TABLE groups ADD COLUMN default_prio INTEGER NOT NULL DEFAULT 0",
            [],
        );
        let _ = conn.execute(
            "ALTER TABLE messages ADD COLUMN rf_tx INTEGER NOT NULL DEFAULT 0",
            [],
        );
    }

    fn group_key(name: &str) -> String {
        crate::slash::group_name(name)
    }

    /// Fold names longer than the packed dest (`compatriots` → `compatri`) so
    /// membership matches what actually goes on the air.
    pub(crate) fn pack_group_names(&self) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let names: Vec<String> = {
            let mut stmt = conn.prepare("SELECT name FROM groups")?;
            let rows = stmt.query_map([], |r| r.get(0))?;
            rows.filter_map(|r| r.ok()).collect()
        };
        for old in names {
            let new = crate::slash::legacy_packed_name(&old);
            if new.is_empty() || new == old {
                continue;
            }
            let now = Self::now() as i64;
            conn.execute(
                "INSERT OR IGNORE INTO groups(name, closed, created, default_prio) VALUES(?1, 1, ?2, 0)",
                params![new, now],
            )?;
            let prio: i64 = conn
                .query_row(
                    "SELECT COALESCE(MAX(default_prio), 0) FROM groups WHERE name IN (?1, ?2)",
                    params![new, old],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            conn.execute(
                "UPDATE groups SET default_prio = ?1 WHERE name = ?2",
                params![prio, new],
            )?;
            conn.execute(
                "INSERT OR IGNORE INTO group_members(group_name, callsign)
                 SELECT ?1, callsign FROM group_members WHERE group_name = ?2",
                params![new, old],
            )?;
            conn.execute(
                "INSERT OR IGNORE INTO group_receipts(group_name, msg_id, callsign, seen_at)
                 SELECT ?1, msg_id, callsign, seen_at FROM group_receipts WHERE group_name = ?2",
                params![new, old],
            )?;
            conn.execute(
                "DELETE FROM group_receipts WHERE group_name = ?1",
                params![old],
            )?;
            conn.execute(
                "DELETE FROM group_members WHERE group_name = ?1",
                params![old],
            )?;
            conn.execute("DELETE FROM groups WHERE name = ?1", params![old])?;
            conn.execute(
                "UPDATE messages SET dest = ?1 WHERE is_group = 1 AND upper(dest) = upper(?2)",
                params![new.to_ascii_uppercase(), old],
            )?;
        }
        let dests: Vec<String> = {
            let mut stmt = conn.prepare("SELECT DISTINCT dest FROM messages WHERE is_group = 1")?;
            let rows = stmt.query_map([], |r| r.get(0))?;
            rows.filter_map(|r| r.ok()).collect()
        };
        for dest in dests {
            let packed = crate::slash::legacy_packed_dest(&dest);
            if packed.is_empty() || packed.eq_ignore_ascii_case(&dest) {
                continue;
            }
            conn.execute(
                "UPDATE messages SET dest = ?1 WHERE is_group = 1 AND dest = ?2",
                params![packed, dest],
            )?;
        }
        Ok(())
    }

    fn now() -> u32 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as u32)
            .unwrap_or(0)
    }

    /// The padlock the user set on the direct chat with `callsign`, if any.
    pub fn chat_seal(&self, callsign: &str) -> Result<Option<bool>> {
        let conn = self.conn.lock().unwrap();
        let on: Option<i64> = conn
            .query_row(
                "SELECT sealed FROM chat_seal WHERE callsign = ?1",
                params![callsign.to_ascii_uppercase()],
                |r| r.get(0),
            )
            .optional()?;
        Ok(on.map(|v| v != 0))
    }

    /// Every direct chat padlock the user set.
    pub fn chat_seals(&self) -> Result<Vec<(String, bool)>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT callsign, sealed FROM chat_seal")?;
        let rows = stmt
            .query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? != 0))
            })?
            .filter_map(|r| r.ok())
            .collect();
        Ok(rows)
    }

    pub fn set_chat_seal(&self, callsign: &str, on: bool) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO chat_seal(callsign, sealed) VALUES(?1, ?2)
             ON CONFLICT(callsign) DO UPDATE SET sealed = excluded.sealed",
            params![callsign.to_ascii_uppercase(), on as i64],
        )?;
        Ok(())
    }

    /// The public key `callsign` sent us for sealed direct lines.
    pub fn peer_key(&self, callsign: &str) -> Result<Option<[u8; 32]>> {
        let conn = self.conn.lock().unwrap();
        let key: Option<Vec<u8>> = conn
            .query_row(
                "SELECT pubkey FROM peer_keys WHERE callsign = ?1",
                params![callsign.to_ascii_uppercase()],
                |r| r.get(0),
            )
            .optional()?;
        Ok(key.and_then(|k| k.try_into().ok()))
    }

    /// Keep the key `callsign` sent us. Says whether it is new, the same as
    /// before, or a change (a reinstall or a new device).
    pub fn set_peer_key(&self, callsign: &str, key: &[u8; 32]) -> Result<PeerKeyChange> {
        let call = callsign.to_ascii_uppercase();
        let before = self.peer_key(&call)?;
        let change = match before {
            None => PeerKeyChange::New,
            Some(k) if &k == key => return Ok(PeerKeyChange::Same),
            Some(_) => PeerKeyChange::Changed,
        };
        let now = Self::now() as i64;
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO peer_keys(callsign, pubkey, first_seen, changed_at) VALUES(?1, ?2, ?3, ?3)
             ON CONFLICT(callsign) DO UPDATE SET pubkey = excluded.pubkey, changed_at = excluded.changed_at",
            params![call, key.to_vec(), now],
        )?;
        Ok(change)
    }

    /// Next per-callsign sequence. One statement so two sends cannot be
    /// handed the same counter (ACK tracking is per `msg_id`, and the id
    /// includes this counter).
    pub fn next_seq(&self, callsign: &str) -> Result<u32> {
        let conn = self.conn.lock().unwrap();
        // Stored value is the next counter to issue, then we advance it.
        // INSERT 2 / RETURNING 2 → issue 1. Conflict adds 1 and returns the
        // new stored value, so the issued counter is that minus one.
        let stored: i64 = conn.query_row(
            "INSERT INTO seq(callsign, next_seq) VALUES(?1, 2)
             ON CONFLICT(callsign) DO UPDATE SET next_seq = seq.next_seq + 1
             RETURNING next_seq",
            params![callsign],
            |r| r.get(0),
        )?;
        Ok((stored as u32).saturating_sub(1).max(1))
    }

    /// Latest stored id for this origin, dest, and body. Used to tag the
    /// local echo of a send that `send_chat` already stored.
    pub fn msgid_of_body(&self, origin: &str, dest: &str, body: &[u8]) -> Result<Option<MsgId>> {
        let conn = self.conn.lock().unwrap();
        let hex: Option<String> = conn
            .query_row(
                "SELECT msg_id FROM messages
                 WHERE origin = ?1 AND dest = ?2 AND body = ?3
                 ORDER BY seq DESC LIMIT 1",
                params![origin, dest, body],
                |r| r.get(0),
            )
            .optional()?;
        Ok(hex.as_deref().and_then(MsgId::parse_hex))
    }

    pub fn insert(&self, env: &Envelope, delivery: Delivery) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let now = Self::now();
        let changed = conn.execute(
            "INSERT OR IGNORE INTO messages(
                msg_id, kind, origin, dest, flags, hops_left, ts, seq, body, signature,
                rx_time, delivery, is_group)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
            params![
                env.msg_id.hex(),
                env.kind.as_str(),
                env.origin.to_string(),
                env.dest.to_string(),
                env.flags.raw() as i64,
                env.hops_left as i64,
                env.ts as i64,
                env.seq as i64,
                env.body.as_slice(),
                env.signature.as_ref().map(|s| s.as_slice()),
                now as i64,
                delivery.as_str(),
                env.flags.group() as i64,
            ],
        )?;
        conn.execute(
            "INSERT INTO seen(msg_id, first_seen, last_seen, hear_count)
             VALUES(?1,?2,?2,1)
             ON CONFLICT(msg_id) DO UPDATE SET last_seen = excluded.last_seen,
                hear_count = hear_count + 1",
            params![env.msg_id.hex(), now as i64],
        )?;
        Ok(changed > 0)
    }

    pub fn seen_before(&self, id: &MsgId) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let n: i64 = conn.query_row(
            "SELECT COUNT(*) FROM seen WHERE msg_id = ?1",
            params![id.hex()],
            |r| r.get(0),
        )?;
        Ok(n > 0)
    }

    pub fn hear_count(&self, id: &MsgId) -> Result<u32> {
        let conn = self.conn.lock().unwrap();
        let n: u32 = conn
            .query_row(
                "SELECT hear_count FROM seen WHERE msg_id = ?1",
                params![id.hex()],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0);
        Ok(n)
    }

    /// `Sent` never replaces `gateway`: in internet mode the hub takes the
    /// line before the send returns, and the late `sent` would walk [gw] back.
    pub fn set_delivery(&self, id: &MsgId, d: Delivery) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE messages SET delivery = ?1
             WHERE msg_id = ?2 AND NOT (?1 = 'sent' AND delivery = 'gateway')",
            params![d.as_str(), id.hex()],
        )?;
        Ok(())
    }

    /// Write `next` only when it does not walk a terminal mark backwards.
    /// Returns false when the row is missing or the transition is refused.
    pub fn advance_delivery(&self, id: &MsgId, next: Delivery) -> Result<bool> {
        let Some(cur) = self.delivery_of(id)? else {
            return Ok(false);
        };
        if !cur.can_advance(next) || cur == next {
            return Ok(false);
        }
        self.set_delivery(id, next)?;
        Ok(true)
    }

    /// Force `[no]` when a closed group is not already `[all]` or `[no]`.
    /// The ack-wait path leaves a partial confirmation at Delivered and paints
    /// `waiting on acks` instead of calling this.
    pub fn conclude_group(&self, id: &MsgId) -> Result<bool> {
        let Some(cur) = self.delivery_of(id)? else {
            return Ok(false);
        };
        if matches!(cur, Delivery::All | Delivery::Failed) {
            return Ok(false);
        }
        self.set_delivery(id, Delivery::Failed)?;
        Ok(true)
    }

    pub fn delivery_of(&self, id: &MsgId) -> Result<Option<Delivery>> {
        let conn = self.conn.lock().unwrap();
        let s: Option<String> = conn
            .query_row(
                "SELECT delivery FROM messages WHERE msg_id = ?1",
                params![id.hex()],
                |r| r.get(0),
            )
            .optional()?;
        Ok(s.map(|x| Delivery::parse(&x)))
    }

    pub fn get(&self, id: &MsgId) -> Result<Option<StoredMsg>> {
        let conn = self.conn.lock().unwrap();
        let row = conn
            .query_row(
                "SELECT kind, origin, dest, flags, hops_left, ts, seq, body, signature, rx_time, delivery
                 FROM messages WHERE msg_id = ?1",
                params![id.hex()],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, i64>(4)?,
                        r.get::<_, i64>(5)?,
                        r.get::<_, i64>(6)?,
                        r.get::<_, Vec<u8>>(7)?,
                        r.get::<_, Option<Vec<u8>>>(8)?,
                        r.get::<_, i64>(9)?,
                        r.get::<_, String>(10)?,
                    ))
                },
            )
            .optional()?;
        Ok(row.map(|t| row_to_stored(id.clone(), t)))
    }

    pub fn history(&self, target: Option<&str>, limit: usize) -> Result<Vec<StoredMsg>> {
        let conn = self.conn.lock().unwrap();
        let mut out = Vec::new();
        if let Some(t) = target {
            let key = if t.starts_with('#') || t.starts_with('&') {
                crate::slash::channel_dest(t)
            } else {
                t.trim()
                    .trim_start_matches('#')
                    .trim_start_matches('&')
                    .to_ascii_uppercase()
            };
            let mut stmt = conn.prepare(
                "SELECT msg_id, kind, origin, dest, flags, hops_left, ts, seq, body, signature, rx_time, delivery
                 FROM messages WHERE upper(dest) = ?1 OR upper(origin) = ?1
                 ORDER BY rx_time ASC LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![key, limit as i64], map_full_row)?;
            for r in rows {
                out.push(r?);
            }
        } else {
            let mut stmt = conn.prepare(
                "SELECT msg_id, kind, origin, dest, flags, hops_left, ts, seq, body, signature, rx_time, delivery
                 FROM messages ORDER BY rx_time ASC LIMIT ?1",
            )?;
            let rows = stmt.query_map(params![limit as i64], map_full_row)?;
            for r in rows {
                out.push(r?);
            }
        }
        Ok(out)
    }

    pub fn purge(&self, target: Option<&str>) -> Result<u64> {
        let conn = self.conn.lock().unwrap();
        let n = if let Some(t) = target {
            conn.execute(
                "DELETE FROM messages WHERE dest = ?1 OR origin = ?1",
                params![t],
            )?
        } else {
            conn.execute("DELETE FROM messages", [])?
        };
        Ok(n as u64)
    }

    /// Drop this computer's copy of one channel or DM. Other stations keep theirs.
    pub fn purge_channel(&self, target: &str, our_call: Option<&str>) -> Result<u64> {
        let trimmed = target.trim();
        let group = trimmed.starts_with('#') || trimmed.starts_with('&');
        let key = trimmed
            .trim_start_matches('#')
            .trim_start_matches('&')
            .to_ascii_uppercase();
        if key.is_empty() {
            return Ok(0);
        }
        let conn = self.conn.lock().unwrap();
        let n = if group || key == "BULLETIN" || key == "BEACON" {
            let dest = crate::slash::channel_dest(trimmed);
            conn.execute(
                "DELETE FROM messages WHERE is_group = 1 AND upper(dest) = ?1",
                params![dest],
            )?
        } else if let Some(us) = our_call.filter(|s| !s.is_empty()) {
            let us = us.to_ascii_uppercase();
            conn.execute(
                "DELETE FROM messages WHERE is_group = 0 AND (
                    (upper(origin) = ?1 AND upper(dest) = ?2)
                    OR (upper(origin) = ?2 AND upper(dest) = ?1)
                )",
                params![us, key],
            )?
        } else {
            conn.execute(
                "DELETE FROM messages WHERE is_group = 0 AND (upper(dest) = ?1 OR upper(origin) = ?1)",
                params![key],
            )?
        };
        Ok(n as u64)
    }

    /// Soonest future (or already-due) relay / ARQ hold.
    pub fn next_hold(&self, origin: &str, max_retries: u32) -> Result<Option<NextHold>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT hold_until, origin FROM messages
             WHERE hold_until > 0 AND suppressed = 0
               AND (
                    (upper(origin) != upper(?1) AND hops_left > 0)
                 OR (upper(origin) = upper(?1) AND delivery IN ('sent','relayed','gateway','delivered') AND retries <= ?2)
               )
             ORDER BY hold_until ASC
             LIMIT 1",
        )?;
        let row = stmt
            .query_row(params![origin, max_retries as i64], |r| {
                let due: i64 = r.get(0)?;
                let from: String = r.get(1)?;
                Ok((due as u32, from))
            })
            .optional()?;
        Ok(row.map(|(due, from)| NextHold {
            due,
            kind: if from.eq_ignore_ascii_case(origin) {
                "retry"
            } else {
                "relay"
            },
        }))
    }

    pub fn hold_due(&self, now: u32) -> Result<Vec<StoredMsg>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT msg_id, kind, origin, dest, flags, hops_left, ts, seq, body, signature, rx_time, delivery
             FROM messages WHERE hold_until > 0 AND hold_until <= ?1 AND suppressed = 0 AND hops_left > 0",
        )?;
        let rows = stmt.query_map(params![now as i64], map_full_row)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// When `id` is next due to go again, 0 for not at all.
    pub fn hold_until(&self, id: &MsgId) -> Result<u32> {
        let conn = self.conn.lock().unwrap();
        Ok(conn
            .query_row(
                "SELECT hold_until FROM messages WHERE msg_id = ?1 AND suppressed = 0",
                params![id.hex()],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .unwrap_or(0)
            .max(0) as u32)
    }

    pub fn set_hold(&self, id: &MsgId, until: u32, hops: u8) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE messages SET hold_until = ?1, hops_left = ?2 WHERE msg_id = ?3",
            params![until as i64, hops as i64, id.hex()],
        )?;
        Ok(())
    }

    pub fn suppress(&self, id: &MsgId) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE messages SET suppressed = 1, hold_until = 0 WHERE msg_id = ?1",
            params![id.hex()],
        )?;
        Ok(())
    }

    pub fn bump_retry(&self, id: &MsgId, next_hold: u32) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE messages SET retries = retries + 1, hold_until = ?1 WHERE msg_id = ?2",
            params![next_hold as i64, id.hex()],
        )?;
        Ok(())
    }

    pub fn bump_rf_tx(&self, id: &MsgId) -> Result<u32> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "UPDATE messages SET rf_tx = rf_tx + 1 WHERE msg_id = ?1",
            params![id.hex()],
        )?;
        if n == 0 {
            return Ok(0);
        }
        let v: i64 = conn.query_row(
            "SELECT rf_tx FROM messages WHERE msg_id = ?1",
            params![id.hex()],
            |r| r.get(0),
        )?;
        Ok(v as u32)
    }

    pub fn rf_tx_of(&self, id: &MsgId) -> Result<u32> {
        let conn = self.conn.lock().unwrap();
        Ok(conn
            .query_row(
                "SELECT rf_tx FROM messages WHERE msg_id = ?1",
                params![id.hex()],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .unwrap_or(0) as u32)
    }

    pub fn retries_of(&self, id: &MsgId) -> Result<u32> {
        let conn = self.conn.lock().unwrap();
        Ok(conn
            .query_row(
                "SELECT retries FROM messages WHERE msg_id = ?1",
                params![id.hex()],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .unwrap_or(0) as u32)
    }

    /// Our own unacked messages whose retry timer has fired.
    pub fn retry_due(
        &self,
        now: u32,
        origin: &str,
        max_retries: u32,
    ) -> Result<Vec<(StoredMsg, u32)>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT msg_id, kind, origin, dest, flags, hops_left, ts, seq, body, signature, rx_time, delivery, retries
             FROM messages
             WHERE origin = ?1
               AND delivery IN ('sent', 'relayed', 'gateway', 'delivered')
               AND hold_until > 0 AND hold_until <= ?2
               AND retries < ?3",
        )?;
        let rows = stmt.query_map(params![origin, now as i64, max_retries as i64], |r| {
            let hex: String = r.get(0)?;
            let id = MsgId::parse_hex(&hex).unwrap_or(MsgId([0; 8]));
            let t: RowTuple = (
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
                r.get(8)?,
                r.get(9)?,
                r.get(10)?,
                r.get(11)?,
            );
            let retries: i64 = r.get(12)?;
            Ok((row_to_stored(id, t), retries as u32))
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Our own lines that never reached the modem because none was running
    /// (QA #402): still `queued`, never keyed, held for a retry check.
    pub fn waiting_for_modem(&self, now: u32, origin: &str) -> Result<Vec<StoredMsg>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT msg_id, kind, origin, dest, flags, hops_left, ts, seq, body, signature, rx_time, delivery
             FROM messages
             WHERE upper(origin) = upper(?1)
               AND delivery = 'queued' AND rf_tx = 0 AND suppressed = 0
               AND hold_until > 0 AND hold_until <= ?2
             ORDER BY rowid",
        )?;
        let rows = stmt.query_map(params![origin, now as i64], map_full_row)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Last keyed copy is out. The hold is one more retry interval; when it
    /// fires, mark `[no]` without keying again.
    pub fn ack_wait_due(&self, now: u32, origin: &str, max_retries: u32) -> Result<Vec<StoredMsg>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT msg_id, kind, origin, dest, flags, hops_left, ts, seq, body, signature, rx_time, delivery
             FROM messages
             WHERE upper(origin) = upper(?1)
               AND delivery IN ('sent', 'relayed', 'gateway', 'delivered')
               AND hold_until > 0 AND hold_until <= ?2
               AND retries >= ?3",
        )?;
        let rows = stmt.query_map(
            params![origin, now as i64, max_retries as i64],
            map_full_row,
        )?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Own unacked rows older than `max_age_secs` become `[no]` and leave the
    /// retry queue. `0` disables the limit.
    pub fn expire_outbound(&self, origin: &str, now: u32, max_age_secs: u32) -> Result<Vec<MsgId>> {
        if max_age_secs == 0 {
            return Ok(Vec::new());
        }
        let cutoff = now.saturating_sub(max_age_secs);
        self.fail_outbound(
            "AND rx_time > 0 AND rx_time <= ?2",
            params![origin, cutoff as i64],
        )
    }

    /// Drop every unacked message this station originated. Used by `/radio flush`.
    pub fn flush_outbound(&self, origin: &str) -> Result<Vec<MsgId>> {
        self.fail_outbound("", params![origin])
    }

    fn fail_outbound(
        &self,
        extra_and: &str,
        query_params: impl rusqlite::Params + Copy,
    ) -> Result<Vec<MsgId>> {
        let conn = self.conn.lock().unwrap();
        let sql = format!(
            "SELECT msg_id FROM messages
             WHERE upper(origin) = upper(?1)
               AND delivery IN ('queued','sent','relayed')
               {extra_and}"
        );
        let ids: Vec<String> = {
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(query_params, |r| r.get::<_, String>(0))?;
            rows.filter_map(|r| r.ok()).collect()
        };
        for id in &ids {
            conn.execute(
                "UPDATE messages SET delivery = 'failed', hold_until = 0 WHERE msg_id = ?1",
                params![id],
            )?;
        }
        // The hub took these: they stop retrying but stay [gw], not [no].
        let sql = format!(
            "UPDATE messages SET hold_until = 0
             WHERE upper(origin) = upper(?1) AND delivery = 'gateway' {extra_and}"
        );
        conn.execute(&sql, query_params)?;
        Ok(ids.iter().filter_map(|hex| MsgId::parse_hex(hex)).collect())
    }

    /// Stop holding other stations' frames. Does not change their delivery mark.
    pub fn clear_relay_holds(&self, origin: &str) -> Result<u64> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "UPDATE messages SET hold_until = 0
             WHERE hold_until > 0 AND upper(origin) != upper(?1)",
            params![origin],
        )?;
        Ok(n as u64)
    }

    /// `(outbound, hold)` for the status bar: what this station `origin`
    /// will still key. Outbound is our own lines and receipts waiting on a
    /// retry or their receipt; a direct message stops counting at `[ok]`, a
    /// group line at `[all]`, and either once its `max_retries` copies have
    /// gone: the line then only waits for a late receipt before `[no]`, two
    /// retry intervals with nothing left to key (a group line that never
    /// reached `[all]` sat at `1` for up to 15 minutes after its last copy).
    /// Hold adds relays waiting for their slot. Every frame heard is stored
    /// `queued` too, and received lines and beacons are never keyed, so a
    /// count by delivery state alone only ever grew (QA v0.1.96: 17 to 20
    /// per station 15 minutes after traffic ended).
    pub fn queue_depth(&self, origin: &str, max_retries: u32) -> Result<(u64, u64)> {
        let conn = self.conn.lock().unwrap();
        let (outbound, hold): (i64, i64) = conn.query_row(
            "SELECT
                COALESCE(SUM(upper(origin) = upper(?1)), 0),
                COUNT(*)
             FROM messages
             WHERE hold_until > 0 AND suppressed = 0
               AND (
                    (upper(origin) != upper(?1) AND hops_left > 0)
                 OR (upper(origin) = upper(?1)
                     AND retries < ?2
                     AND (delivery IN ('queued','sent','relayed','gateway')
                          OR (delivery = 'delivered' AND is_group = 1)))
               )",
            params![origin, max_retries as i64],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok((outbound as u64, hold as u64))
    }

    pub fn heard_touch(
        &self,
        callsign: &str,
        snr: Option<f32>,
        mode: Option<&str>,
        gateway: bool,
        medium: &str,
        freq_khz: Option<u32>,
    ) -> Result<()> {
        let khz = freq_khz.filter(|k| *k > 0);
        let band = khz.and_then(crate::band::band_for_khz);
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO heard(callsign, last_heard, snr, mode, gateway, medium, freq_khz, band)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8)
             ON CONFLICT(callsign) DO UPDATE SET
                last_heard = excluded.last_heard,
                snr = COALESCE(excluded.snr, heard.snr),
                mode = COALESCE(excluded.mode, heard.mode),
                gateway = excluded.gateway,
                medium = excluded.medium,
                freq_khz = CASE WHEN excluded.freq_khz > 0 THEN excluded.freq_khz ELSE heard.freq_khz END,
                band = CASE WHEN excluded.freq_khz > 0 THEN excluded.band ELSE heard.band END",
            params![
                callsign,
                Self::now() as i64,
                snr,
                mode,
                gateway as i64,
                medium,
                khz.unwrap_or(0) as i64,
                band,
            ],
        )?;
        Ok(())
    }

    pub fn heard_list(&self) -> Result<Vec<HeardStation>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT callsign, last_heard, snr, mode, grid, gateway, medium, freq_khz, band FROM heard ORDER BY last_heard DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(HeardStation {
                callsign: r.get(0)?,
                last_heard: r.get::<_, i64>(1)? as u32,
                snr: r.get(2)?,
                mode: r.get(3)?,
                grid: r.get(4)?,
                gateway: r.get::<_, i64>(5)? != 0,
                medium: r.get(6)?,
                freq_khz: r.get::<_, i64>(7).unwrap_or(0) as u32,
                band: r.get(8)?,
            })
        })?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    pub fn channels_for(&self, callsign: &str, since: u32) -> Result<Vec<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT DISTINCT dest FROM messages
             WHERE origin = ?1 AND is_group = 1 AND rx_time >= ?2",
        )?;
        let rows = stmt.query_map(params![callsign, since as i64], |r| r.get::<_, String>(0))?;
        Ok(rows
            .filter_map(|r| r.ok())
            .filter(|d| !d.is_empty())
            .map(|d| {
                if d.starts_with('#') || d.starts_with('&') {
                    d
                } else {
                    format!("#{d}")
                }
            })
            .collect())
    }

    /// When `callsign` was last heard on any medium, 0 for never.
    pub fn last_heard(&self, callsign: &str) -> Result<u32> {
        let conn = self.conn.lock().unwrap();
        let last: Option<i64> = conn
            .query_row(
                "SELECT MAX(last_heard) FROM heard WHERE upper(callsign) = upper(?1)",
                params![callsign],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        Ok(last.unwrap_or(0).max(0) as u32)
    }

    pub fn recently_heard(&self, callsign: &str, within_secs: u32) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let last: Option<i64> = conn
            .query_row(
                "SELECT last_heard FROM heard WHERE callsign = ?1",
                params![callsign],
                |r| r.get(0),
            )
            .optional()?;
        Ok(last
            .map(|t| Self::now() - t as u32 <= within_secs)
            .unwrap_or(false))
    }

    /// Heard on RF on this dial recently. Rows with `freq_khz == 0` never match.
    pub fn recently_heard_rf(
        &self,
        callsign: &str,
        within_secs: u32,
        freq_khz: u32,
    ) -> Result<bool> {
        if freq_khz == 0 {
            return Ok(false);
        }
        let conn = self.conn.lock().unwrap();
        let row: Option<(i64, String, i64)> = conn
            .query_row(
                "SELECT last_heard, medium, freq_khz FROM heard WHERE callsign = ?1",
                params![callsign],
                |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2).unwrap_or(0))),
            )
            .optional()?;
        Ok(row
            .map(|(last, medium, khz)| {
                medium == "rf"
                    && khz > 0
                    && khz as u32 == freq_khz
                    && Self::now().saturating_sub(last as u32) <= within_secs
            })
            .unwrap_or(false))
    }

    /// Any station heard on RF on this dial recently.
    pub fn recently_heard_any_rf(&self, within_secs: u32, freq_khz: u32) -> Result<bool> {
        if freq_khz == 0 {
            return Ok(false);
        }
        let cutoff = Self::now().saturating_sub(within_secs) as i64;
        let conn = self.conn.lock().unwrap();
        let n: i64 = conn.query_row(
            "SELECT COUNT(*) FROM heard
             WHERE medium = 'rf' AND freq_khz = ?1 AND last_heard >= ?2",
            params![freq_khz as i64, cutoff],
            |r| r.get(0),
        )?;
        Ok(n > 0)
    }

    pub fn add_hop(&self, id: &MsgId, hop: &str, medium: &str, snr: Option<f32>) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR IGNORE INTO hops(msg_id, hop_call, medium, ts, snr) VALUES(?1,?2,?3,?4,?5)",
            params![id.hex(), hop, medium, Self::now() as i64, snr],
        )?;
        Ok(())
    }

    pub fn rx_medium(&self, id: &MsgId) -> Result<Option<String>> {
        Ok(self
            .trace(id)?
            .into_iter()
            .next()
            .map(|(_, medium, _, _)| medium))
    }

    pub fn trace(&self, id: &MsgId) -> Result<Vec<(String, String, u32, Option<f32>)>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT hop_call, medium, ts, snr FROM hops WHERE msg_id = ?1 ORDER BY ts ASC",
        )?;
        let rows = stmt.query_map(params![id.hex()], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)? as u32, r.get(3)?))
        })?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    pub fn group_create(&self, name: &str, members: &[String]) -> Result<()> {
        let name = Self::group_key(name);
        if name.is_empty() {
            return Ok(());
        }
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR IGNORE INTO groups(name, closed, created, default_prio) VALUES(?1, 1, ?2, 0)",
            params![name, Self::now() as i64],
        )?;
        for m in members {
            conn.execute(
                "INSERT OR IGNORE INTO group_members(group_name, callsign) VALUES(?1,?2)",
                params![name, m],
            )?;
        }
        Ok(())
    }

    pub fn group_members(&self, name: &str) -> Result<Vec<String>> {
        let name = Self::group_key(name);
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT callsign FROM group_members WHERE group_name = ?1")?;
        let rows = stmt.query_map(params![name], |r| r.get(0))?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    pub fn is_group_member(&self, name: &str, callsign: &str) -> Result<bool> {
        let want = callsign.to_ascii_uppercase();
        Ok(self
            .group_members(name)?
            .iter()
            .any(|m| m.eq_ignore_ascii_case(&want)))
    }

    pub fn group_remove_member(&self, name: &str, callsign: &str) -> Result<()> {
        let name = Self::group_key(name);
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "DELETE FROM group_members WHERE group_name = ?1 AND upper(callsign) = upper(?2)",
            params![name, callsign],
        )?;
        Ok(())
    }

    /// Drop this computer's copy of a group. Other stations keep theirs.
    pub fn group_forget(&self, name: &str) -> Result<()> {
        let name = Self::group_key(name);
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "DELETE FROM group_receipts WHERE group_name = ?1",
            params![name],
        )?;
        conn.execute(
            "DELETE FROM group_members WHERE group_name = ?1",
            params![name],
        )?;
        conn.execute("DELETE FROM groups WHERE name = ?1", params![name])?;
        Ok(())
    }

    pub fn group_list(&self) -> Result<Vec<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT name FROM groups ORDER BY name")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    /// Ensure a group row exists so channel defaults can be stored.
    pub fn group_ensure(&self, name: &str) -> Result<()> {
        let name = Self::group_key(name);
        if name.is_empty() {
            return Ok(());
        }
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR IGNORE INTO groups(name, closed, created, default_prio) VALUES(?1, 1, ?2, 0)",
            params![name, Self::now() as i64],
        )?;
        Ok(())
    }

    pub fn group_set_prio(&self, name: &str, prio: u8) -> Result<()> {
        let name = Self::group_key(name);
        self.group_ensure(&name)?;
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE groups SET default_prio = ?1 WHERE name = ?2",
            params![prio as i64, name],
        )?;
        Ok(())
    }

    pub fn group_prio(&self, name: &str) -> Result<u8> {
        let name = Self::group_key(name);
        let conn = self.conn.lock().unwrap();
        let p: Option<i64> = conn
            .query_row(
                "SELECT default_prio FROM groups WHERE name = ?1",
                params![name],
                |r| r.get(0),
            )
            .optional()?;
        Ok(p.unwrap_or(0).clamp(0, 2) as u8)
    }

    /// All stored channel default priorities as `(group_name, prio_bits)`.
    pub fn group_prios(&self) -> Result<Vec<(String, u8)>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT name, default_prio FROM groups ORDER BY name")?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as u8))
        })?;
        Ok(rows
            .filter_map(|r| r.ok())
            .map(|(n, p)| (n, p.clamp(0, 2)))
            .collect())
    }

    pub fn receipt(&self, group: &str, msg_id: &MsgId, callsign: &str) -> Result<()> {
        let group = Self::group_key(group);
        let callsign = callsign.trim().to_ascii_uppercase();
        if callsign.is_empty() {
            return Ok(());
        }
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR IGNORE INTO group_receipts(group_name, msg_id, callsign, seen_at)
             VALUES(?1,?2,?3,?4)",
            params![group, msg_id.hex(), callsign, Self::now() as i64],
        )?;
        Ok(())
    }

    pub fn receipts_for(&self, group: &str, msg_id: &MsgId) -> Result<Vec<String>> {
        let group = Self::group_key(group);
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare("SELECT callsign FROM group_receipts WHERE group_name = ?1 AND msg_id = ?2")?;
        let rows = stmt.query_map(params![group, msg_id.hex()], |r| r.get(0))?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    /// Stored ACK frames for `msg_id` keyed by stations other than `our_call`.
    pub fn acks_for(&self, msg_id: &MsgId, our_call: &str) -> Result<Vec<StoredMsg>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT msg_id, kind, origin, dest, flags, hops_left, ts, seq, body, signature, rx_time, delivery
             FROM messages
             WHERE kind = 'ack' AND substr(body, 1, 8) = ?1 AND upper(origin) != upper(?2)",
        )?;
        let rows = stmt.query_map(params![msg_id.0.as_slice(), our_call], map_full_row)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// The latest ACK `our_call` keyed for `msg_id`, if it is still stored.
    pub fn own_ack_for(&self, msg_id: &MsgId, our_call: &str) -> Result<Option<StoredMsg>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT msg_id, kind, origin, dest, flags, hops_left, ts, seq, body, signature, rx_time, delivery
             FROM messages
             WHERE kind = 'ack' AND substr(body, 1, 8) = ?1 AND upper(origin) = upper(?2)
             ORDER BY seq DESC LIMIT 1",
        )?;
        Ok(stmt
            .query_row(params![msg_id.0.as_slice(), our_call], map_full_row)
            .optional()?)
    }

    pub fn group_all_received(&self, group: &str, msg_id: &MsgId) -> Result<bool> {
        let members = self.group_members(group)?;
        if members.is_empty() {
            return Ok(false);
        }
        let got = self.receipts_for(group, msg_id)?;
        Ok(members
            .iter()
            .all(|m| got.iter().any(|g| g.eq_ignore_ascii_case(m))))
    }

    pub fn have_digest(
        &self,
        dest: &str,
        max_msgs: usize,
        max_age_hours: u64,
    ) -> Result<Vec<String>> {
        let cutoff = Self::now().saturating_sub((max_age_hours * 3600) as u32);
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT msg_id FROM messages WHERE dest = ?1 AND rx_time >= ?2
             ORDER BY rx_time DESC LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![dest, cutoff as i64, max_msgs as i64], |r| r.get(0))?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    pub fn checkin(
        &self,
        callsign: &str,
        note: &str,
        grid: Option<&str>,
        snr: Option<f32>,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO checkins(callsign, note, at, grid, snr) VALUES(?1,?2,?3,?4,?5)
             ON CONFLICT(callsign) DO UPDATE SET note=excluded.note, at=excluded.at, grid=excluded.grid, snr=excluded.snr",
            params![callsign, note, Self::now() as i64, grid, snr],
        )?;
        Ok(())
    }

    pub fn checkins(&self) -> Result<Vec<(String, String, u32, Option<String>, Option<f32>)>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt =
            conn.prepare("SELECT callsign, note, at, grid, snr FROM checkins ORDER BY at DESC")?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get::<_, i64>(2)? as u32,
                r.get(3)?,
                r.get(4)?,
            ))
        })?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    pub fn welfare(&self, callsign: &str, code: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO welfare(callsign, code, at) VALUES(?1,?2,?3)
             ON CONFLICT(callsign) DO UPDATE SET code=excluded.code, at=excluded.at",
            params![callsign, code, Self::now() as i64],
        )?;
        Ok(())
    }

    pub fn welfare_of(&self, callsign: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().unwrap();
        Ok(conn
            .query_row(
                "SELECT code FROM welfare WHERE callsign = ?1",
                params![callsign],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn set_mute(&self, target: &str, mute: bool) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        if mute {
            conn.execute(
                "INSERT OR IGNORE INTO mutes(target) VALUES(?1)",
                params![target],
            )?;
        } else {
            conn.execute("DELETE FROM mutes WHERE target = ?1", params![target])?;
        }
        Ok(())
    }

    pub fn is_muted(&self, target: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let n: i64 = conn.query_row(
            "SELECT COUNT(*) FROM mutes WHERE target = ?1",
            params![target],
            |r| r.get(0),
        )?;
        Ok(n > 0)
    }

    pub fn gc(&self) -> Result<()> {
        let cutoff = Self::now().saturating_sub((self.max_age_hours * 3600) as u32);
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "DELETE FROM seen WHERE first_seen < ?1",
            params![cutoff as i64],
        )?;
        // Keep conversation history forever; only bound the relay/hold window via hold_until.
        conn.execute(
            "UPDATE messages SET hold_until = 0 WHERE rx_time < ?1",
            params![cutoff as i64],
        )?;
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0))?;
        if count as u64 > self.max_msgs {
            let extra = count as u64 - self.max_msgs;
            conn.execute(
                "DELETE FROM messages WHERE msg_id IN (
                    SELECT msg_id FROM messages ORDER BY rx_time ASC LIMIT ?1
                )",
                params![extra as i64],
            )?;
        }
        Ok(())
    }
}

type RowTuple = (
    String,
    String,
    String,
    i64,
    i64,
    i64,
    i64,
    Vec<u8>,
    Option<Vec<u8>>,
    i64,
    String,
);

fn row_to_stored(id: MsgId, t: RowTuple) -> StoredMsg {
    let (kind, origin, dest, flags, hops, ts, seq, body, sig, rx, delivery) = t;
    StoredMsg {
        env: tuple_to_env(id, kind, origin, dest, flags, hops, ts, seq, body, sig),
        rx_time: rx as u32,
        delivery: Delivery::parse(&delivery),
    }
}

fn map_full_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<StoredMsg> {
    let hex: String = r.get(0)?;
    let id = MsgId::parse_hex(&hex).unwrap_or(MsgId([0; 8]));
    let t: RowTuple = (
        r.get(1)?,
        r.get(2)?,
        r.get(3)?,
        r.get(4)?,
        r.get(5)?,
        r.get(6)?,
        r.get(7)?,
        r.get(8)?,
        r.get(9)?,
        r.get(10)?,
        r.get(11)?,
    );
    Ok(row_to_stored(id, t))
}

fn tuple_to_env(
    id: MsgId,
    kind: String,
    origin: String,
    dest: String,
    flags: i64,
    hops: i64,
    ts: i64,
    seq: i64,
    body: Vec<u8>,
    sig: Option<Vec<u8>>,
) -> Envelope {
    let kind = match kind.as_str() {
        "ack" => MsgType::Ack,
        "beacon" => MsgType::Beacon,
        "have" => MsgType::Have,
        "want" => MsgType::Want,
        "ping" => MsgType::Ping,
        "checkin" => MsgType::Checkin,
        "status" => MsgType::Status,
        "form" => MsgType::Form,
        "file" => MsgType::File,
        "frag" => MsgType::Frag,
        _ => MsgType::Msg,
    };
    let mut signature = None;
    if let Some(s) = sig {
        if s.len() == 64 {
            let mut a = [0u8; 64];
            a.copy_from_slice(&s);
            signature = Some(a);
        }
    }
    Envelope {
        ver: crate::proto::VERSION,
        kind,
        flags: Flags(flags as u16),
        msg_id: id,
        origin: Callsign::from_raw(origin),
        dest: Callsign::from_raw(dest),
        hops_left: hops as u8,
        ts: ts as u32,
        seq: seq as u32,
        body,
        signature,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::{Envelope, FLAG_GROUP};

    #[test]
    fn bracket_marks() {
        assert_eq!(Delivery::Queued.ticks_bracket(), "[..]");
        assert_eq!(Delivery::Sent.ticks_bracket(), "[tx]");
        assert_eq!(Delivery::Relayed.ticks_bracket(), "[rl]");
        assert_eq!(Delivery::Delivered.ticks_bracket(), "[ok]");
        assert_eq!(Delivery::All.ticks_bracket(), "[all]");
        assert_eq!(Delivery::Relayed.ticks(true), "[rl]");
        assert_eq!(Delivery::Delivered.ticks(true), "[ok]");
        assert_ne!(
            Delivery::Relayed.ticks(true),
            Delivery::Delivered.ticks(true)
        );
        assert_eq!(via_bracket("rf"), "[rf]");
        assert_eq!(via_bracket("inet"), "[net]");
        assert_eq!(via_bracket("lan"), "[lan]");
        assert_eq!(via_bracket(""), "");
        assert_eq!(normalize_via(Some("peer")), Some("inet"));
        assert_eq!(normalize_via(None), None);
        assert_eq!(tries_bracket(0), "");
        assert_eq!(tries_bracket(1), "[x1]");
        assert_eq!(tries_bracket(3), "[x3]");
        assert_eq!(tries_bracket(4), "[x4]");
        assert!(Delivery::Relayed.can_advance(Delivery::Delivered));
        assert!(!Delivery::Delivered.can_advance(Delivery::Relayed));
        assert!(Delivery::Sent.can_advance(Delivery::Gateway));
        assert!(Delivery::Gateway.can_advance(Delivery::Delivered));
        assert!(!Delivery::Delivered.can_advance(Delivery::Gateway));
        assert!(!Delivery::All.can_advance(Delivery::Gateway));
        assert!(!Delivery::Failed.can_advance(Delivery::Gateway));
        assert!(Delivery::Delivered.can_advance(Delivery::Delivered));
        assert!(Delivery::Relayed.can_advance(Delivery::Failed));
        assert!(!Delivery::Failed.can_advance(Delivery::Relayed));
        assert!(Delivery::Failed.can_advance(Delivery::Delivered));
        assert!(!Delivery::Delivered.can_advance(Delivery::Failed));
        assert_eq!(Delivery::Failed.ticks_bracket(), "[no]");
        let stamp = chat_stamp(Some("2026-09-18T12:00:00Z"));
        assert_eq!(stamp.len(), 19);
        assert!(stamp.chars().nth(10) == Some(' '));
        assert!(stamp.chars().nth(13) == Some(':'));
        assert!(stamp.chars().nth(16) == Some(':'));
    }

    #[test]
    fn a_peer_key_is_kept_and_a_new_one_reported_as_changed() {
        let s = Store::open_memory().unwrap();
        assert_eq!(s.peer_key("G0ABC").unwrap(), None);
        assert_eq!(
            s.set_peer_key("g0abc", &[1; 32]).unwrap(),
            PeerKeyChange::New
        );
        assert_eq!(
            s.set_peer_key("G0ABC", &[1; 32]).unwrap(),
            PeerKeyChange::Same
        );
        assert_eq!(s.peer_key("G0ABC").unwrap(), Some([1; 32]));
        assert_eq!(
            s.set_peer_key("G0ABC", &[2; 32]).unwrap(),
            PeerKeyChange::Changed
        );
        assert_eq!(s.peer_key("g0abc").unwrap(), Some([2; 32]));
    }

    #[test]
    fn two_sends_get_distinct_seqs_and_ids() {
        use crate::proto::{Callsign, Flags};
        let s = Store::open_memory().unwrap();
        let origin = Callsign::parse("~RFSIMB").unwrap();
        let a = Callsign::parse("~RFSIMA").unwrap();
        let c = Callsign::parse("~RFSIMC").unwrap();
        let seq1 = s.next_seq(origin.as_str()).unwrap();
        let seq2 = s.next_seq(origin.as_str()).unwrap();
        assert_eq!(seq1, 1);
        assert_eq!(seq2, 2);
        let e1 =
            Envelope::new_msg(origin.clone(), a, seq1, b"for A".to_vec(), 3, Flags::new()).unwrap();
        let e2 =
            Envelope::new_msg(origin.clone(), c, seq2, b"for C".to_vec(), 3, Flags::new()).unwrap();
        assert_ne!(e1.msg_id, e2.msg_id);
        s.insert(&e1, Delivery::Sent).unwrap();
        s.insert(&e2, Delivery::Sent).unwrap();
        assert_eq!(
            s.msgid_of_body(origin.as_str(), e1.dest.as_str(), &e1.body)
                .unwrap(),
            Some(e1.msg_id)
        );
        assert_eq!(
            s.msgid_of_body(origin.as_str(), e2.dest.as_str(), &e2.body)
                .unwrap(),
            Some(e2.msg_id)
        );
    }

    #[test]
    fn rf_tx_counts_radio_sends() {
        let s = Store::open_memory().unwrap();
        let env = Envelope::new_msg(
            Callsign::parse("G4ABC").unwrap(),
            Callsign::parse("M0XYZ").unwrap(),
            1,
            b"hi".to_vec(),
            3,
            Flags::new(),
        )
        .unwrap();
        s.insert(&env, Delivery::Queued).unwrap();
        assert_eq!(s.rf_tx_of(&env.msg_id).unwrap(), 0);
        assert_eq!(s.bump_rf_tx(&env.msg_id).unwrap(), 1);
        assert_eq!(s.bump_rf_tx(&env.msg_id).unwrap(), 2);
        assert_eq!(s.rf_tx_of(&env.msg_id).unwrap(), 2);
    }

    #[test]
    fn rx_medium_is_first_hop() {
        let s = Store::open_memory().unwrap();
        let env = Envelope::new_msg(
            Callsign::parse("G4ABC").unwrap(),
            Callsign::parse("M0XYZ").unwrap(),
            1,
            b"hi".to_vec(),
            3,
            Flags::new(),
        )
        .unwrap();
        assert!(s.rx_medium(&env.msg_id).unwrap().is_none());
        s.add_hop(&env.msg_id, "G4ABC", "rf", Some(8.0)).unwrap();
        s.add_hop(&env.msg_id, "M0XYZ", "inet", None).unwrap();
        assert_eq!(s.rx_medium(&env.msg_id).unwrap().as_deref(), Some("rf"));
    }

    #[test]
    fn purge_channel_is_local_and_scoped() {
        let s = Store::open_memory().unwrap();
        let mut bulletin = Envelope::new_msg(
            Callsign::parse("G4ABC").unwrap(),
            Callsign::from_raw("BULLETIN"),
            1,
            b"pub".to_vec(),
            3,
            Flags::new().with(FLAG_GROUP),
        )
        .unwrap();
        bulletin.flags.set(FLAG_GROUP, true);
        let mut ops = Envelope::new_msg(
            Callsign::parse("G4ABC").unwrap(),
            Callsign::from_raw("OPS"),
            2,
            b"priv".to_vec(),
            3,
            Flags::new().with(FLAG_GROUP),
        )
        .unwrap();
        ops.flags.set(FLAG_GROUP, true);
        let dm = Envelope::new_msg(
            Callsign::parse("G4ABC").unwrap(),
            Callsign::parse("M0XYZ").unwrap(),
            3,
            b"dm".to_vec(),
            3,
            Flags::new(),
        )
        .unwrap();
        s.insert(&bulletin, Delivery::Sent).unwrap();
        s.insert(&ops, Delivery::Sent).unwrap();
        s.insert(&dm, Delivery::Sent).unwrap();
        assert_eq!(s.purge_channel("#bulletin", Some("G4ABC")).unwrap(), 1);
        assert!(s.get(&bulletin.msg_id).unwrap().is_none());
        assert!(s.get(&ops.msg_id).unwrap().is_some());
        assert!(s.get(&dm.msg_id).unwrap().is_some());
        assert_eq!(s.purge_channel("M0XYZ", Some("G4ABC")).unwrap(), 1);
        assert!(s.get(&dm.msg_id).unwrap().is_none());
        assert!(s.get(&ops.msg_id).unwrap().is_some());
    }

    #[test]
    fn insert_and_dedupe() {
        let s = Store::open_memory().unwrap();
        let env = Envelope::new_msg(
            Callsign::parse("G4ABC").unwrap(),
            Callsign::parse("M0XYZ").unwrap(),
            1,
            b"hi".to_vec(),
            3,
            Flags::new(),
        )
        .unwrap();
        assert!(s.insert(&env, Delivery::Queued).unwrap());
        assert!(!s.insert(&env, Delivery::Queued).unwrap());
        assert!(s.seen_before(&env.msg_id).unwrap());
        s.set_delivery(&env.msg_id, Delivery::Delivered).unwrap();
        assert_eq!(
            s.delivery_of(&env.msg_id).unwrap(),
            Some(Delivery::Delivered)
        );
    }

    #[test]
    fn next_hold_picks_soonest_relay_or_retry() {
        let s = Store::open_memory().unwrap();
        let retry = Envelope::new_msg(
            Callsign::parse("G4ABC").unwrap(),
            Callsign::parse("M0XYZ").unwrap(),
            1,
            b"hi".to_vec(),
            3,
            Flags::new(),
        )
        .unwrap();
        let relay = Envelope::new_msg(
            Callsign::parse("M0XYZ").unwrap(),
            Callsign::parse("G4ABC").unwrap(),
            2,
            b"ho".to_vec(),
            3,
            Flags::new(),
        )
        .unwrap();
        s.insert(&retry, Delivery::Sent).unwrap();
        s.insert(&relay, Delivery::Queued).unwrap();
        s.set_hold(&retry.msg_id, 400, 3).unwrap();
        s.set_hold(&relay.msg_id, 250, 3).unwrap();
        assert_eq!(
            s.next_hold("G4ABC", 3).unwrap(),
            Some(NextHold {
                due: 250,
                kind: "relay"
            })
        );
        s.set_hold(&relay.msg_id, 0, 3).unwrap();
        assert_eq!(
            s.next_hold("G4ABC", 3).unwrap(),
            Some(NextHold {
                due: 400,
                kind: "retry"
            })
        );
        s.set_hold(&retry.msg_id, 0, 3).unwrap();
        assert!(s.next_hold("G4ABC", 3).unwrap().is_none());
    }

    #[test]
    fn retry_due_lists_unacked_sent() {
        let s = Store::open_memory().unwrap();
        let env = Envelope::new_msg(
            Callsign::parse("G4ABC").unwrap(),
            Callsign::parse("M0XYZ").unwrap(),
            1,
            b"hi".to_vec(),
            3,
            Flags::new(),
        )
        .unwrap();
        s.insert(&env, Delivery::Sent).unwrap();
        s.set_hold(&env.msg_id, 1, 3).unwrap();
        let due = s.retry_due(10, "G4ABC", 3).unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].1, 0);
        // Hearing our own frame paints [rl] but the ACK is still outstanding.
        s.set_delivery(&env.msg_id, Delivery::Relayed).unwrap();
        assert_eq!(s.retry_due(10, "G4ABC", 3).unwrap().len(), 1);
        // [ok] with the hold still set stays due. A closed group is waiting
        // on the other members. A direct message clears the hold in the ACK
        // handler, and the ARQ loop drops it via still_awaiting_ack.
        s.set_delivery(&env.msg_id, Delivery::Delivered).unwrap();
        assert_eq!(s.retry_due(10, "G4ABC", 3).unwrap().len(), 1);
        s.set_delivery(&env.msg_id, Delivery::Sent).unwrap();
        assert!(s.advance_delivery(&env.msg_id, Delivery::Failed).unwrap());
        assert!(s.retry_due(100, "G4ABC", 3).unwrap().is_empty());
        assert!(!s.advance_delivery(&env.msg_id, Delivery::Failed).unwrap());
        assert!(!s.advance_delivery(&env.msg_id, Delivery::Relayed).unwrap());
        assert_eq!(s.delivery_of(&env.msg_id).unwrap(), Some(Delivery::Failed));
        s.set_delivery(&env.msg_id, Delivery::Sent).unwrap();
        s.bump_retry(&env.msg_id, 20).unwrap();
        assert_eq!(s.retries_of(&env.msg_id).unwrap(), 1);
        assert!(s.retry_due(10, "G4ABC", 3).unwrap().is_empty());
        assert_eq!(s.retry_due(20, "G4ABC", 3).unwrap().len(), 1);
    }

    #[test]
    fn queue_depth_counts_what_will_still_key() {
        let s = Store::open_memory().unwrap();
        let mk = |from: &str, to: &str, seq, flags: Flags| {
            Envelope::new_msg(
                Callsign::parse(from).unwrap(),
                Callsign::from_raw(to),
                seq,
                b"line".to_vec(),
                3,
                flags,
            )
            .unwrap()
        };
        let group = Flags::new().with(crate::proto::FLAG_GROUP);
        let waiting = mk("G4ABC", "M0XYZ", 1, Flags::new());
        let acked = mk("G4ABC", "M0XYZ", 2, Flags::new());
        let group_ok = mk("G4ABC", "NET", 3, group);
        let failed = mk("G4ABC", "M0XYZ", 4, Flags::new());
        let heard = mk("M0XYZ", "G4ABC", 1, Flags::new());
        let mut beacon = mk("M0XYZ", "BEACON", 2, Flags::new());
        beacon.kind = MsgType::Beacon;
        beacon.hops_left = 0;
        let relay = mk("M0XYZ", "2E0CCC", 3, Flags::new());
        let cancelled = mk("M0XYZ", "2E0CCC", 4, Flags::new());
        s.insert(&waiting, Delivery::Sent).unwrap();
        s.insert(&acked, Delivery::Delivered).unwrap();
        s.insert(&group_ok, Delivery::Delivered).unwrap();
        s.insert(&failed, Delivery::Failed).unwrap();
        s.insert(&heard, Delivery::Queued).unwrap();
        s.insert(&beacon, Delivery::Queued).unwrap();
        s.insert(&relay, Delivery::Queued).unwrap();
        s.insert(&cancelled, Delivery::Queued).unwrap();
        for id in [
            &waiting.msg_id,
            &acked.msg_id,
            &group_ok.msg_id,
            &relay.msg_id,
            &cancelled.msg_id,
        ] {
            s.set_hold(id, 50, 3).unwrap();
        }
        s.suppress(&cancelled.msg_id).unwrap();
        // QA v0.1.96: every frame heard is stored `queued`, and the count
        // grew with each beacon. Our DM waiting on its receipt and our group
        // line at [ok] still key; the DM at [ok] and the failed line do not.
        // A held relay counts toward hold only.
        assert_eq!(s.queue_depth("G4ABC", 3).unwrap(), (2, 3));
        // The group line's last copy has gone (three retries of three): it
        // now only waits for a late receipt, with nothing left to key.
        for _ in 0..3 {
            s.bump_retry(&group_ok.msg_id, 50).unwrap();
        }
        assert_eq!(s.queue_depth("G4ABC", 3).unwrap(), (1, 2));
        s.set_hold(&waiting.msg_id, 0, 3).unwrap();
        s.set_hold(&group_ok.msg_id, 0, 3).unwrap();
        s.set_hold(&relay.msg_id, 0, 3).unwrap();
        assert_eq!(s.queue_depth("G4ABC", 3).unwrap(), (0, 0));
    }

    #[test]
    fn group_receipts() {
        let s = Store::open_memory().unwrap();
        s.group_create("net", &["G4ABC".into(), "M0XYZ".into()])
            .unwrap();
        let env = Envelope::new_msg(
            Callsign::parse("G4ABC").unwrap(),
            Callsign::from_raw("NET"),
            1,
            b"hello".to_vec(),
            3,
            Flags::new().with(crate::proto::FLAG_GROUP),
        )
        .unwrap();
        s.insert(&env, Delivery::Sent).unwrap();
        s.receipt("net", &env.msg_id, "G4ABC").unwrap();
        assert!(!s.group_all_received("net", &env.msg_id).unwrap());
        s.receipt("net", &env.msg_id, "m0xyz").unwrap();
        assert!(s.group_all_received("net", &env.msg_id).unwrap());
        assert!(s.is_group_member("net", "G4ABC").unwrap());
        s.group_remove_member("net", "G4ABC").unwrap();
        assert!(!s.is_group_member("net", "G4ABC").unwrap());
        assert!(s.is_group_member("net", "M0XYZ").unwrap());
        s.group_forget("net").unwrap();
        assert!(s.group_members("net").unwrap().is_empty());
        assert!(!s.group_list().unwrap().iter().any(|n| n == "net"));
    }

    #[test]
    fn held_acks_are_found_by_the_message_they_answer() {
        let s = Store::open_memory().unwrap();
        let msg = Envelope::new_msg(
            Callsign::parse("G4AAA").unwrap(),
            Callsign::from_raw("NET"),
            1,
            b"g1".to_vec(),
            6,
            Flags::new().with(crate::proto::FLAG_GROUP),
        )
        .unwrap();
        let other = Envelope::new_msg(
            Callsign::parse("G4AAA").unwrap(),
            Callsign::from_raw("NET"),
            2,
            b"g2".to_vec(),
            6,
            Flags::new().with(crate::proto::FLAG_GROUP),
        )
        .unwrap();
        s.insert(&msg, Delivery::Queued).unwrap();
        let d = Envelope::ack_for(&msg, Callsign::parse("M0DDD").unwrap(), 1, Some(9.0));
        let e = Envelope::ack_for(&msg, Callsign::parse("G4EEE").unwrap(), 1, None);
        let ours_old = Envelope::ack_for(&msg, Callsign::parse("2E0CCC").unwrap(), 3, None);
        let ours = Envelope::ack_for(&msg, Callsign::parse("2E0CCC").unwrap(), 4, None);
        let unrelated = Envelope::ack_for(&other, Callsign::parse("M0DDD").unwrap(), 2, None);
        for a in [&d, &e, &ours_old, &ours, &unrelated] {
            s.insert(a, Delivery::Queued).unwrap();
        }
        let mut held: Vec<String> = s
            .acks_for(&msg.msg_id, "2e0ccc")
            .unwrap()
            .into_iter()
            .map(|m| m.env.origin.to_string())
            .collect();
        held.sort();
        assert_eq!(held, vec!["G4EEE", "M0DDD"]);
        let own = s.own_ack_for(&msg.msg_id, "2e0ccc").unwrap().unwrap();
        assert_eq!(own.env.msg_id, ours.msg_id);
        assert!(s.own_ack_for(&other.msg_id, "2E0CCC").unwrap().is_none());
    }

    #[test]
    fn a_gateway_line_stays_gw_when_it_expires_or_is_flushed() {
        let s = Store::open_memory().unwrap();
        let env = Envelope::new_msg(
            Callsign::parse("G4ABC").unwrap(),
            Callsign::from_raw("BULLETIN"),
            1,
            b"hub took it".to_vec(),
            3,
            Flags::new(),
        )
        .unwrap();
        s.insert(&env, Delivery::Queued).unwrap();
        assert!(s.advance_delivery(&env.msg_id, Delivery::Gateway).unwrap());
        // The late send-side update must not walk it back to [tx].
        s.set_delivery(&env.msg_id, Delivery::Sent).unwrap();
        assert_eq!(s.delivery_of(&env.msg_id).unwrap(), Some(Delivery::Gateway));
        s.set_hold(&env.msg_id, 1, 3).unwrap();
        let now = crate::proto::now_ts();
        assert_eq!(s.retry_due(now, "G4ABC", 3).unwrap().len(), 1);
        assert!(s
            .expire_outbound("G4ABC", now + 7200, 3600)
            .unwrap()
            .is_empty());
        assert_eq!(s.delivery_of(&env.msg_id).unwrap(), Some(Delivery::Gateway));
        assert!(
            s.retry_due(now, "G4ABC", 3).unwrap().is_empty(),
            "retries stop"
        );
        s.set_hold(&env.msg_id, 1, 3).unwrap();
        assert!(s.flush_outbound("G4ABC").unwrap().is_empty());
        assert_eq!(s.delivery_of(&env.msg_id).unwrap(), Some(Delivery::Gateway));
        assert!(s.retry_due(now, "G4ABC", 3).unwrap().is_empty());
    }

    #[test]
    fn old_outbound_expires_and_flush_clears_the_rest() {
        let s = Store::open_memory().unwrap();
        let env = Envelope::new_msg(
            Callsign::parse("G4ABC").unwrap(),
            Callsign::parse("M0XYZ").unwrap(),
            1,
            b"old".to_vec(),
            3,
            Flags::new(),
        )
        .unwrap();
        s.insert(&env, Delivery::Sent).unwrap();
        s.set_hold(&env.msg_id, 1, 3).unwrap();
        let now = crate::proto::now_ts();
        assert!(s.expire_outbound("G4ABC", now, 3600).unwrap().is_empty());
        let expired = s.expire_outbound("G4ABC", now + 7200, 3600).unwrap();
        assert_eq!(expired, vec![env.msg_id]);
        assert_eq!(s.delivery_of(&env.msg_id).unwrap(), Some(Delivery::Failed));

        let fresh = Envelope::new_msg(
            Callsign::parse("G4ABC").unwrap(),
            Callsign::parse("M0XYZ").unwrap(),
            2,
            b"fresh".to_vec(),
            3,
            Flags::new(),
        )
        .unwrap();
        s.insert(&fresh, Delivery::Relayed).unwrap();
        s.bump_retry(&fresh.msg_id, now.saturating_sub(1)).unwrap();
        s.bump_retry(&fresh.msg_id, now.saturating_sub(1)).unwrap();
        s.bump_retry(&fresh.msg_id, now.saturating_sub(1)).unwrap();
        let waiting = s.ack_wait_due(now, "G4ABC", 3).unwrap();
        assert_eq!(waiting.len(), 1);
        assert_eq!(waiting[0].env.msg_id, fresh.msg_id);
        assert!(s.retry_due(now, "G4ABC", 3).unwrap().is_empty());

        let flushed = s.flush_outbound("g4abc").unwrap();
        assert_eq!(flushed, vec![fresh.msg_id]);
        assert_eq!(
            s.delivery_of(&fresh.msg_id).unwrap(),
            Some(Delivery::Failed)
        );
    }

    #[test]
    fn long_group_name_matches_packed_dest() {
        let s = Store::open_memory().unwrap();
        {
            let conn = s.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO groups(name, closed, created, default_prio) VALUES('compatriots', 1, 1, 0)",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO group_members(group_name, callsign) VALUES('compatriots', 'M7TJF')",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO group_members(group_name, callsign) VALUES('compatriots', 'TF101')",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO messages(msg_id, kind, origin, dest, flags, hops_left, ts, seq, body, rx_time, delivery, is_group)
                 VALUES('deadbeef', 'msg', 'M7TJF', 'COMPATRIOTS', 0, 3, 1, 1, x'6869', 1, 'sent', 1)",
                [],
            )
            .unwrap();
        }
        assert!(!s.is_group_member("compatri", "M7TJF").unwrap());
        s.pack_group_names().unwrap();
        assert!(s.is_group_member("compatri", "M7TJF").unwrap());
        assert!(s.is_group_member("compatri", "TF101").unwrap());
        assert_eq!(s.group_list().unwrap(), vec!["compatri".to_string()]);
        let dest: String = {
            let conn = s.conn.lock().unwrap();
            conn.query_row(
                "SELECT dest FROM messages WHERE msg_id = 'deadbeef'",
                [],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert_eq!(dest, "COMPATRI");
    }

    #[test]
    fn open_file_sets_wal() {
        let dir = std::env::temp_dir().join("wcr-store-wal-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("hub.db");
        Store::open(&p, 1, 10).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recently_heard_rf_filters_medium_and_dial() {
        let s = Store::open_memory().unwrap();
        s.heard_touch("G4ABC", None, None, false, "inet", Some(144950))
            .unwrap();
        assert!(!s.recently_heard_rf("G4ABC", 600, 144950).unwrap());
        assert!(s.recently_heard("G4ABC", 600).unwrap());

        s.heard_touch("G4ABC", None, None, false, "rf", Some(7045))
            .unwrap();
        assert!(!s.recently_heard_rf("G4ABC", 600, 144950).unwrap());
        assert!(s.recently_heard_rf("G4ABC", 600, 7045).unwrap());
        assert!(!s.recently_heard_rf("G4ABC", 600, 0).unwrap());

        s.heard_touch("M0XYZ", None, None, false, "rf", None)
            .unwrap();
        assert!(!s.recently_heard_rf("M0XYZ", 600, 144950).unwrap());

        s.heard_touch("M7TJF", None, None, false, "rf", Some(144950))
            .unwrap();
        assert!(s.recently_heard_any_rf(600, 144950).unwrap());
        assert!(s.recently_heard_any_rf(600, 7045).unwrap());
        assert!(!s.recently_heard_any_rf(600, 146520).unwrap());
    }
}
