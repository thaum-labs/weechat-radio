//! SPDX-License-Identifier: Apache-2.0
//! Station names for the web page, so phones open it with no certificate
//! warning.
//!
//! Each station that asks gets `<callsign>.<zone>`, for example
//! `m7xyz.lan.weechatradio.com`. The hub answers DNS for that zone itself:
//!
//! - `m7xyz.lan.weechatradio.com` A: the home network address the station
//!   last reported (private addresses only).
//! - `_acme-challenge.m7xyz.lan.weechatradio.com` TXT: the proof the station
//!   is showing Let's Encrypt while it gets its certificate.
//!
//! Only the station whose key the hub has bound to that callsign can set its
//! own records. The station makes its own certificate key, so the hub never
//! sees it.
//!
//! The hub turns this on when `WCR_LAN_ZONE` is set. `WCR_LAN_NS` is the name
//! the registrar's NS record points at (default `hub.<WCR_DOMAIN>`), and
//! `WCR_LAN_DNS_BIND` is where DNS listens (default `0.0.0.0:5300`; Docker
//! maps port 53 to it).

use crate::error::Result;
use crate::rate_limit::{self, KeyedLimiter};
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use parking_lot::Mutex;
use rusqlite::{params, Connection};
use serde::Deserialize;
use serde_json::{json, Value};
use simple_dns::rdata::{RData, A, NS, SOA, TXT};
use simple_dns::{Name, Packet, PacketFlag, ResourceRecord, CLASS, QTYPE, RCODE, TYPE};
use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::hub_server::HubState;

/// Where a station reports its home network address and gets its name back.
pub const NAME_PATH: &str = "/api/v1/lan/name";
/// Where a station shows (or clears) its Let's Encrypt proof.
pub const PROOF_PATH: &str = "/api/v1/lan/proof";

/// Short, so a station that moves to a new address is found again quickly.
const TTL_SECS: u32 = 60;
/// A proof is only needed while Let's Encrypt checks it.
const PROOF_LIFE: Duration = Duration::from_secs(10 * 60);
/// A name no station has refreshed for this long is forgotten.
const FORGET_AFTER_SECS: i64 = 90 * 86_400;
/// A signed request older or newer than this is refused (no replays).
const MAX_CLOCK_SKEW_SECS: i64 = 10 * 60;
/// The label Let's Encrypt looks under for the DNS proof.
const ACME_LABEL: &str = "_acme-challenge";

pub struct LanZone {
    /// Lower case, no trailing dot, e.g. `lan.weechatradio.com`.
    zone: String,
    /// The name server the registrar delegates the zone to.
    ns: String,
    db: Mutex<Connection>,
    /// label -> address, mirrored from `db` so DNS answers never wait on disk.
    names: Mutex<HashMap<String, Ipv4Addr>>,
    /// label -> (proof, when it stops being shown).
    proofs: Mutex<HashMap<String, (String, Instant)>>,
    by_call: Arc<KeyedLimiter>,
}

impl LanZone {
    /// From the hub's environment. `None` when `WCR_LAN_ZONE` is not set.
    pub fn from_env() -> Option<Arc<Self>> {
        let zone = std::env::var("WCR_LAN_ZONE").unwrap_or_default();
        if zone.trim().is_empty() {
            return None;
        }
        let ns = std::env::var("WCR_LAN_NS")
            .ok()
            .filter(|s| !s.trim().is_empty());
        let ns = ns.unwrap_or_else(|| {
            let domain = std::env::var("WCR_DOMAIN").unwrap_or_default();
            format!("hub.{}", domain.trim())
        });
        let path = crate::config::default_data_dir().join("hub-lan.sqlite");
        match Self::open(&zone, &ns, Some(&path)) {
            Ok(z) => Some(Arc::new(z)),
            Err(e) => {
                tracing::warn!("lan names: {e}");
                None
            }
        }
    }

