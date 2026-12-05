//! Implementação do Noise Protocol Framework (Noise_XX_25519_ChaChaPoly_SHA256) compatível com BitChat.

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::ChaCha20Poly1305;
use hmac::{Hmac, Mac};
use rand::rngs::OsRng;
use sha2::{Digest, Sha256};
use x25519_dalek::{PublicKey, StaticSecret};

type HmacSha256 = Hmac<Sha256>;

pub const NOISE_PROTOCOL_NAME: &[u8; 32] = b"Noise_XX_25519_ChaChaPoly_SHA256";
pub const NOISE_PAYLOAD_PRIVATE_MSG: u8 = 0x01;
pub const NOISE_PAYLOAD_FILE_TRANSFER: u8 = 0x20;
const REPLAY_WINDOW_SIZE: u64 = 1024;

fn hkdf_two(chaining_key: &[u8; 32], ikm: &[u8]) -> ([u8; 32], [u8; 32]) {
    let mut mac0 = <HmacSha256 as Mac>::new_from_slice(chaining_key).expect("HMAC key");
    mac0.update(ikm);
    let prk: [u8; 32] = mac0.finalize().into_bytes().into();

    let mut mac1 = <HmacSha256 as Mac>::new_from_slice(&prk).expect("HMAC prk");
    mac1.update(&[0x01]);
    let out1: [u8; 32] = mac1.finalize().into_bytes().into();

    let mut mac2 = <HmacSha256 as Mac>::new_from_slice(&prk).expect("HMAC prk");
    mac2.update(&out1);
    mac2.update(&[0x02]);
    let out2: [u8; 32] = mac2.finalize().into_bytes().into();

    (out1, out2)
}

fn x25519_dh(priv_key: &StaticSecret, pub_bytes: &[u8]) -> Result<[u8; 32], String> {
    let pub_arr: [u8; 32] = pub_bytes
        .try_into()
        .map_err(|_| "X25519 public key must be 32 bytes".to_string())?;
    let pk = PublicKey::from(pub_arr);
    Ok(*priv_key.diffie_hellman(&pk).as_bytes())
}

#[derive(Clone)]
pub struct NoiseCipherState {
    key: Option<[u8; 32]>,
    use_extracted_nonce: bool,
    nonce: u64,
    highest_nonce: u64,
    replay_bitmap: [u64; 16], // 1024 bits
}

impl NoiseCipherState {
    pub fn new(key: Option<[u8; 32]>, use_extracted_nonce: bool) -> Self {
        Self {
            key,
            use_extracted_nonce,
            nonce: 0,
            highest_nonce: 0,
            replay_bitmap: [0; 16],
        }
    }

    fn make_nonce12(counter: u64) -> [u8; 12] {
        let mut nonce = [0u8; 12];
        nonce[4..12].copy_from_slice(&counter.to_le_bytes());
        nonce
    }

    fn shift_bitmap_left(&mut self, shift: u64) {
        if shift >= REPLAY_WINDOW_SIZE {
            self.replay_bitmap = [0; 16];
            return;
        }
        let word_shift = (shift / 64) as usize;
        let bit_shift = (shift % 64) as u32;
        let mut next = [0u64; 16];
        for i in word_shift..16 {
            let mut val = self.replay_bitmap[i - word_shift] << bit_shift;
            if bit_shift > 0 && i > word_shift {
                val |= self.replay_bitmap[i - word_shift - 1] >> (64 - bit_shift);
            }
            next[i] = val;
        }
        self.replay_bitmap = next;
    }

    fn check_and_mark_replay(&mut self, n: u64) -> Result<(), String> {
        if n > self.highest_nonce {
            let shift = n - self.highest_nonce;
            self.shift_bitmap_left(shift);
            self.replay_bitmap[0] |= 1;
            self.highest_nonce = n;
            Ok(())
        } else {
            let diff = self.highest_nonce - n;
            if diff >= REPLAY_WINDOW_SIZE {
                return Err("Nonce outside the anti-replay window".to_string());
            }
            let word = (diff / 64) as usize;
            let bit = diff % 64;
            let mask = 1u64 << bit;
            if (self.replay_bitmap[word] & mask) != 0 {
                return Err("Duplicate nonce (replay detected)".to_string());
            }
            self.replay_bitmap[word] |= mask;
            Ok(())
        }
    }

