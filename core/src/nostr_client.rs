//! Cliente Nostr + BLE Mesh assíncrono compatível com BitChat.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::stream::FuturesUnordered;
use futures_util::{SinkExt, StreamExt};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, mpsc};
use tokio::task::JoinHandle;
use tokio_tungstenite::{client_async_tls_with_config, Connector};
use tokio_tungstenite::tungstenite::Message as WsMessage;

use crate::ble::{BleMeshHandle, MeshEvent};
use crate::crypto_nostr::{
    build_signed_event, unix_timestamp, verify_event, NostrEvent, NostrIdentity,
};
use crate::geohash::{
    allows_presence_broadcast, encode as geohash_encode, load_georelays, normalize_geohash,
    parse_relay_url, select_relays_for_geohash, GeoRelay, DEFAULT_LAT, DEFAULT_LON,
};
use crate::nostr_dm::{create_private_envelope, decode_npub, encode_npub, open_private_envelope};
use crate::packet::MeshIdentity;

pub const KIND_EPHEMERAL_CHAT: u32 = 20000;
pub const KIND_GEOHASH_PRESENCE: u32 = 20001;
pub const PRESENCE_TTL_SECS: u64 = 300;
const MAX_SEEN_IDS: usize = 4096;

#[derive(Debug, Clone)]
pub struct ChatMessage {
    pub event_id: String,
    pub geohash: String,
    pub pubkey: String,
    pub nick: String,
    pub content: String,
    pub timestamp: i64,
    pub teleported: bool,
    pub is_self: bool,
    /// Número de sequência global, atribuído em push_message (usado pelo IPC
    /// para enviar só mensagens novas, mesmo após limpeza/rotação da sala).
    pub seq: u64,
    /// Arquivo anexado (foto, áudio, documento) enviado/recebido por Bluetooth.
    pub attachment: Option<Attachment>,
}

#[derive(Debug, Clone, Default)]
pub struct Attachment {
    pub path: String,
    pub filename: String,
    pub mime: String,
    pub size: usize,
    /// Id da transferência (envio) para acompanhar o progresso.
    pub transfer_id: String,
}

static NEXT_MSG_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

#[derive(Debug, Clone)]
pub struct Participant {
    pub pubkey: String,
    pub nick: Option<String>,
    pub last_seen: Instant,
    pub teleported: bool,
}

#[derive(Debug, Clone)]
pub struct RelayState {
    pub url: String,
    pub connected: bool,
    pub last_error: String,
    pub events_rx: u64,
    pub events_tx: u64,
}

#[derive(Debug, Clone)]
pub struct ChannelRoom {
    pub geohash: String,
    pub teleported: bool,
    pub is_dm: bool,
    pub dm_transport: String, // "nostr" | "ble"
    pub dm_target: String,
    pub dm_label: String,
    pub dm_source_geohash: Option<String>,
    pub messages: Vec<ChatMessage>,
    pub participants: HashMap<String, Participant>,
    pub unread: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DmTarget {
    Nostr {
        pubkey_hex: String,
        label: String,
        source_geohash: Option<String>,
    },
    Ble {
        peer_id_hex: String,
        nickname: String,
    },
}

fn format_nostr_label(pubkey_hex: &str, nick: Option<&str>) -> String {
    if let Some(n) = nick.map(str::trim).filter(|n| !n.is_empty()) {
        format!("{n}#{}", &pubkey_hex[..6.min(pubkey_hex.len())])
    } else {
        format!("nostr:{}", &pubkey_hex[..8.min(pubkey_hex.len())])
    }
}

impl ChannelRoom {
    pub fn new(geohash: String, teleported: bool) -> Self {
        Self {
            geohash,
            teleported,
            is_dm: false,
            dm_transport: String::new(),
            dm_target: String::new(),
            dm_label: String::new(),
            dm_source_geohash: None,
            messages: Vec::new(),
            participants: HashMap::new(),
            unread: 0,
        }
    }

    pub fn prune_participants(&mut self) {
        self.participants
            .retain(|_, p| p.last_seen.elapsed().as_secs() <= PRESENCE_TTL_SECS);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    pub nick: String,
    #[serde(default = "default_pow")]
    pub pow_bits: u32,
    #[serde(default = "default_net")]
    pub default_net: String,
    #[serde(default = "default_tor_mode")]
    pub tor_mode: String, // "auto" | "strict" | "off"
    #[serde(default)]
    pub favorites: Vec<String>,
    #[serde(default)]
    pub blocked: Vec<String>,
    /// Relays adicionados pela pessoa: usados em qualquer região.
    #[serde(default)]
    pub custom_relays: Vec<String>,
}

const MAX_CUSTOM_RELAYS: usize = 20;
/// Relays próximos da região, além dos fixos.
const NEAREST_RELAYS: usize = 15;

fn default_pow() -> u32 {
    8
}
fn default_net() -> String {
    "6g".to_string()
}
fn default_tor_mode() -> String {
    "auto".to_string()
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            nick: format!("anon{:03}", std::process::id() % 1000),
            pow_bits: 8,
            default_net: "6g".to_string(),
            tor_mode: "auto".to_string(),
            favorites: Vec::new(),
            blocked: Vec::new(),
            custom_relays: Vec::new(),
        }
    }
}

pub struct StateStore {
    pub base_dir: PathBuf,
    seed_path: PathBuf,
    config_path: PathBuf,
}

/// Pasta de dados do KChat (~/.local/share/kchat).
pub fn default_data_dir() -> PathBuf {
    let base = dirs::data_local_dir()
        .or_else(|| dirs::home_dir().map(|h| h.join(".local").join("share")))
        .unwrap_or_else(|| PathBuf::from("."));
    let dir = base.join("kchat");
    migrate_legacy_dir(&base.join("kbitchat"), &dir);
    dir
}

/// O kbitchat virou KChat: na primeira execução, copia identidade e configuração
/// (seed.hex, config.json…) para a pasta nova. A pasta antiga fica intacta.
fn migrate_legacy_dir(old: &std::path::Path, new: &std::path::Path) {
    if new.exists() || !old.is_dir() {
        return;
    }
    let tmp = new.with_extension("migrating");
    let _ = std::fs::remove_dir_all(&tmp);
    if copy_dir(old, &tmp).is_ok() {
        let _ = std::fs::rename(&tmp, new);
    } else {
        let _ = std::fs::remove_dir_all(&tmp);
    }
}

fn copy_dir(src: &std::path::Path, dst: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let target = dst.join(entry.file_name());
        let ft = entry.file_type()?;
        if ft.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else if ft.is_file() {
            std::fs::copy(entry.path(), &target)?; // preserva permissões (seed.hex 0600)
        }
    }
    Ok(())
}

impl StateStore {
    pub fn new(base_dir: Option<PathBuf>) -> Self {
        let dir = base_dir.unwrap_or_else(default_data_dir);
        let _ = std::fs::create_dir_all(&dir);
        let seed_path = dir.join("seed.hex");
        let config_path = dir.join("config.json");
        Self {
            base_dir: dir,
            seed_path,
            config_path,
        }
    }

    pub fn load_or_create_seed(&self) -> [u8; 32] {
        if let Ok(raw) = std::fs::read_to_string(&self.seed_path) {
            if let Ok(bytes) = hex::decode(raw.trim()) {
                if bytes.len() == 32 {
                    let mut out = [0u8; 32];
                    out.copy_from_slice(&bytes);
                    return out;
                }
            }
        }
        let mut seed = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut seed);
        let _ = std::fs::write(&self.seed_path, format!("{}\n", hex::encode(seed)));
        seed
    }

    pub fn load_config(&self) -> AppConfig {
        if let Ok(raw) = std::fs::read_to_string(&self.config_path) {
            if let Ok(cfg) = serde_json::from_str::<AppConfig>(&raw) {
                return cfg;
            }
        }
        AppConfig::default()
    }

    pub fn save_config(&self, cfg: &AppConfig) {
        if let Ok(raw) = serde_json::to_string_pretty(cfg) {
            let _ = std::fs::write(&self.config_path, raw);
        }
    }

    pub fn wipe(&self) {
        let _ = std::fs::remove_dir_all(&self.base_dir);
    }
}

#[derive(Debug, Clone)]
pub enum UiNotification {
    Redraw,
    SystemNote(String),
    IncomingDmAlert(String),
    FileSaved(String),
    Transfer(crate::ble::TransferUpdate),
}

pub fn human_size(n: usize) -> String {
    if n < 1024 {
        format!("{n} B")
    } else if n < 1024 * 1024 {
        format!("{:.1} KB", n as f64 / 1024.0)
    } else {
        format!("{:.2} MB", n as f64 / 1048576.0)
    }
}

