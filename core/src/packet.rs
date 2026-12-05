//! Protocolo binário BLE Mesh (#mesh) compatível com BitChat (BinaryProtocol v1/v2 + Announcement TLV).

use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use flate2::read::{DeflateDecoder, ZlibDecoder};
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use std::io::Read;
use x25519_dalek::{PublicKey as X25519PublicKey, StaticSecret as X25519Secret};

type HmacSha256 = Hmac<Sha256>;

pub const BITCHAT_SERVICE_UUID_MAINNET: &str = "f47b5e2d-4a9e-4c5a-9b3f-8e1d2c3a4b5c";
pub const BITCHAT_SERVICE_UUID_TESTNET: &str = "f47b5e2d-4a9e-4c5a-9b3f-8e1d2c3a4b5a";
pub const BITCHAT_CHAR_UUID: &str = "a1b2c3d4-e5f6-4a5b-8c9d-0e1f2a3b4c5d";

pub const MSG_ANNOUNCE: u8 = 0x01;
pub const MSG_MESSAGE: u8 = 0x02;
pub const MSG_LEAVE: u8 = 0x03;
pub const MSG_NOISE_HANDSHAKE: u8 = 0x10;
pub const MSG_NOISE_ENCRYPTED: u8 = 0x11;
pub const MSG_FRAGMENT: u8 = 0x20;
pub const MSG_REQUEST_SYNC: u8 = 0x21;
pub const MSG_FILE_TRANSFER: u8 = 0x22;

pub const FLAG_HAS_RECIPIENT: u8 = 0x01;
pub const FLAG_HAS_SIGNATURE: u8 = 0x02;
pub const FLAG_IS_COMPRESSED: u8 = 0x04;
pub const FLAG_HAS_ROUTE: u8 = 0x08;

pub const TLV_NICKNAME: u8 = 0x01;
pub const TLV_NOISE_PUBKEY: u8 = 0x02;
pub const TLV_SIGNING_PUBKEY: u8 = 0x03;

#[derive(Clone)]
pub struct MeshIdentity {
    pub noise_priv_bytes: [u8; 32],
    pub noise_pub_bytes: [u8; 32],
    pub signing_priv: SigningKey,
    pub signing_pub_bytes: [u8; 32],
    pub peer_id: [u8; 8],
}

impl MeshIdentity {
    pub fn from_seed(seed: &[u8]) -> Self {
        let mut mac_n = HmacSha256::new_from_slice(seed).expect("HMAC");
        mac_n.update(b"kbitchat-mesh-noise");
        let noise_seed: [u8; 32] = mac_n.finalize().into_bytes().into();

        let mut mac_s = HmacSha256::new_from_slice(seed).expect("HMAC");
        mac_s.update(b"kbitchat-mesh-ed25519");
        let sign_seed: [u8; 32] = mac_s.finalize().into_bytes().into();

        let noise_secret = X25519Secret::from(noise_seed);
        let noise_pub = X25519PublicKey::from(&noise_secret).to_bytes();

        let signing_priv = SigningKey::from_bytes(&sign_seed);
        let signing_pub_bytes = signing_priv.verifying_key().to_bytes();

        let hash: [u8; 32] = Sha256::digest(noise_pub).into();
        let mut peer_id = [0u8; 8];
        peer_id.copy_from_slice(&hash[..8]);

        Self {
            noise_priv_bytes: noise_seed,
            noise_pub_bytes: noise_pub,
            signing_priv,
            signing_pub_bytes,
            peer_id,
        }
    }

    pub fn noise_secret(&self) -> X25519Secret {
        X25519Secret::from(self.noise_priv_bytes)
    }

    pub fn peer_id_hex(&self) -> String {
        hex::encode(self.peer_id)
    }
}

#[derive(Debug, Clone)]
pub struct BitchatPacket {
    pub msg_type: u8,
    pub sender_id: [u8; 8],
    pub payload: Vec<u8>,
    pub timestamp_ms: u64,
    pub ttl: u8,
    pub version: u8,
    pub recipient_id: Option<[u8; 8]>,
    pub signature: Option<[u8; 64]>,
    pub is_compressed: bool,
    pub raw_payload: Option<Vec<u8>>,
    pub route_bytes: Option<Vec<u8>>,
}

