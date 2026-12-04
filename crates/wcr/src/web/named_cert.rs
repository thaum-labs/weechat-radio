//! SPDX-License-Identifier: Apache-2.0
//! A certificate browsers trust, so the page opens with no warning.
//!
//! The station asks its hub for a name (`m7xyz.lan.weechatradio.com`) that
//! points at this computer's home network address, then gets a free Let's
//! Encrypt certificate for that name. Let's Encrypt checks a DNS proof the
//! hub shows for us, so nothing needs to be open to the internet. The key is
//! made here and never leaves this computer.
//!
//! Best effort: with no hub, no internet, or a hub that gives out no names,
//! the page keeps its self-signed certificate and works as before.

use super::tls::Certs;
use crate::config::Config;
use crate::error::{Error, Result};
use crate::proto::IdentityKeys;
use instant_acme::{
    Account, AccountCredentials, AuthorizationStatus, ChallengeType, Identifier, NewAccount,
    NewOrder, OrderStatus, RetryPolicy,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// Let's Encrypt. `WCR_ACME_DIRECTORY` points tests at a test server, with
/// `WCR_ACME_ROOT` naming that server's root certificate.
const LETS_ENCRYPT: &str = "https://acme-v02.api.letsencrypt.org/directory";
/// How often the station tells the hub its address and checks the
/// certificate.
const CHECK_EVERY: Duration = Duration::from_secs(30 * 60);
/// When the hub cannot be asked yet (the station has not connected to it,
/// no network): ask again after this, doubling up to `CHECK_EVERY`.
const SOON: Duration = Duration::from_secs(2 * 60);
/// After a failed certificate attempt: wait this long, doubling up to a day,
/// so a broken setup never hits Let's Encrypt's limits.
const FIRST_RETRY: Duration = Duration::from_secs(60 * 60);
const LONGEST_RETRY: Duration = Duration::from_secs(24 * 60 * 60);
/// Renew when less than this share of the certificate's life is left
/// (a third: about 30 days of 90, 15 of 45).
const RENEW_WHEN_LEFT: f64 = 1.0 / 3.0;
/// The files in the data folder's `web/`.
const SAVED_CERT: &str = "named-cert.json";
const SAVED_ACCOUNT: &str = "acme-account.json";

/// The certificate as saved: one file, readable only by us.
#[derive(Serialize, Deserialize)]
pub struct Saved {
    pub name: String,
    pub cert_pem: String,
    pub key_pem: String,
}

pub fn saved_path() -> PathBuf {
    crate::config::default_data_dir()
        .join("web")
        .join(SAVED_CERT)
}

/// The station's name from the last certificate, if it has one. The desktop
/// app shows it in setup.
pub fn saved_name() -> Option<String> {
    load_saved(&saved_path()).map(|s| s.name)
}

fn load_saved(path: &Path) -> Option<Saved> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// Keep the named certificate going for as long as the page runs.
pub async fn keep(cfg_path: PathBuf, certs: Arc<Certs>) {
    let saved = saved_path();
    if let Some(s) = load_saved(&saved) {
        if certs.set_named(&s.name, &s.cert_pem, &s.key_pem).is_ok() {
            println!("certificate for https://{}/ loaded", s.name);
        }
    }
    let mut retry = FIRST_RETRY;
    let mut soon = SOON;
    let mut no_cert_before = std::time::Instant::now();
    loop {
        let wait = match check_once(&cfg_path, &certs, &saved, no_cert_before).await {
            Step::Done => {
                retry = FIRST_RETRY;
                soon = SOON;
                CHECK_EVERY
            }
            // This hub gives out no names; ask again much later in case the
            // hub (or the [hub] setting) changes.
            Step::NoNames => LONGEST_RETRY,
            Step::TryLater(why) => {
                println!("named certificate: {why}");
                let wait = soon;
                soon = (soon * 2).min(CHECK_EVERY);
                wait
            }
            Step::CertFailed(why) => {
                println!(
                    "named certificate: {why}; trying again in {} min",
                    retry.as_secs() / 60
                );
                no_cert_before = std::time::Instant::now() + retry;
                retry = (retry * 2).min(LONGEST_RETRY);
                CHECK_EVERY.min(retry)
            }
        };
        tokio::time::sleep(wait).await;
    }
}

enum Step {
    Done,
    NoNames,
    TryLater(String),
    CertFailed(String),
}

async fn check_once(
    cfg_path: &Path,
    certs: &Certs,
    saved: &Path,
    no_cert_before: std::time::Instant,
) -> Step {
    let Ok(cfg) = Config::load(cfg_path) else {
        return Step::TryLater("could not read wcr.toml".into());
    };
    if cfg.hub.url.trim().is_empty() {
        return Step::NoNames;
    }
    let Ok(keys) = crate::proto::sign::load_secret(&cfg.identity_key_path()) else {
        return Step::TryLater("this station has no identity key yet; start it once".into());
    };
    let Some(ip) = home_address() else {
        return Step::TryLater("no home network address".into());
    };
    let hub = Hub {
        base: crate::mail::http_base_from_hub(&cfg.hub.url),
        keys,
        callsign: cfg.callsign.clone(),
    };
    let name = match hub.name(ip).await {
        Ok(Some(n)) => n,
        Ok(None) => return Step::NoNames,
        Err(e) => return Step::TryLater(e.to_string()),
    };
    let current = load_saved(saved).filter(|s| s.name.eq_ignore_ascii_case(&name));
    if let Some(s) = &current {
        if !due(&s.cert_pem) {
            if certs.name().as_deref() != Some(name.as_str()) {
                let _ = certs.set_named(&s.name, &s.cert_pem, &s.key_pem);
            }
            return Step::Done;
        }
    }
    if std::time::Instant::now() < no_cert_before {
        return Step::TryLater("waiting before the next certificate attempt".into());
    }
    match get_certificate(&hub, &name).await {
        Ok(new) => {
            if let Err(e) =
                write_private(saved, &serde_json::to_vec_pretty(&new).unwrap_or_default())
            {
                return Step::CertFailed(format!("could not save it: {e}"));
            }
            match certs.set_named(&new.name, &new.cert_pem, &new.key_pem) {
                Ok(()) => {
                    println!("new certificate for https://{}/", new.name);
                    Step::Done
                }
                Err(e) => Step::CertFailed(e.to_string()),
            }
        }
        Err(e) => {
            // The proof is only needed while Let's Encrypt checks it.
            let _ = hub.proof("").await;
            Step::CertFailed(e.to_string())
        }
    }
}

/// This computer's home network address: the one it uses for the internet
/// when that is private, else the first private one it has.
pub fn home_address() -> Option<Ipv4Addr> {
    let routed = std::net::UdpSocket::bind("0.0.0.0:0").ok().and_then(|s| {
        // No packet is sent: connect only picks the route.
        s.connect("1.1.1.1:53").ok()?;
        match s.local_addr().ok()?.ip() {
            IpAddr::V4(v4) if v4.is_private() => Some(v4),
            _ => None,
        }
    });
    routed.or_else(|| {
        if_addrs::get_if_addrs()
            .ok()?
            .into_iter()
            .find_map(|i| match i.ip() {
                IpAddr::V4(v4) if v4.is_private() => Some(v4),
                _ => None,
            })
    })
}

/// True when the certificate is close enough to its end to renew (or cannot
/// be read).
fn due(cert_pem: &str) -> bool {
    use rustls_pki_types::pem::PemObject;
    let Some(Ok(first)) =
        rustls_pki_types::CertificateDer::pem_slice_iter(cert_pem.as_bytes()).next()
    else {
        return true;
    };
    let Some((from, until)) = validity(&first) else {
        return true;
    };
    let now = chrono::Utc::now().timestamp();
    let life = (until - from).max(1) as f64;
    ((until - now) as f64) < life * RENEW_WHEN_LEFT
}

struct Hub {
    base: String,
    keys: IdentityKeys,
    callsign: String,
}

impl Hub {
    /// Tell the hub our address; it answers with our name. `Ok(None)`: this
    /// hub gives out no names.
    async fn name(&self, ip: Ipv4Addr) -> Result<Option<String>> {
        let body = json!({ "ts": chrono::Utc::now().timestamp(), "ip": ip.to_string() });
        self.post(crate::net::lan_names::NAME_PATH, &body).await
    }

    async fn proof(&self, proof: &str) -> Result<Option<String>> {
        let body = json!({ "ts": chrono::Utc::now().timestamp(), "proof": proof });
        self.post(crate::net::lan_names::PROOF_PATH, &body).await
    }

    async fn post(&self, path: &str, body: &serde_json::Value) -> Result<Option<String>> {
        let (status, text) =
            crate::mail::hub::signed_post_raw(&self.base, path, &self.keys, &self.callsign, body)
                .await?;
        if status == 404 {
            return Ok(None);
        }
        let v: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
        if !(200..300).contains(&status) {
            let why = v["error"].as_str().unwrap_or(&text).to_string();
            return Err(Error::Net(format!("hub {status}: {why}")));
        }
        Ok(v["name"].as_str().map(str::to_string))
    }
}

async fn get_certificate(hub: &Hub, name: &str) -> Result<Saved> {
    let acme = |e: instant_acme::Error| Error::Net(format!("Let's Encrypt: {e}"));
    let account = account().await?;
    let ids = [Identifier::Dns(name.to_string())];
    let mut order = account
        .new_order(&NewOrder::new(&ids))
        .await
        .map_err(acme)?;
    {
        let mut auths = order.authorizations();
        while let Some(auth) = auths.next().await {
            let mut auth = auth.map_err(acme)?;
            match auth.status {
                AuthorizationStatus::Valid => continue,
                AuthorizationStatus::Pending => {}
                other => return Err(Error::Net(format!("Let's Encrypt: {other:?}"))),
            }
            let mut challenge = auth
                .challenge(ChallengeType::Dns01)
                .ok_or_else(|| Error::Net("Let's Encrypt offered no DNS proof".into()))?;
            let proof = challenge.key_authorization().dns_value();
            hub.proof(&proof).await?;
            challenge.set_ready().await.map_err(acme)?;
        }
    }
    let status = order
        .poll_ready(&RetryPolicy::default())
        .await
        .map_err(acme)?;
    if status != OrderStatus::Ready {
        return Err(Error::Net(format!(
            "Let's Encrypt did not accept the proof ({status:?})"
        )));
    }
    let key = rcgen::KeyPair::generate().map_err(|e| Error::Msg(e.to_string()))?;
    let mut params = rcgen::CertificateParams::new(vec![name.to_string()])
        .map_err(|e| Error::Msg(e.to_string()))?;
    params.distinguished_name = rcgen::DistinguishedName::new();
    let csr = params
        .serialize_request(&key)
        .map_err(|e| Error::Msg(e.to_string()))?;
    order.finalize_csr(csr.der()).await.map_err(acme)?;
    let cert_pem = order
        .poll_certificate(&RetryPolicy::default())
        .await
        .map_err(acme)?;
    let _ = hub.proof("").await;
    Ok(Saved {
        name: name.to_string(),
        cert_pem,
        key_pem: key.serialize_pem(),
    })
}

/// Our Let's Encrypt account: made once (no e-mail address), then reused.
async fn account() -> Result<Account> {
    let acme = |e: instant_acme::Error| Error::Net(format!("Let's Encrypt: {e}"));
    let builder = match std::env::var("WCR_ACME_ROOT") {
        Ok(root) if !root.trim().is_empty() => Account::builder_with_root(root.trim()),
        _ => Account::builder(),
    }
    .map_err(acme)?;
    let path = crate::config::default_data_dir()
        .join("web")
        .join(SAVED_ACCOUNT);
    if let Some(creds) = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice::<AccountCredentials>(&b).ok())
    {
        return builder.from_credentials(creds).await.map_err(acme);
    }
    let directory = std::env::var("WCR_ACME_DIRECTORY")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| LETS_ENCRYPT.into());
    let (account, creds) = builder
        .create(
            &NewAccount {
                contact: &[],
                terms_of_service_agreed: true,
                only_return_existing: false,
            },
            directory,
            None,
        )
        .await
        .map_err(acme)?;
    write_private(&path, &serde_json::to_vec(&creds)?)?;
    Ok(account)
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    super::tls::write_private_bytes(path, bytes)
}