/// Tipo MIME pela extensão (o app BitChat usa image/jpeg e audio/mp4 para voz).
pub fn guess_mime(filename: &str) -> &'static str {
    let ext = filename.rsplit('.').next().unwrap_or("").to_lowercase();
    match ext.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "heic" => "image/heic",
        "m4a" | "mp4a" => "audio/mp4",
        "aac" => "audio/aac",
        "mp3" => "audio/mpeg",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "wav" => "audio/wav",
        "pdf" => "application/pdf",
        "txt" | "log" | "md" => "text/plain",
        "csv" => "text/csv",
        "json" => "application/json",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "xls" => "application/vnd.ms-excel",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "doc" => "application/msword",
        "odt" => "application/vnd.oasis.opendocument.text",
        "ods" => "application/vnd.oasis.opendocument.spreadsheet",
        "zip" => "application/zip",
        _ => "application/octet-stream",
    }
}

pub fn is_dm_channel(ch: &str) -> bool {
    ch.starts_with("dm:") || ch.starts_with("ble:")
}

pub struct ClientInner {
    pub store: StateStore,
    pub seed: [u8; 32],
    pub config: AppConfig,
    pub georelays: Vec<GeoRelay>,
    pub active_geohash: String,
    pub fallback_geohash: String,
    pub rooms: HashMap<String, ChannelRoom>,
    pub room_order: Vec<String>,
    pub identities: HashMap<String, NostrIdentity>,
    pub dm_identity: NostrIdentity,
    pub relays: HashMap<String, RelayState>,
    pub seen_ids: VecDeque<String>,
    pub seen_set: HashSet<String>,
    pub mesh: BleMeshHandle,
    pub ui_tx: mpsc::UnboundedSender<UiNotification>,
    pub tor_proxy: Option<(String, u16)>,
    relay_txs: HashMap<String, mpsc::UnboundedSender<String>>,
    relay_tasks: HashMap<String, JoinHandle<()>>,
    sub_tx: broadcast::Sender<()>,
}

impl ClientInner {
    /// Região em uso: a do canal aberto ou, no #mesh e em conversas privadas, a padrão.
    pub fn region_geohash(&self) -> String {
        if self.active_geohash == "mesh" || is_dm_channel(&self.active_geohash) {
            self.fallback_geohash.clone()
        } else {
            self.active_geohash.clone()
        }
    }

    /// Relays escolhidos pelo KChat para a região em uso (sem os da pessoa).
    fn automatic_relays(&self) -> Vec<String> {
        select_relays_for_geohash(&self.region_geohash(), &self.georelays, NEAREST_RELAYS)
    }

    fn drop_relays(&mut self) {
        for (_, t) in self.relay_tasks.drain() {
            t.abort();
        }
        self.relay_txs.clear();
        self.relays.clear();
    }
}

#[derive(Clone)]
pub struct BitChatClient {
    pub inner: Arc<Mutex<ClientInner>>,
    #[cfg(target_os = "linux")]
    ble_runner: Arc<Mutex<Option<crate::ble::linux::LinuxBleRunner>>>,
    #[cfg(target_os = "windows")]
    ble_runner: Arc<Mutex<Option<crate::ble::windows::WindowsBleRunner>>>,
}

impl BitChatClient {
    pub fn new(
        initial_geohash: Option<String>,
        ui_tx: mpsc::UnboundedSender<UiNotification>,
    ) -> (Self, mpsc::UnboundedReceiver<MeshEvent>) {
        Self::with_store(StateStore::new(None), initial_geohash, ui_tx)
    }

    fn with_store(
        store: StateStore,
        initial_geohash: Option<String>,
        ui_tx: mpsc::UnboundedSender<UiNotification>,
    ) -> (Self, mpsc::UnboundedReceiver<MeshEvent>) {
        let seed = store.load_or_create_seed();
        let config = store.load_config();
        let georelays = load_georelays();

        let mesh_ident = MeshIdentity::from_seed(&seed);
        let (mesh_tx, mesh_rx) = mpsc::unbounded_channel();
        let mesh = BleMeshHandle::new(mesh_ident, config.nick.clone(), mesh_tx);
        let dm_identity = NostrIdentity::from_seed(&seed, "_dm").expect("dm_identity");

        let raw_default = if config.default_net.trim().is_empty() {
            "6g".to_string()
        } else {
            normalize_geohash(&config.default_net)
        };
        let fallback = if crate::geohash::is_valid_geohash(&raw_default) {
            raw_default
        } else {
            geohash_encode(DEFAULT_LAT, DEFAULT_LON, 2)
        };

        let start_gh = match initial_geohash {
            Some(g) if !g.trim().is_empty() => normalize_geohash(&g),
            _ => "mesh".to_string(),
        };

        let mut rooms = HashMap::new();
        rooms.insert("mesh".to_string(), ChannelRoom::new("mesh".to_string(), false));
        let mut room_order = vec!["mesh".to_string()];
        if start_gh != "mesh" {
            rooms.insert(start_gh.clone(), ChannelRoom::new(start_gh.clone(), false));
            room_order.push(start_gh.clone());
        }

        let (sub_tx, _) = broadcast::channel(16);

        let inner = Arc::new(Mutex::new(ClientInner {
            store,
            seed,
            config,
            georelays,
            active_geohash: start_gh,
            fallback_geohash: fallback,
            rooms,
            room_order,
            identities: HashMap::new(),
            dm_identity,
            relays: HashMap::new(),
            seen_ids: VecDeque::new(),
            seen_set: HashSet::new(),
            mesh,
            ui_tx,
            tor_proxy: None,
            relay_txs: HashMap::new(),
            relay_tasks: HashMap::new(),
            sub_tx,
        }));

        let client = Self {
            inner,
            #[cfg(target_os = "linux")]
            ble_runner: Arc::new(Mutex::new(None)),
            #[cfg(target_os = "windows")]
            ble_runner: Arc::new(Mutex::new(None)),
        };

        client.ensure_identity(&client.active_geohash());
        (client, mesh_rx)
    }

    pub fn active_geohash(&self) -> String {
        self.inner.lock().unwrap().active_geohash.clone()
    }

    pub fn region_geohash(&self) -> String {
        self.inner.lock().unwrap().region_geohash()
    }

    pub fn nick(&self) -> String {
        self.inner.lock().unwrap().config.nick.clone()
    }

    pub fn mesh(&self) -> BleMeshHandle {
        self.inner.lock().unwrap().mesh.clone()
    }

    pub fn dm_npub(&self) -> String {
        let g = self.inner.lock().unwrap();
        encode_npub(&g.dm_identity.pubkey_hex).unwrap_or_default()
    }

    pub fn ensure_identity(&self, geohash: &str) -> NostrIdentity {
        let mut g = self.inner.lock().unwrap();
        if let Some(id) = g.identities.get(geohash) {
            return id.clone();
        }
        let id = NostrIdentity::from_seed(&g.seed, geohash).expect("derive identity");
        g.identities.insert(geohash.to_string(), id.clone());
        id
    }

