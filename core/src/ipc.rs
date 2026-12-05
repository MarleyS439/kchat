//! Modo IPC (headless) usado pela interface gráfica do KChat.
//!
//! Protocolo: JSON Lines (um objeto JSON por linha, UTF-8).
//!
//! * stdin  → comandos: `{"id": 1, "cmd": "send", "room": "mesh", "text": "oi"}`
//! * stdout → eventos:  `{"t": "msg", ...}`, `{"t": "state", ...}`, `{"t": "note", ...}`,
//!   `{"t": "result", "id": 1, "ok": true, "text": "..."}`
//!
//! Nada além do protocolo é escrito no stdout. Se a interface morrer (stdin
//! fechado ou stdout quebrado), o núcleo encerra o BLE e sai — sem processos órfãos.

use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

use crate::ble::MediaMode;
use crate::geohash::{is_valid_geohash, normalize_geohash, precision_label};
use crate::nostr_client::{is_dm_channel, BitChatClient, UiNotification};
use crate::regions::{self, Hit};

pub const PROTOCOL_VERSION: u32 = 1;
/// Linhas de comando maiores que isso são descartadas (proteção de memória).
const MAX_LINE_BYTES: usize = 64 * 1024;
/// Mensagens mais longas que isso são recusadas antes de chegar à rede.
const MAX_MESSAGE_CHARS: usize = 4000;

type Out = mpsc::UnboundedSender<String>;

fn emit(out: &Out, v: Value) {
    let _ = out.send(v.to_string());
}

fn note(out: &Out, text: impl Into<String>) {
    emit(out, json!({"t": "note", "text": text.into()}));
}

fn result(out: &Out, id: &Value, ok: bool, text: impl Into<String>) {
    emit(out, json!({"t": "result", "id": id, "ok": ok, "text": text.into()}));
}

fn room_kind(key: &str) -> &'static str {
    if key == "mesh" {
        "mesh"
    } else if key.starts_with("ble:") {
        "ble_dm"
    } else if key.starts_with("dm:") {
        "nostr_dm"
    } else {
        "geo"
    }
}

struct Tracker {
    last_seq: u64,
    last_state: String,
}

/// Envia mensagens novas (seq > last_seq) de todas as salas.
fn flush_messages(client: &BitChatClient, out: &Out, tr: &mut Tracker) {
    let g = client.inner.lock().unwrap();
    let mut batch: Vec<Value> = Vec::new();
    let mut max_seq = tr.last_seq;
    for (key, room) in g.rooms.iter() {
        // As mensagens de uma sala estão em ordem crescente de seq.
        let start = room.messages.partition_point(|m| m.seq <= tr.last_seq);
        for m in &room.messages[start..] {
            max_seq = max_seq.max(m.seq);
            batch.push(json!({
                "seq": m.seq,
                "room": key,
                "id": m.event_id,
                "from": m.pubkey,
                "nick": m.nick,
                "text": m.content,
                "ts": m.timestamp,
                "self": m.is_self,
                "teleported": m.teleported,
                "attachment": m.attachment.as_ref().map(|a| json!({
                    "path": a.path, "name": a.filename, "mime": a.mime,
                    "size": a.size, "transfer_id": a.transfer_id,
                })),
            }));
        }
    }
    drop(g);
    if batch.is_empty() {
        return;
    }
    batch.sort_by_key(|v| v["seq"].as_u64().unwrap_or(0));
    tr.last_seq = max_seq;
    emit(out, json!({"t": "msgs", "items": batch}));
}