/// `notBefore` and `notAfter` of a DER certificate, as Unix seconds.
fn validity(der: &[u8]) -> Option<(i64, i64)> {
    // Certificate ::= SEQUENCE { tbsCertificate SEQUENCE { [0] version?,
    //   serial, signature, issuer, validity SEQUENCE { notBefore, notAfter } ...
    let (_, cert) = der_item(der, 0x30)?;
    let (_, mut tbs) = der_item(cert, 0x30)?;
    if tbs.first() == Some(&0xa0) {
        tbs = der_skip(tbs)?;
    }
    for _ in 0..3 {
        tbs = der_skip(tbs)?; // serial, signature, issuer
    }
    let (_, validity) = der_item(tbs, 0x30)?;
    let (tag, from) = der_any(validity)?;
    let rest = der_skip(validity)?;
    let (tag2, until) = der_any(rest)?;
    Some((der_time(tag, from)?, der_time(tag2, until)?))
}

/// The tag, contents and what follows, of the first DER item in `b`.
fn der_split(b: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let tag = *b.first()?;
    let first = *b.get(1)? as usize;
    let (len, head) = if first < 0x80 {
        (first, 2)
    } else {
        let n = first & 0x7f;
        if n == 0 || n > 4 {
            return None;
        }
        let mut len = 0usize;
        for i in 0..n {
            len = (len << 8) | *b.get(2 + i)? as usize;
        }
        (len, 2 + n)
    };
    let body = b.get(head..head + len)?;
    Some((tag, body, &b[head + len..]))
}