    pub fn start(&self, mut mesh_rx: mpsc::UnboundedReceiver<MeshEvent>) {
        // Inicia BLE Mesh backend específico do SO
        let mesh = self.mesh();
        #[cfg(target_os = "linux")]
        {
            let runner = crate::ble::linux::LinuxBleRunner::start(mesh);
            *self.ble_runner.lock().unwrap() = Some(runner);
        }
        #[cfg(target_os = "windows")]
        {
            let runner = crate::ble::windows::WindowsBleRunner::start(mesh);
            *self.ble_runner.lock().unwrap() = Some(runner);
        }

        // Detecta Tor local e conecta aos GeoRelays Nostr
        let client_tor = self.clone();
        tokio::spawn(async move {
            let mode = client_tor.inner.lock().unwrap().config.tor_mode.clone();
            if mode != "off" {
                let detected = crate::socks5::detect_tor_socks().await;
                {
                    let mut g = client_tor.inner.lock().unwrap();
                    g.tor_proxy = detected.clone();
                }
                if let Some((h, p)) = detected {
                    let _ = client_tor.inner.lock().unwrap().ui_tx.send(UiNotification::SystemNote(
                        t!("✓ Tor SOCKS5 active ({host}:{port}) — relays routed through Tor.", host = h, port = p),
                    ));
                } else if mode == "strict" {
                    let _ = client_tor.inner.lock().unwrap().ui_tx.send(UiNotification::SystemNote(
                        t!("⚠ Strict Tor (Tor:WAIT): waiting for the Tor daemon on 127.0.0.1:9050/9150.").to_string(),
                    ));
                }
            }
            client_tor.refresh_relays();
        });

        // Consome eventos BLE Mesh
        let client_mesh = self.clone();
        tokio::spawn(async move {
            while let Some(ev) = mesh_rx.recv().await {
                client_mesh.handle_mesh_event(ev);
            }
        });

        // Loop periódico de presença
        let client_pres = self.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(60));
            loop {
                tick.tick().await;
                let active = client_pres.active_geohash();
                if active != "mesh" && !is_dm_channel(&active) {
                    client_pres.publish_presence(&active);
                }
            }
        });
    }

    pub fn stop(&self) {
        #[cfg(target_os = "linux")]
        if let Some(mut r) = self.ble_runner.lock().unwrap().take() {
            r.stop();
        }
        #[cfg(target_os = "windows")]
        if let Some(mut r) = self.ble_runner.lock().unwrap().take() {
            r.stop();
        }
        let mut g = self.inner.lock().unwrap();
        g.drop_relays();
    }

    pub fn refresh_relays(&self) {
        let mut g = self.inner.lock().unwrap();
        g.drop_relays();
        let mut urls = g.automatic_relays();
        urls.extend(g.config.custom_relays.iter().filter_map(|u| parse_relay_url(u).ok()));
        for url in urls {
            self.connect_relay(&mut g, url);
        }
    }

    /// Começa a usar um relay (sem efeito se já estiver em uso).
    fn connect_relay(&self, g: &mut ClientInner, url: String) {
        if g.relays.contains_key(&url) {
            return;
        }
        g.relays.insert(
            url.clone(),
            RelayState {
                url: url.clone(),
                connected: false,
                last_error: String::new(),
                events_rx: 0,
                events_tx: 0,
            },
        );
        let (tx, rx) = mpsc::unbounded_channel::<String>();
        g.relay_txs.insert(url.clone(), tx);
        let worker = relay_worker(self.clone(), url.clone(), rx, g.sub_tx.subscribe(), g.ui_tx.clone());
        g.relay_tasks.insert(url, tokio::spawn(worker));
    }

    /// Guarda um relay da pessoa e conecta nele já, sem mexer nos outros.
    pub fn add_relay(&self, raw: &str) -> Result<String, String> {
        let url = parse_relay_url(raw)?;
        let mut g = self.inner.lock().unwrap();
        if g.config.custom_relays.contains(&url) {
            return Err(t!("The relay {url} is already in your list.", url = url));
        }
        if g.config.custom_relays.len() >= MAX_CUSTOM_RELAYS {
            return Err(t!("Limit of {max} relays: remove one first.", max = MAX_CUSTOM_RELAYS));
        }
        g.config.custom_relays.push(url.clone());
        g.store.save_config(&g.config);
        self.connect_relay(&mut g, url.clone());
        Ok(url)
    }

    pub fn remove_relay(&self, raw: &str) -> Result<String, String> {
        // Um endereço inválido (arquivo editado à mão) também precisa poder sair.
        let url = parse_relay_url(raw).unwrap_or_else(|_| raw.trim().to_string());
        let mut g = self.inner.lock().unwrap();
        let before = g.config.custom_relays.len();
        g.config.custom_relays.retain(|u| *u != url && u != raw.trim());
        if g.config.custom_relays.len() == before {
            return Err(t!("The relay {url} is not in your list.", url = url));
        }
        g.store.save_config(&g.config);
        // Se a região atual também usa este relay, ele continua conectado.
        if !g.automatic_relays().contains(&url) {
            if let Some(t) = g.relay_tasks.remove(&url) {
                t.abort();
            }
            g.relay_txs.remove(&url);
            g.relays.remove(&url);
        }
        Ok(url)
    }

    /// `/relay`, `/relay add <endereço>` e `/relay remove <endereço>`.
    pub fn relay_command(&self, args: &str) -> (bool, String) {
        let (action, url) = args.trim().split_once(char::is_whitespace).unwrap_or((args.trim(), ""));
        let done = match action.to_lowercase().as_str() {
            "" | "list" | "lista" => {
                let g = self.inner.lock().unwrap();
                let list: Vec<String> = g
                    .config
                    .custom_relays
                    .iter()
                    .map(|u| {
                        let up = g.relays.get(u).is_some_and(|r| r.connected);
                        if up {
                            t!("{url} (connected)", url = u)
                        } else {
                            t!("{url} (not connected)", url = u)
                        }
                    })
                    .collect();
                return if list.is_empty() {
                    (true, t!("You have not added any relays. Use /relay add <address>.").into())
                } else {
                    (true, t!("Your relays: {list}", list = list.join(", ")))
                };
            }
            "add" | "adicionar" => self.add_relay(url).map(|u| t!("Relay added: {url}", url = u)),
            "remove" | "rm" | "del" | "remover" => self.remove_relay(url).map(|u| t!("Relay removed: {url}", url = u)),
            _ => Err(t!("Usage: /relay add <address> | /relay remove <address> | /relay").to_string()),
        };
        match done {
            Ok(text) => (true, text),
            Err(text) => (false, text),
        }
    }

    pub fn join_channel(&self, raw_gh: &str, teleported: bool) -> String {
        let gh = normalize_geohash(raw_gh);
        let notify_sub = {
            let mut g = self.inner.lock().unwrap();
            if !g.rooms.contains_key(&gh) {
                g.rooms.insert(gh.clone(), ChannelRoom::new(gh.clone(), teleported));
                g.room_order.push(gh.clone());
            } else if let Some(r) = g.rooms.get_mut(&gh) {
                r.teleported = teleported;
                r.unread = 0;
            }
            g.active_geohash = gh.clone();
            if gh != "mesh" && !is_dm_channel(&gh) {
                g.fallback_geohash = gh.clone();
            }
            g.sub_tx.clone()
        };
        if gh != "mesh" && !is_dm_channel(&gh) {
            self.ensure_identity(&gh);
            let _ = notify_sub.send(());
            self.publish_presence(&gh);
        }
        let _ = self.inner.lock().unwrap().ui_tx.send(UiNotification::Redraw);
        gh
    }

    pub fn open_dm(&self, transport: &str, target: &str, label: &str) -> String {
        self.open_dm_with_source(transport, target, label, None)
    }

    pub fn open_dm_with_source(
        &self,
        transport: &str,
        target: &str,
        label: &str,
        source_geohash: Option<String>,
    ) -> String {
        let prefix = if transport == "ble" { "ble" } else { "dm" };
        let key = format!("{prefix}:{target}");
        let mut g = self.inner.lock().unwrap();
        if !g.rooms.contains_key(&key) {
            let mut room = ChannelRoom::new(key.clone(), false);
            room.is_dm = true;
            room.dm_transport = transport.to_string();
            room.dm_target = target.to_string();
            room.dm_label = label.to_string();
            room.dm_source_geohash = source_geohash;
            g.rooms.insert(key.clone(), room);
            g.room_order.push(key.clone());
        } else if let Some(r) = g.rooms.get_mut(&key) {
            r.unread = 0;
            if !label.is_empty() {
                r.dm_label = label.to_string();
            }
            if source_geohash.is_some() {
                r.dm_source_geohash = source_geohash;
            }
        }
        g.active_geohash = key.clone();
        let _ = g.ui_tx.send(UiNotification::Redraw);
        key
    }

    pub fn close_room(&self, room_key: &str) -> bool {
        if !is_dm_channel(room_key) {
            return false;
        }
        let mut g = self.inner.lock().unwrap();
        g.rooms.remove(room_key);
        g.room_order.retain(|r| r != room_key);
        if g.active_geohash == room_key {
            g.active_geohash = g
                .room_order
                .first()
                .cloned()
                .unwrap_or_else(|| "mesh".to_string());
        }
        let _ = g.ui_tx.send(UiNotification::Redraw);
        true
    }

    pub fn cycle_room(&self, delta: isize) -> String {
        let mut g = self.inner.lock().unwrap();
        if g.room_order.is_empty() {
            return g.active_geohash.clone();
        }
        let cur = g
            .room_order
            .iter()
            .position(|r| r == &g.active_geohash)
            .unwrap_or(0) as isize;
        let len = g.room_order.len() as isize;
        let next = (cur + delta).rem_euclid(len) as usize;
        let target = g.room_order[next].clone();
        g.active_geohash = target.clone();
        if let Some(r) = g.rooms.get_mut(&target) {
            r.unread = 0;
        }
        let _ = g.ui_tx.send(UiNotification::Redraw);
        target
    }

    pub fn set_nick(&self, new_nick: &str) {
        let clean = new_nick.trim().chars().take(24).collect::<String>();
        if clean.is_empty() {
            return;
        }
        let mesh = {
            let mut g = self.inner.lock().unwrap();
            g.config.nick = clean.clone();
            g.store.save_config(&g.config);
            g.mesh.clone()
        };
        mesh.set_nick(clean);
    }

    pub fn set_pow(&self, bits: u32) {
        let mut g = self.inner.lock().unwrap();
        g.config.pow_bits = bits.min(24);
        g.store.save_config(&g.config);
    }

    pub async fn set_tor_mode(&self, mode: &str) -> String {
        let norm = match mode.trim().to_lowercase().as_str() {
            "on" | "strict" => "strict".to_string(),
            "off" => "off".to_string(),
            _ => "auto".to_string(),
        };
        let detected = if norm != "off" {
            crate::socks5::detect_tor_socks().await
        } else {
            None
        };
        {
            let mut g = self.inner.lock().unwrap();
            g.config.tor_mode = norm.clone();
            g.tor_proxy = detected.clone();
            g.store.save_config(&g.config);
        }
        self.refresh_relays();
        match (norm.as_str(), detected) {
            ("off", _) => t!("Tor disabled (direct TLS connection).").to_string(),
            ("strict", Some((h, p))) => t!("STRICT Tor active via {host}:{port}.", host = h, port = p),
            ("strict", None) => t!("STRICT Tor: waiting for Tor on 127.0.0.1:9050/9150 (no IP leak).").to_string(),
            (_, Some((h, p))) => t!("AUTO Tor: connected via {host}:{port}.", host = h, port = p),
            (_, None) => t!("AUTO Tor: Tor not detected locally (using direct TLS).").to_string(),
        }
    }

    pub fn set_default_net(&self, gh: &str) -> Result<String, String> {
        let norm = normalize_geohash(gh);
        if !crate::geohash::is_valid_geohash(&norm) {
            return Err(t!("Invalid geohash: '{geohash}'", geohash = gh));
        }
        let mut g = self.inner.lock().unwrap();
        g.config.default_net = norm.clone();
        g.fallback_geohash = norm.clone();
        g.store.save_config(&g.config);
        Ok(norm)
    }

    pub fn add_fav(&self, npub_or_hex: &str) -> Result<String, String> {
        let hex_pk = decode_npub(npub_or_hex).ok_or_else(|| t!("invalid npub/pubkey").to_string())?;
        let mut g = self.inner.lock().unwrap();
        if !g.config.favorites.contains(&hex_pk) {
            g.config.favorites.push(hex_pk.clone());
            g.store.save_config(&g.config);
        }
        Ok(encode_npub(&hex_pk).unwrap_or(hex_pk))
    }

    pub fn block_pk(&self, pk: &str) {
        let hex_pk = decode_npub(pk).unwrap_or_else(|| pk.trim().to_lowercase());
        let mut g = self.inner.lock().unwrap();
        if !g.config.blocked.contains(&hex_pk) {
            g.config.blocked.push(hex_pk);
            g.store.save_config(&g.config);
        }
    }

    pub fn unblock_pk(&self, pk: &str) -> bool {
        let hex_pk = decode_npub(pk).unwrap_or_else(|| pk.trim().to_lowercase());
        let mut g = self.inner.lock().unwrap();
        let before = g.config.blocked.len();
        g.config.blocked.retain(|b| b != &hex_pk);
        if g.config.blocked.len() != before {
            g.store.save_config(&g.config);
            true
        } else {
            false
        }
    }

    pub fn send_message(&self, text: &str) -> (bool, String) {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return (false, String::new());
        }

        let (active, room_info) = {
            let g = self.inner.lock().unwrap();
            let room = g.rooms.get(&g.active_geohash).cloned();
            (g.active_geohash.clone(), room)
        };

        // 1. Canal #mesh BLE
        if active == "mesh" {
            let mesh = self.mesh();
            let sent = mesh.send_public_message(trimmed);
            if sent == 0 {
                return (false, t!("No BLE peer connected in #mesh yet.").to_string());
            }
            let ts = unix_timestamp();
            let nick = self.nick();
            let pid = mesh.identity().peer_id_hex();
            self.push_message(
                "mesh",
                ChatMessage {
                    event_id: format!("ble-tx-{ts}-{}", rand::random::<u32>()),
                    geohash: "mesh".to_string(),
                    pubkey: pid,
                    nick,
                    content: trimmed.to_string(),
                    timestamp: ts,
                    teleported: false,
                    is_self: true,
                    seq: 0,
                    attachment: None,
                },
            );
            return (true, String::new());
        }

        // 2. DM BLE Noise XX
        if let Some(ref room) = room_info {
            if room.is_dm && room.dm_transport == "ble" {
                let mesh = self.mesh();
                let (ok, note) = mesh.send_private_message(&room.dm_target, trimmed);
                if ok {
                    let ts = unix_timestamp();
                    let nick = self.nick();
                    let pid = mesh.identity().peer_id_hex();
                    self.push_message(
                        &active,
                        ChatMessage {
                            event_id: format!("bledm-tx-{ts}-{}", rand::random::<u32>()),
                            geohash: active.clone(),
                            pubkey: pid,
                            nick,
                            content: trimmed.to_string(),
                            timestamp: ts,
                            teleported: false,
                            is_self: true,
                            seq: 0,
                            attachment: None,
                        },
                    );
                }
                return (ok, note);
            }

            // 3. DM Nostr v2 (kind 1059)
            if room.is_dm && room.dm_transport == "nostr" {
                return self.send_nostr_dm_to_room(
                    &active,
                    &room.dm_target,
                    room.dm_source_geohash.as_deref(),
                    trimmed,
                );
            }
        }

        // 4. Canal Geohash Nostr (kind 20000)
        let id = self.ensure_identity(&active);
        let (nick, pow_bits, teleported) = {
            let g = self.inner.lock().unwrap();
            let tp = g.rooms.get(&active).is_some_and(|r| r.teleported);
            (g.config.nick.clone(), g.config.pow_bits, tp)
        };
        let mut tags = vec![
            vec!["g".to_string(), active.clone()],
            vec!["n".to_string(), nick.clone()],
        ];
        if teleported {
            tags.push(vec!["t".to_string(), "teleport".to_string()]);
        }
        let Ok(ev) = build_signed_event(&id, KIND_EPHEMERAL_CHAT, tags, trimmed, None, pow_bits, 1.5) else {
            return (false, t!("Error signing the Nostr event.").to_string());
        };
        let sent = self.broadcast_event(&ev);
        if sent == 0 {
            return (false, t!("No Nostr relay connected to publish to.").to_string());
        }
        self.mark_seen(&ev.id);
        self.push_message(
            &active.clone(),
            ChatMessage {
                event_id: ev.id,
                geohash: active,
                pubkey: id.pubkey_hex,
                nick,
                content: trimmed.to_string(),
                timestamp: ev.created_at,
                teleported,
                is_self: true,
                seq: 0,
                attachment: None,
            },
        );
        (true, String::new())
    }

    fn send_nostr_dm_to_room(
        &self,
        room_key: &str,
        target_pk: &str,
        source_geohash: Option<&str>,
        text: &str,
    ) -> (bool, String) {
        let sender_id = match source_geohash {
            Some(gh) => self.ensure_identity(gh),
            None => self.inner.lock().unwrap().dm_identity.clone(),
        };
        let Ok(wrap) = create_private_envelope(text, target_pk, &sender_id) else {
            return (false, t!("Error creating the private Nostr envelope.").to_string());
        };
        let wrap_id = wrap.id.clone();
        self.mark_seen(&wrap_id);
        let sent = self.broadcast_event(&wrap);
        if sent == 0 {
            return (false, t!("No Nostr relay connected to send the DM.").to_string());
        }
        let nick = self.nick();
        self.push_message(
            room_key,
            ChatMessage {
                event_id: wrap_id,
                geohash: room_key.to_string(),
                pubkey: sender_id.pubkey_hex,
                nick,
                content: text.to_string(),
                timestamp: unix_timestamp(),
                teleported: false,
                is_self: true,
                seq: 0,
                attachment: None,
            },
        );
        (true, String::new())
    }

    fn lookup_nick_in_inner(g: &ClientInner, pubkey_hex: &str) -> Option<String> {
        let mut ordered_keys: Vec<String> = Vec::new();
        if g.active_geohash != "mesh" && !is_dm_channel(&g.active_geohash) {
            ordered_keys.push(g.active_geohash.clone());
        }
        for k in g.rooms.keys() {
            if k != "mesh" && !is_dm_channel(k) && !ordered_keys.contains(k) {
                ordered_keys.push(k.clone());
            }
        }
        for rk in ordered_keys {
            if let Some(room) = g.rooms.get(&rk) {
                if let Some(p) = room.participants.get(pubkey_hex) {
                    if let Some(ref n) = p.nick {
                        if !n.trim().is_empty() {
                            return Some(n.clone());
                        }
                    }
                }
                for m in room.messages.iter().rev() {
                    if !m.is_self && m.pubkey == pubkey_hex {
                        let synth = format!("anon#{}", &pubkey_hex[..4.min(pubkey_hex.len())]);
                        if !m.nick.trim().is_empty() && m.nick != synth {
                            return Some(m.nick.clone());
                        }
                    }
                }
            }
        }
        None
    }

    fn find_nostr_target(&self, target: &str) -> Option<DmTarget> {
        let q = target.trim().trim_start_matches('@').to_lowercase();
        if q.is_empty() {
            return None;
        }

        let g = self.inner.lock().unwrap();
        let dm_self_pk = g.dm_identity.pubkey_hex.clone();

        let mut geo_rooms: Vec<String> = Vec::new();
        if g.active_geohash != "mesh" && !is_dm_channel(&g.active_geohash) && g.rooms.contains_key(&g.active_geohash) {
            geo_rooms.push(g.active_geohash.clone());
        }
        if g.fallback_geohash != "mesh"
            && !is_dm_channel(&g.fallback_geohash)
            && !geo_rooms.contains(&g.fallback_geohash)
            && g.rooms.contains_key(&g.fallback_geohash)
        {
            geo_rooms.push(g.fallback_geohash.clone());
        }
        for rk in &g.room_order {
            if rk != "mesh" && !is_dm_channel(rk) && !geo_rooms.contains(rk) {
                geo_rooms.push(rk.clone());
            }
        }

        struct Candidate {
            pubkey: String,
            nick: Option<String>,
            source_geohash: Option<String>,
        }

        let mut candidates: Vec<Candidate> = Vec::new();
        let mut seen_idx: HashMap<String, usize> = HashMap::new();
        let mut push_candidate = |pubkey: String, nick: Option<String>, source_geohash: Option<String>| {
            let clean_nick = nick.filter(|n| !n.trim().is_empty());
            if let Some(&idx) = seen_idx.get(&pubkey) {
                if candidates[idx].nick.is_none() && clean_nick.is_some() {
                    candidates[idx].nick = clean_nick;
                }
                if candidates[idx].source_geohash.is_none() && source_geohash.is_some() {
                    candidates[idx].source_geohash = source_geohash;
                }
                return;
            }
            seen_idx.insert(pubkey.clone(), candidates.len());
            candidates.push(Candidate {
                pubkey,
                nick: clean_nick,
                source_geohash,
            });
        };

        for rk in geo_rooms {
            let Some(room) = g.rooms.get(&rk) else {
                continue;
            };
            let room_self_pk = g.identities.get(&rk).map(|id| id.pubkey_hex.as_str());

            let mut parts: Vec<&Participant> = room
                .participants
                .values()
                .filter(|p| p.pubkey != dm_self_pk && Some(p.pubkey.as_str()) != room_self_pk)
                .collect();
            parts.sort_by(|a, b| b.last_seen.cmp(&a.last_seen));
            for p in parts {
                push_candidate(p.pubkey.clone(), p.nick.clone(), Some(rk.clone()));
            }

            for m in room.messages.iter().rev() {
                if m.is_self || m.pubkey == dm_self_pk || Some(m.pubkey.as_str()) == room_self_pk {
                    continue;
                }
                let synth = format!("anon#{}", &m.pubkey[..4.min(m.pubkey.len())]);
                let nick = if m.nick == synth {
                    None
                } else {
                    Some(m.nick.clone())
                };
                push_candidate(m.pubkey.clone(), nick, Some(rk.clone()));
            }
        }

        for (rk, room) in &g.rooms {
            if room.is_dm && room.dm_transport == "nostr" && rk.starts_with("dm:") {
                let nick = room
                    .dm_label
                    .split('#')
                    .next()
                    .filter(|s| !s.is_empty() && !s.starts_with("nostr:"))
                    .map(str::to_string);
                push_candidate(room.dm_target.clone(), nick, room.dm_source_geohash.clone());
            }
        }

        let match_pass = |pass: u8| -> Option<&Candidate> {
            candidates.iter().find(|c| {
                let pk_l = c.pubkey.to_lowercase();
                let short4 = &pk_l[..4.min(pk_l.len())];
                let anon = format!("anon#{short4}");
                let nick_l = c.nick.as_deref().unwrap_or("").trim().to_lowercase();
                let display_l = if nick_l.is_empty() { anon.clone() } else { nick_l.clone() };
                match pass {
                    1 => {
                        if let Some((q_name, q_pk)) = q.rsplit_once('#') {
                            !q_pk.is_empty()
                                && (display_l == q_name || anon == q)
                                && (pk_l.starts_with(q_pk) || anon == q)
                        } else {
                            false
                        }
                    }
                    2 => (!nick_l.is_empty() && nick_l == q) || anon == q,
                    3 => q.len() >= 4 && q.chars().all(|ch| ch.is_ascii_hexdigit()) && pk_l.starts_with(&q),
                    _ => false,
                }
            })
        };

        let matched = match_pass(1).or_else(|| match_pass(2)).or_else(|| match_pass(3))?;
        Some(DmTarget::Nostr {
            pubkey_hex: matched.pubkey.clone(),
            label: format_nostr_label(&matched.pubkey, matched.nick.as_deref()),
            source_geohash: matched.source_geohash.clone(),
        })
    }

    fn find_ble_target(&self, target: &str) -> Option<DmTarget> {
        let q = target.trim().trim_start_matches('@').to_lowercase();
        if q.is_empty() {
            return None;
        }
        self.mesh()
            .peers_snapshot()
            .into_iter()
            .find(|p| p.peer_id_hex.to_lowercase().starts_with(&q) || p.nickname.to_lowercase() == q)
            .map(|p| DmTarget::Ble {
                peer_id_hex: p.peer_id_hex,
                nickname: p.nickname,
            })
    }

    /// Envia um arquivo pela sala indicada (#mesh ou DM Bluetooth).
    /// Retorna (ok, mensagem, id da transferência).
    pub fn send_file(&self, room_key: &str, path: &str, display_name: Option<&str>) -> (bool, String, String) {
        let transfer_id = format!("tx-{:016x}", rand::random::<u64>());
        let target: Option<String> = if room_key == "mesh" {
            None
        } else if let Some(pid) = room_key.strip_prefix("ble:") {
            Some(pid.to_string())
        } else {
            return (false, t!("Files can only be sent over Bluetooth (#mesh or a Bluetooth conversation).").into(), transfer_id);
        };
        let meta = match std::fs::metadata(path) {
            Ok(m) if m.is_file() => m,
            Ok(_) => return (false, t!("That is not a file.").into(), transfer_id),
            Err(e) => return (false, t!("Could not read the file: {err}", err = e), transfer_id),
        };
        if meta.len() as usize > crate::ble::MAX_FILE_BYTES {
            return (
                false,
                t!("File too large ({size}). The limit is 2 MB.", size = human_size(meta.len() as usize)),
                transfer_id,
            );
        }
        let content = match std::fs::read(path) {
            Ok(c) => c,
            Err(e) => return (false, t!("Could not read the file: {err}", err = e), transfer_id),
        };
        let filename = display_name
            .map(|s| s.to_string())
            .filter(|s| !s.trim().is_empty())
            .or_else(|| std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().to_string()))
            .unwrap_or_else(|| "arquivo".to_string());
        let mime = guess_mime(&filename).to_string();
        let size = content.len();

        match self.mesh().send_file(target.as_deref(), &transfer_id, &filename, &mime, content) {
            Ok(note) => {
                let ts = unix_timestamp();
                let nick = self.nick();
                let pid = self.mesh().identity().peer_id_hex();
                self.push_message(
                    room_key,
                    ChatMessage {
                        event_id: format!("file-tx-{transfer_id}"),
                        geohash: room_key.to_string(),
                        pubkey: pid,
                        nick,
                        content: format!("📎 {filename} ({})", human_size(size)),
                        timestamp: ts,
                        teleported: false,
                        is_self: true,
                        seq: 0,
                        attachment: Some(Attachment {
                            path: path.to_string(),
                            filename,
                            mime,
                            size,
                            transfer_id: transfer_id.clone(),
                        }),
                    },
                );
                (true, note, transfer_id)
            }
            Err(e) => (false, e, transfer_id),
        }
    }

    pub fn resolve_dm_target(&self, target: &str) -> Option<DmTarget> {
        if let Some(hex_pk) = decode_npub(target) {
            let label = {
                let g = self.inner.lock().unwrap();
                let nick = Self::lookup_nick_in_inner(&g, &hex_pk);
                format_nostr_label(&hex_pk, nick.as_deref())
            };
            return Some(DmTarget::Nostr {
                pubkey_hex: hex_pk,
                label,
                source_geohash: None,
            });
        }

        let active = self.active_geohash();
        let prefer_ble = active == "mesh" || active.starts_with("ble:");
        if prefer_ble {
            self.find_ble_target(target)
                .or_else(|| self.find_nostr_target(target))
        } else {
            self.find_nostr_target(target)
                .or_else(|| self.find_ble_target(target))
        }
    }

    pub fn open_dm_by_target(&self, target: &str) -> (bool, String) {
        match self.resolve_dm_target(target) {
            Some(DmTarget::Nostr {
                pubkey_hex,
                label,
                source_geohash,
            }) => {
                self.open_dm_with_source("nostr", &pubkey_hex, &label, source_geohash);
                (true, t!("Nostr DM room opened with {name}", name = label))
            }
            Some(DmTarget::Ble {
                peer_id_hex,
                nickname,
            }) => {
                self.open_dm("ble", &peer_id_hex, &nickname);
                (true, t!("BLE DM room opened with {name}", name = nickname))
            }
            None => (
                false,
                t!("Recipient '{target}' not found in the channel/BLE (use nick, nick#hex, npub or hex).", target = target),
            ),
        }
    }

    pub fn send_dm_by_target(&self, target: &str, text: &str) -> (bool, String) {
        match self.resolve_dm_target(target) {
            Some(DmTarget::Nostr {
                pubkey_hex,
                label,
                source_geohash,
            }) => {
                let room_key = self.open_dm_with_source(
                    "nostr",
                    &pubkey_hex,
                    &label,
                    source_geohash.clone(),
                );
                let (ok, note) = self.send_nostr_dm_to_room(
                    &room_key,
                    &pubkey_hex,
                    source_geohash.as_deref(),
                    text,
                );
                if ok {
                    (true, t!("Nostr DM sent to {name}", name = label))
                } else {
                    (false, note)
                }
            }
            Some(DmTarget::Ble {
                peer_id_hex,
                nickname,
            }) => {
                let room_key = self.open_dm("ble", &peer_id_hex, &nickname);
                let (ok, note) = self.mesh().send_private_message(&peer_id_hex, text);
                if ok {
                    let ts = unix_timestamp();
                    let nick = self.nick();
                    let pid = self.mesh().identity().peer_id_hex();
                    self.push_message(
                        &room_key.clone(),
                        ChatMessage {
                            event_id: format!("bledm-tx-{ts}-{}", rand::random::<u32>()),
                            geohash: room_key,
                            pubkey: pid,
                            nick,
                            content: text.to_string(),
                            timestamp: ts,
                            teleported: false,
                            is_self: true,
                            seq: 0,
                            attachment: None,
                        },
                    );
                }
                (ok, note)
            }
            None => (
                false,
                t!("Recipient '{target}' not found in the channel/BLE (use nick, nick#hex, npub or hex).", target = target),
            ),
        }
    }

    pub fn publish_presence(&self, gh: &str) {
        if !allows_presence_broadcast(gh) {
            return;
        }
        let id = self.ensure_identity(gh);
        let nick = self.nick();
        let tags = vec![
            vec!["g".to_string(), gh.to_string()],
            vec!["n".to_string(), nick],
        ];
        if let Ok(ev) = build_signed_event(&id, KIND_GEOHASH_PRESENCE, tags, "", None, 0, 0.0) {
            self.broadcast_event(&ev);
        }
    }

    fn broadcast_event(&self, ev: &NostrEvent) -> usize {
        let frame = serde_json::json!(["EVENT", ev]).to_string();
        let mut g = self.inner.lock().unwrap();
        let mut sent = 0;
        let urls: Vec<String> = g
            .relays
            .iter()
            .filter(|(_, r)| r.connected)
            .map(|(u, _)| u.clone())
            .collect();
        for u in urls {
            if let Some(tx) = g.relay_txs.get(&u) {
                if tx.send(frame.clone()).is_ok() {
                    if let Some(rs) = g.relays.get_mut(&u) {
                        rs.events_tx += 1;
                    }
                    sent += 1;
                }
            }
        }
        sent
    }

    fn mark_seen(&self, event_id: &str) {
        let mut g = self.inner.lock().unwrap();
        if g.seen_set.insert(event_id.to_string()) {
            g.seen_ids.push_back(event_id.to_string());
            while g.seen_ids.len() > MAX_SEEN_IDS {
                if let Some(old) = g.seen_ids.pop_front() {
                    g.seen_set.remove(&old);
                }
            }
        }
    }

    fn push_message(&self, room_key: &str, mut msg: ChatMessage) {
        let mut g = self.inner.lock().unwrap();
        // Atribuído sob o lock: a ordem de seq acompanha a ordem de inserção.
        msg.seq = NEXT_MSG_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let is_active = g.active_geohash == room_key;
        let room = g
            .rooms
            .entry(room_key.to_string())
            .or_insert_with(|| ChannelRoom::new(room_key.to_string(), false));
        room.messages.push(msg);
        if room.messages.len() > 500 {
            let drain = room.messages.len() - 500;
            room.messages.drain(..drain);
        }
        if !is_active && is_dm_channel(room_key) {
            room.unread += 1;
        }
        let _ = g.ui_tx.send(UiNotification::Redraw);
    }

    fn handle_mesh_event(&self, ev: MeshEvent) {
        match ev {
            MeshEvent::Peer { peer_id, nick } => {
                let mut g = self.inner.lock().unwrap();
                if let Some(room) = g.rooms.get_mut("mesh") {
                    room.participants.insert(
                        peer_id,
                        Participant {
                            pubkey: String::new(),
                            nick: Some(nick),
                            last_seen: Instant::now(),
                            teleported: false,
                        },
                    );
                }
                let _ = g.ui_tx.send(UiNotification::Redraw);
            }
            MeshEvent::Leave { peer_id } => {
                let mut g = self.inner.lock().unwrap();
                if let Some(room) = g.rooms.get_mut("mesh") {
                    room.participants.remove(&peer_id);
                }
                let _ = g.ui_tx.send(UiNotification::Redraw);
            }
            MeshEvent::Message {
                peer_id,
                nick,
                content,
                timestamp,
            } => {
                self.push_message(
                    "mesh",
                    ChatMessage {
                        event_id: format!("ble-{timestamp}-{peer_id}"),
                        geohash: "mesh".to_string(),
                        pubkey: peer_id,
                        nick,
                        content,
                        timestamp,
                        teleported: false,
                        is_self: false,
                        seq: 0,
                        attachment: None,
                    },
                );
            }
            MeshEvent::Dm {
                peer_id,
                nick,
                content,
                timestamp,
            } => {
                let room_key = format!("ble:{peer_id}");
                let is_active = {
                    let mut g = self.inner.lock().unwrap();
                    if !g.rooms.contains_key(&room_key) {
                        let mut room = ChannelRoom::new(room_key.clone(), false);
                        room.is_dm = true;
                        room.dm_transport = "ble".to_string();
                        room.dm_target = peer_id.clone();
                        room.dm_label = nick.clone();
                        g.rooms.insert(room_key.clone(), room);
                        g.room_order.push(room_key.clone());
                    }
                    g.active_geohash == room_key
                };
                self.push_message(
                    &room_key,
                    ChatMessage {
                        event_id: format!("bledm-{timestamp}-{peer_id}"),
                        geohash: room_key.clone(),
                        pubkey: peer_id,
                        nick: nick.clone(),
                        content,
                        timestamp,
                        teleported: false,
                        is_self: false,
                        seq: 0,
                        attachment: None,
                    },
                );
                if !is_active {
                    let _ = self
                        .inner
                        .lock()
                        .unwrap()
                        .ui_tx
                        .send(UiNotification::IncomingDmAlert(t!(
                            "📩 New BLE DM from {nick} (use /chat {nick} or Ctrl+Right)",
                            nick = nick
                        )));
                }
            }
            MeshEvent::FileRequest(pf) => {
                let _ = self
                    .inner
                    .lock()
                    .unwrap()
                    .ui_tx
                    .send(UiNotification::SystemNote(t!(
                        "📥 File #{id} '{name}' ({size}B, {mime}) from {nick} — /accept {id} or /reject {id}",
                        id = pf.id,
                        name = pf.filename,
                        size = pf.size_bytes,
                        mime = pf.mime_type,
                        nick = pf.nick
                    )));
            }
            MeshEvent::FileSaved {
                peer_id,
                filename,
                nick,
                mime_type,
                size_bytes,
                path,
                is_dm,
                timestamp,
            } => {
                let room_key = if is_dm { format!("ble:{peer_id}") } else { "mesh".to_string() };
                if is_dm {
                    let mut g = self.inner.lock().unwrap();
                    if !g.rooms.contains_key(&room_key) {
                        let mut room = ChannelRoom::new(room_key.clone(), false);
                        room.is_dm = true;
                        room.dm_transport = "ble".to_string();
                        room.dm_target = peer_id.clone();
                        room.dm_label = nick.clone();
                        g.rooms.insert(room_key.clone(), room);
                        g.room_order.push(room_key.clone());
                    }
                }
                self.push_message(
                    &room_key,
                    ChatMessage {
                        event_id: format!("file-{timestamp}-{peer_id}-{}", rand::random::<u32>()),
                        geohash: room_key.clone(),
                        pubkey: peer_id,
                        nick,
                        content: format!("📎 {filename} ({})", human_size(size_bytes)),
                        timestamp,
                        teleported: false,
                        is_self: false,
                        seq: 0,
                        attachment: Some(Attachment {
                            path: path.clone(),
                            filename,
                            mime: mime_type,
                            size: size_bytes,
                            transfer_id: String::new(),
                        }),
                    },
                );
                let _ = self.inner.lock().unwrap().ui_tx.send(UiNotification::FileSaved(path));
            }
            MeshEvent::Transfer(t) => {
                let _ = self.inner.lock().unwrap().ui_tx.send(UiNotification::Transfer(t));
            }
            MeshEvent::Status(txt) => {
                let _ = self
                    .inner
                    .lock()
                    .unwrap()
                    .ui_tx
                    .send(UiNotification::SystemNote(txt));
            }
        }
    }

    pub(crate) fn handle_nostr_event(&self, ev: NostrEvent) {
        if !verify_event(&ev) {
            return;
        }
        {
            let mut g = self.inner.lock().unwrap();
            if g.config.blocked.contains(&ev.pubkey) {
                return;
            }
            if g.seen_set.contains(&ev.id) {
                return;
            }
            g.seen_set.insert(ev.id.clone());
            g.seen_ids.push_back(ev.id.clone());
            while g.seen_ids.len() > MAX_SEEN_IDS {
                if let Some(old) = g.seen_ids.pop_front() {
                    g.seen_set.remove(&old);
                }
            }
        }

        if ev.kind == 1059 {
            let candidate_ids: Vec<(Option<String>, NostrIdentity)> = {
                let g = self.inner.lock().unwrap();
                let p_tags: HashSet<String> = ev
                    .tags
                    .iter()
                    .filter(|t| t.len() >= 2 && t[0] == "p")
                    .map(|t| t[1].to_lowercase())
                    .collect();
                let mut list = Vec::new();
                if p_tags.contains(&g.dm_identity.pubkey_hex.to_lowercase()) {
                    list.push((None, g.dm_identity.clone()));
                }
                for (gh, id) in &g.identities {
                    if p_tags.contains(&id.pubkey_hex.to_lowercase()) {
                        list.push((Some(gh.clone()), id.clone()));
                    }
                }
                if list.is_empty() {
                    list.push((None, g.dm_identity.clone()));
                    for (gh, id) in &g.identities {
                        list.push((Some(gh.clone()), id.clone()));
                    }
                }
                list
            };

            let mut decrypted = None;
            for (source_gh, id) in candidate_ids {
                if let Some(res) = open_private_envelope(&ev, &id) {
                    decrypted = Some((source_gh, res));
                    break;
                }
            }

            if let Some((source_gh, (content, sender_pk, ts))) = decrypted {
                let room_key = format!("dm:{sender_pk}");
                let (label, is_active) = {
                    let mut g = self.inner.lock().unwrap();
                    let known_nick = Self::lookup_nick_in_inner(&g, &sender_pk);
                    let label = format_nostr_label(&sender_pk, known_nick.as_deref());
                    if !g.rooms.contains_key(&room_key) {
                        let mut room = ChannelRoom::new(room_key.clone(), false);
                        room.is_dm = true;
                        room.dm_transport = "nostr".to_string();
                        room.dm_target = sender_pk.clone();
                        room.dm_label = label.clone();
                        room.dm_source_geohash = source_gh;
                        g.rooms.insert(room_key.clone(), room);
                        g.room_order.push(room_key.clone());
                    } else if let Some(room) = g.rooms.get_mut(&room_key) {
                        if known_nick.is_some() {
                            room.dm_label = label.clone();
                        }
                        if room.dm_source_geohash.is_none() && source_gh.is_some() {
                            room.dm_source_geohash = source_gh;
                        }
                    }
                    (label, g.active_geohash == room_key)
                };
                self.push_message(
                    &room_key,
                    ChatMessage {
                        event_id: ev.id,
                        geohash: room_key.clone(),
                        pubkey: sender_pk,
                        nick: label.clone(),
                        content,
                        timestamp: ts,
                        teleported: false,
                        is_self: false,
                        seq: 0,
                        attachment: None,
                    },
                );
                if !is_active {
                    let _ = self
                        .inner
                        .lock()
                        .unwrap()
                        .ui_tx
                        .send(UiNotification::IncomingDmAlert(t!("📩 New Nostr DM from {name}", name = label)));
                }
            }
            return;
        }

        let mut gh: Option<String> = None;
        let mut nick: Option<String> = None;
        let mut teleported = false;
        for t in &ev.tags {
            if t.len() >= 2 {
                match t[0].as_str() {
                    "g" => gh = Some(normalize_geohash(&t[1])),
                    "n" => nick = Some(t[1].clone()),
                    "t" if t[1] == "teleport" => teleported = true,
                    _ => {}
                }
            }
        }
        let Some(gh) = gh else {
            return;
        };

        let display_nick = nick.clone().unwrap_or_else(|| format!("anon#{}", &ev.pubkey[..4.min(ev.pubkey.len())]));

        {
            let mut g = self.inner.lock().unwrap();
            let room = g
                .rooms
                .entry(gh.clone())
                .or_insert_with(|| ChannelRoom::new(gh.clone(), false));
            room.participants.insert(
                ev.pubkey.clone(),
                Participant {
                    pubkey: ev.pubkey.clone(),
                    nick: nick.clone(),
                    last_seen: Instant::now(),
                    teleported,
                },
            );
            room.prune_participants();
        }

        if ev.kind == KIND_EPHEMERAL_CHAT && !ev.content.trim().is_empty() {
            let is_self = self
                .inner
                .lock()
                .unwrap()
                .identities
                .get(&gh)
                .is_some_and(|id| id.pubkey_hex == ev.pubkey);
            self.push_message(
                &gh.clone(),
                ChatMessage {
                    event_id: ev.id,
                    geohash: gh,
                    pubkey: ev.pubkey,
                    nick: display_nick,
                    content: ev.content,
                    timestamp: ev.created_at,
                    teleported,
                    is_self,
                    seq: 0,
                    attachment: None,
                },
            );
        }
    }

    pub(crate) fn build_req_filters(&self) -> (String, String) {
        let g = self.inner.lock().unwrap();
        let geohashes: Vec<String> = g
            .rooms
            .keys()
            .filter(|k| *k != "mesh" && !is_dm_channel(k))
            .cloned()
            .collect();
        let since_geo = unix_timestamp() - 3600;
        let since_dm = unix_timestamp() - 86400;
        let mut p_keys = vec![g.dm_identity.pubkey_hex.clone()];
        for (gh, id) in &g.identities {
            if gh != "mesh" && !p_keys.contains(&id.pubkey_hex) {
                p_keys.push(id.pubkey_hex.clone());
            }
        }

        let geo_req = if !geohashes.is_empty() {
            serde_json::json!([
                "REQ",
                "geo",
                {
                    "kinds": [KIND_EPHEMERAL_CHAT, KIND_GEOHASH_PRESENCE],
                    "#g": geohashes,
                    "since": since_geo,
                    "limit": 100
                }
            ])
            .to_string()
        } else {
            String::new()
        };

        let dm_req = serde_json::json!([
            "REQ",
            "dm",
            {
                "kinds": [1059],
                "#p": p_keys,
                "since": since_dm,
                "limit": 50
            }
        ])
        .to_string();

        (geo_req, dm_req)
    }
}

