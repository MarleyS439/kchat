//! Criptografia Nostr em Rust puro: secp256k1, BIP-340 Schnorr e PoW NIP-13.

use hmac::{Hmac, Mac};
use k256::schnorr::{Signature, SigningKey, VerifyingKey};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

type HmacSha256 = Hmac<Sha256>;

#[derive(Debug, Clone)]
pub struct NostrIdentity {
    pub seckey: [u8; 32],
    pub pubkey_hex: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NostrEvent {
    pub id: String,
    pub pubkey: String,
    pub created_at: i64,
    pub kind: u32,
    pub tags: Vec<Vec<String>>,
    pub content: String,
    pub sig: String,
}

pub fn pubkey_from_seckey(seckey: &[u8; 32]) -> Result<[u8; 32], String> {
    let sk = SigningKey::from_bytes(seckey).map_err(|e| format!("invalid seckey: {e}"))?;
    let vk = sk.verifying_key();
    let bytes = vk.to_bytes();
    let mut out = [0u8; 32];
    out.copy_from_slice(&bytes);
    Ok(out)
}

pub fn schnorr_sign(msg32: &[u8; 32], seckey: &[u8; 32], aux_rand: Option<&[u8; 32]>) -> Result<[u8; 64], String> {
    let sk = SigningKey::from_bytes(seckey).map_err(|e| format!("invalid seckey: {e}"))?;
    let mut aux = [0u8; 32];
    if let Some(provided) = aux_rand {
        aux.copy_from_slice(provided);
    } else {
        rand::rngs::OsRng.fill_bytes(&mut aux);
    }
    let sig = sk
        .sign_raw(msg32, &aux)
        .map_err(|e| format!("BIP-340 signing error: {e}"))?;
    Ok(sig.to_bytes())
}

pub fn schnorr_verify(msg32: &[u8; 32], pubkey32: &[u8; 32], sig64: &[u8; 64]) -> bool {
    let Ok(vk) = VerifyingKey::from_bytes(pubkey32) else {
        return false;
    };
    let Ok(sig) = Signature::try_from(&sig64[..]) else {
        return false;
    };
    vk.verify_raw(msg32, &sig).is_ok()
}

impl NostrIdentity {
    pub fn from_seed(seed: &[u8], geohash: &str) -> Result<Self, String> {
        let gh = geohash.to_lowercase();
        for counter in 0..16 {
            let msg = format!("kbitchat-geohash:{gh}:{counter}");
            let mut mac = HmacSha256::new_from_slice(seed).map_err(|e| e.to_string())?;
            mac.update(msg.as_bytes());
            let digest: [u8; 32] = mac.finalize().into_bytes().into();
            if let Ok(pub_bytes) = pubkey_from_seckey(&digest) {
                return Ok(Self {
                    seckey: digest,
                    pubkey_hex: hex::encode(pub_bytes),
                });
            }
        }
        Err("Could not derive a valid key".to_string())
    }

    pub fn short_tag(&self) -> &str {
        &self.pubkey_hex[..4.min(self.pubkey_hex.len())]
    }
}

pub fn compute_event_id(
    pubkey_hex: &str,
    created_at: i64,
    kind: u32,
    tags: &[Vec<String>],
    content: &str,
) -> (String, [u8; 32]) {
    let payload = serde_json::json!([0, pubkey_hex, created_at, kind, tags, content]);
    let serialized = serde_json::to_string(&payload).unwrap_or_default();
    let digest: [u8; 32] = Sha256::digest(serialized.as_bytes()).into();
    (hex::encode(digest), digest)
}

pub fn leading_zero_bits(digest: &[u8]) -> u32 {
    let mut bits = 0_u32;
    for &b in digest {
        if b == 0 {
            bits += 8;
        } else {
            bits += b.leading_zeros();
            break;
        }
    }
    bits
}

pub fn unix_timestamp() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn build_signed_event(
    identity: &NostrIdentity,
    kind: u32,
    tags: Vec<Vec<String>>,
    content: &str,
    created_at: Option<i64>,
    pow_target_bits: u32,
    pow_timeout_s: f64,
) -> Result<NostrEvent, String> {
    let ts = created_at.unwrap_or_else(unix_timestamp);
    let mut final_tags = tags;

    if pow_target_bits > 0 {
        let nonce_idx = final_tags.len();
        final_tags.push(vec![
            "nonce".to_string(),
            "0000000000000000".to_string(),
            pow_target_bits.to_string(),
        ]);
        let deadline = Instant::now() + Duration::from_secs_f64(pow_timeout_s.max(0.01));
        let mut best_bits = -1_i32;
        let mut best_nonce = "0000000000000000".to_string();
        let mut counter = 0_u64;

        loop {
            let nonce_hex = format!("{counter:016x}");
            final_tags[nonce_idx][1] = nonce_hex.clone();
            let (_, digest) = compute_event_id(&identity.pubkey_hex, ts, kind, &final_tags, content);
            let zbits = leading_zero_bits(&digest) as i32;
            if zbits > best_bits {
                best_bits = zbits;
                best_nonce = nonce_hex;
            }
            if zbits >= pow_target_bits as i32 {
                break;
            }
            counter += 1;
            if (counter & 0x3FF) == 0 && Instant::now() >= deadline {
                final_tags[nonce_idx][1] = best_nonce;
                break;
            }
        }
    }

    let (id, digest) = compute_event_id(&identity.pubkey_hex, ts, kind, &final_tags, content);
    let sig = schnorr_sign(&digest, &identity.seckey, None)?;
    Ok(NostrEvent {
        id,
        pubkey: identity.pubkey_hex.clone(),
        created_at: ts,
        kind,
        tags: final_tags,
        content: content.to_string(),
        sig: hex::encode(sig),
    })
}

pub fn verify_event(ev: &NostrEvent) -> bool {
    let (expected_id, digest) = compute_event_id(&ev.pubkey, ev.created_at, ev.kind, &ev.tags, &ev.content);
    if expected_id != ev.id {
        return false;
    }
    let Ok(pub_bytes) = hex::decode(&ev.pubkey) else {
        return false;
    };
    let Ok(sig_bytes) = hex::decode(&ev.sig) else {
        return false;
    };
    let Ok(pub32): Result<[u8; 32], _> = pub_bytes.try_into() else {
        return false;
    };
    let Ok(sig64): Result<[u8; 64], _> = sig_bytes.try_into() else {
        return false;
    };
    schnorr_verify(&digest, &pub32, &sig64)
}