fn build_state(client: &BitChatClient) -> Value {
    let mesh = client.mesh();
    let peers: Vec<Value> = {
        let mut list = mesh.peers_snapshot();
        list.sort_by(|a, b| a.nickname.to_lowercase().cmp(&b.nickname.to_lowercase()));
        list.iter()
            .map(|p| json!({"id": p.peer_id_hex, "nick": p.nickname}))
            .collect()
    };
    let pending: Vec<Value> = mesh
        .pending_files_snapshot()
        .iter()
        .map(|f| {
            json!({
                "id": f.id, "nick": f.nick, "filename": f.filename,
                "mime": f.mime_type, "size": f.size_bytes, "dm": f.is_dm,
            })
        })
        .collect();
    let my_peer_id = mesh.identity().peer_id_hex();
    let connections = mesh.connection_count();
    let media_mode = mesh.media_mode().as_str();
    let npub = client.dm_npub();

    let mut g = client.inner.lock().unwrap();
    let active = g.active_geohash.clone();

    if let Some(room) = g.rooms.get_mut(&active) {
        room.prune_participants();
    }

    let rooms: Vec<Value> = g
        .room_order
        .iter()
        .filter_map(|key| g.rooms.get(key).map(|r| (key, r)))
        .map(|(key, r)| {
            let title = if r.is_dm {
                if r.dm_label.is_empty() {
                    r.dm_target.chars().take(12).collect()
                } else {
                    r.dm_label.clone()
                }
            } else if key == "mesh" {
                "mesh".to_string()
            } else {
                format!("#{key}")
            };
            json!({
                "key": key,
                "kind": room_kind(key),
                "title": title,
                "unread": r.unread,
                "teleported": r.teleported,
                "target": r.dm_target,
                "precision": if !r.is_dm && key != "mesh" { precision_label(key) } else { "" },
                "members": r.participants.len(),
            })
        })
        .collect();

    let participants: Vec<Value> = g
        .rooms
        .get(&active)
        .map(|r| {
            let mut v: Vec<(String, Value)> = r
                .participants
                .iter()
                .map(|(id, p)| {
                    let nick = p.nick.clone().unwrap_or_default();
                    (
                        nick.to_lowercase(),
                        json!({"id": id, "nick": nick, "teleported": p.teleported}),
                    )
                })
                .collect();
            v.sort_by(|a, b| a.0.cmp(&b.0));
            v.into_iter().map(|(_, x)| x).collect()
        })
        .unwrap_or_default();

    let up = g.relays.values().filter(|r| r.connected).count();
    let total = g.relays.len();
    let custom: Vec<Value> = g
        .config
        .custom_relays
        .iter()
        .map(|u| {
            let r = g.relays.get(u);
            json!({
                "url": u, "up": r.is_some_and(|r| r.connected),
                "error": r.map(|r| r.last_error.as_str()).unwrap_or(""),
            })
        })
        .collect();
    let tor = g.tor_proxy.as_ref().map(|(h, p)| format!("{h}:{p}"));

    json!({
        "t": "state",
        "active": active,
        "nick": g.config.nick,
        "npub": npub,
        "peer_id": my_peer_id,
        "rooms": rooms,
        "participants": participants,
        "ble": {"connections": connections, "peers": peers},
        "relays": {"up": up, "total": total, "custom": custom},
        "tor": tor,
        "tor_mode": g.config.tor_mode,
        "pow": g.config.pow_bits,
        "default_net": g.fallback_geohash,
        "media_mode": media_mode,
        "pending_files": pending,
        "favorites": g.config.favorites,
        "blocked": g.config.blocked,
    })
}

fn flush_state(client: &BitChatClient, out: &Out, tr: &mut Tracker, force: bool) {
    let s = build_state(client).to_string();
    if force || s != tr.last_state {
        let _ = out.send(s.clone());
        tr.last_state = s;
    }
}

fn str_arg<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(|x| x.as_str()).unwrap_or("").trim()
}

