//! Transporte BLE Mesh (#mesh) multiplataforma compatível com BitChat.

#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "windows")]
pub mod windows;

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};
use tokio::sync::mpsc;

use crate::noise_xx::{
    decode_file_packet, decode_private_message_payload, encode_file_packet,
    encode_private_message_payload, NoiseCipherState, NoiseXXHandshake, NOISE_PAYLOAD_FILE_TRANSFER,
    NOISE_PAYLOAD_PRIVATE_MSG,
};
use crate::packet::{
    decode_announcement_tlv, encode_announcement_tlv, verify_packet_signature, BitchatPacket,
    MeshIdentity, MSG_ANNOUNCE, MSG_FILE_TRANSFER, MSG_FRAGMENT, MSG_LEAVE, MSG_MESSAGE,
    MSG_NOISE_ENCRYPTED, MSG_NOISE_HANDSHAKE, MSG_REQUEST_SYNC,
};

pub const LOCAL_GATT_SOURCE: &str = "__local_gatt__";

#[derive(Debug, Clone)]
pub struct MeshPeer {
    pub peer_id_hex: String,
    pub nickname: String,
    pub signing_pub: Vec<u8>,
    pub last_seen: Instant,
}

#[derive(Debug, Clone)]
pub struct PendingFile {
    pub id: String,
    pub peer_id: String,
    pub nick: String,
    pub filename: String,
    pub mime_type: String,
    pub content: Vec<u8>,
    pub size_bytes: usize,
    pub is_dm: bool,
    pub timestamp: i64,
}

#[derive(Debug, Clone)]
pub enum MeshEvent {
    Peer {
        peer_id: String,
        nick: String,
    },
    Leave {
        peer_id: String,
    },
    Message {
        peer_id: String,
        nick: String,
        content: String,
        timestamp: i64,
    },
    Dm {
        peer_id: String,
        nick: String,
        content: String,
        timestamp: i64,
    },
    FileRequest(PendingFile),
    FileSaved {
        peer_id: String,
        nick: String,
        filename: String,
        mime_type: String,
        size_bytes: usize,
        path: String,
        is_dm: bool,
        timestamp: i64,
    },
    Status(String),
    /// Progresso de envio/recebimento de arquivo.
    Transfer(TransferUpdate),
}

/// Limite de envio de arquivos por Bluetooth (teste de mídia).
pub const MAX_FILE_BYTES: usize = 2 * 1024 * 1024;
/// Dados por fragmento: com cabeçalhos, cada pacote fica < 512 bytes (limiar do app oficial).
const FRAGMENT_DATA_BYTES: usize = 440;
/// Intervalo entre fragmentos: as escritas BLE são disparadas sem fila.
/// (Nos testes, sem espera: o "cabo virtual" não tem limite de vazão.)
const FRAGMENT_INTERVAL_MS: u64 = if cfg!(test) { 0 } else { 20 };
/// Remontagem: máximo de partes aceitas (2 MiB / 440 ≈ 4800) e de transmissões simultâneas.
const MAX_FRAGMENTS: u16 = 8192;
const MAX_FRAGMENT_SETS: usize = 16;
/// Transmissão parada há esse tempo é dada como incompleta (o app oficial usa 30 s).
const FRAGMENT_TIMEOUT_SECS: u64 = if cfg!(test) { 1 } else { 20 };

pub fn fragment_timeout_secs() -> u64 {
    FRAGMENT_TIMEOUT_SECS
}
/// Limites do app BitChat oficial (Android): DM com no máx. 256 fragmentos; remontagem até 1 MiB.
pub const BITCHAT_APP_DM_LIMIT: usize = 256 * 450;
pub const BITCHAT_APP_PUBLIC_LIMIT: usize = 1024 * 1024;

#[derive(Debug, Clone)]
pub struct TransferUpdate {
    pub id: String,
    /// "waiting" | "sending" | "done" | "failed" | "receiving" | "received"
    pub state: String,
    pub sent: usize,
    pub total: usize,
    pub filename: String,
    pub detail: String,
}

#[derive(Debug, Clone)]
struct OutgoingFile {
    id: String,
    filename: String,
    mime_type: String,
    content: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaMode {
    Ask,
    Auto,
    Off,
}

impl MediaMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            MediaMode::Ask => "ask",
            MediaMode::Auto => "auto",
            MediaMode::Off => "off",
        }
    }
}

struct FragmentBuffer {
    total: u16,
    parts: HashMap<u16, Vec<u8>>,
    ts: Instant,
}

pub trait BleOutboundSink: Send + Sync {
    fn write_to_all(&self, data: Vec<u8>, exclude_source: Option<&str>) -> usize;
    fn connection_count(&self) -> usize;
}

struct MeshCore {
    identity: MeshIdentity,
    nick: String,
    peers: HashMap<String, MeshPeer>,
    handshakes: HashMap<String, NoiseXXHandshake>,
    sessions: HashMap<String, (NoiseCipherState, NoiseCipherState)>,
    pending_dms: HashMap<String, Vec<String>>,
    /// Arquivos aguardando o fim do handshake Noise com o destinatário.
    pending_file_sends: HashMap<String, Vec<OutgoingFile>>,
    /// Recuperação de canal seguro: última renegociação e falhas seguidas por peer.
    last_rekey: HashMap<String, Instant>,
    decrypt_failures: HashMap<String, u32>,
    pending_files: HashMap<String, PendingFile>,
    pending_file_order: VecDeque<String>,
    pending_file_seq: u64,
    media_mode: MediaMode,
    seen_packets: VecDeque<Vec<u8>>,
    seen_set: HashSet<Vec<u8>>,
    fragment_buffers: HashMap<[u8; 8], FragmentBuffer>,
    media_dir: PathBuf,
    last_sync_reply: Option<Instant>,
    event_tx: mpsc::UnboundedSender<MeshEvent>,
    outbound: Option<Arc<dyn BleOutboundSink>>,
}