impl BitchatPacket {
    pub fn new(msg_type: u8, sender_id: [u8; 8], payload: Vec<u8>, timestamp_ms: u64) -> Self {
        Self {
            msg_type,
            sender_id,
            payload,
            timestamp_ms,
            ttl: 7,
            version: 1,
            recipient_id: None,
            signature: None,
            is_compressed: false,
            raw_payload: None,
            route_bytes: None,
        }
    }

    fn pack_header(&self, ttl: u8, flags: u8, payload_len: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(16);
        out.push(self.version);
        out.push(self.msg_type);
        out.push(ttl);
        out.extend_from_slice(&self.timestamp_ms.to_be_bytes());
        out.push(flags);
        if self.version == 2 {
            out.extend_from_slice(&(payload_len as u32).to_be_bytes());
        } else {
            out.extend_from_slice(&(payload_len as u16).to_be_bytes());
        }
        out
    }

    pub fn encode_for_signing(&self, include_route: bool) -> Vec<u8> {
        let mut flags = 0_u8;
        if self.recipient_id.is_some() {
            flags |= FLAG_HAS_RECIPIENT;
        }
        let payload_bytes: &[u8] = if self.is_compressed {
            if let Some(ref raw) = self.raw_payload {
                flags |= FLAG_IS_COMPRESSED;
                raw.as_slice()
            } else {
                &self.payload
            }
        } else {
            &self.payload
        };
        if include_route && self.route_bytes.as_ref().is_some_and(|r| !r.is_empty()) {
            flags |= FLAG_HAS_ROUTE;
        }

        let mut out = self.pack_header(0, flags, payload_bytes.len());
        out.extend_from_slice(&self.sender_id);
        if let Some(rec) = self.recipient_id {
            out.extend_from_slice(&rec);
        }
        if include_route {
            if let Some(ref rb) = self.route_bytes {
                out.extend_from_slice(rb);
            }
        }
        out.extend_from_slice(payload_bytes);
        out
    }

    pub fn encode(&self, signing_key: Option<&SigningKey>, pad: bool) -> Vec<u8> {
        let mut sig = self.signature;
        if let Some(sk) = signing_key {
            let mut to_sign = self.encode_for_signing(true);
            if pad {
                to_sign = pkcs7_pad_bitchat(&to_sign);
            }
            let signed: Signature = sk.sign(&to_sign);
            sig = Some(signed.to_bytes());
        }

        let mut flags = 0_u8;
        if self.recipient_id.is_some() {
            flags |= FLAG_HAS_RECIPIENT;
        }
        if sig.is_some() {
            flags |= FLAG_HAS_SIGNATURE;
        }
        let payload_bytes: &[u8] = if self.is_compressed {
            if let Some(ref raw) = self.raw_payload {
                flags |= FLAG_IS_COMPRESSED;
                raw.as_slice()
            } else {
                &self.payload
            }
        } else {
            &self.payload
        };
        if self.route_bytes.as_ref().is_some_and(|r| !r.is_empty()) {
            flags |= FLAG_HAS_ROUTE;
        }

        let mut out = self.pack_header(self.ttl, flags, payload_bytes.len());
        out.extend_from_slice(&self.sender_id);
        if let Some(rec) = self.recipient_id {
            out.extend_from_slice(&rec);
        }
        if let Some(ref rb) = self.route_bytes {
            out.extend_from_slice(rb);
        }
        out.extend_from_slice(payload_bytes);
        if let Some(s) = sig {
            out.extend_from_slice(&s);
        }
        if pad {
            pkcs7_pad_bitchat(&out)
        } else {
            out
        }
    }