    /// `path` `None` keeps the names in memory (tests).
    pub fn open(zone: &str, ns: &str, path: Option<&Path>) -> Result<Self> {
        let conn = match path {
            Some(p) => {
                if let Some(dir) = p.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                Connection::open(p)?
            }
            None => Connection::open_in_memory()?,
        };
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS lan_names (
                label TEXT PRIMARY KEY,
                ip TEXT NOT NULL,
                updated INTEGER NOT NULL
            );",
        )?;
        let now = chrono::Utc::now().timestamp();
        conn.execute(
            "DELETE FROM lan_names WHERE updated < ?1",
            params![now - FORGET_AFTER_SECS],
        )?;
        let mut names = HashMap::new();
        {
            let mut stmt = conn.prepare("SELECT label, ip FROM lan_names")?;
            let rows =
                stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            for (label, ip) in rows.flatten() {
                if let Ok(ip) = ip.parse() {
                    names.insert(label, ip);
                }
            }
        }
        Ok(Self {
            zone: clean_name(zone),
            ns: clean_name(ns),
            db: Mutex::new(conn),
            names: Mutex::new(names),
            proofs: Mutex::new(HashMap::new()),
            by_call: rate_limit::per_hour(60),
        })
    }

    pub fn zone(&self) -> &str {
        &self.zone
    }

    /// The full name for a callsign's label.
    pub fn full_name(&self, label: &str) -> String {
        format!("{label}.{}", self.zone)
    }

    pub fn set_address(&self, label: &str, ip: Ipv4Addr) -> Result<()> {
        let now = chrono::Utc::now().timestamp();
        self.db.lock().execute(
            "INSERT INTO lan_names (label, ip, updated) VALUES (?1, ?2, ?3)
             ON CONFLICT(label) DO UPDATE SET ip = excluded.ip, updated = excluded.updated",
            params![label, ip.to_string(), now],
        )?;
        self.names.lock().insert(label.to_string(), ip);
        Ok(())
    }

    /// An empty `proof` takes it down.
    pub fn set_proof(&self, label: &str, proof: &str) {
        let mut proofs = self.proofs.lock();
        if proof.is_empty() {
            proofs.remove(label);
        } else {
            proofs.insert(label.into(), (proof.into(), Instant::now() + PROOF_LIFE));
        }
    }

    fn address(&self, label: &str) -> Option<Ipv4Addr> {
        self.names.lock().get(label).copied()
    }

    fn proof(&self, label: &str) -> Option<String> {
        let mut proofs = self.proofs.lock();
        match proofs.get(label) {
            Some((p, until)) if *until > Instant::now() => Some(p.clone()),
            Some(_) => {
                proofs.remove(label);
                None
            }
            None => None,
        }
    }

    /// The answer to one DNS query, as bytes to send back. `None` for
    /// anything that is not a readable query (nothing is sent).
    pub fn answer(&self, query: &[u8]) -> Option<Vec<u8>> {
        let q = Packet::parse(query).ok()?;
        if q.has_flags(PacketFlag::RESPONSE) {
            return None;
        }
        let mut reply = Packet::new_reply(q.id());
        if q.has_flags(PacketFlag::RECURSION_DESIRED) {
            reply.set_flags(PacketFlag::RECURSION_DESIRED);
        }
        let Some(question) = q.questions.first() else {
            *reply.rcode_mut() = RCODE::FormatError;
            return reply.build_bytes_vec().ok();
        };
        // The question goes back exactly as asked: resolvers mix the letter
        // case on purpose and check it comes back the same.
        reply.questions.push(question.clone());
        let asked = clean_name(&question.qname.to_string());
        let Some(inside) = self.inside(&asked) else {
            *reply.rcode_mut() = RCODE::Refused;
            return reply.build_bytes_vec().ok();
        };
        reply.set_flags(PacketFlag::AUTHORITATIVE_ANSWER);
        let qname = question.qname.clone();
        let wants = |t: TYPE| question.qtype == QTYPE::TYPE(t) || question.qtype == QTYPE::ANY;
        let zone = Name::new_unchecked(&self.zone);
        let ns = Name::new_unchecked(&self.ns);
        let soa = ResourceRecord::new(
            zone.clone(),
            CLASS::IN,
            TTL_SECS,
            RData::SOA(SOA {
                mname: ns.clone(),
                rname: Name::new_unchecked("hostmaster.weechatradio.com"),
                serial: 1,
                refresh: 3600,
                retry: 600,
                expire: 86_400,
                minimum: TTL_SECS,
            }),
        );
        let mut found = true;
        match inside {
            Inside::Apex => {
                if wants(TYPE::SOA) {
                    reply.answers.push(soa.clone());
                }
                if wants(TYPE::NS) {
                    reply.answers.push(ResourceRecord::new(
                        qname.clone(),
                        CLASS::IN,
                        3600,
                        RData::NS(NS(ns.clone())),
                    ));
                }
            }
            Inside::Station(label) => match self.address(&label) {
                Some(ip) => {
                    if wants(TYPE::A) {
                        reply.answers.push(ResourceRecord::new(
                            qname.clone(),
                            CLASS::IN,
                            TTL_SECS,
                            RData::A(A { address: ip.into() }),
                        ));
                    }
                }
                // A station showing a proof before it has an address still
                // exists, or resolvers would think the proof name cannot.
                None => found = self.proof(&label).is_some(),
            },
            Inside::Proof(label) => match self.proof(&label) {
                Some(p) => {
                    if wants(TYPE::TXT) {
                        let txt = TXT::new().with_string(&p).ok()?.into_owned();
                        reply.answers.push(ResourceRecord::new(
                            qname.clone(),
                            CLASS::IN,
                            TTL_SECS,
                            RData::TXT(txt),
                        ));
                    }
                }
                None => found = false,
            },
            Inside::Other => found = false,
        }
        if !found {
            *reply.rcode_mut() = RCODE::NameError;
        }
        if reply.answers.is_empty() {
            reply.name_servers.push(soa);
        }
        reply.build_bytes_vec().ok()
    }

    fn inside(&self, name: &str) -> Option<Inside> {
        if name == self.zone {
            return Some(Inside::Apex);
        }
        let rest = name.strip_suffix(&format!(".{}", self.zone))?;
        let parts: Vec<&str> = rest.split('.').collect();
        Some(match parts.as_slice() {
            [label] => Inside::Station((*label).to_string()),
            [acme, label] if *acme == ACME_LABEL => Inside::Proof((*label).to_string()),
            _ => Inside::Other,
        })
    }
}