/// Troca a sala ativa sem efeitos colaterais além de presença em canais geo.
fn switch_room(client: &BitChatClient, key: &str) -> Result<(), String> {
    let (exists, teleported) = {
        let g = client.inner.lock().unwrap();
        match g.rooms.get(key) {
            Some(r) => (true, r.teleported),
            None => (false, false),
        }
    };
    if !exists {
        return Err(t!("Room '{room}' does not exist.", room = key));
    }
    if is_dm_channel(key) {
        let mut g = client.inner.lock().unwrap();
        g.active_geohash = key.to_string();
        if let Some(r) = g.rooms.get_mut(key) {
            r.unread = 0;
        }
        let _ = g.ui_tx.send(UiNotification::Redraw);
    } else {
        let before = client.inner.lock().unwrap().fallback_geohash.clone();
        client.join_channel(key, teleported);
        // Relays são escolhidos por região: só reconecta se a região mudou.
        if key != "mesh" && before != key {
            client.refresh_relays();
        }
    }
    Ok(())
}

fn join_geo(client: &BitChatClient, raw: &str, teleport: bool) -> (bool, String) {
    let norm = normalize_geohash(raw);
    if norm == "mesh" {
        client.join_channel("mesh", false);
        return (true, t!("Channel #mesh (Bluetooth LE).").into());
    }
    if !is_valid_geohash(&norm) {
        return (false, t!("Invalid geohash: '{geohash}'", geohash = raw));
    }
    client.join_channel(&norm, teleport);
    client.refresh_relays();
    let precision = precision_label(&norm);
    let text = if teleport {
        t!("Teleported to #{geohash} ({precision})", geohash = norm, precision = precision)
    } else {
        t!("Joined channel #{geohash} ({precision})", geohash = norm, precision = precision)
    };
    (true, text)
}

fn set_media(client: &BitChatClient, mode: &str) -> (bool, String) {
    let mesh = client.mesh();
    match mode.to_lowercase().as_str() {
        "on" | "auto" => {
            mesh.set_media_mode(MediaMode::Auto);
            (true, t!("Media reception: automatic.").into())
        }
        "ask" | "perguntar" => {
            mesh.set_media_mode(MediaMode::Ask);
            (true, t!("Media reception: ask.").into())
        }
        "off" => {
            mesh.set_media_mode(MediaMode::Off);
            (true, t!("Media reception: off.").into())
        }
        _ => (false, t!("Invalid media mode (use auto, ask or off).").into()),
    }
}

async fn blescan(out: Out, id: Value) {
    #[cfg(target_os = "linux")]
    let res = crate::ble::linux::scan_bitchat_ble(4.0).await;
    #[cfg(target_os = "windows")]
    let res = crate::ble::windows::scan_bitchat_ble(4.0).await;
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    let res: Result<Vec<crate::ble::linux::BleDeviceInfo>, String> = Err(t!("BLE unavailable").into());

    match res {
        Ok(devs) => {
            let list: Vec<Value> = devs
                .iter()
                .map(|d| json!({"name": d.name, "address": d.address, "rssi": d.rssi}))
                .collect();
            emit(&out, json!({"t": "blescan", "devices": list}));
            let msg = if devs.is_empty() {
                t!("No BitChat BLE device found.").to_string()
            } else {
                t!("{count} BitChat device(s) found.", count = devs.len())
            };
            result(&out, &id, true, msg);
        }
        Err(e) => result(&out, &id, false, t!("BLE scan error: {err}", err = e)),
    }
}

/// Resultados de busca enviados por vez ao globo.
const MAX_GLOBE_RESULTS: usize = 60;

/// Linhas do mapa como [lon, lat, lon, lat, …].
fn flat_lines(lines: &[Vec<(f64, f64)>]) -> Vec<Vec<f64>> {
    lines.iter().map(|l| l.iter().flat_map(|&(lat, lon)| [lon, lat]).collect()).collect()
}

/// The built-in map and relay regions (every relay "idle"), with no network or Bluetooth.
/// Printed by `kchat-core --globe-json`; used to generate the screenshots.
pub fn offline_globe_json() -> Value {
    let list: Vec<Value> = regions::regions()
        .iter()
        .map(|r| {
            let relays: Vec<Value> =
                r.relays.iter().map(|x| json!({"host": regions::host(&x.url), "state": "idle"})).collect();
            json!({"name": r.name, "country": r.country, "lat": r.lat, "lon": r.lon, "relays": relays})
        })
        .collect();
    let w = regions::world();
    json!({
        "t": "globe", "home": "", "regions": list,
        "world": {"land": flat_lines(&w.land), "water": flat_lines(&w.water), "borders": flat_lines(&w.borders)},
    })
}