    pub fn encrypt_with_ad(&mut self, ad: &[u8], plaintext: &[u8]) -> Result<Vec<u8>, String> {
        let Some(key) = self.key else {
            return Ok(plaintext.to_vec());
        };
        let cur = self.nonce;
        if cur >= u32::MAX as u64 {
            return Err("Noise nonce exhausted".to_string());
        }
        let aead = ChaCha20Poly1305::new(&key.into());
        let nonce12 = Self::make_nonce12(cur);
        let ct = aead
            .encrypt(
                &nonce12.into(),
                Payload {
                    msg: plaintext,
                    aad: ad,
                },
            )
            .map_err(|_| "Noise encryption failed".to_string())?;
        self.nonce += 1;
        if self.use_extracted_nonce {
            let mut out = Vec::with_capacity(4 + ct.len());
            out.extend_from_slice(&(cur as u32).to_be_bytes());
            out.extend_from_slice(&ct);
            Ok(out)
        } else {
            Ok(ct)
        }
    }

    pub fn decrypt_with_ad(&mut self, ad: &[u8], data: &[u8]) -> Result<Vec<u8>, String> {
        let Some(key) = self.key else {
            return Ok(data.to_vec());
        };
        let aead = ChaCha20Poly1305::new(&key.into());
        if self.use_extracted_nonce {
            if data.len() < 20 {
                return Err("Noise ciphertext too short".to_string());
            }
            let dec_nonce = u32::from_be_bytes(data[..4].try_into().unwrap()) as u64;
            let ct = &data[4..];
            let nonce12 = Self::make_nonce12(dec_nonce);
            let pt = aead
                .decrypt(&nonce12.into(), Payload { msg: ct, aad: ad })
                .map_err(|_| "Noise decryption failed".to_string())?;
            self.check_and_mark_replay(dec_nonce)?;
            Ok(pt)
        } else {
            let nonce12 = Self::make_nonce12(self.nonce);
            let pt = aead
                .decrypt(&nonce12.into(), Payload { msg: data, aad: ad })
                .map_err(|_| "Noise decryption failed".to_string())?;
            self.nonce += 1;
            Ok(pt)
        }
    }
}

pub struct NoiseSymmetricState {
    h: [u8; 32],
    ck: [u8; 32],
    cipher: NoiseCipherState,
}

impl NoiseSymmetricState {
    pub fn new() -> Self {
        Self {
            h: *NOISE_PROTOCOL_NAME,
            ck: *NOISE_PROTOCOL_NAME,
            cipher: NoiseCipherState::new(None, false),
        }
    }

    pub fn mix_hash(&mut self, data: &[u8]) {
        let mut hasher = Sha256::new();
        hasher.update(self.h);
        hasher.update(data);
        self.h = hasher.finalize().into();
    }

    pub fn mix_key(&mut self, ikm: &[u8]) {
        let (ck, temp_k) = hkdf_two(&self.ck, ikm);
        self.ck = ck;
        self.cipher = NoiseCipherState::new(Some(temp_k), false);
    }

    pub fn encrypt_and_hash(&mut self, plaintext: &[u8]) -> Result<Vec<u8>, String> {
        let ct = self.cipher.encrypt_with_ad(&self.h, plaintext)?;
        self.mix_hash(&ct);
        Ok(ct)
    }

    pub fn decrypt_and_hash(&mut self, ciphertext: &[u8]) -> Result<Vec<u8>, String> {
        let pt = self.cipher.decrypt_with_ad(&self.h, ciphertext)?;
        self.mix_hash(ciphertext);
        Ok(pt)
    }

    pub fn split(&self) -> (NoiseCipherState, NoiseCipherState) {
        let (k1, k2) = hkdf_two(&self.ck, &[]);
        (
            NoiseCipherState::new(Some(k1), true),
            NoiseCipherState::new(Some(k2), true),
        )
    }
}

pub struct NoiseXXHandshake {
    pub initiator: bool,
    s: StaticSecret,
    e: Option<StaticSecret>,
    re: Option<[u8; 32]>,
    rs: Option<[u8; 32]>,
    sym: NoiseSymmetricState,
    pub step: u8,
    pub finished: bool,
    pub send_cipher: Option<NoiseCipherState>,
    pub recv_cipher: Option<NoiseCipherState>,
}

impl NoiseXXHandshake {
    pub fn new(initiator: bool, local_static: StaticSecret) -> Self {
        let mut sym = NoiseSymmetricState::new();
        sym.mix_hash(&[]); // prologue vazio
        Self {
            initiator,
            s: local_static,
            e: None,
            re: None,
            rs: None,
            sym,
            step: 0,
            finished: false,
            send_cipher: None,
            recv_cipher: None,
        }
    }

