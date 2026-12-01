//! SPDX-License-Identifier: Apache-2.0
//! Sealed direct lines: optional encryption between two stations.
//!
//! Each station reuses its identity key (Ed25519) as an X25519 key. Two
//! stations that know each other's public key work out the same pair key
//! without sending anything secret. A sealed body is
//! `[4 random bytes][ChaCha20-Poly1305 ciphertext + 16-byte tag]`, so a
//! line costs [`SEAL_OVERHEAD`] bytes more on the air. The header fields that
//! never change on the way (type, from, to, sequence, time) are covered by
//! the tag, so a sealed line cannot be re-addressed or altered. Time is
//! bound in whole minutes, as a v2 frame carries it.

use crate::proto::callsign::Callsign;
use crate::proto::compress;
use crate::proto::sign::IdentityKeys;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use curve25519_dalek::montgomery::MontgomeryPoint;
use rand::RngCore;
use zeroize::Zeroize;

/// Bytes a sealed body adds: 4 random bytes plus the 16-byte tag.
pub const SEAL_OVERHEAD: usize = SALT_LEN + TAG_LEN;
/// An X25519 public key on the air.
pub const PUBLIC_LEN: usize = 32;

const SALT_LEN: usize = 4;
const TAG_LEN: usize = 16;
/// Top bit of the first random byte: the text inside was compressed.
const SALT_COMPRESSED: u8 = 0x80;
const PAIR_CONTEXT: &str = "weechat-radio 2026-12 sealed direct line pair key v1";
const AAD_TAG: &[u8] = b"wcr-seal1";
const BLOB_NONCE_CONTEXT: &str = "weechat-radio 2026-12 sealed block nonce v1";

/// This station's encryption key pair, made from its identity key.
#[derive(Clone)]
pub struct SealKeys {
    secret: [u8; 32],
    public: [u8; PUBLIC_LEN],
}

impl SealKeys {
    pub fn from_identity(id: &IdentityKeys) -> Self {
        let public = id.verifying_key().to_montgomery().to_bytes();
        Self {
            secret: id.x25519_secret(),
            public,
        }
    }

    /// The public half, as sent in a key frame.
    pub fn public(&self) -> [u8; PUBLIC_LEN] {
        self.public
    }

    /// The key we share with the station whose public key is `theirs`.
    /// `None` for a key that cannot be used (a low-order point).
    pub fn pair_key(&self, theirs: &[u8; PUBLIC_LEN]) -> Option<PairKey> {
        let mut shared = MontgomeryPoint(*theirs).mul_clamped(self.secret).to_bytes();
        if shared.iter().all(|b| *b == 0) {
            return None;
        }
        // Both sides feed the two public keys in the same order.
        let (lo, hi) = if self.public <= *theirs {
            (self.public, *theirs)
        } else {
            (*theirs, self.public)
        };
        let mut material = Vec::with_capacity(96);
        material.extend_from_slice(&shared);
        material.extend_from_slice(&lo);
        material.extend_from_slice(&hi);
        let key = blake3::derive_key(PAIR_CONTEXT, &material);
        shared.zeroize();
        material.zeroize();
        Some(PairKey(key))
    }
}

impl Drop for SealKeys {
    fn drop(&mut self) {
        self.secret.zeroize();
    }
}

/// The secret two stations share. Seals and opens their direct lines.
#[derive(Clone)]
pub struct PairKey([u8; 32]);

impl Drop for PairKey {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

/// The header fields a sealed body is bound to.
#[derive(Debug, Clone, Copy)]
pub struct SealHeader<'a> {
    pub kind: u8,
    pub origin: &'a Callsign,
    pub dest: &'a Callsign,
    pub seq: u32,
    /// Unix seconds; only the minute counts.
    pub ts: u32,
}