fn der_item(b: &[u8], want: u8) -> Option<(&[u8], &[u8])> {
    let (tag, body, rest) = der_split(b)?;
    (tag == want).then_some((rest, body))
}

fn der_any(b: &[u8]) -> Option<(u8, &[u8])> {
    der_split(b).map(|(t, body, _)| (t, body))
}

fn der_skip(b: &[u8]) -> Option<&[u8]> {
    der_split(b).map(|(_, _, rest)| rest)
}

/// UTCTime (0x17, YYMMDDHHMMSSZ) or GeneralizedTime (0x18, YYYYMMDDHHMMSSZ).
fn der_time(tag: u8, body: &[u8]) -> Option<i64> {
    let s = std::str::from_utf8(body).ok()?;
    let full = match tag {
        0x17 => {
            let yy: i32 = s.get(0..2)?.parse().ok()?;
            let century = if yy >= 50 { "19" } else { "20" };
            format!("{century}{s}")
        }
        0x18 => s.to_string(),
        _ => return None,
    };
    chrono::NaiveDateTime::parse_from_str(full.trim_end_matches('Z'), "%Y%m%d%H%M%S")
        .ok()
        .map(|t| t.and_utc().timestamp())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Datelike, Duration as Days, NaiveDate, Utc};

    fn cert_between(from: NaiveDate, until: NaiveDate) -> String {
        let ymd = |d: NaiveDate| rcgen::date_time_ymd(d.year(), d.month() as u8, d.day() as u8);
        let mut p = rcgen::CertificateParams::new(vec!["m7xyz.lan.example.com".into()]).unwrap();
        p.not_before = ymd(from);
        p.not_after = ymd(until);
        let key = rcgen::KeyPair::generate().unwrap();
        p.self_signed(&key).unwrap().pem()
    }

    fn first_der(pem: &str) -> Vec<u8> {
        use rustls_pki_types::pem::PemObject;
        rustls_pki_types::CertificateDer::pem_slice_iter(pem.as_bytes())
            .next()
            .unwrap()
            .unwrap()
            .to_vec()
    }

    fn unix(y: i32, m: u32, d: u32) -> i64 {
        NaiveDate::from_ymd_opt(y, m, d)
            .unwrap()
            .and_hms_opt(0, 0, 0)
            .unwrap()
            .and_utc()
            .timestamp()
    }

    #[test]
    fn validity_is_read_from_the_certificate() {
        let d = |y, m, day| NaiveDate::from_ymd_opt(y, m, day).unwrap();
        let pem = cert_between(d(2026, 1, 1), d(2026, 4, 1));
        assert_eq!(
            validity(&first_der(&pem)),
            Some((unix(2026, 1, 1), unix(2026, 4, 1)))
        );
        // From 2050 on, certificates write the date the long way.
        let pem = cert_between(d(2026, 1, 1), d(2051, 6, 2));
        assert_eq!(
            validity(&first_der(&pem)),
            Some((unix(2026, 1, 1), unix(2051, 6, 2)))
        );
    }

    #[test]
    fn a_certificate_is_renewed_in_the_last_third_of_its_life() {
        let today = Utc::now().date_naive();
        assert!(!due(&cert_between(
            today - Days::days(10),
            today + Days::days(80)
        )));
        assert!(due(&cert_between(
            today - Days::days(80),
            today + Days::days(10)
        )));
        // The same rule for Let's Encrypt's shorter certificates.
        assert!(!due(&cert_between(
            today - Days::days(20),
            today + Days::days(25)
        )));
        assert!(due(&cert_between(
            today - Days::days(35),
            today + Days::days(10)
        )));
        assert!(due("not a certificate"));
    }

    #[test]
    fn the_saved_certificate_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("web").join(SAVED_CERT);
        let saved = Saved {
            name: "m7xyz.lan.example.com".into(),
            cert_pem: "c".into(),
            key_pem: "k".into(),
        };
        write_private(&path, &serde_json::to_vec(&saved).unwrap()).unwrap();
        assert_eq!(load_saved(&path).unwrap().name, "m7xyz.lan.example.com");
    }
}