fn hit_json(h: &Hit) -> Value {
    json!({
        "kind": h.kind.as_str(), "name": h.name, "country": h.country, "label": h.label(),
        "lat": h.lat, "lon": h.lon, "geohash": h.geohash, "nearest": h.nearest, "km": h.km,
    })
}

/// Regiões dos relays com a situação de cada um: `up` (conectado), `wait`
/// (escolhido para a região atual, sem conexão) ou `idle` (fora de uso).
/// `full` inclui o mapa, que nunca muda: só é preciso na primeira vez.
fn globe_event(client: &BitChatClient, full: bool) -> Value {
    let mut ev = {
        let g = client.inner.lock().unwrap();
        let list: Vec<Value> = regions::regions()
            .iter()
            .map(|r| {
                let relays: Vec<Value> = r
                    .relays
                    .iter()
                    .map(|x| {
                        let state = match g.relays.get(&x.url) {
                            Some(s) if s.connected => "up",
                            Some(_) => "wait",
                            None => "idle",
                        };
                        json!({"host": regions::host(&x.url), "state": state})
                    })
                    .collect();
                json!({"name": r.name, "country": r.country, "lat": r.lat, "lon": r.lon, "relays": relays})
            })
            .collect();
        json!({"t": "globe", "home": g.region_geohash(), "regions": list})
    };
    if full {
        let w = regions::world();
        ev["world"] = json!({
            "land": flat_lines(&w.land), "water": flat_lines(&w.water), "borders": flat_lines(&w.borders),
        });
    }
    ev
}

enum Flow {
    Continue,
    Quit,
}

/// Converte uma linha digitada com "/" em comando estruturado.
fn parse_slash(line: &str) -> Value {
    let t = line.trim();
    let (cmd, rest) = match t.find(char::is_whitespace) {
        Some(i) => (&t[..i], t[i..].trim_start()),
        None => (t, ""),
    };
    let (a1, a2) = match rest.find(char::is_whitespace) {
        Some(i) => (&rest[..i], rest[i..].trim_start()),
        None => (rest, ""),
    };
    match cmd.to_lowercase().as_str() {
        "/mesh" => json!({"cmd": "join", "geohash": "mesh"}),
        "/net" | "/rede" if a1.eq_ignore_ascii_case("default") => {
            json!({"cmd": "default_net", "geohash": a2})
        }
        "/net" | "/rede" => json!({"cmd": "net", "geohash": a1}),
        "/j" | "/join" => json!({"cmd": "join", "geohash": a1}),
        "/tp" | "/teleport" => json!({"cmd": "join", "geohash": a1, "teleport": true}),
        "/nick" | "/nome" | "/name" => json!({"cmd": "nick", "nick": rest}),
        "/dm" | "/msg" => json!({"cmd": "dm", "target": a1, "text": a2}),
        "/chat" | "/pv" => json!({"cmd": "dm_open", "target": a1}),
        "/close" => json!({"cmd": "close"}),
        "/npub" => json!({"cmd": "npub"}),
        "/tor" => json!({"cmd": "tor", "mode": a1}),
        "/who" => json!({"cmd": "who"}),
        "/relays" => json!({"cmd": "relays"}),
        "/relay" => json!({"cmd": "relay", "args": rest}),
        "/globe" | "/globo" | "/mapa" => json!({"cmd": "globe", "open": true, "query": rest}),
        "/blescan" => json!({"cmd": "blescan"}),
        "/pow" => json!({"cmd": "pow", "bits": a1.parse::<u32>().ok()}),
        "/fav" => json!({"cmd": "fav", "target": a1}),
        "/block" => json!({"cmd": "block", "target": a1}),
        "/unblock" => json!({"cmd": "unblock", "target": a1}),
        "/files" | "/arquivos" | "/file" => json!({"cmd": "media", "mode": a1}),
        "/accept" | "/aceitar" => json!({"cmd": "accept", "file": a1}),
        "/reject" | "/recusar" => json!({"cmd": "reject", "file": a1}),
        "/clear" => json!({"cmd": "clear"}),
        "/send" | "/enviar" => json!({"cmd": "send_file", "path": rest}),
        "/slap" => json!({"cmd": "send", "text": t!("* slaps {target} around a bit with a large trout *", target = a1)}),
        "/help" => json!({"cmd": "help"}),
        _ => json!({"cmd": "unknown", "name": cmd}),
    }
}