    /// Flags como seriam codificadas (para diagnóstico).
    pub fn flags_debug(&self) -> u8 {
        let mut f = 0u8;
        if self.recipient_id.is_some() { f |= FLAG_HAS_RECIPIENT; }
        if self.signature.is_some() { f |= FLAG_HAS_SIGNATURE; }
        f
    }

    pub fn decode(raw: &[u8]) -> Option<Self> {
        if raw.len() < 22 {
            return None;
        }
        let version = raw[0];
        let msg_type = raw[1];
        let ttl = raw[2];
        let timestamp_ms = u64::from_be_bytes(raw[3..11].try_into().ok()?);
        let flags = raw[11];
        let mut offset = 12;

        let payload_len: usize = if version == 1 {
            if raw.len() < 14 {
                return None;
            }
            let len = u16::from_be_bytes(raw[offset..offset + 2].try_into().ok()?) as usize;
            offset += 2;
            len
        } else if version == 2 {
            if raw.len() < 16 {
                return None;
            }
            let len = u32::from_be_bytes(raw[offset..offset + 4].try_into().ok()?) as usize;
            offset += 4;
            len
        } else {
            return None;
        };

        if offset + 8 > raw.len() {
            return None;
        }
        let sender_id: [u8; 8] = raw[offset..offset + 8].try_into().ok()?;
        offset += 8;

        let recipient_id = if (flags & FLAG_HAS_RECIPIENT) != 0 {
            if offset + 8 > raw.len() {
                return None;
            }
            let rec: [u8; 8] = raw[offset..offset + 8].try_into().ok()?;
            offset += 8;
            Some(rec)
        } else {
            None
        };

        let route_bytes = if (flags & FLAG_HAS_ROUTE) != 0 {
            if offset >= raw.len() {
                return None;
            }
            let hop_count = raw[offset] as usize;
            let route_end = offset + 1 + hop_count * 8;
            if route_end > raw.len() {
                return None;
            }
            let rb = raw[offset..route_end].to_vec();
            offset = route_end;
            Some(rb)
        } else {
            None
        };

        if offset + payload_len > raw.len() {
            return None;
        }
        let wire_payload = &raw[offset..offset + payload_len];
        offset += payload_len;

        let is_compressed = (flags & FLAG_IS_COMPRESSED) != 0;
        let raw_payload = if is_compressed {
            Some(wire_payload.to_vec())
        } else {
            None
        };

        let payload = if is_compressed {
            decompress_payload(wire_payload, version)?
        } else {
            wire_payload.to_vec()
        };

        let signature = if (flags & FLAG_HAS_SIGNATURE) != 0 {
            if offset + 64 > raw.len() {
                return None;
            }
            let sig: [u8; 64] = raw[offset..offset + 64].try_into().ok()?;
            Some(sig)
        } else {
            None
        };

        Some(Self {
            msg_type,
            sender_id,
            payload,
            timestamp_ms,
            ttl,
            version,
            recipient_id,
            signature,
            is_compressed,
            raw_payload,
            route_bytes,
        })
    }
}

/// Limite do conteúdo descomprimido (proteção contra "bombas" de compressão).
const MAX_DECOMPRESSED: usize = 4 * 1024 * 1024;