    pub fn write_message(&mut self, payload: &[u8]) -> Result<Vec<u8>, String> {
        if self.finished {
            return Err("Handshake already finished".to_string());
        }
        let mut out = Vec::new();
        if self.initiator && self.step == 0 {
            let e = StaticSecret::random_from_rng(OsRng);
            let epk = PublicKey::from(&e).to_bytes();
            out.extend_from_slice(&epk);
            self.sym.mix_hash(&epk);
            out.extend_from_slice(&self.sym.encrypt_and_hash(payload)?);
            self.e = Some(e);
            self.step = 1;
        } else if !self.initiator && self.step == 1 {
            let re = self.re.ok_or_else(|| "missing re".to_string())?;
            let e = StaticSecret::random_from_rng(OsRng);
            let epk = PublicKey::from(&e).to_bytes();
            out.extend_from_slice(&epk);
            self.sym.mix_hash(&epk);
            self.sym.mix_key(&x25519_dh(&e, &re)?);
            let spk = PublicKey::from(&self.s).to_bytes();
            out.extend_from_slice(&self.sym.encrypt_and_hash(&spk)?);
            self.sym.mix_key(&x25519_dh(&self.s, &re)?);
            out.extend_from_slice(&self.sym.encrypt_and_hash(payload)?);
            self.e = Some(e);
            self.step = 2;
        } else if self.initiator && self.step == 2 {
            let re = self.re.ok_or_else(|| "missing re".to_string())?;
            let spk = PublicKey::from(&self.s).to_bytes();
            out.extend_from_slice(&self.sym.encrypt_and_hash(&spk)?);
            self.sym.mix_key(&x25519_dh(&self.s, &re)?);
            out.extend_from_slice(&self.sym.encrypt_and_hash(payload)?);
            let (c1, c2) = self.sym.split();
            self.send_cipher = Some(c1);
            self.recv_cipher = Some(c2);
            self.finished = true;
            self.step = 3;
        } else {
            return Err(format!(
                "Invalid state in write_message (initiator={}, step={})",
                self.initiator, self.step
            ));
        }
        Ok(out)
    }

    pub fn read_message(&mut self, message: &[u8]) -> Result<Vec<u8>, String> {
        if self.finished {
            return Err("Handshake already finished".to_string());
        }
        if !self.initiator && self.step == 0 {
            if message.len() < 32 {
                return Err("Invalid Noise XX message 1".to_string());
            }
            let re: [u8; 32] = message[..32].try_into().unwrap();
            self.re = Some(re);
            self.sym.mix_hash(&re);
            let payload = self.sym.decrypt_and_hash(&message[32..])?;
            self.step = 1;
            Ok(payload)
        } else if self.initiator && self.step == 1 {
            let e = self.e.as_ref().ok_or_else(|| "missing e".to_string())?;
            if message.len() < 32 + 48 {
                return Err("Invalid Noise XX message 2".to_string());
            }
            let re: [u8; 32] = message[..32].try_into().unwrap();
            self.re = Some(re);
            self.sym.mix_hash(&re);
            self.sym.mix_key(&x25519_dh(e, &re)?);
            let enc_s = &message[32..80];
            let rs_vec = self.sym.decrypt_and_hash(enc_s)?;
            let rs: [u8; 32] = rs_vec.try_into().map_err(|_| "invalid rs".to_string())?;
            self.rs = Some(rs);
            self.sym.mix_key(&x25519_dh(e, &rs)?);
            let payload = self.sym.decrypt_and_hash(&message[80..])?;
            self.step = 2;
            Ok(payload)
        } else if !self.initiator && self.step == 2 {
            let e = self.e.as_ref().ok_or_else(|| "missing e".to_string())?;
            if message.len() < 48 {
                return Err("Invalid Noise XX message 3".to_string());
            }
            let enc_s = &message[..48];
            let rs_vec = self.sym.decrypt_and_hash(enc_s)?;
            let rs: [u8; 32] = rs_vec.try_into().map_err(|_| "invalid rs".to_string())?;
            self.rs = Some(rs);
            self.sym.mix_key(&x25519_dh(e, &rs)?);
            let payload = self.sym.decrypt_and_hash(&message[48..])?;
            let (c1, c2) = self.sym.split();
            self.recv_cipher = Some(c1);
            self.send_cipher = Some(c2);
            self.finished = true;
            self.step = 3;
            Ok(payload)
        } else {
            Err(format!(
                "Invalid state in read_message (initiator={}, step={})",
                self.initiator, self.step
            ))
        }
    }
}