enum Inside {
    Apex,
    Station(String),
    Proof(String),
    Other,
}

/// Lower case, no trailing dot.
fn clean_name(s: &str) -> String {
    s.trim().trim_end_matches('.').to_ascii_lowercase()
}

/// The DNS label for a callsign: `M7XYZ` -> `m7xyz`, `M7XYZ/P` -> `m7xyz-p`.
pub fn callsign_label(call: &str) -> String {
    let mut label: String = call
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    label = label.trim_matches('-').to_string();
    label.truncate(63);
    label
}

/// Home network addresses only: a name under weechatradio.com never points
/// at someone's public server.
pub fn is_home_address(ip: Ipv4Addr) -> bool {
    ip.is_private()
}

/// Answer DNS for the zone over UDP and TCP until the hub stops.
pub async fn serve_dns(zone: Arc<LanZone>, bind: &str) -> Result<()> {
    let udp = tokio::net::UdpSocket::bind(bind).await?;
    let tcp = tokio::net::TcpListener::bind(bind).await?;
    tracing::info!("lan names: DNS for {} on {bind}", zone.zone);
    let z = zone.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = tcp.accept().await else {
                continue;
            };
            let z = z.clone();
            tokio::spawn(async move {
                let _ = tokio::time::timeout(Duration::from_secs(10), tcp_exchange(&z, &mut sock))
                    .await;
            });
        }
    });
    let mut buf = vec![0u8; 1500];
    loop {
        let Ok((n, from)) = udp.recv_from(&mut buf).await else {
            continue;
        };
        if let Some(out) = zone.answer(&buf[..n]) {
            let _ = udp.send_to(&out, from).await;
        }
    }
}

/// DNS over TCP: each message has a two-byte length in front.
async fn tcp_exchange(zone: &LanZone, sock: &mut tokio::net::TcpStream) -> std::io::Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    loop {
        let len = sock.read_u16().await? as usize;
        let mut q = vec![0u8; len];
        sock.read_exact(&mut q).await?;
        let Some(out) = zone.answer(&q) else {
            return Ok(());
        };
        sock.write_u16(out.len() as u16).await?;
        sock.write_all(&out).await?;
    }
}

#[derive(Deserialize)]
struct NameAsk {
    ts: i64,
    ip: String,
}

#[derive(Deserialize)]
struct ProofAsk {
    ts: i64,
    #[serde(default)]
    proof: String,
}

type Reply = (StatusCode, Json<Value>);

fn refuse(status: StatusCode, msg: &str) -> Reply {
    (status, Json(json!({ "ok": false, "error": msg })))
}

