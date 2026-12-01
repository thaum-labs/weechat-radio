//! SPDX-License-Identifier: Apache-2.0
//! Sealed mail on the radio hop between a station and its mail gateway.
//!
//! The gateway has to read a mail to send it on to the internet, so this is
//! not end to end: it keeps the radio hop, the only part in the open, private.
//! To, Subject and the text go inside one sealed block (squeezed first, then
//! base64 for the text wire); the routing callsigns and From stay readable.
//! Every sealed block carries its sender's public key (`k`), so the far side
//! can open it without an earlier swap. A station learns a gateway's key from
//! its Auto reply or from any answer to a Check mail.

use super::proto::MailMeta;
use crate::proto::seal::{key_from_text, key_to_text, SealKeys, PUBLIC_LEN};
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};

#[derive(Serialize, Deserialize)]
struct Inner {
    #[serde(default)]
    t: String,
    #[serde(default)]
    s: String,
    #[serde(default)]
    b: String,
}

/// Bound into every sealed block: who it is for.
fn aad(dest: &str) -> Vec<u8> {
    format!("wcr-mail1 {}", dest.trim().to_ascii_uppercase()).into_bytes()
}

fn squeeze(raw: &[u8]) -> Vec<u8> {
    let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
    let packed = z.write_all(raw).and_then(|_| z.finish()).ok();
    match packed {
        Some(p) if p.len() < raw.len() => {
            let mut out = vec![1u8];
            out.extend_from_slice(&p);
            out
        }
        _ => {
            let mut out = vec![0u8];
            out.extend_from_slice(raw);
            out
        }
    }
}

fn unsqueeze(packed: &[u8]) -> Option<Vec<u8>> {
    let (&how, rest) = packed.split_first()?;
    match how {
        0 => Some(rest.to_vec()),
        1 => {
            let mut out = Vec::new();
            flate2::read::DeflateDecoder::new(rest)
                .take(8 * 1024 * 1024)
                .read_to_end(&mut out)
                .ok()?;
            Some(out)
        }
        _ => None,
    }
}

/// Our key as `meta.k`, so the far side can answer sealed.
pub fn offer_key(keys: &SealKeys, meta: &mut MailMeta) {
    meta.k = key_to_text(&keys.public());
}

/// Seal `body` (and `meta.to`, `meta.subject`) for the station whose public
/// key is `theirs`. `seed` is the mail id. Returns the text to send as the
/// body, or `None` when no pair key can be made from `theirs`.
pub fn seal(
    keys: &SealKeys,
    theirs: &[u8; PUBLIC_LEN],
    meta: &mut MailMeta,
    body: &str,
    seed: &str,
) -> Option<String> {
    let pair = keys.pair_key(theirs)?;
    let inner = serde_json::to_vec(&Inner {
        t: meta.to.clone(),
        s: meta.subject.clone(),
        b: body.to_string(),
    })
    .ok()?;
    let blob = pair.seal_blob(&aad(&meta.dest), seed.as_bytes(), &squeeze(&inner));
    meta.to.clear();
    meta.subject.clear();
    meta.e = true;
    offer_key(keys, meta);
    Some(base64::engine::general_purpose::STANDARD.encode(blob))
}

/// Open a sealed mail in place: `meta.to` and `meta.subject` come back and
/// the text is returned. `None` when it is not sealed for us.
pub fn open(keys: &SealKeys, meta: &mut MailMeta, body: &str) -> Option<String> {
    if !meta.e {
        return None;
    }
    let theirs = key_from_text(&meta.k)?;
    let pair = keys.pair_key(&theirs)?;
    let blob = base64::engine::general_purpose::STANDARD
        .decode(body.trim())
        .ok()?;
    let packed = pair.open_blob(&aad(&meta.dest), &blob)?;
    let inner: Inner = serde_json::from_slice(&unsqueeze(&packed)?).ok()?;
    meta.to = inner.t;
    meta.subject = inner.s;
    meta.e = false;
    Some(inner.b)
}

/// The words shown when a sealed mail cannot go.
pub mod words {
    pub fn no_gateway_key(gateway: &str) -> String {
        format!(
            "No encryption key from mail gateway {gateway} yet (it may run an older version). \
             Press Check mail once to fetch it, then Retry, or turn off the padlock to send it unencrypted."
        )
    }

    pub const NOT_OPENED: &str = "fail: the gateway could not open the encrypted mail (its key changed). Press Check mail, then Retry";

    /// Beside the padlock in New mail.
    pub fn honest(gateway: &str) -> String {
        if gateway.is_empty() {
            "Encrypted over the radio. Your mail gateway opens it to send it on, like any mail server.".into()
        } else {
            format!("Encrypted over the radio. Your gateway ({gateway}) opens it to send it on, like any mail server.")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::IdentityKeys;

    fn keys() -> SealKeys {
        SealKeys::from_identity(&IdentityKeys::generate())
    }

    #[test]
    fn a_sealed_mail_opens_at_the_gateway_with_to_and_subject_back() {
        let (station, gateway) = (keys(), keys());
        let mut meta = MailMeta {
            from: "M7AAA@mail.weechatradio.com".into(),
            to: "friend@example.com".into(),
            subject: "Field day plans".into(),
            dest: "G4GW".into(),
            via: "G4GW".into(),
            ..MailMeta::default()
        };
        let text = "We set up at 9 on the hill. ".repeat(20);
        let body = seal(&station, &gateway.public(), &mut meta, &text, "id1").unwrap();
        assert!(meta.to.is_empty() && meta.subject.is_empty() && meta.e);
        assert!(!body.contains("hill"));
        // Squeezed first: the base64 is still shorter than the text.
        assert!(body.len() < text.len(), "{} vs {}", body.len(), text.len());
        let mut heard = meta.clone();
        let opened = open(&gateway, &mut heard, &body).unwrap();
        assert_eq!(opened, text);
        assert_eq!(heard.to, "friend@example.com");
        assert_eq!(heard.subject, "Field day plans");
        // Same mail, same chunks: a retry fits the copy the gateway holds.
        let mut again = MailMeta {
            to: "friend@example.com".into(),
            subject: "Field day plans".into(),
            dest: "G4GW".into(),
            ..MailMeta::default()
        };
        assert_eq!(
            seal(&station, &gateway.public(), &mut again, &text, "id1").unwrap(),
            body
        );
    }

    #[test]
    fn another_station_or_another_gateway_cannot_open_it() {
        let (station, gateway, other) = (keys(), keys(), keys());
        let mut meta = MailMeta {
            to: "a@b.example".into(),
            dest: "G4GW".into(),
            ..MailMeta::default()
        };
        let body = seal(&station, &gateway.public(), &mut meta, "hi", "x").unwrap();
        assert!(open(&other, &mut meta.clone(), &body).is_none());
        let mut moved = meta.clone();
        moved.dest = "G4XX".into();
        assert!(open(&gateway, &mut moved, &body).is_none());
        let mut plain = meta.clone();
        plain.e = false;
        assert!(open(&gateway, &mut plain, &body).is_none());
    }
}