async fn connect_ws_maybe_tor(
    url: &str,
    tor_proxy: Option<(String, u16)>,
    tor_mode: &str,
) -> Result<tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>, String> {
    if let Some((ph, pp)) = tor_proxy {
        let rest = url
            .strip_prefix("wss://")
            .or_else(|| url.strip_prefix("ws://"))
            .ok_or_else(|| t!("Invalid WebSocket URL").to_string())?;
        let is_tls = url.starts_with("wss://");
        let host_port = rest.split('/').next().unwrap_or(rest);
        let (host, port) = if let Some((h, p)) = host_port.rsplit_once(':') {
            (h, p.parse::<u16>().unwrap_or(if is_tls { 443 } else { 80 }))
        } else {
            (host_port, if is_tls { 443 } else { 80 })
        };

        let tcp = crate::socks5::open_socks5_stream(&ph, pp, host, port).await?;
        let connector = if is_tls {
            let mut root_store = rustls::RootCertStore::empty();
            root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            let tls_cfg = rustls::ClientConfig::builder()
                .with_root_certificates(root_store)
                .with_no_client_auth();
            Connector::Rustls(Arc::new(tls_cfg))
        } else {
            Connector::Plain
        };
        let (ws, _) = client_async_tls_with_config(url, tcp, None, Some(connector))
            .await
            .map_err(|e| t!("WS/Tor error: {err}", err = e))?;
        return Ok(ws);
    }

    if tor_mode == "strict" {
        return Err(t!("Strict Tor waiting for the daemon").to_string());
    }

    let uri: tokio_tungstenite::tungstenite::http::Uri = url.parse().map_err(|_| t!("Invalid WebSocket URL").to_string())?;
    let host = uri.host().unwrap_or("").trim_matches(['[', ']']);
    let port = uri.port_u16().unwrap_or(if url.starts_with("wss://") { 443 } else { 80 });
    let addrs = tokio::net::lookup_host((host, port)).await.map_err(|e| e.to_string())?.collect();
    let tcp = connect_first(addrs).await?;
    let (ws, _) = client_async_tls_with_config(url, tcp, None, None)
        .await
        .map_err(|e| e.to_string())?;
    Ok(ws)
}