impl SealHeader<'_> {
    fn aad(&self) -> Vec<u8> {
        let mut aad = Vec::with_capacity(AAD_TAG.len() + 1 + 12 + 8);
        aad.extend_from_slice(AAD_TAG);
        aad.push(self.kind);
        aad.extend_from_slice(&self.origin.pack());
        aad.extend_from_slice(&self.dest.pack());
        aad.extend_from_slice(&self.seq.to_le_bytes());
        aad.extend_from_slice(&self.wire_minutes().to_le_bytes());
        aad
    }

    /// The time as a v2 frame carries it: whole minutes, 16 bits. The far
    /// side only ever sees that, so the seal is bound to it, not to seconds.
    fn wire_minutes(&self) -> u16 {
        ((self.ts / 60) % 65536) as u16
    }

    fn nonce(&self, salt: &[u8; SALT_LEN]) -> [u8; 12] {
        let mut n = [0u8; 12];
        n[..4].copy_from_slice(&self.seq.to_le_bytes());
        n[4..6].copy_from_slice(&self.wire_minutes().to_le_bytes());
        n[8..].copy_from_slice(salt);
        n
    }
}

impl PairKey {
    /// Seal `plain` for the line with header `h`. Text is compressed first
    /// when that makes it shorter, as an unsealed line is on the air.
    pub fn seal(&self, h: &SealHeader<'_>, plain: &[u8]) -> Vec<u8> {
        let mut salt = [0u8; SALT_LEN];
        rand::thread_rng().fill_bytes(&mut salt);
        let inner = match compress::compress(plain) {
            Some(c) => {
                salt[0] |= SALT_COMPRESSED;
                c
            }
            None => {
                salt[0] &= !SALT_COMPRESSED;
                plain.to_vec()
            }
        };
        let cipher = ChaCha20Poly1305::new(Key::from_slice(&self.0));
        let nonce = h.nonce(&salt);
        let aad = h.aad();
        let sealed = cipher
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: &inner,
                    aad: &aad,
                },
            )
            .expect("chacha20poly1305 seals any length we send");
        let mut out = Vec::with_capacity(SALT_LEN + sealed.len());
        out.extend_from_slice(&salt);
        out.extend_from_slice(&sealed);
        out
    }

    /// Open a sealed body. `None` when it was not sealed with this key for
    /// this header (wrong key, altered, or re-addressed).
    pub fn open(&self, h: &SealHeader<'_>, body: &[u8]) -> Option<Vec<u8>> {
        if body.len() < SEAL_OVERHEAD {
            return None;
        }
        let (salt, sealed) = body.split_at(SALT_LEN);
        let salt: [u8; SALT_LEN] = salt.try_into().ok()?;
        let cipher = ChaCha20Poly1305::new(Key::from_slice(&self.0));
        let nonce = h.nonce(&salt);
        let aad = h.aad();
        let inner = cipher
            .decrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: sealed,
                    aad: &aad,
                },
            )
            .ok()?;
        if salt[0] & SALT_COMPRESSED != 0 {
            compress::decompress(&inner).ok()
        } else {
            Some(inner)
        }
    }
}

impl PairKey {
    /// Seal a whole block (a mail, a mail list). The 12-byte nonce comes
    /// from `seed` (the mail's id, itself a hash of its content), so keying
    /// the same mail again gives the same chunks, and goes in front:
    /// `[12-byte nonce][ciphertext + 16-byte tag]`. `aad` binds the block to
    /// where it is going.
    pub fn seal_blob(&self, aad: &[u8], seed: &[u8], plain: &[u8]) -> Vec<u8> {
        let mut nonce = [0u8; 12];
        let mut h = blake3::Hasher::new_derive_key(BLOB_NONCE_CONTEXT);
        h.update(aad);
        h.update(seed);
        h.update(plain);
        nonce.copy_from_slice(&h.finalize().as_bytes()[..12]);
        let cipher = ChaCha20Poly1305::new(Key::from_slice(&self.0));
        let sealed = cipher
            .encrypt(Nonce::from_slice(&nonce), Payload { msg: plain, aad })
            .expect("chacha20poly1305 seals any length we send");
        let mut out = Vec::with_capacity(12 + sealed.len());
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&sealed);
        out
    }

    pub fn open_blob(&self, aad: &[u8], blob: &[u8]) -> Option<Vec<u8>> {
        if blob.len() < 12 + TAG_LEN {
            return None;
        }
        let (nonce, sealed) = blob.split_at(12);
        let cipher = ChaCha20Poly1305::new(Key::from_slice(&self.0));
        cipher
            .decrypt(Nonce::from_slice(nonce), Payload { msg: sealed, aad })
            .ok()
    }
}