/// Descomprime o payload de um pacote BitChat com a flag IS_COMPRESSED.
///
/// O app oficial usa DEFLATE cru (Android: `Deflater(nowrap = true)`; iOS:
/// COMPRESSION_ZLIB da Apple, que também é DEFLATE sem cabeçalho), precedido do
/// tamanho original: 2 bytes na versão 1 e 4 bytes na versão 2. Por segurança
/// aceitamos também zlib com cabeçalho e conferimos o tamanho declarado.
pub fn decompress_payload(wire: &[u8], version: u8) -> Option<Vec<u8>> {
    fn inflate<R: Read>(mut r: R) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        (&mut r).take(MAX_DECOMPRESSED as u64 + 1).read_to_end(&mut out).ok()?;
        (out.len() <= MAX_DECOMPRESSED && !out.is_empty()).then_some(out)
    }
    let prefixes: [usize; 3] = if version >= 2 { [4, 2, 0] } else { [2, 4, 0] };
    for pre in prefixes {
        if wire.len() <= pre {
            continue;
        }
        let declared = match pre {
            2 => Some(u16::from_be_bytes([wire[0], wire[1]]) as usize),
            4 => Some(u32::from_be_bytes([wire[0], wire[1], wire[2], wire[3]]) as usize),
            _ => None,
        };
        if declared.is_some_and(|d| d == 0 || d > MAX_DECOMPRESSED) {
            continue;
        }
        let body = &wire[pre..];
        // Sem tamanho declarado não há como validar DEFLATE cru (não tem checksum):
        // nesse caso só aceitamos zlib, que confere a integridade (Adler-32).
        let raw = if declared.is_some() { inflate(DeflateDecoder::new(body)) } else { None };
        for out in [raw, inflate(ZlibDecoder::new(body))].into_iter().flatten() {
            if declared.is_none_or(|d| d == out.len()) {
                return Some(out);
            }
        }
    }
    None
}

pub fn pkcs7_pad_bitchat(data: &[u8]) -> Vec<u8> {
    for block in [256_usize, 512, 1024, 2048] {
        if data.len() < block && (block - data.len()) <= 255 {
            let pad_len = block - data.len();
            let mut out = Vec::with_capacity(block);
            out.extend_from_slice(data);
            out.resize(block, pad_len as u8);
            return out;
        }
    }
    data.to_vec()
}

pub fn verify_packet_signature(signing_pub: &[u8], pkt: &BitchatPacket) -> bool {
    let Some(sig_bytes) = pkt.signature else {
        return false;
    };
    let Ok(pub_arr): Result<[u8; 32], _> = signing_pub.try_into() else {
        return false;
    };
    let Ok(vk) = VerifyingKey::from_bytes(&pub_arr) else {
        return false;
    };
    let sig = Signature::from_bytes(&sig_bytes);

    let mut candidates = vec![pkt.encode_for_signing(true)];
    if pkt.route_bytes.is_some() {
        candidates.push(pkt.encode_for_signing(false));
    }
    let bases = candidates.clone();
    for base in bases {
        let padded = pkcs7_pad_bitchat(&base);
        if padded != base {
            candidates.push(padded);
        }
    }
    candidates.iter().any(|msg| vk.verify(msg, &sig).is_ok())
}

pub fn encode_announcement_tlv(nickname: &str, noise_pub: &[u8], signing_pub: &[u8]) -> Vec<u8> {
    let nick_b = &nickname.as_bytes()[..nickname.len().min(255)];
    let mut out = Vec::with_capacity(6 + nick_b.len() + noise_pub.len() + signing_pub.len());
    out.push(TLV_NICKNAME);
    out.push(nick_b.len() as u8);
    out.extend_from_slice(nick_b);
    out.push(TLV_NOISE_PUBKEY);
    out.push(noise_pub.len() as u8);
    out.extend_from_slice(noise_pub);
    out.push(TLV_SIGNING_PUBKEY);
    out.push(signing_pub.len() as u8);
    out.extend_from_slice(signing_pub);
    out
}

pub fn decode_announcement_tlv(data: &[u8]) -> Option<(String, Vec<u8>, Vec<u8>)> {
    let mut offset = 0;
    let mut nick: Option<String> = None;
    let mut noise_pub: Option<Vec<u8>> = None;
    let mut signing_pub: Option<Vec<u8>> = None;

    while offset + 2 <= data.len() {
        let t = data[offset];
        let l = data[offset + 1] as usize;
        offset += 2;
        if offset + l > data.len() {
            return None;
        }
        let val = &data[offset..offset + l];
        offset += l;
        match t {
            TLV_NICKNAME => nick = Some(String::from_utf8_lossy(val).to_string()),
            TLV_NOISE_PUBKEY => noise_pub = Some(val.to_vec()),
            TLV_SIGNING_PUBKEY => signing_pub = Some(val.to_vec()),
            _ => {}
        }
    }
    Some((nick?, noise_pub?, signing_pub?))
}