/// The signed-in station's label, or why not.
fn station_label(
    st: &HubState,
    headers: &HeaderMap,
    body: &[u8],
    ts: i64,
) -> std::result::Result<(Arc<LanZone>, String), Reply> {
    let Some(zone) = st.lan.clone() else {
        return Err(refuse(
            StatusCode::NOT_FOUND,
            "this hub does not give out names",
        ));
    };
    let call = crate::net::hub_mail::verify_station(
        st,
        headers,
        body,
        crate::net::hub_mail::Unbound::Refuse,
    )
    .map_err(|(s, msg)| refuse(s, &msg))?;
    if (chrono::Utc::now().timestamp() - ts).abs() > MAX_CLOCK_SKEW_SECS {
        return Err(refuse(
            StatusCode::BAD_REQUEST,
            "this computer's clock is wrong",
        ));
    }
    if !rate_limit::allow(&zone.by_call, &call) {
        return Err(refuse(
            StatusCode::TOO_MANY_REQUESTS,
            "too many name updates, try later",
        ));
    }
    let label = callsign_label(&call);
    if label.is_empty() || label.starts_with(ACME_LABEL) {
        return Err(refuse(
            StatusCode::BAD_REQUEST,
            "this callsign cannot have a name",
        ));
    }
    Ok((zone, label))
}

/// `POST /api/v1/lan/name {ts, ip}`: point the station's name at its home
/// network address. Answers `{ok, name}`.
pub async fn post_name(State(st): State<HubState>, headers: HeaderMap, body: Bytes) -> Reply {
    let Ok(ask) = serde_json::from_slice::<NameAsk>(&body) else {
        return refuse(StatusCode::BAD_REQUEST, "bad request");
    };
    let (zone, label) = match station_label(&st, &headers, &body, ask.ts) {
        Ok(x) => x,
        Err(r) => return r,
    };
    let Ok(ip) = ask.ip.trim().parse::<Ipv4Addr>() else {
        return refuse(StatusCode::BAD_REQUEST, "not an IPv4 address");
    };
    if !is_home_address(ip) {
        return refuse(
            StatusCode::BAD_REQUEST,
            "only home network addresses can have a name",
        );
    }
    if let Err(e) = zone.set_address(&label, ip) {
        tracing::warn!("lan names: {e}");
        return refuse(StatusCode::INTERNAL_SERVER_ERROR, "could not save the name");
    }
    (
        StatusCode::OK,
        Json(json!({ "ok": true, "name": zone.full_name(&label) })),
    )
}