/// A public key as text (mail meta): URL-safe base64, no padding, 43 chars.
pub fn key_to_text(public: &[u8; PUBLIC_LEN]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(public)
}

pub fn key_from_text(text: &str) -> Option<[u8; PUBLIC_LEN]> {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(text.trim())
        .ok()?
        .try_into()
        .ok()
}

/// What a key frame asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyOp {
    /// "Here is my key; send me yours."
    Ask = 0,
    /// "Here is mine," in answer to an ask.
    Answer = 1,
}

/// Body of a key frame: one byte (ask or answer) and the 32-byte key.
pub fn key_frame_body(op: KeyOp, public: &[u8; PUBLIC_LEN]) -> Vec<u8> {
    let mut b = Vec::with_capacity(1 + PUBLIC_LEN);
    b.push(op as u8);
    b.extend_from_slice(public);
    b
}

/// Read a key frame body. Longer bodies are fine: a later version may add
/// fields after the key.
pub fn read_key_frame(body: &[u8]) -> Option<(KeyOp, [u8; PUBLIC_LEN])> {
    let op = match *body.first()? {
        0 => KeyOp::Ask,
        1 => KeyOp::Answer,
        _ => return None,
    };
    let key: [u8; PUBLIC_LEN] = body.get(1..1 + PUBLIC_LEN)?.try_into().ok()?;
    Some((op, key))
}