fn handle_command(client: &BitChatClient, out: &Out, req: &Value, tr: &mut Tracker) -> Flow {
    let id = req.get("id").cloned().unwrap_or(Value::Null);
    let cmd = str_arg(req, "cmd");

    match cmd {
        "ping" => result(out, &id, true, "pong"),
        "sync" => {
            tr.last_seq = 0;
            flush_messages(client, out, tr);
            flush_state(client, out, tr, true);
            result(out, &id, true, "");
        }
        "switch" => match switch_room(client, str_arg(req, "room")) {
            Ok(()) => result(out, &id, true, ""),
            Err(e) => result(out, &id, false, e),
        },
        "send" => {
            let text = req.get("text").and_then(|x| x.as_str()).unwrap_or("");
            let room = str_arg(req, "room");
            if text.trim().starts_with('/') {
                // Comando digitado na caixa de mensagem.
                let mut sub = parse_slash(text);
                sub["id"] = id;
                return handle_command(client, out, &sub, tr);
            }
            if text.trim().is_empty() {
                result(out, &id, false, t!("Message is empty."));
            } else if text.chars().count() > MAX_MESSAGE_CHARS {
                result(out, &id, false, t!("Message too long (max. {max} characters).", max = MAX_MESSAGE_CHARS));
            } else {
                if !room.is_empty() && room != client.active_geohash() {
                    if let Err(e) = switch_room(client, room) {
                        result(out, &id, false, e);
                        return Flow::Continue;
                    }
                }
                let (ok, msg) = client.send_message(text);
                result(out, &id, ok, msg);
            }
        }
        "send_file" => {
            let room = str_arg(req, "room");
            let path = str_arg(req, "path");
            let key = if room.is_empty() { client.active_geohash() } else { room.to_string() };
            if path.is_empty() {
                result(out, &id, false, t!("Specify the file."));
            } else {
                let name = req.get("name").and_then(|x| x.as_str());
                let (ok, msg, tid) = client.send_file(&key, path, name);
                emit(out, json!({"t": "result", "id": id, "ok": ok, "text": msg, "transfer_id": tid}));
            }
        }
        "join" => {
            let (ok, msg) = join_geo(client, str_arg(req, "geohash"), req["teleport"].as_bool().unwrap_or(false));
            result(out, &id, ok, msg);
        }
        "net" => {
            let gh = str_arg(req, "geohash");
            if gh.is_empty() {
                let fb = client.inner.lock().unwrap().fallback_geohash.clone();
                let (ok, msg) = join_geo(client, &fb, false);
                result(out, &id, ok, msg);
            } else {
                let (ok, msg) = join_geo(client, gh, false);
                result(out, &id, ok, msg);
            }
        }
        "default_net" => match client.set_default_net(str_arg(req, "geohash")) {
            Ok(n) => result(out, &id, true, t!("Default internet channel: #{geohash}", geohash = n)),
            Err(e) => result(out, &id, false, e),
        },
        "nick" => {
            let nick = str_arg(req, "nick");
            if nick.is_empty() {
                result(out, &id, true, t!("Your nickname: {nick}", nick = client.nick()));
            } else {
                client.set_nick(nick);
                result(out, &id, true, t!("Nickname changed to {nick}", nick = client.nick()));
            }
        }
        "dm" => {
            let target = str_arg(req, "target");
            let text = req.get("text").and_then(|x| x.as_str()).unwrap_or("").trim();
            if target.is_empty() || text.is_empty() {
                result(out, &id, false, t!("Usage: /dm <nickname|npub> <message>"));
            } else {
                let (ok, msg) = client.send_dm_by_target(target, text);
                result(out, &id, ok, msg);
            }
        }
        "dm_open" => {
            let target = str_arg(req, "target");
            if target.is_empty() {
                result(out, &id, false, t!("Specify the contact's nickname, npub or id."));
            } else {
                let (ok, msg) = client.open_dm_by_target(target);
                result(out, &id, ok, msg);
            }
        }
        "dm_open_peer" => {
            // Abre DM direto a partir da lista de pessoas (sem ambiguidade de apelido).
            let transport = if str_arg(req, "transport") == "ble" { "ble" } else { "nostr" };
            let target = str_arg(req, "target");
            if target.is_empty() {
                result(out, &id, false, t!("Invalid contact."));
            } else {
                let source = req.get("source").and_then(|x| x.as_str()).map(|s| s.to_string());
                let key = client.open_dm_with_source(transport, target, str_arg(req, "label"), source);
                result(out, &id, true, key);
            }
        }
        "close" => {
            let room = str_arg(req, "room");
            let key = if room.is_empty() { client.active_geohash() } else { room.to_string() };
            if client.close_room(&key) {
                result(out, &id, true, t!("Conversation closed."));
            } else {
                result(out, &id, false, t!("Only private conversations can be closed."));
            }
        }
        "npub" => result(out, &id, true, t!("Your npub: {npub}", npub = client.dm_npub())),
        "who" => {
            let peers = client.mesh().peers_snapshot();
            let names: Vec<String> = peers.iter().map(|p| p.nickname.clone()).collect();
            result(out, &id, true, t!("Bluetooth ({count}): {names}", count = names.len(), names = names.join(", ")));
        }
        "relays" => {
            let g = client.inner.lock().unwrap();
            let up = g.relays.values().filter(|r| r.connected).count();
            result(out, &id, true, t!("Relays online: {up}/{total}", up = up, total = g.relays.len()));
        }
        "relay" => {
            let (ok, msg) = client.relay_command(str_arg(req, "args"));
            result(out, &id, ok, msg);
        }
        "relay_add" | "relay_remove" => {
            let url = str_arg(req, "url");
            let done = if cmd == "relay_add" { client.add_relay(url) } else { client.remove_relay(url) };
            match done {
                Ok(u) => result(out, &id, true, u),
                Err(e) => result(out, &id, false, e),
            }
        }
        "globe" => {
            // `open`: abrir a janela do globo; sem ele, só atualiza a que já está aberta.
            let open = req["open"].as_bool().unwrap_or(false);
            let mut ev = globe_event(client, open);
            ev["open"] = json!(open);
            ev["query"] = json!(str_arg(req, "query"));
            emit(out, ev);
            result(out, &id, true, "");
        }
        "globe_search" => {
            let query = str_arg(req, "query");
            let items: Vec<Value> = regions::search(query, MAX_GLOBE_RESULTS).iter().map(hit_json).collect();
            emit(out, json!({"t": "globe_results", "query": query, "items": items}));
            result(out, &id, true, "");
        }
        "globe_point" => match (req["lat"].as_f64(), req["lon"].as_f64()) {
            (Some(lat), Some(lon)) if lat.abs() <= 90.0 && lon.abs() <= 180.0 => {
                emit(out, json!({"t": "globe_point", "item": hit_json(&regions::point_hit(lat, lon))}));
                result(out, &id, true, "");
            }
            _ => result(out, &id, false, t!("Invalid coordinates.")),
        },
        "tor" => {
            let mode = str_arg(req, "mode").to_string();
            let client = client.clone();
            let out = out.clone();
            tokio::spawn(async move {
                let msg = client.set_tor_mode(if mode.is_empty() { "auto" } else { &mode }).await;
                result(&out, &id, true, msg);
            });
        }
        "pow" => match req.get("bits").and_then(|b| b.as_u64()) {
            Some(bits) if bits <= 24 => {
                client.set_pow(bits as u32);
                result(out, &id, true, t!("Proof of work: {bits} bits.", bits = bits));
            }
            _ => result(out, &id, false, t!("Use a value from 0 to 24.")),
        },
        "fav" => match client.add_fav(str_arg(req, "target")) {
            Ok(n) => result(out, &id, true, t!("Favorite added: {npub}", npub = n)),
            Err(e) => result(out, &id, false, e),
        },
        "block" => {
            let t = str_arg(req, "target");
            if t.is_empty() {
                result(out, &id, false, t!("Specify whom to block."));
            } else {
                client.block_pk(t);
                result(out, &id, true, t!("Contact blocked."));
            }
        }
        "unblock" => {
            let ok = client.unblock_pk(str_arg(req, "target"));
            result(out, &id, ok, if ok { t!("Contact unblocked.") } else { t!("Contact was not blocked.") });
        }
        "media" => {
            let mode = str_arg(req, "mode");
            if mode.is_empty() {
                let m = client.mesh();
                result(
                    out,
                    &id,
                    true,
                    t!("Media: {mode} — folder {folder}", mode = m.media_mode().as_str(), folder = m.media_dir().display()),
                );
            } else {
                let (ok, msg) = set_media(client, mode);
                result(out, &id, ok, msg);
            }
        }
        "accept" | "reject" => {
            let f = str_arg(req, "file");
            let fid = if f.is_empty() { None } else { Some(f) };
            let mesh = client.mesh();
            let (ok, msg) = if cmd == "accept" {
                mesh.accept_pending_file(fid)
            } else {
                mesh.reject_pending_file(fid)
            };
            result(out, &id, ok, msg);
        }
        "clear" => {
            let room = str_arg(req, "room");
            let key = if room.is_empty() { client.active_geohash() } else { room.to_string() };
            if let Some(r) = client.inner.lock().unwrap().rooms.get_mut(&key) {
                r.messages.clear();
            }
            emit(out, json!({"t": "cleared", "room": key}));
            result(out, &id, true, "");
        }
        "blescan" => {
            note(out, t!("Looking for BitChat devices over Bluetooth (4 s)…"));
            tokio::spawn(blescan(out.clone(), id));
        }
        "wipe" => {
            client.inner.lock().unwrap().store.wipe();
            result(out, &id, true, t!("Identity and local data erased. Restarting the core…"));
            return Flow::Quit;
        }
        "help" => result(
            out,
            &id,
            true,
            t!(
                "Commands: /mesh, /net [geohash], /j <geohash>, /tp <geohash>, /nick <name>, \
                 /dm <target> <msg>, /chat <target>, /close, /npub, /who, /relays, /relay add|remove <address>, /globe [search], /blescan, /tor [auto|on|off], \
                 /pow <bits>, /fav <npub>, /block <id>, /unblock <id>, /files [auto|ask|off], /accept, /reject, /clear"
            ),
        ),
        "quit" => {
            result(out, &id, true, "");
            return Flow::Quit;
        }
        "unknown" => result(out, &id, false, t!("Unknown command: {name} (use /help)", name = str_arg(req, "name"))),
        other => result(out, &id, false, t!("Invalid command: '{name}'", name = other)),
    }
    Flow::Continue
}

