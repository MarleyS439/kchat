//! Envelopes privados BitChat sobre Nostr (v2: XChaCha20-Poly1305, kind 1059/13/14) e Bech32 npub.

use std::time::{SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::XChaCha20Poly1305;
use hmac::{Hmac, Mac};
use k256::elliptic_curve::sec1::ToEncodedPoint;
use k256::{PublicKey, SecretKey};
use rand::Rng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::Sha256;

use crate::crypto_nostr::{
    build_signed_event, pubkey_from_seckey, unix_timestamp, verify_event, NostrEvent, NostrIdentity,
};
use crate::noise_xx::{
    decode_private_message_payload, encode_private_message_payload, NOISE_PAYLOAD_PRIVATE_MSG,
};
use crate::packet::{BitchatPacket, MSG_NOISE_ENCRYPTED};

type HmacSha256 = Hmac<Sha256>;

const BECH32_CHARSET: &[u8; 32] = b"qpzry9x8gf2tvdw0s3jn54khce6mua7l";

fn bech32_polymod(values: &[u8]) -> u32 {
    const GEN: [u32; 5] = [0x3b6a57b2, 0x26508e6d, 0x1ea119fa, 0x3d4233dd, 0x2a1462b3];
    let mut chk = 1_u32;
    for &v in values {
        let b = chk >> 25;
        chk = ((chk & 0x1ffffff) << 5) ^ (v as u32);
        for (i, &g) in GEN.iter().enumerate() {
            if ((b >> i) & 1) != 0 {
                chk ^= g;
            }
        }
    }
    chk
}

fn bech32_hrp_expand(hrp: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(hrp.len() * 2 + 1);
    for b in hrp.bytes() {
        out.push(b >> 5);
    }
    out.push(0);
    for b in hrp.bytes() {
        out.push(b & 31);
    }
    out
}

fn convert_bits(data: &[u8], from_bits: u32, to_bits: u32, pad: bool) -> Option<Vec<u8>> {
    let mut acc = 0_u32;
    let mut bits = 0_u32;
    let mut ret = Vec::new();
    let maxv = (1_u32 << to_bits) - 1;
    for &val in data {
        if (val as u32) >> from_bits != 0 {
            return None;
        }
        acc = (acc << from_bits) | (val as u32);
        bits += from_bits;
        while bits >= to_bits {
            bits -= to_bits;
            ret.push(((acc >> bits) & maxv) as u8);
        }
    }
    if pad {
        if bits > 0 {
            ret.push(((acc << (to_bits - bits)) & maxv) as u8);
        }
    } else if bits >= from_bits || ((acc << (to_bits - bits)) & maxv) != 0 {
        return None;
    }
    Some(ret)
}

pub fn encode_npub(pubkey_hex: &str) -> Result<String, String> {
    let raw = hex::decode(pubkey_hex).map_err(|e| e.to_string())?;
    let data = convert_bits(&raw, 8, 5, true).ok_or_else(|| "convert_bits failed".to_string())?;
    let hrp = "npub";
    let mut polymod_input = bech32_hrp_expand(hrp);
    polymod_input.extend_from_slice(&data);
    polymod_input.extend_from_slice(&[0; 6]);
    let polymod = bech32_polymod(&polymod_input) ^ 1;
    let mut out = String::from("npub1");
    for d in data {
        out.push(BECH32_CHARSET[d as usize] as char);
    }
    for i in 0..6 {
        let c = ((polymod >> (5 * (5 - i))) & 31) as usize;
        out.push(BECH32_CHARSET[c] as char);
    }
    Ok(out)
}

pub fn decode_npub(npub: &str) -> Option<String> {
    let s = npub.trim().to_lowercase();
    if s.starts_with("npub1") {
        let pos = s.rfind('1')?;
        let hrp = &s[..pos];
        let payload = &s[pos + 1..];
        let mut data = Vec::with_capacity(payload.len());
        for ch in payload.bytes() {
            let idx = BECH32_CHARSET.iter().position(|&b| b == ch)?;
            data.push(idx as u8);
        }
        if data.len() < 7 {
            return None;
        }
        let mut check_input = bech32_hrp_expand(hrp);
        check_input.extend_from_slice(&data);
        if bech32_polymod(&check_input) != 1 {
            return None;
        }
        let raw = convert_bits(&data[..data.len() - 6], 5, 8, false)?;
        if raw.len() == 32 {
            return Some(hex::encode(raw));
        }
        return None;
    }
    if s.len() == 64 && hex::decode(&s).is_ok() {
        return Some(s);
    }
    None
}

fn derive_shared_compressed(
    seckey: &[u8; 32],
    peer_pubkey_hex: &str,
    prefer_odd_y: bool,
) -> Result<[u8; 33], String> {
    let peer_bytes = hex::decode(peer_pubkey_hex).map_err(|e| e.to_string())?;
    if peer_bytes.len() != 32 {
        return Err("Peer pubkey must be 32 bytes".to_string());
    }
    let mut sec1 = [0u8; 33];
    sec1[0] = if prefer_odd_y { 0x03 } else { 0x02 };
    sec1[1..].copy_from_slice(&peer_bytes);
    let peer_pk = PublicKey::from_sec1_bytes(&sec1).map_err(|e| format!("Invalid peer key: {e}"))?;
    let sk = SecretKey::from_slice(seckey).map_err(|e| format!("Invalid local key: {e}"))?;
    let shared_affine = (peer_pk.to_projective() * sk.to_nonzero_scalar().as_ref()).to_affine();
    let encoded = shared_affine.to_encoded_point(true);
    let bytes = encoded.as_bytes();
    if bytes.len() != 33 {
        return Err("Invalid compressed shared point".to_string());
    }
    let mut out = [0u8; 33];
    out.copy_from_slice(bytes);
    Ok(out)
}

fn hkdf_sha256(salt: &[u8], ikm: &[u8], info: &[u8]) -> Result<[u8; 32], String> {
    let salt_key = if salt.is_empty() { &[0u8; 32][..] } else { salt };
    let mut mac1 = <HmacSha256 as Mac>::new_from_slice(salt_key).map_err(|e| e.to_string())?;
    mac1.update(ikm);
    let prk = mac1.finalize().into_bytes();

    let mut mac2 = <HmacSha256 as Mac>::new_from_slice(&prk).map_err(|e| e.to_string())?;
    mac2.update(info);
    mac2.update(&[0x01]);
    Ok(mac2.finalize().into_bytes().into())
}

/// Derivação oficial BitChat (iOS/Android):
/// HKDF-SHA256(ikm = 33-byte compressed shared point, salt = "", info = "nip44-v2").
pub fn derive_shared_key(seckey: &[u8; 32], peer_pubkey_hex: &str) -> Result<[u8; 32], String> {
    let compressed = derive_shared_compressed(seckey, peer_pubkey_hex, false)?;
    hkdf_sha256(&[], &compressed, b"nip44-v2")
}

fn encrypt_v2(plaintext: &str, seckey: &[u8; 32], peer_pubkey_hex: &str) -> Result<String, String> {
    let key = derive_shared_key(seckey, peer_pubkey_hex)?;
    let mut nonce = [0u8; 24];
    rand::rngs::OsRng.fill_bytes(&mut nonce);
    let cipher = XChaCha20Poly1305::new(&key.into());
    let ct = cipher
        .encrypt(&nonce.into(), plaintext.as_bytes())
        .map_err(|e| format!("encrypt_v2 error: {e}"))?;
    let mut combined = Vec::with_capacity(24 + ct.len());
    combined.extend_from_slice(&nonce);
    combined.extend_from_slice(&ct);
    Ok(format!("v2:{}", URL_SAFE_NO_PAD.encode(combined)))
}

fn decrypt_v2(payload: &str, seckey: &[u8; 32], peer_pubkey_hex: &str) -> Result<String, String> {
    let Some(b64) = payload.strip_prefix("v2:") else {
        return Err("Missing v2: prefix".to_string());
    };
    let raw = URL_SAFE_NO_PAD
        .decode(b64.trim_end_matches('='))
        .map_err(|e| e.to_string())?;
    if raw.len() < 24 + 16 {
        return Err("v2 envelope too short".to_string());
    }
    let (nonce, ct) = raw.split_at(24);

    // 1. Oficial BitChat iOS/Android: ponto compartilhado de 33 bytes (paridade par e ímpar)
    let even_33 = derive_shared_compressed(seckey, peer_pubkey_hex, false)?;
    let mut candidate_keys = vec![hkdf_sha256(&[], &even_33, b"nip44-v2")?];
    if let Ok(odd_33) = derive_shared_compressed(seckey, peer_pubkey_hex, true) {
        candidate_keys.push(hkdf_sha256(&[], &odd_33, b"nip44-v2")?);
    }
    // 2. Fallbacks legados (32-byte x-only do kbitchat anterior)
    let x_32 = &even_33[1..];
    candidate_keys.push(hkdf_sha256(&[], x_32, b"nip44-v2")?);
    candidate_keys.push(hkdf_sha256(b"nip44-v2", x_32, b"bitchat-v2")?);

    for key in candidate_keys {
        if let Ok(pt) = XChaCha20Poly1305::new(&key.into()).decrypt(nonce.into(), ct) {
            return String::from_utf8(pt).map_err(|e| e.to_string());
        }
    }
    Err("Failed to decrypt v2 envelope".to_string())
}

fn random_uuid_v4() -> String {
    let mut b = [0u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

pub fn encode_embedded_pm_for_nostr(content: &str) -> String {
    let message_id = random_uuid_v4();
    let payload = encode_private_message_payload(&message_id, content);
    let mut sender_id = [0u8; 8];
    rand::rngs::OsRng.fill_bytes(&mut sender_id);
    let ts_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let pkt = BitchatPacket::new(MSG_NOISE_ENCRYPTED, sender_id, payload, ts_ms);
    let bin = pkt.encode(None, true);
    format!("bitchat1:{}", URL_SAFE_NO_PAD.encode(bin))
}

fn decode_embedded_pm_from_nostr(content: &str) -> Option<String> {
    if let Some(b64) = content.strip_prefix("bitchat1:") {
        let raw = URL_SAFE_NO_PAD.decode(b64.trim_end_matches('=')).ok()?;
        let pkt = BitchatPacket::decode(&raw)?;
        if pkt.msg_type != MSG_NOISE_ENCRYPTED || pkt.payload.is_empty() {
            return None;
        }
        if pkt.payload[0] == NOISE_PAYLOAD_PRIVATE_MSG {
            return decode_private_message_payload(&pkt.payload).map(|(_, msg)| msg);
        }
        // ACKs (0x02 delivered, 0x03 readReceipt) não são mensagens de texto
        return None;
    }
    Some(content.to_string())
}

fn random_ephemeral_identity() -> Result<NostrIdentity, String> {
    loop {
        let mut sk = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut sk);
        if let Ok(pub_bytes) = pubkey_from_seckey(&sk) {
            return Ok(NostrIdentity {
                seckey: sk,
                pubkey_hex: hex::encode(pub_bytes),
            });
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct Rumor {
    pubkey: String,
    created_at: i64,
    kind: u32,
    tags: Vec<Vec<String>>,
    content: String,
}

pub fn create_private_envelope(
    content: &str,
    recipient_pubkey_hex: &str,
    sender_identity: &NostrIdentity,
) -> Result<NostrEvent, String> {
    let now = unix_timestamp();
    let embedded_content = encode_embedded_pm_for_nostr(content);
    let rumor = Rumor {
        pubkey: sender_identity.pubkey_hex.clone(),
        created_at: now,
        kind: 14,
        tags: Vec::new(),
        content: embedded_content,
    };
    let rumor_json = serde_json::to_string(&rumor).map_err(|e| e.to_string())?;
    let seal_content = encrypt_v2(&rumor_json, &sender_identity.seckey, recipient_pubkey_hex)?;
    let seal_offset = rand::thread_rng().gen_range(0..=900);
    let seal = build_signed_event(
        sender_identity,
        13,
        Vec::new(),
        &seal_content,
        Some(now - seal_offset),
        0,
        0.0,
    )?;

    let one_time = random_ephemeral_identity()?;
    let seal_json = serde_json::to_string(&seal).map_err(|e| e.to_string())?;
    let wrap_content = encrypt_v2(&seal_json, &one_time.seckey, recipient_pubkey_hex)?;
    let wrap_offset = rand::thread_rng().gen_range(0..=900);
    build_signed_event(
        &one_time,
        1059,
        vec![vec!["p".to_string(), recipient_pubkey_hex.to_string()]],
        &wrap_content,
        Some(now - wrap_offset),
        0,
        0.0,
    )
}

pub fn open_private_envelope(
    gift_wrap: &NostrEvent,
    recipient_identity: &NostrIdentity,
) -> Option<(String, String, i64)> {
    if gift_wrap.kind != 1059 || !verify_event(gift_wrap) {
        return None;
    }
    let seal_json = decrypt_v2(&gift_wrap.content, &recipient_identity.seckey, &gift_wrap.pubkey).ok()?;
    let seal: NostrEvent = serde_json::from_str(&seal_json).ok()?;
    if seal.kind != 13 || !seal.tags.is_empty() || !verify_event(&seal) {
        return None;
    }
    let rumor_json = decrypt_v2(&seal.content, &recipient_identity.seckey, &seal.pubkey).ok()?;
    let rumor: Rumor = serde_json::from_str(&rumor_json).ok()?;
    if rumor.kind != 14 || rumor.pubkey != seal.pubkey {
        return None;
    }
    let text = decode_embedded_pm_from_nostr(&rumor.content)?;
    Some((text, seal.pubkey, rumor.created_at))
}