/// A short code for a key, to read out by voice if two operators want to
/// check they have the right key: `ABCD EFGH IJKL`.
pub fn key_code(public: &[u8; PUBLIC_LEN]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let digest = blake3::hash(public);
    let mut out = String::with_capacity(14);
    let mut bits: u64 = u64::from_le_bytes(digest.as_bytes()[..8].try_into().unwrap());
    for i in 0..12 {
        if i > 0 && i % 4 == 0 {
            out.push(' ');
        }
        out.push(ALPHABET[(bits & 31) as usize] as char);
        bits >>= 5;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header<'a>(o: &'a Callsign, d: &'a Callsign, seq: u32) -> SealHeader<'a> {
        SealHeader {
            kind: 0,
            origin: o,
            dest: d,
            seq,
            ts: 1_764_590_000,
        }
    }

    fn pair() -> (SealKeys, SealKeys) {
        (
            SealKeys::from_identity(&IdentityKeys::generate()),
            SealKeys::from_identity(&IdentityKeys::generate()),
        )
    }

    #[test]
    fn both_sides_work_out_the_same_pair_key() {
        let (a, b) = pair();
        let ab = a.pair_key(&b.public()).unwrap();
        let ba = b.pair_key(&a.public()).unwrap();
        assert_eq!(ab.0, ba.0);
    }

    #[test]
    fn a_sealed_line_opens_on_the_far_side_only() {
        let (a, b) = pair();
        let c = SealKeys::from_identity(&IdentityKeys::generate());
        let (oa, ob) = (
            Callsign::parse("M7AAA").unwrap(),
            Callsign::parse("G0BBB").unwrap(),
        );
        let h = header(&oa, &ob, 7);
        let text = b"meet at the club hut at seven, bring the dummy load";
        let body = a.pair_key(&b.public()).unwrap().seal(&h, text);
        assert!(!body.windows(4).any(|w| w == b"meet"));
        let opened = b.pair_key(&a.public()).unwrap().open(&h, &body).unwrap();
        assert_eq!(opened, text);
        // A third station with its own key cannot open it.
        assert!(c.pair_key(&a.public()).unwrap().open(&h, &body).is_none());
    }

    #[test]
    fn a_re_addressed_or_altered_line_does_not_open() {
        let (a, b) = pair();
        let (oa, ob) = (
            Callsign::parse("M7AAA").unwrap(),
            Callsign::parse("G0BBB").unwrap(),
        );
        let other = Callsign::parse("G0CCC").unwrap();
        let k = a.pair_key(&b.public()).unwrap();
        let h = header(&oa, &ob, 7);
        let body = k.seal(&h, b"hello");
        assert!(k.open(&header(&oa, &other, 7), &body).is_none());
        assert!(k.open(&header(&oa, &ob, 8), &body).is_none());
        let mut bent = body.clone();
        let last = bent.len() - 1;
        bent[last] ^= 1;
        assert!(k.open(&h, &bent).is_none());
        assert!(k.open(&h, &body[..SEAL_OVERHEAD - 1]).is_none());
    }

    #[test]
    fn sealing_costs_twenty_bytes_at_most() {
        let (a, b) = pair();
        let (oa, ob) = (
            Callsign::parse("M7AAA").unwrap(),
            Callsign::parse("G0BBB").unwrap(),
        );
        let h = header(&oa, &ob, 1);
        let k = a.pair_key(&b.public()).unwrap();
        for text in [
            &b"x"[..],
            b"zq9\x01\x02",
            b"the weather is fine and the band is open",
        ] {
            let body = k.seal(&h, text);
            assert!(body.len() <= text.len() + SEAL_OVERHEAD, "{}", body.len());
            assert_eq!(k.open(&h, &body).unwrap(), text);
        }
    }

    #[test]
    fn a_key_frame_reads_back() {
        let k = [9u8; 32];
        let body = key_frame_body(KeyOp::Ask, &k);
        assert_eq!(body.len(), 33);
        assert_eq!(read_key_frame(&body), Some((KeyOp::Ask, k)));
        let body = key_frame_body(KeyOp::Answer, &k);
        assert_eq!(read_key_frame(&body), Some((KeyOp::Answer, k)));
        assert_eq!(read_key_frame(&body[..20]), None);
        assert_eq!(read_key_frame(&[7u8; 33]), None);
    }

    #[test]
    fn the_seconds_lost_on_the_air_do_not_matter() {
        let (a, b) = pair();
        let (oa, ob) = (
            Callsign::parse("M7AAA").unwrap(),
            Callsign::parse("G0BBB").unwrap(),
        );
        let sent = SealHeader {
            ts: 1_764_590_017,
            ..header(&oa, &ob, 3)
        };
        let heard = SealHeader {
            ts: 1_764_589_980,
            ..header(&oa, &ob, 3)
        };
        let body = a.pair_key(&b.public()).unwrap().seal(&sent, b"hi");
        assert_eq!(
            b.pair_key(&a.public())
                .unwrap()
                .open(&heard, &body)
                .unwrap(),
            b"hi"
        );
    }

    #[test]
    fn a_sealed_block_opens_with_the_same_aad_only_and_repeats_exactly() {
        let (a, b) = pair();
        let k = a.pair_key(&b.public()).unwrap();
        let blob = k.seal_blob(b"to G4GW", b"mail-1", b"Subject: hi");
        assert_eq!(blob, k.seal_blob(b"to G4GW", b"mail-1", b"Subject: hi"));
        let kb = b.pair_key(&a.public()).unwrap();
        assert_eq!(kb.open_blob(b"to G4GW", &blob).unwrap(), b"Subject: hi");
        assert!(kb.open_blob(b"to G4XX", &blob).is_none());
        assert_eq!(key_from_text(&key_to_text(&a.public())), Some(a.public()));
        assert_eq!(key_to_text(&a.public()).len(), 43);
    }

    #[test]
    fn a_low_order_key_is_refused() {
        let (a, _) = pair();
        assert!(a.pair_key(&[0u8; 32]).is_none());
    }

    #[test]
    fn the_key_code_is_stable_and_readable() {
        let k = [7u8; 32];
        let code = key_code(&k);
        assert_eq!(code, key_code(&k));
        assert_eq!(code.len(), 14);
        assert_ne!(code, key_code(&[8u8; 32]));
    }
}