/// `POST /api/v1/lan/proof {ts, proof}`: show (or with `""`, take down) the
/// station's Let's Encrypt DNS proof.
pub async fn post_proof(State(st): State<HubState>, headers: HeaderMap, body: Bytes) -> Reply {
    let Ok(ask) = serde_json::from_slice::<ProofAsk>(&body) else {
        return refuse(StatusCode::BAD_REQUEST, "bad request");
    };
    let (zone, label) = match station_label(&st, &headers, &body, ask.ts) {
        Ok(x) => x,
        Err(r) => return r,
    };
    let proof = ask.proof.trim();
    // A Let's Encrypt DNS proof is a base64url SHA-256: 43 characters.
    let looks_right = proof.len() <= 64
        && proof
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if !looks_right {
        return refuse(StatusCode::BAD_REQUEST, "that is not a certificate proof");
    }
    zone.set_proof(&label, proof);
    (
        StatusCode::OK,
        Json(json!({ "ok": true, "name": zone.full_name(&label) })),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zone() -> LanZone {
        LanZone::open("lan.example.com", "hub.example.com", None).unwrap()
    }

    fn ask(name: &str, qtype: TYPE) -> Vec<u8> {
        let mut q = Packet::new_query(7);
        q.set_flags(PacketFlag::RECURSION_DESIRED);
        q.questions.push(simple_dns::Question::new(
            Name::new_unchecked(name),
            QTYPE::TYPE(qtype),
            simple_dns::QCLASS::CLASS(CLASS::IN),
            false,
        ));
        q.build_bytes_vec().unwrap()
    }

    /// What came back, in a form tests can compare.
    struct Got {
        rcode: RCODE,
        authoritative: bool,
        qname: String,
        answers: Vec<String>,
        authority: usize,
    }

    fn reply(z: &LanZone, name: &str, qtype: TYPE) -> Got {
        let bytes = z.answer(&ask(name, qtype)).unwrap();
        let p = Packet::parse(&bytes).unwrap();
        let answers = p
            .answers
            .iter()
            .map(|rr| match &rr.rdata {
                RData::A(a) => Ipv4Addr::from(a.address).to_string(),
                RData::TXT(t) => String::from_utf8_lossy(t.iter_raw().next().unwrap().0).into(),
                RData::NS(ns) => ns.0.to_string(),
                RData::SOA(soa) => format!("SOA {}", soa.mname),
                other => format!("{other:?}"),
            })
            .collect();
        Got {
            rcode: p.rcode(),
            authoritative: p.has_flags(PacketFlag::AUTHORITATIVE_ANSWER),
            qname: p.questions[0].qname.to_string(),
            answers,
            authority: p.name_servers.len(),
        }
    }

    #[test]
    fn a_station_name_points_at_its_home_address() {
        let z = zone();
        z.set_address("m7xyz", "192.168.1.20".parse().unwrap())
            .unwrap();
        // Mixed case on purpose: it must come back exactly as asked.
        let r = reply(&z, "M7xYz.Lan.Example.com", TYPE::A);
        assert_eq!(r.rcode, RCODE::NoError);
        assert!(r.authoritative);
        assert_eq!(r.qname, "M7xYz.Lan.Example.com");
        assert_eq!(r.answers, vec!["192.168.1.20"]);
        // Another type: the name exists, there is just no answer.
        let r = reply(&z, "m7xyz.lan.example.com", TYPE::AAAA);
        assert_eq!(r.rcode, RCODE::NoError);
        assert!(r.answers.is_empty());
        assert_eq!(r.authority, 1);
    }

    #[test]
    fn a_proof_shows_while_it_is_set_and_keeps_its_station_name_alive() {
        let z = zone();
        let proof_name = "_acme-challenge.g4abc.lan.example.com";
        assert_eq!(reply(&z, proof_name, TYPE::TXT).rcode, RCODE::NameError);
        z.set_proof("g4abc", "abcDEF_-123");
        let r = reply(&z, proof_name, TYPE::TXT);
        assert_eq!(r.rcode, RCODE::NoError);
        assert_eq!(r.answers, vec!["abcDEF_-123"]);
        // The parent name must not say "no such name", or a resolver that
        // walks down one label at a time stops before the proof.
        assert_eq!(
            reply(&z, "g4abc.lan.example.com", TYPE::A).rcode,
            RCODE::NoError
        );
        z.set_proof("g4abc", "");
        assert_eq!(reply(&z, proof_name, TYPE::TXT).rcode, RCODE::NameError);
    }

    #[test]
    fn the_zone_names_its_server_and_refuses_other_zones() {
        let z = zone();
        assert_eq!(
            reply(&z, "lan.example.com", TYPE::NS).answers,
            vec!["hub.example.com"]
        );
        assert_eq!(
            reply(&z, "lan.example.com", TYPE::SOA).answers,
            vec!["SOA hub.example.com"]
        );
        assert_eq!(
            reply(&z, "nobody.lan.example.com", TYPE::A).rcode,
            RCODE::NameError
        );
        assert_eq!(reply(&z, "example.org", TYPE::A).rcode, RCODE::Refused);
    }

    #[test]
    fn callsign_labels_are_plain_dns_labels() {
        assert_eq!(callsign_label("M7XYZ"), "m7xyz");
        assert_eq!(callsign_label("M7XYZ/P"), "m7xyz-p");
        assert_eq!(callsign_label("G4ABC-1"), "g4abc-1");
    }

    #[test]
    fn only_home_addresses_get_a_name() {
        assert!(is_home_address("10.0.0.5".parse().unwrap()));
        assert!(is_home_address("172.20.1.1".parse().unwrap()));
        assert!(is_home_address("192.168.0.9".parse().unwrap()));
        assert!(!is_home_address("8.8.8.8".parse().unwrap()));
        assert!(!is_home_address("127.0.0.1".parse().unwrap()));
    }

    #[test]
    fn names_survive_a_hub_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lan.sqlite");
        {
            let z = LanZone::open("lan.example.com", "hub.example.com", Some(&path)).unwrap();
            z.set_address("m7xyz", "10.1.2.3".parse().unwrap()).unwrap();
        }
        let z = LanZone::open("lan.example.com", "hub.example.com", Some(&path)).unwrap();
        assert_eq!(z.address("m7xyz"), Some(Ipv4Addr::new(10, 1, 2, 3)));
    }
}