fn truncate_utf8(s: &str, max_bytes: usize) -> &[u8] {
    if s.len() <= max_bytes {
        return s.as_bytes();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s.as_bytes()[..end]
}

pub fn encode_private_message_payload(message_id: &str, content: &str) -> Vec<u8> {
    let id_b = truncate_utf8(message_id, 255);
    let ct_b = truncate_utf8(content, 255);
    let mut out = Vec::with_capacity(5 + id_b.len() + ct_b.len());
    out.push(NOISE_PAYLOAD_PRIVATE_MSG);
    out.push(0x00);
    out.push(id_b.len() as u8);
    out.extend_from_slice(id_b);
    out.push(0x01);
    out.push(ct_b.len() as u8);
    out.extend_from_slice(ct_b);
    out
}

pub fn decode_private_message_payload(data: &[u8]) -> Option<(String, String)> {
    if data.len() < 2 || data[0] != NOISE_PAYLOAD_PRIVATE_MSG {
        return None;
    }
    let mut offset = 1;
    let mut msg_id: Option<String> = None;
    let mut content: Option<String> = None;
    while offset + 2 <= data.len() {
        let t = data[offset];
        let l = data[offset + 1] as usize;
        offset += 2;
        if offset + l > data.len() {
            return None;
        }
        let val = String::from_utf8_lossy(&data[offset..offset + l]).to_string();
        offset += l;
        match t {
            0x00 => msg_id = Some(val),
            0x01 => content = Some(val),
            _ => {}
        }
    }
    content.map(|c| (msg_id.unwrap_or_default(), c))
}

/// BitchatFilePacket (TLV), igual ao app oficial (Android BitchatFilePacket.kt):
/// 0x01 nome (len u16) · 0x02 tamanho (len u16 = 4, valor u32) · 0x03 MIME (len u16) ·
/// 0x04 conteúdo (len u32). Tudo big-endian. Em DM, vai prefixado com o tipo Noise 0x20.
pub fn encode_file_packet(filename: &str, mime_type: &str, content: &[u8], with_noise_prefix: bool) -> Vec<u8> {
    let name_b = &filename.as_bytes()[..filename.len().min(255)];
    let mime_b = &mime_type.as_bytes()[..mime_type.len().min(128)];
    let size_u32 = content.len() as u32;
    let mut out = Vec::with_capacity(24 + name_b.len() + mime_b.len() + content.len());
    if with_noise_prefix {
        out.push(NOISE_PAYLOAD_FILE_TRANSFER);
    }
    out.push(0x01);
    out.extend_from_slice(&(name_b.len() as u16).to_be_bytes());
    out.extend_from_slice(name_b);
    out.push(0x02);
    out.extend_from_slice(&4_u16.to_be_bytes());
    out.extend_from_slice(&size_u32.to_be_bytes());
    out.push(0x03);
    out.extend_from_slice(&(mime_b.len() as u16).to_be_bytes());
    out.extend_from_slice(mime_b);
    out.push(0x04);
    out.extend_from_slice(&size_u32.to_be_bytes());
    out.extend_from_slice(content);
    out
}

pub fn decode_file_packet(data: &[u8]) -> Option<(String, String, Vec<u8>)> {
    if data.is_empty() {
        return None;
    }
    let buf = if data[0] == NOISE_PAYLOAD_FILE_TRANSFER && data.len() > 2 {
        &data[1..]
    } else {
        data
    };

    fn parse(buf: &[u8], use_u32_for_content: bool) -> Option<(String, String, Vec<u8>)> {
        let mut offset = 0;
        let mut filename = String::new();
        let mut mime_type = "application/octet-stream".to_string();
        let mut content: Option<Vec<u8>> = None;

        while offset < buf.len() {
            let t = buf[offset];
            offset += 1;
            let l: usize = if t == 0x04 && use_u32_for_content {
                if offset + 4 > buf.len() {
                    return None;
                }
                let v = u32::from_be_bytes(buf[offset..offset + 4].try_into().unwrap()) as usize;
                offset += 4;
                v
            } else if offset + 2 <= buf.len() {
                let l16 = u16::from_be_bytes(buf[offset..offset + 2].try_into().unwrap()) as usize;
                if l16 <= buf.len() - (offset + 2) {
                    offset += 2;
                    l16
                } else {
                    let v = buf[offset] as usize;
                    offset += 1;
                    v
                }
            } else if offset + 1 <= buf.len() {
                let v = buf[offset] as usize;
                offset += 1;
                v
            } else {
                return None;
            };

            if offset + l > buf.len() {
                return None;
            }
            let val = &buf[offset..offset + l];
            offset += l;
            match t {
                0x01 => filename = String::from_utf8_lossy(val).trim().to_string(),
                0x02 => {}
                0x03 => {
                    let m = String::from_utf8_lossy(val).trim().to_string();
                    if !m.is_empty() {
                        mime_type = m;
                    }
                }
                0x04 => content = Some(val.to_vec()),
                _ => {}
            }
        }
        let c = content?;
        if filename.is_empty() {
            filename = "arquivo.bin".to_string();
        }
        Some((filename, mime_type, c))
    }

    parse(buf, true).or_else(|| parse(buf, false))
}