/// Conecta no primeiro endereço que responder, alternando IPv6 e IPv4 com 250 ms entre
/// as tentativas. Um de cada vez não serve: com IPv6 quebrado na rede, o tempo acaba
/// antes de chegar a vez do IPv4.
async fn connect_first(addrs: Vec<std::net::SocketAddr>) -> Result<tokio::net::TcpStream, String> {
    let (v6, v4): (Vec<_>, Vec<_>) = addrs.into_iter().partition(|a| a.is_ipv6());
    let mut ordered = Vec::new();
    for i in 0..v6.len().max(v4.len()) {
        ordered.extend(v6.get(i).into_iter().chain(v4.get(i)).copied());
    }
    let mut attempts: FuturesUnordered<_> = ordered
        .into_iter()
        .enumerate()
        .map(|(i, addr)| async move {
            tokio::time::sleep(Duration::from_millis(250 * i as u64)).await;
            tokio::net::TcpStream::connect(addr).await
        })
        .collect();
    let mut error = t!("address not found").to_string();
    while let Some(done) = attempts.next().await {
        match done {
            Ok(tcp) => return Ok(tcp),
            Err(e) => error = e.to_string(),
        }
    }
    Err(error)
}

async fn relay_worker(
    client: BitChatClient,
    url: String,
    mut outbound_rx: mpsc::UnboundedReceiver<String>,
    mut sub_rx: broadcast::Receiver<()>,
    ui_tx: mpsc::UnboundedSender<UiNotification>,
) {
    let mut backoff = 2_u64;
    loop {
        let (tor_proxy, tor_mode) = {
            let g = client.inner.lock().unwrap();
            (g.tor_proxy.clone(), g.config.tor_mode.clone())
        };
        match tokio::time::timeout(Duration::from_secs(12), connect_ws_maybe_tor(&url, tor_proxy, &tor_mode)).await {
            Ok(Ok(ws_stream)) => {
                backoff = 2;
                {
                    let mut g = client.inner.lock().unwrap();
                    if let Some(rs) = g.relays.get_mut(&url) {
                        rs.connected = true;
                        rs.last_error.clear();
                    }
                }
                let _ = ui_tx.send(UiNotification::Redraw);

                let (mut write, mut read) = ws_stream.split();
                let mut seen_rejects: HashSet<String> = HashSet::new();
                let (geo_req, dm_req) = client.build_req_filters();
                if !geo_req.is_empty() {
                    let _ = write.send(WsMessage::Text(geo_req.into())).await;
                }
                let _ = write.send(WsMessage::Text(dm_req.into())).await;

                loop {
                    tokio::select! {
                        msg = outbound_rx.recv() => {
                            let Some(txt) = msg else { break; };
                            if write.send(WsMessage::Text(txt.into())).await.is_err() {
                                break;
                            }
                        }
                        Ok(_) = sub_rx.recv() => {
                            let (geo_req, dm_req) = client.build_req_filters();
                            if !geo_req.is_empty() && write.send(WsMessage::Text(geo_req.into())).await.is_err() {
                                break;
                            }
                            if !dm_req.is_empty() && write.send(WsMessage::Text(dm_req.into())).await.is_err() {
                                break;
                            }
                        }
                        frame = read.next() => {
                            match frame {
                                Some(Ok(WsMessage::Text(txt))) => {
                                    if let Ok(val) = serde_json::from_str::<serde_json::Value>(&txt) {
                                        if let Some(arr) = val.as_array() {
                                            match arr.first().and_then(|v| v.as_str()) {
                                                Some("EVENT") if arr.len() >= 3 => {
                                                    if let Ok(ev) = serde_json::from_value::<NostrEvent>(arr[2].clone()) {
                                                        {
                                                            let mut g = client.inner.lock().unwrap();
                                                            if let Some(rs) = g.relays.get_mut(&url) {
                                                                rs.events_rx += 1;
                                                            }
                                                        }
                                                        client.handle_nostr_event(ev);
                                                    }
                                                }
                                                Some("OK") if arr.len() >= 4 => {
                                                    if arr[2].as_bool() == Some(false) {
                                                        let reason = arr[3].as_str().unwrap_or("").trim();
                                                        let recorded = if reason.is_empty() {
                                                            t!("rejected (no reason given)").to_string()
                                                        } else {
                                                            reason.to_string()
                                                        };
                                                        {
                                                            let mut g = client.inner.lock().unwrap();
                                                            if let Some(rs) = g.relays.get_mut(&url) {
                                                                rs.last_error = recorded.clone();
                                                            }
                                                        }
                                                        let lower = reason.to_lowercase();
                                                        let noisy_policy = reason.is_empty()
                                                            || lower.contains("kind 20001")
                                                            || lower.contains("not supported on this relay")
                                                            || lower.contains("personal relay")
                                                            || lower.contains("owner write only")
                                                            || lower.contains("nip-44")
                                                            || lower.contains("nip44");
                                                        if !noisy_policy && seen_rejects.insert(recorded.clone()) {
                                                            let _ = ui_tx.send(UiNotification::SystemNote(t!(
                                                                "⚠ Relay {url} rejected an event: {reason}",
                                                                url = url,
                                                                reason = recorded
                                                            )));
                                                        }
                                                    }
                                                }
                                                _ => {}
                                            }
                                        }
                                    }
                                }
                                Some(Ok(WsMessage::Ping(p))) => {
                                    let _ = write.send(WsMessage::Pong(p)).await;
                                }
                                Some(Ok(WsMessage::Close(_))) | Some(Err(_)) | None => break,
                                _ => {}
                            }
                        }
                    }
                }
            }
            Ok(Err(e)) => {
                let mut g = client.inner.lock().unwrap();
                if let Some(rs) = g.relays.get_mut(&url) {
                    rs.connected = false;
                    rs.last_error = e;
                }
            }
            Err(_) => {
                let mut g = client.inner.lock().unwrap();
                if let Some(rs) = g.relays.get_mut(&url) {
                    rs.connected = false;
                    rs.last_error = "timeout".to_string();
                }
            }
        }

        {
            let mut g = client.inner.lock().unwrap();
            if let Some(rs) = g.relays.get_mut(&url) {
                rs.connected = false;
            }
        }
        let _ = ui_tx.send(UiNotification::Redraw);
        tokio::time::sleep(Duration::from_secs(backoff)).await;
        backoff = (backoff * 2).min(30);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client(dir: &std::path::Path) -> BitChatClient {
        let (ui_tx, _) = mpsc::unbounded_channel();
        BitChatClient::with_store(StateStore::new(Some(dir.to_path_buf())), Some("6g".into()), ui_tx).0
    }

    #[tokio::test]
    async fn custom_relays_are_saved_and_used_without_touching_the_others() {
        let dir = std::env::temp_dir().join(format!("kchat-relays-{}", uuid::Uuid::new_v4()));
        let c = client(&dir);
        // Porta local fechada: o teste não depende da internet.
        let mine = "ws://127.0.0.1:9";
        assert_eq!(c.add_relay("127.0.0.1:9 x").is_err(), true);
        assert_eq!(c.add_relay("ws://127.0.0.1:9/").as_deref(), Ok(mine));
        assert!(c.add_relay(mine).is_err(), "repetido");
        assert!(c.inner.lock().unwrap().relays.contains_key(mine));

        // Outro núcleo, com a mesma pasta, lê o relay salvo.
        let again = client(&dir);
        assert_eq!(again.inner.lock().unwrap().config.custom_relays, [mine]);
        assert!(again.relay_command("").1.contains(mine));

        assert_eq!(c.relay_command("remove 127.0.0.1:9").0, false, "wss ≠ ws");
        assert_eq!(c.relay_command(&format!("remove {mine}")).0, true);
        {
            let g = c.inner.lock().unwrap();
            assert!(!g.relays.contains_key(mine) && !g.relay_tasks.contains_key(mine) && !g.relay_txs.contains_key(mine));
        }
        assert!(client(&dir).inner.lock().unwrap().config.custom_relays.is_empty());
        assert!(!c.relay_command("xyz").0);
        c.stop();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn a_dead_address_does_not_block_the_working_one() {
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let good = server.local_addr().unwrap();
        // 2001:db8::/32 é reservado para documentação: nunca responde.
        let dead = "[2001:db8::1]:443".parse().unwrap();
        let tcp = tokio::time::timeout(Duration::from_secs(3), connect_first(vec![dead, good])).await;
        assert_eq!(tcp.expect("travou no endereço morto").unwrap().peer_addr().unwrap(), good);
        assert!(connect_first(Vec::new()).await.is_err());
    }

    #[test]
    fn config_from_older_versions_still_loads() {
        let cfg: AppConfig = serde_json::from_str(r#"{"nick":"alice","favorites":["x"]}"#).unwrap();
        assert!(cfg.custom_relays.is_empty() && cfg.nick == "alice");
    }
}