#[derive(Clone)]
pub struct BleMeshHandle {
    core: Arc<Mutex<MeshCore>>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl BleMeshHandle {
    pub fn new(identity: MeshIdentity, nick: String, event_tx: mpsc::UnboundedSender<MeshEvent>) -> Self {
        let media_dir = dirs::download_dir()
            .or_else(|| dirs::home_dir().map(|h| h.join("Downloads")))
            .unwrap_or_else(|| PathBuf::from("."))
            .join("KChat");

        Self {
            core: Arc::new(Mutex::new(MeshCore {
                identity,
                nick,
                peers: HashMap::new(),
                handshakes: HashMap::new(),
                sessions: HashMap::new(),
                pending_dms: HashMap::new(),
                pending_file_sends: HashMap::new(),
                last_rekey: HashMap::new(),
                decrypt_failures: HashMap::new(),
                pending_files: HashMap::new(),
                pending_file_order: VecDeque::new(),
                pending_file_seq: 0,
                media_mode: MediaMode::Ask,
                seen_packets: VecDeque::new(),
                seen_set: HashSet::new(),
                fragment_buffers: HashMap::new(),
                media_dir,
                last_sync_reply: None,
                event_tx,
                outbound: None,
            })),
        }
    }

    pub fn set_outbound(&self, sink: Arc<dyn BleOutboundSink>) {
        if let Ok(mut g) = self.core.lock() {
            g.outbound = Some(sink);
        }
    }

    pub fn set_nick(&self, nick: String) {
        if let Ok(mut g) = self.core.lock() {
            g.nick = nick;
        }
    }

    pub fn get_nick(&self) -> String {
        self.core.lock().map(|g| g.nick.clone()).unwrap_or_default()
    }

    pub fn identity(&self) -> MeshIdentity {
        self.core.lock().unwrap().identity.clone()
    }

    pub fn emit(&self, ev: MeshEvent) {
        if let Ok(g) = self.core.lock() {
            let _ = g.event_tx.send(ev);
        }
    }

    pub fn connection_count(&self) -> usize {
        self.core
            .lock()
            .ok()
            .and_then(|g| g.outbound.as_ref().map(|o| o.connection_count()))
            .unwrap_or(0)
    }

    pub fn has_connections(&self) -> bool {
        self.connection_count() > 0
    }

    pub fn has_active_fragments(&self) -> bool {
        self.core
            .lock()
            .map(|g| !g.fragment_buffers.is_empty())
            .unwrap_or(false)
    }

    pub fn peers_snapshot(&self) -> Vec<MeshPeer> {
        self.core
            .lock()
            .map(|g| g.peers.values().cloned().collect())
            .unwrap_or_default()
    }

    pub fn media_mode(&self) -> MediaMode {
        self.core.lock().map(|g| g.media_mode).unwrap_or(MediaMode::Ask)
    }

    pub fn set_media_mode(&self, mode: MediaMode) {
        if let Ok(mut g) = self.core.lock() {
            g.media_mode = mode;
        }
    }

    pub fn pending_files_snapshot(&self) -> Vec<PendingFile> {
        self.core
            .lock()
            .map(|g| {
                g.pending_file_order
                    .iter()
                    .filter_map(|id| g.pending_files.get(id).cloned())
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn media_dir(&self) -> PathBuf {
        self.core.lock().map(|g| g.media_dir.clone()).unwrap_or_else(|_| PathBuf::from("."))
    }

    pub fn build_announce_wire(&self) -> Vec<u8> {
        let g = self.core.lock().unwrap();
        let tlv = encode_announcement_tlv(
            &g.nick,
            &g.identity.noise_pub_bytes,
            &g.identity.signing_pub_bytes,
        );
        let pkt = BitchatPacket::new(MSG_ANNOUNCE, g.identity.peer_id, tlv, now_ms());
        pkt.encode(Some(&g.identity.signing_priv), true)
    }

    pub fn send_public_message(&self, text: &str) -> usize {
        let (wire, outbound) = {
            let g = self.core.lock().unwrap();
            let Some(ref out) = g.outbound else {
                return 0;
            };
            if out.connection_count() == 0 {
                return 0;
            }
            let mut pkt = BitchatPacket::new(
                MSG_MESSAGE,
                g.identity.peer_id,
                text.as_bytes().to_vec(),
                now_ms(),
            );
            pkt.recipient_id = Some([0xFF; 8]);
            let wire = pkt.encode(Some(&g.identity.signing_priv), true);
            (wire, Arc::clone(out))
        };
        outbound.write_to_all(wire, None)
    }

    pub fn send_private_message(&self, target: &str, text: &str) -> (bool, String) {
        let q = target.trim().to_lowercase().trim_start_matches('@').to_string();
        let (wire, pid_hex, nick, outbound, status_msg) = {
            let mut g = self.core.lock().unwrap();
            let peer = g
                .peers
                .values()
                .find(|p| p.peer_id_hex.to_lowercase().starts_with(&q) || p.nickname.to_lowercase() == q)
                .cloned();
            let Some(peer) = peer else {
                return (false, t!("Peer '{target}' not found in #mesh.", target = target));
            };
            let pid_hex = peer.peer_id_hex.clone();
            let Some(ref out) = g.outbound else {
                return (false, t!("No active BLE connections.").to_string());
            };
            let out_arc = Arc::clone(out);

            if let Some((send_c, _)) = g.sessions.get_mut(&pid_hex) {
                let ts = now_ms();
                let hash_in = format!("{ts}{text}");
                let msg_id = hex::encode(&Sha256::digest(hash_in.as_bytes())[..8]);
                let pt = encode_private_message_payload(&msg_id, text);
                let Ok(ct) = send_c.encrypt_with_ad(&[], &pt) else {
                    return (false, t!("Error encrypting the Noise DM.").to_string());
                };
                let mut pkt = BitchatPacket::new(MSG_NOISE_ENCRYPTED, g.identity.peer_id, ct, ts);
                if let Ok(rec_bytes) = hex::decode(&pid_hex) {
                    if rec_bytes.len() == 8 {
                        pkt.recipient_id = Some(rec_bytes.try_into().unwrap());
                    }
                }
                let wire = pkt.encode(Some(&g.identity.signing_priv), false);
                (wire, pid_hex, peer.nickname, out_arc, None)
            } else {
                g.pending_dms
                    .entry(pid_hex.clone())
                    .or_default()
                    .push(text.to_string());
                let mut hs = NoiseXXHandshake::new(true, g.identity.noise_secret());
                let Ok(msg1) = hs.write_message(&[]) else {
                    return (false, t!("Error starting the Noise XX handshake.").to_string());
                };
                g.handshakes.insert(pid_hex.clone(), hs);
                let mut pkt = BitchatPacket::new(MSG_NOISE_HANDSHAKE, g.identity.peer_id, msg1, now_ms());
                if let Ok(rec_bytes) = hex::decode(&pid_hex) {
                    if rec_bytes.len() == 8 {
                        pkt.recipient_id = Some(rec_bytes.try_into().unwrap());
                    }
                }
                let wire = pkt.encode(None, false);
                (
                    wire,
                    pid_hex,
                    peer.nickname.clone(),
                    out_arc,
                    Some(t!(
                        "Starting Noise XX handshake with {nick}; the DM will be sent when it completes.",
                        nick = peer.nickname
                    )),
                )
            }
        };

        let sent = outbound.write_to_all(wire, None);
        if let Some(msg) = status_msg {
            return (sent > 0, msg);
        }
        if sent > 0 {
            (true, t!("Noise DM sent to {nick} ({peer_id}).", nick = nick, peer_id = pid_hex))
        } else {
            (false, t!("No active BLE connection to send the DM.").to_string())
        }
    }

    // ------------------------------------------------------------------
    // Envio de arquivos (fotos, áudios, documentos) — até MAX_FILE_BYTES
    // ------------------------------------------------------------------

    fn transfer(&self, id: &str, state: &str, sent: usize, total: usize, filename: &str, detail: impl Into<String>) {
        self.emit(MeshEvent::Transfer(TransferUpdate {
            id: id.to_string(),
            state: state.to_string(),
            sent,
            total,
            filename: filename.to_string(),
            detail: detail.into(),
        }));
    }

    /// Envia um arquivo para todos no #mesh (target = None) ou em privado para um peer.
    /// O progresso chega como MeshEvent::Transfer com o `id` informado.
    pub fn send_file(
        &self,
        target_peer: Option<&str>,
        id: &str,
        filename: &str,
        mime_type: &str,
        content: Vec<u8>,
    ) -> Result<String, String> {
        if content.is_empty() {
            return Err(t!("Empty file.").to_string());
        }
        if content.len() > MAX_FILE_BYTES {
            return Err(t!(
                "File too large ({size} MB). The Bluetooth limit is 2 MB.",
                size = format!("{:.1}", content.len() as f64 / 1048576.0)
            ));
        }
        let file = OutgoingFile {
            id: id.to_string(),
            filename: filename.to_string(),
            mime_type: mime_type.to_string(),
            content,
        };

        let (wire, orig_type, recipient, outbound, label) = {
            let mut g = self.core.lock().unwrap();
            let Some(out) = g.outbound.clone() else {
                return Err(t!("Bluetooth is not ready yet.").to_string());
            };
            if out.connection_count() == 0 {
                return Err(t!("Nobody is connected over Bluetooth right now.").to_string());
            }
            match target_peer {
                None => {
                    let payload = encode_file_packet(&file.filename, &file.mime_type, &file.content, false);
                    let mut pkt = BitchatPacket::new(MSG_FILE_TRANSFER, g.identity.peer_id, payload, now_ms());
                    pkt.version = if pkt.payload.len() > u16::MAX as usize { 2 } else { 1 };
                    pkt.recipient_id = Some([0xFF; 8]);
                    let wire = pkt.encode(Some(&g.identity.signing_priv), false);
                    (wire, MSG_FILE_TRANSFER, Some([0xFF; 8]), out, "#mesh".to_string())
                }
                Some(target) => {
                    let pid_hex = target.trim().to_lowercase();
                    let nick = g
                        .peers
                        .get(&pid_hex)
                        .map(|p| p.nickname.clone())
                        .ok_or_else(|| t!("This person is no longer connected over Bluetooth.").to_string())?;
                    let Ok(rec_vec) = hex::decode(&pid_hex) else {
                        return Err(t!("Invalid Bluetooth id.").to_string());
                    };
                    let Ok(rec) = <[u8; 8]>::try_from(rec_vec.as_slice()) else {
                        return Err(t!("Invalid Bluetooth id.").to_string());
                    };
                    let our_peer_id = g.identity.peer_id;
                    let signing_priv = g.identity.signing_priv.clone();
                    match g.sessions.get_mut(&pid_hex) {
                        Some((send_c, _)) => {
                            let pt = encode_file_packet(&file.filename, &file.mime_type, &file.content, true);
                            let ct = send_c
                                .encrypt_with_ad(&[], &pt)
                                .map_err(|_| t!("Error encrypting the file.").to_string())?;
                            let mut pkt = BitchatPacket::new(MSG_NOISE_ENCRYPTED, our_peer_id, ct, now_ms());
                            pkt.version = if pkt.payload.len() > u16::MAX as usize { 2 } else { 1 };
                            pkt.recipient_id = Some(rec);
                            let wire = pkt.encode(Some(&signing_priv), false);
                            (wire, MSG_NOISE_ENCRYPTED, Some(rec), out, nick)
                        }
                        None => {
                            // Sem sessão criptografada ainda: enfileira e inicia o handshake.
                            g.pending_file_sends.entry(pid_hex.clone()).or_default().push(file.clone());
                            let start_hs = g.handshakes.get(&pid_hex).is_none_or(|hs| hs.finished);
                            if start_hs {
                                let mut hs = NoiseXXHandshake::new(true, g.identity.noise_secret());
                                if let Ok(msg1) = hs.write_message(&[]) {
                                    g.handshakes.insert(pid_hex.clone(), hs);
                                    let mut pkt = BitchatPacket::new(MSG_NOISE_HANDSHAKE, our_peer_id, msg1, now_ms());
                                    pkt.recipient_id = Some(rec);
                                    out.write_to_all(pkt.encode(None, false), None);
                                }
                            }
                            drop(g);
                            self.transfer(&file.id, "waiting", 0, file.content.len(), &file.filename,
                                t!("Creating a secure channel with {nick}…", nick = nick));
                            return Ok(t!("Creating a secure channel with {nick}; the file will be sent next.", nick = nick));
                        }
                    }
                }
            }
        };

        self.spawn_fragmented_send(wire, orig_type, recipient, outbound, file.id, file.filename, file.content.len(), label.clone());
        Ok(t!("Sending to {name}…", name = label))
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_fragmented_send(
        &self,
        wire: Vec<u8>,
        orig_type: u8,
        recipient: Option<[u8; 8]>,
        outbound: Arc<dyn BleOutboundSink>,
        id: String,
        filename: String,
        size: usize,
        label: String,
    ) {
        let our_peer_id = self.identity().peer_id;
        let mesh = self.clone();
        tokio::spawn(async move {
            if wire.len() <= 512 {
                let ok = outbound.write_to_all(wire, None) > 0;
                if ok {
                    mesh.transfer(&id, "done", size, size, &filename, t!("Sent to {name}.", name = label));
                } else {
                    mesh.transfer(&id, "failed", 0, size, &filename, t!("Bluetooth connection lost."));
                }
                return;
            }
            let chunks: Vec<&[u8]> = wire.chunks(FRAGMENT_DATA_BYTES).collect();
            let total = chunks.len();
            if total > u16::MAX as usize {
                mesh.transfer(&id, "failed", 0, size, &filename, t!("File exceeds the maximum number of fragments."));
                return;
            }
            let frag_id: [u8; 8] = rand::random();
            let mut last_pct = usize::MAX;
            dlog!("TX arquivo {id}: {}B em {total} fragmentos, tipo 0x{orig_type:02x}, para {label}", wire.len());
            for (idx, chunk) in chunks.iter().enumerate() {
                if outbound.connection_count() == 0 {
                    mesh.transfer(&id, "failed", idx, total, &filename,
                        t!("Bluetooth connection lost ({sent}/{total} parts).", sent = idx, total = total));
                    return;
                }
                let mut payload = Vec::with_capacity(13 + chunk.len());
                payload.extend_from_slice(&frag_id);
                payload.extend_from_slice(&(idx as u16).to_be_bytes());
                payload.extend_from_slice(&(total as u16).to_be_bytes());
                payload.push(orig_type);
                payload.extend_from_slice(chunk);
                let mut pkt = BitchatPacket::new(MSG_FRAGMENT, our_peer_id, payload, now_ms());
                pkt.recipient_id = recipient;
                outbound.write_to_all(pkt.encode(None, false), None);

                let pct = (idx + 1) * 100 / total;
                if pct != last_pct && (pct % 2 == 0 || idx + 1 == total) {
                    last_pct = pct;
                    mesh.transfer(&id, "sending", idx + 1, total, &filename, String::new());
                }
                tokio::time::sleep(std::time::Duration::from_millis(FRAGMENT_INTERVAL_MS)).await;
            }
            mesh.transfer(&id, "done", total, total, &filename, t!("Sent to {name} ({total} parts).", name = label, total = total));
        });
    }

    /// Inicia um handshake Noise XX com `pid_hex` (com o lock já adquirido).
    /// Limitado a 1 tentativa a cada 15 s por pessoa e só se não houver um em andamento.
    /// Retorna o pacote a enviar e o apelido.
    fn start_rekey_locked(&self, g: &mut MeshCore, pid_hex: &str, sender: [u8; 8]) -> Option<(Vec<u8>, String)> {
        if g.last_rekey.get(pid_hex).is_some_and(|t| t.elapsed().as_secs() < 15) {
            dlog!("Renegociação com {pid_hex} adiada (feita há menos de 15 s)");
            return None;
        }
        if g.handshakes.get(pid_hex).is_some_and(|hs| !hs.finished) {
            dlog!("Renegociação com {pid_hex}: handshake já em andamento");
            return None;
        }
        let mut hs = NoiseXXHandshake::new(true, g.identity.noise_secret());
        let msg1 = hs.write_message(&[]).ok()?;
        g.handshakes.insert(pid_hex.to_string(), hs);
        g.last_rekey.insert(pid_hex.to_string(), Instant::now());
        let mut pkt = BitchatPacket::new(MSG_NOISE_HANDSHAKE, g.identity.peer_id, msg1, now_ms());
        pkt.recipient_id = Some(sender);
        let nick = g
            .peers
            .get(pid_hex)
            .map(|p| p.nickname.clone())
            .unwrap_or_else(|| format!("mesh#{}", &pid_hex[..4.min(pid_hex.len())]));
        dlog!("Renegociando canal seguro com {pid_hex} ({nick})");
        Some((pkt.encode(None, false), nick))
    }

    /// Descarta transmissões paradas e avisa claramente o que faltou.
    /// Chamado a cada fragmento recebido e periodicamente (sweep_fragments).
    fn expire_fragments_locked(g: &mut MeshCore) {
        let expired: Vec<[u8; 8]> = g
            .fragment_buffers
            .iter()
            .filter(|(_, v)| v.ts.elapsed().as_secs() >= FRAGMENT_TIMEOUT_SECS)
            .map(|(k, _)| *k)
            .collect();
        for k in expired {
            let Some(old) = g.fragment_buffers.remove(&k) else { continue };
            let missing: Vec<String> = (0..old.total)
                .filter(|i| !old.parts.contains_key(i))
                .take(8)
                .map(|i| (i + 1).to_string())
                .collect();
            dlog!("FRAG id={} expirou com {}/{} partes; faltaram: {}", hex::encode(k), old.parts.len(), old.total, missing.join(","));
            if old.total >= 10 {
                let lost = old.total as usize - old.parts.len();
                let _ = g.event_tx.send(MeshEvent::Transfer(TransferUpdate {
                    id: format!("rx-{}", hex::encode(k)),
                    state: "incomplete".to_string(),
                    sent: old.parts.len(),
                    total: old.total as usize,
                    filename: String::new(),
                    detail: String::new(),
                }));
                let _ = g.event_tx.send(MeshEvent::Status(t!(
                    "⚠ Incomplete file received: {lost} of {total} parts were lost over Bluetooth. Ask for it to be resent.",
                    lost = lost,
                    total = old.total
                )));
            }
        }
    }

    /// Verificação periódica (a camada BLE chama a cada poucos segundos): sem isso,
    /// uma transmissão que perde o último pedaço nunca seria dada como incompleta.
    pub fn sweep_fragments(&self) {
        let mut g = self.core.lock().unwrap();
        if !g.fragment_buffers.is_empty() {
            Self::expire_fragments_locked(&mut g);
        }
    }

    /// Chamado quando uma sessão Noise fica pronta: envia arquivos enfileirados.
    fn flush_pending_file_sends(&self, pid_hex: &str) {
        let queued = self.core.lock().unwrap().pending_file_sends.remove(pid_hex).unwrap_or_default();
        for f in queued {
            if let Err(e) = self.send_file(Some(pid_hex), &f.id, &f.filename, &f.mime_type, f.content) {
                self.transfer(&f.id, "failed", 0, 0, &f.filename, e);
            }
        }
    }

    pub fn accept_pending_file(&self, req_id: Option<&str>) -> (bool, String) {
        let entry = {
            let mut g = self.core.lock().unwrap();
            if g.pending_files.is_empty() {
                return (false, t!("No pending file to accept.").to_string());
            }
            let key = match req_id {
                Some(id) if g.pending_files.contains_key(id) => id.to_string(),
                _ => match g.pending_file_order.back() {
                    Some(k) => k.clone(),
                    None => return (false, t!("No pending file to accept.").to_string()),
                },
            };
            g.pending_file_order.retain(|x| x != &key);
            g.pending_files.remove(&key)
        };
        let Some(entry) = entry else {
            return (false, t!("Pending file not found.").to_string());
        };
        self.write_media_to_disk(
            &entry.peer_id,
            &entry.nick,
            &entry.filename,
            &entry.mime_type,
            &entry.content,
            entry.is_dm,
            entry.timestamp,
        )
    }

    pub fn reject_pending_file(&self, req_id: Option<&str>) -> (bool, String) {
        let mut g = self.core.lock().unwrap();
        if g.pending_files.is_empty() {
            return (false, t!("No pending file to reject.").to_string());
        }
        let key = match req_id {
            Some(id) if g.pending_files.contains_key(id) => id.to_string(),
            _ => match g.pending_file_order.back() {
                Some(k) => k.clone(),
                None => return (false, t!("No pending file to reject.").to_string()),
            },
        };
        g.pending_file_order.retain(|x| x != &key);
        if let Some(entry) = g.pending_files.remove(&key) {
            (
                true,
                t!(
                    "✗ File #{id} ('{name}') from {nick} rejected and discarded.",
                    id = key,
                    name = entry.filename,
                    nick = entry.nick
                ),
            )
        } else {
            (false, t!("Pending file not found.").to_string())
        }
    }

    fn write_media_to_disk(
        &self,
        pid_hex: &str,
        nick: &str,
        safe_name: &str,
        mime_type: &str,
        content: &[u8],
        is_dm: bool,
        ts: i64,
    ) -> (bool, String) {
        let media_dir = self.media_dir();
        if let Err(e) = std::fs::create_dir_all(&media_dir) {
            return (false, t!("Failed to create the media folder: {err}", err = e));
        }
        let short_pid = &pid_hex[..4.min(pid_hex.len())];
        let dest = media_dir.join(format!("{ts}_{short_pid}_{safe_name}"));
        if let Err(e) = std::fs::write(&dest, content) {
            return (false, t!("Failed to save media: {err}", err = e));
        }
        let path_str = dest.to_string_lossy().to_string();
        self.emit(MeshEvent::FileSaved {
            peer_id: pid_hex.to_string(),
            nick: nick.to_string(),
            filename: safe_name.to_string(),
            mime_type: mime_type.to_string(),
            size_bytes: content.len(),
            path: path_str.clone(),
            is_dm,
            timestamp: ts,
        });
        (true, t!("File saved to: {path}", path = path_str))
    }

    pub fn handle_raw_packet(&self, raw: &[u8], source_id: Option<&str>) {
        let Some(pkt) = BitchatPacket::decode(raw) else {
            dlog!("RX inválido src={source_id:?} len={} head={}", raw.len(), crate::debuglog::head(raw));
            // Pacote grande que não decodifica = provavelmente cortado no caminho (MTU).
            static WARN: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);
            if raw.len() >= 100 && crate::debuglog::throttle(&WARN, 30) {
                self.emit(MeshEvent::Status(t!(
                    "⚠ Incomplete Bluetooth packet received ({bytes} bytes) — part of a file may have been lost.",
                    bytes = raw.len()
                )));
            }
            return;
        };
        dlog!(
            "RX ok src={source_id:?} len={} v={} type=0x{:02x} flags=0x{:02x} ttl={} payload={} from={} to={}",
            raw.len(), pkt.version, pkt.msg_type, pkt.flags_debug(), pkt.ttl, pkt.payload.len(),
            hex::encode(pkt.sender_id), pkt.recipient_id.map(hex::encode).unwrap_or_else(|| "-".into())
        );

        let mut writes_to_send: Vec<(Vec<u8>, Option<String>)> = Vec::new();
        let mut events_to_emit: Vec<MeshEvent> = Vec::new();
        let mut media_to_write: Option<(String, String, String, String, Vec<u8>, bool, i64)> = None;
        let mut session_ready: Option<String> = None;

        {
            let mut g = self.core.lock().unwrap();
            if pkt.sender_id == g.identity.peer_id {
                return;
            }

            let sig_key = pkt
                .signature
                .map(|s| s[..16].to_vec())
                .unwrap_or_else(|| Sha256::digest(&pkt.payload)[..16].to_vec());
            let mut pkt_key = Vec::with_capacity(26);
            pkt_key.push(pkt.msg_type);
            pkt_key.extend_from_slice(&pkt.sender_id);
            pkt_key.extend_from_slice(&pkt.timestamp_ms.to_be_bytes());
            pkt_key.extend_from_slice(&sig_key);

            if g.seen_set.contains(&pkt_key) {
                dlog!("RX duplicado type=0x{:02x} (ignorado)", pkt.msg_type);
                return;
            }
            g.seen_set.insert(pkt_key.clone());
            g.seen_packets.push_back(pkt_key);
            while g.seen_packets.len() > 2048 {
                if let Some(old) = g.seen_packets.pop_front() {
                    g.seen_set.remove(&old);
                }
            }

            // Relay de pacotes com TTL > 1
            if pkt.ttl > 1 && pkt.msg_type != MSG_FRAGMENT {
                if let Some(out) = g.outbound.as_ref() {
                    if out.connection_count() > 1 {
                        let mut relay_pkt = pkt.clone();
                        relay_pkt.ttl -= 1;
                        let relay_wire = relay_pkt.encode(None, false);
                        writes_to_send.push((relay_wire, source_id.map(|s| s.to_string())));
                    }
                }
            }

            let pid_hex = hex::encode(pkt.sender_id);
            let ts_sec = if pkt.timestamp_ms > 0 {
                (pkt.timestamp_ms / 1000) as i64
            } else {
                (now_ms() / 1000) as i64
            };
            // Sem destinatário, destinatário = nós, ou broadcast (FF…FF, usado em arquivos públicos).
            let target_is_us = pkt
                .recipient_id
                .is_none_or(|r| r == g.identity.peer_id || r == [0xFF; 8]);

            match pkt.msg_type {
                MSG_FRAGMENT => {
                    drop(g);
                    self.handle_fragment(&pkt, source_id);
                    return;
                }
                MSG_REQUEST_SYNC => {
                    let should_reply = g
                        .last_sync_reply
                        .is_none_or(|t| t.elapsed().as_secs_f64() >= 5.0);
                    if should_reply {
                        g.last_sync_reply = Some(Instant::now());
                        let tlv = encode_announcement_tlv(
                            &g.nick,
                            &g.identity.noise_pub_bytes,
                            &g.identity.signing_pub_bytes,
                        );
                        let announce =
                            BitchatPacket::new(MSG_ANNOUNCE, g.identity.peer_id, tlv, now_ms());
                        writes_to_send.push((
                            announce.encode(Some(&g.identity.signing_priv), true),
                            None,
                        ));
                    }
                }
                MSG_ANNOUNCE => {
                    if let Some((nick, _noise_pub, signing_pub)) = decode_announcement_tlv(&pkt.payload) {
                        if verify_packet_signature(&signing_pub, &pkt) {
                            let is_new = !g.peers.contains_key(&pid_hex);
                            g.peers.insert(
                                pid_hex.clone(),
                                MeshPeer {
                                    peer_id_hex: pid_hex.clone(),
                                    nickname: nick.clone(),
                                    signing_pub,
                                    last_seen: Instant::now(),
                                },
                            );
                            events_to_emit.push(MeshEvent::Peer {
                                peer_id: pid_hex.clone(),
                                nick,
                            });
                            if is_new {
                                let tlv = encode_announcement_tlv(
                                    &g.nick,
                                    &g.identity.noise_pub_bytes,
                                    &g.identity.signing_pub_bytes,
                                );
                                let announce = BitchatPacket::new(
                                    MSG_ANNOUNCE,
                                    g.identity.peer_id,
                                    tlv,
                                    now_ms(),
                                );
                                writes_to_send.push((
                                    announce.encode(Some(&g.identity.signing_priv), true),
                                    None,
                                ));
                            }
                        }
                    }
                }
                MSG_LEAVE => {
                    g.peers.remove(&pid_hex);
                    events_to_emit.push(MeshEvent::Leave { peer_id: pid_hex });
                }
                MSG_MESSAGE => {
                    if let Some(peer) = g.peers.get(&pid_hex) {
                        if !verify_packet_signature(&peer.signing_pub, &pkt) {
                            return;
                        }
                    }
                    let text = String::from_utf8_lossy(&pkt.payload).trim().to_string();
                    let nick = g
                        .peers
                        .get(&pid_hex)
                        .map(|p| p.nickname.clone())
                        .unwrap_or_else(|| format!("mesh#{}", &pid_hex[..4.min(pid_hex.len())]));
                    if !text.is_empty() {
                        events_to_emit.push(MeshEvent::Message {
                            peer_id: pid_hex,
                            nick,
                            content: text,
                            timestamp: ts_sec,
                        });
                    }
                }
                MSG_FILE_TRANSFER => {
                    dlog!(
                        "FILE_TRANSFER de {pid_hex}: payload={} assinado={} peer_conhecido={} para_nos={target_is_us}",
                        pkt.payload.len(), pkt.signature.is_some(), g.peers.contains_key(&pid_hex)
                    );
                    if let Some(peer) = g.peers.get(&pid_hex) {
                        if !verify_packet_signature(&peer.signing_pub, &pkt) {
                            dlog!("FILE_TRANSFER: assinatura inválida");
                            events_to_emit.push(MeshEvent::Status(t!(
                                "⚠ Invalid signature on MSG_FILE_TRANSFER from {nick} ({size}B)",
                                nick = peer.nickname,
                                size = pkt.payload.len()
                            )));
                            // Continua tentativa de decodificação? Por segurança não, mas logamos claro!
                            drop(g);
                            for ev in events_to_emit {
                                self.emit(ev);
                            }
                            return;
                        }
                    }
                    if target_is_us {
                        if let Some((filename, mime, content)) = decode_file_packet(&pkt.payload) {
                            dlog!("FILE_TRANSFER decodificado: mime={mime} bytes={}", content.len());
                            media_to_write = Some((
                                pid_hex,
                                filename,
                                mime,
                                String::new(),
                                content,
                                pkt.recipient_id == Some(g.identity.peer_id),
                                ts_sec,
                            ));
                        } else {
                            dlog!("FILE_TRANSFER: TLV inválido head={}", crate::debuglog::head(&pkt.payload));
                            let hex_head = hex::encode(&pkt.payload[..16.min(pkt.payload.len())]);
                            events_to_emit.push(MeshEvent::Status(t!(
                                "⚠ Failed to decode FilePacket ({size}B, head={head})",
                                size = pkt.payload.len(),
                                head = hex_head
                            )));
                        }
                    }
                }
                MSG_NOISE_HANDSHAKE => {
                    if target_is_us {
                        let hs_exists = g.handshakes.get(&pid_hex);
                        let tie_keep_initiator = hs_exists.is_some_and(|hs| {
                            hs.initiator
                                && hs.step == 1
                                && pkt.payload.len() == 32
                                && g.identity.peer_id < pkt.sender_id
                        });
                        if !tie_keep_initiator {
                            let need_new = g
                                .handshakes
                                .get(&pid_hex)
                                .is_none_or(|hs| hs.finished || (hs.initiator && hs.step == 1 && pkt.payload.len() == 32));
                            if need_new {
                                let hs = NoiseXXHandshake::new(false, g.identity.noise_secret());
                                g.handshakes.insert(pid_hex.clone(), hs);
                            }
                            let our_peer_id = g.identity.peer_id;
                            if let Some(hs) = g.handshakes.get_mut(&pid_hex) {
                                if hs.read_message(&pkt.payload).is_ok() {
                                    if !hs.finished {
                                        if let Ok(resp) = hs.write_message(&[]) {
                                            let mut resp_pkt = BitchatPacket::new(
                                                MSG_NOISE_HANDSHAKE,
                                                our_peer_id,
                                                resp,
                                                now_ms(),
                                            );
                                            resp_pkt.recipient_id = Some(pkt.sender_id);
                                            writes_to_send.push((resp_pkt.encode(None, false), None));
                                        }
                                    }
                                    if hs.finished {
                                        if let (Some(sc), Some(rc)) =
                                            (hs.send_cipher.take(), hs.recv_cipher.take())
                                        {
                                            g.sessions.insert(pid_hex.clone(), (sc, rc));
                                            session_ready = Some(pid_hex.clone());
                                            events_to_emit.push(MeshEvent::Status(t!(
                                                "Noise XX session established with {peer_id}.",
                                                peer_id = pid_hex
                                            )));
                                            if let Some(queued) = g.pending_dms.remove(&pid_hex) {
                                                let our_peer_id = g.identity.peer_id;
                                                let signing_priv = g.identity.signing_priv.clone();
                                                if let Some((send_c, _)) = g.sessions.get_mut(&pid_hex) {
                                                    for msg in queued {
                                                        let ts = now_ms();
                                                        let msg_id = hex::encode(
                                                            &Sha256::digest(format!("{ts}{msg}").as_bytes())[..8],
                                                        );
                                                        let pt = encode_private_message_payload(&msg_id, &msg);
                                                        if let Ok(ct) = send_c.encrypt_with_ad(&[], &pt) {
                                                            let mut dm_pkt = BitchatPacket::new(
                                                                MSG_NOISE_ENCRYPTED,
                                                                our_peer_id,
                                                                ct,
                                                                ts,
                                                            );
                                                            dm_pkt.recipient_id = Some(pkt.sender_id);
                                                            writes_to_send.push((
                                                                dm_pkt.encode(Some(&signing_priv), false),
                                                                None,
                                                            ));
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                MSG_NOISE_ENCRYPTED => {
                    if !target_is_us {
                        dlog!("NOISE_ENCRYPTED de {pid_hex} para outro destinatário (ignorado)");
                    } else if !g.sessions.contains_key(&pid_hex) {
                        // O outro lado ainda usa um canal seguro que nós perdemos (ex.: o KChat
                        // reiniciou). Ninguém avisaria: renegociamos por iniciativa própria.
                        dlog!("NOISE_ENCRYPTED de {pid_hex}: sem sessão Noise ({}B) — renegociando", pkt.payload.len());
                        if let Some((wire, nick)) = self.start_rekey_locked(&mut g, &pid_hex, pkt.sender_id) {
                            writes_to_send.push((wire, None));
                            events_to_emit.push(MeshEvent::Status(t!(
                                "🔐 A private message from {nick} arrived that could not be opened (the secure channel had expired). \
                                 Channel renewed — ask for it to be resent.",
                                nick = nick
                            )));
                        }
                    }
                    let decrypted: Option<Result<Vec<u8>, ()>> = if target_is_us {
                        g.sessions
                            .get_mut(&pid_hex)
                            .map(|(_, recv_c)| recv_c.decrypt_with_ad(&[], &pkt.payload).map_err(|_| ()))
                    } else {
                        None
                    };
                    match decrypted {
                        Some(Err(())) => {
                            let fails = {
                                let c = g.decrypt_failures.entry(pid_hex.clone()).or_insert(0);
                                *c += 1;
                                *c
                            };
                            dlog!("NOISE_ENCRYPTED de {pid_hex}: falha ao decifrar ({}B), falhas seguidas={fails}", pkt.payload.len());
                            // Como o app oficial: 3 falhas seguidas = canal dessincronizado; renova.
                            if fails >= 3 {
                                g.sessions.remove(&pid_hex);
                                g.decrypt_failures.remove(&pid_hex);
                                if let Some((wire, nick)) = self.start_rekey_locked(&mut g, &pid_hex, pkt.sender_id) {
                                    writes_to_send.push((wire, None));
                                    events_to_emit.push(MeshEvent::Status(t!(
                                        "🔐 The secure channel with {nick} went out of sync and was renewed — recent messages from this person may need to be resent.",
                                        nick = nick
                                    )));
                                }
                            }
                        }
                        Some(Ok(pt)) => {
                            g.decrypt_failures.remove(&pid_hex);
                            dlog!("NOISE_ENCRYPTED decifrado: tipo=0x{:02x} {}B", pt.first().copied().unwrap_or(0), pt.len());
                            if pt.first().copied() == Some(NOISE_PAYLOAD_FILE_TRANSFER) {
                                if let Some((filename, mime, content)) = decode_file_packet(&pt) {
                                    media_to_write = Some((pid_hex, filename, mime, String::new(), content, true, ts_sec));
                                } else {
                                    dlog!("Arquivo privado com TLV inválido head={}", crate::debuglog::head(&pt));
                                }
                            } else if pt.first().copied() == Some(NOISE_PAYLOAD_PRIVATE_MSG) {
                                if let Some((_, content)) = decode_private_message_payload(&pt) {
                                    let nick = g
                                        .peers
                                        .get(&pid_hex)
                                        .map(|p| p.nickname.clone())
                                        .unwrap_or_else(|| format!("mesh#{}", &pid_hex[..4.min(pid_hex.len())]));
                                    events_to_emit.push(MeshEvent::Dm {
                                        peer_id: pid_hex,
                                        nick,
                                        content,
                                        timestamp: ts_sec,
                                    });
                                }
                            }
                        }
                        None => {}
                    }
                }
                _ => {}
            }
        }

        if let Some(pid) = session_ready {
            self.flush_pending_file_sends(&pid);
        }

        if let Some((pid_hex, filename, mime, _, content, is_dm, ts)) = media_to_write {
            self.handle_received_media(&pid_hex, &filename, &mime, content, is_dm, ts);
        }

        if !writes_to_send.is_empty() {
            let outbound = self
                .core
                .lock()
                .ok()
                .and_then(|g| g.outbound.clone());
            if let Some(out) = outbound {
                for (wire, excl) in writes_to_send {
                    out.write_to_all(wire, excl.as_deref());
                }
            }
        }

        for ev in events_to_emit {
            self.emit(ev);
        }
    }

    fn handle_fragment(&self, pkt: &BitchatPacket, source_id: Option<&str>) {
        if pkt.payload.len() < 13 {
            self.emit(MeshEvent::Status(t!("⚠ Short BLE fragment ({size}B)", size = pkt.payload.len())));
            return;
        }
        let frag_id: [u8; 8] = pkt.payload[..8].try_into().unwrap();
        let index = u16::from_be_bytes(pkt.payload[8..10].try_into().unwrap());
        let total = u16::from_be_bytes(pkt.payload[10..12].try_into().unwrap());
        let orig_type = pkt.payload[12];
        let chunk = pkt.payload[13..].to_vec();
        dlog!("FRAG id={} {}/{} orig=0x{orig_type:02x} chunk={}B", hex::encode(frag_id), index + 1, total, chunk.len());

        if total == 0 || total > MAX_FRAGMENTS || index >= total || chunk.len() > 1024 {
            self.emit(MeshEvent::Status(t!(
                "⚠ Invalid BLE fragment (idx={index}, total={total}, orig=0x{orig})",
                index = index,
                total = total,
                orig = format!("{orig_type:02x}")
            )));
            return;
        }

        let assembled: Option<Vec<u8>> = {
            let mut g = self.core.lock().unwrap();
            Self::expire_fragments_locked(&mut g);

            let is_new = g
                .fragment_buffers
                .get(&frag_id)
                .is_none_or(|b| b.total != total);
            if is_new {
                // Limita transmissões simultâneas (memória): descarta a mais antiga.
                while g.fragment_buffers.len() >= MAX_FRAGMENT_SETS {
                    let oldest = g.fragment_buffers.iter().min_by_key(|(_, b)| b.ts).map(|(k, _)| *k);
                    match oldest {
                        Some(k) => { g.fragment_buffers.remove(&k); }
                        None => break,
                    }
                }
                g.fragment_buffers.insert(
                    frag_id,
                    FragmentBuffer {
                        total,
                        parts: HashMap::new(),
                        ts: Instant::now(),
                    },
                );
            }
            if let Some(buf) = g.fragment_buffers.get_mut(&frag_id) {
                buf.parts.insert(index, chunk);
                buf.ts = Instant::now();
                let count = buf.parts.len();
                let step = (total as usize / 50).max(1);
                if total >= 10 && (count == 1 || count % step == 0 || count == total as usize) {
                    let _ = g.event_tx.send(MeshEvent::Transfer(TransferUpdate {
                        id: format!("rx-{}", hex::encode(frag_id)),
                        state: if count == total as usize { "received" } else { "receiving" }.to_string(),
                        sent: count,
                        total: total as usize,
                        filename: String::new(),
                        detail: String::new(),
                    }));
                }
                if count == total as usize {
                    let done = g.fragment_buffers.remove(&frag_id).unwrap();
                    let mut out = Vec::new();
                    for i in 0..total {
                        if let Some(part) = done.parts.get(&i) {
                            out.extend_from_slice(part);
                        }
                    }
                    Some(out)
                } else {
                    None
                }
            } else {
                None
            }
        };

        if let Some(raw) = assembled {
            dlog!("FRAG id={} completo: {}B remontados", hex::encode(frag_id), raw.len());
            if BitchatPacket::decode(&raw).is_none() {
                let hex_head = hex::encode(&raw[..20.min(raw.len())]);
                self.emit(MeshEvent::Status(t!(
                    "⚠ Invalid reassembled packet ({size}B, head={head})",
                    size = raw.len(),
                    head = hex_head
                )));
                return;
            }
            self.handle_raw_packet(&raw, source_id);
        }
    }

    fn handle_received_media(
        &self,
        pid_hex: &str,
        filename: &str,
        mime_type: &str,
        content: Vec<u8>,
        is_dm: bool,
        ts: i64,
    ) {
        let safe_raw = std::path::Path::new(filename)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("arquivo.bin")
            .replace(['/', '\\'], "_");
        let safe_name = if safe_raw.is_empty() {
            "arquivo.bin".to_string()
        } else if safe_raw.len() > 96 {
            safe_raw[safe_raw.len() - 96..].to_string()
        } else {
            safe_raw
        };

        dlog!("MÍDIA recebida de {pid_hex}: nome={safe_name} mime={mime_type} {}B dm={is_dm}", content.len());
        let (mode, nick) = {
            let mut g = self.core.lock().unwrap();
            let nick = g
                .peers
                .get(pid_hex)
                .map(|p| p.nickname.clone())
                .unwrap_or_else(|| format!("mesh#{}", &pid_hex[..4.min(pid_hex.len())]));
            match g.media_mode {
                MediaMode::Off => {
                    let _ = g.event_tx.send(MeshEvent::Status(t!(
                        "🚫 File '{name}' from {nick} rejected (reception OFF).",
                        name = safe_name,
                        nick = nick
                    )));
                    return;
                }
                MediaMode::Ask => {
                    g.pending_file_seq += 1;
                    let req_id = g.pending_file_seq.to_string();
                    let pf = PendingFile {
                        id: req_id.clone(),
                        peer_id: pid_hex.to_string(),
                        nick: nick.clone(),
                        filename: safe_name,
                        mime_type: mime_type.to_string(),
                        size_bytes: content.len(),
                        content,
                        is_dm,
                        timestamp: ts,
                    };
                    g.pending_files.insert(req_id.clone(), pf.clone());
                    g.pending_file_order.push_back(req_id);
                    while g.pending_file_order.len() > 20 {
                        if let Some(old) = g.pending_file_order.pop_front() {
                            g.pending_files.remove(&old);
                        }
                    }
                    let _ = g.event_tx.send(MeshEvent::FileRequest(pf));
                    return;
                }
                MediaMode::Auto => (MediaMode::Auto, nick),
            }
        };

        if mode == MediaMode::Auto {
            let _ = self.write_media_to_disk(pid_hex, &nick, &safe_name, mime_type, &content, is_dm, ts);
        }
    }
}