pub async fn run_ipc(client: BitChatClient, mut ui_rx: mpsc::UnboundedReceiver<UiNotification>) {
    // Escritor dedicado: se o stdout quebrar, a interface morreu → encerra.
    let (out, mut out_rx) = mpsc::unbounded_channel::<String>();
    let writer = tokio::spawn(async move {
        let mut stdout = tokio::io::stdout();
        while let Some(mut line) = out_rx.recv().await {
            line.push('\n');
            if stdout.write_all(line.as_bytes()).await.is_err() || stdout.flush().await.is_err() {
                return false;
            }
        }
        true
    });

    // Leitor de comandos em tarefa própria (linhas longas demais são descartadas).
    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<Value>();
    let out_reader = out.clone();
    tokio::spawn(async move {
        let mut reader = BufReader::new(tokio::io::stdin());
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match reader.read_until(b'\n', &mut buf).await {
                Ok(0) | Err(_) => break, // EOF: interface fechou
                Ok(_) => {}
            }
            if buf.len() > MAX_LINE_BYTES {
                note(&out_reader, t!("Command ignored: too large."));
                continue;
            }
            let line = String::from_utf8_lossy(&buf);
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            match serde_json::from_str::<Value>(line) {
                Ok(v) if v.is_object() => {
                    if cmd_tx.send(v).is_err() {
                        break;
                    }
                }
                _ => note(&out_reader, t!("Command ignored: invalid JSON.")),
            }
        }
    });

    let mut tr = Tracker { last_seq: 0, last_state: String::new() };
    emit(
        &out,
        json!({
            "t": "hello",
            "protocol": PROTOCOL_VERSION,
            "version": env!("CARGO_PKG_VERSION"),
            "os": std::env::consts::OS,
        }),
    );
    flush_messages(&client, &out, &mut tr);
    flush_state(&client, &out, &mut tr, true);

    let mut fast = tokio::time::interval(Duration::from_millis(80));
    fast.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut slow = tokio::time::interval(Duration::from_secs(2));
    slow.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut dirty = false;

    loop {
        tokio::select! {
            maybe_cmd = cmd_rx.recv() => {
                let Some(req) = maybe_cmd else { break };
                let flow = handle_command(&client, &out, &req, &mut tr);
                // Responde já com o estado novo (troca de sala, apelido…).
                flush_messages(&client, &out, &mut tr);
                flush_state(&client, &out, &mut tr, false);
                if let Flow::Quit = flow { break; }
            }
            maybe_notif = ui_rx.recv() => {
                let Some(notif) = maybe_notif else { break };
                match notif {
                    UiNotification::Redraw => dirty = true,
                    UiNotification::SystemNote(t) => note(&out, t),
                    UiNotification::IncomingDmAlert(t) => emit(&out, json!({"t": "dm_alert", "text": t})),
                    UiNotification::FileSaved(p) => emit(&out, json!({"t": "file_saved", "path": p})),
                    UiNotification::Transfer(tu) => emit(&out, json!({
                        "t": "transfer", "id": tu.id, "state": tu.state, "sent": tu.sent,
                        "total": tu.total, "name": tu.filename, "detail": tu.detail,
                    })),
                }
            }
            _ = fast.tick() => {
                // Agrupa rajadas de eventos em um único envio.
                if dirty {
                    dirty = false;
                    flush_messages(&client, &out, &mut tr);
                    flush_state(&client, &out, &mut tr, false);
                }
            }
            _ = slow.tick() => {
                // Relays, peers BLE e presença mudam sem Redraw explícito.
                flush_state(&client, &out, &mut tr, false);
            }
        }
        if writer.is_finished() {
            break;
        }
    }

    emit(&out, json!({"t": "bye"}));
    drop(out);
    // Dá tempo ao escritor de esvaziar a fila antes de sair.
    let _ = tokio::time::timeout(Duration::from_millis(300), writer).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globe_slash_command_keeps_the_whole_search() {
        let v = parse_slash("/globe  nova york ");
        assert_eq!((&v["cmd"], &v["open"], &v["query"]), (&json!("globe"), &json!(true), &json!("nova york")));
        assert_eq!(parse_slash("/globo")["query"], json!(""));
    }
}
