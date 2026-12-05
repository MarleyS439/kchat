//! Transporte BLE Mesh para Linux usando `bluer` (BlueZ via D-Bus puro em Rust).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bluer::adv::{Advertisement, AdvertisementHandle, Type as AdvType};
use bluer::gatt::local::{
    characteristic_control, Application, Characteristic, CharacteristicControlEvent,
    CharacteristicNotify, CharacteristicNotifyMethod, CharacteristicRead, CharacteristicWrite,
    CharacteristicWriteMethod, Service,
};
use bluer::gatt::remote::{Characteristic as RemoteChar, CharacteristicWriteRequest};
use bluer::gatt::WriteOp;
use bluer::{Adapter, Address, DiscoveryFilter, DiscoveryTransport, Session};
use futures_util::StreamExt;
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::ble::{BleMeshHandle, BleOutboundSink, MeshEvent, LOCAL_GATT_SOURCE};
use crate::packet::{
    BITCHAT_CHAR_UUID, BITCHAT_SERVICE_UUID_MAINNET, BITCHAT_SERVICE_UUID_TESTNET,
};

#[derive(Debug, Clone)]
pub struct BleDeviceInfo {
    pub address: String,
    pub name: String,
    pub rssi: Option<i16>,
    pub uuids: Vec<String>,
}

struct LinuxOutbound {
    central_chars: Mutex<HashMap<String, RemoteChar>>,
    local_txs: Mutex<Vec<mpsc::UnboundedSender<Vec<u8>>>>,
    rt: tokio::runtime::Handle,
}

impl BleOutboundSink for LinuxOutbound {
    fn write_to_all(&self, data: Vec<u8>, exclude_source: Option<&str>) -> usize {
        let mut sent = 0;

        if exclude_source != Some(LOCAL_GATT_SOURCE) {
            let mut txs = self.local_txs.lock().unwrap();
            txs.retain(|tx| tx.send(data.clone()).is_ok());
            sent += txs.len();
        }

        let chars: Vec<(String, RemoteChar)> = {
            self.central_chars
                .lock()
                .unwrap()
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()
        };

        for (addr, ch) in chars {
            if exclude_source == Some(addr.as_str()) {
                continue;
            }
            let payload = data.clone();
            self.rt.spawn(async move {
                let req = CharacteristicWriteRequest {
                    op_type: WriteOp::Command,
                    ..Default::default()
                };
                if ch.write_ext(&payload, &req).await.is_err() {
                    let _ = ch.write(&payload).await;
                }
            });
            sent += 1;
        }
        sent
    }

    fn connection_count(&self) -> usize {
        let central = self.central_chars.lock().unwrap().len();
        let local = self.local_txs.lock().unwrap().len();
        central + local
    }
}

pub async fn scan_bitchat_ble(timeout_secs: f64) -> Result<Vec<BleDeviceInfo>, String> {
    let session = Session::new().await.map_err(|e| format!("D-Bus/BlueZ: {e}"))?;
    let adapter = session
        .default_adapter()
        .await
        .map_err(|e| t!("Bluetooth adapter missing: {err}", err = e))?;
    adapter
        .set_powered(true)
        .await
        .map_err(|e| t!("Error powering on the adapter: {err}", err = e))?;

    let uuid_main = Uuid::parse_str(BITCHAT_SERVICE_UUID_MAINNET).unwrap();
    let uuid_test = Uuid::parse_str(BITCHAT_SERVICE_UUID_TESTNET).unwrap();

    let _ = adapter
        .set_discovery_filter(DiscoveryFilter {
            transport: DiscoveryTransport::Le,
            ..Default::default()
        })
        .await;

    let mut found: HashMap<Address, BleDeviceInfo> = HashMap::new();

    // Verifica dispositivos já conhecidos no BlueZ
    if let Ok(addrs) = adapter.device_addresses().await {
        for addr in addrs {
            if let Some(info) = inspect_bitchat_device(&adapter, addr, uuid_main, uuid_test).await {
                found.insert(addr, info);
            }
        }
    }

    let mut events = adapter
        .discover_devices_with_changes()
        .await
        .map_err(|e| t!("Failed to start the BLE scan: {err}", err = e))?;

    let deadline = tokio::time::Instant::now() + Duration::from_secs_f64(timeout_secs.max(1.0));
    while tokio::time::Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(remaining, events.next()).await {
            Ok(Some(bluer::AdapterEvent::DeviceAdded(addr))) => {
                if let Some(info) = inspect_bitchat_device(&adapter, addr, uuid_main, uuid_test).await {
                    found.insert(addr, info);
                }
            }
            Ok(Some(_)) => {}
            Ok(None) | Err(_) => break,
        }
    }

    Ok(found.into_values().collect())
}

async fn inspect_bitchat_device(
    adapter: &Adapter,
    addr: Address,
    uuid_main: Uuid,
    uuid_test: Uuid,
) -> Option<BleDeviceInfo> {
    let dev = adapter.device(addr).ok()?;
    let uuids = dev.uuids().await.ok().flatten().unwrap_or_default();
    if !uuids.iter().any(|u| *u == uuid_main || *u == uuid_test) {
        return None;
    }
    let name = dev.alias().await.ok().unwrap_or_else(|| addr.to_string());
    let rssi = dev.rssi().await.ok().flatten();
    Some(BleDeviceInfo {
        address: addr.to_string(),
        name,
        rssi,
        uuids: uuids.into_iter().map(|u| u.to_string()).collect(),
    })
}

pub struct LinuxBleRunner {
    stop_tx: tokio::sync::watch::Sender<bool>,
    task: Option<JoinHandle<()>>,
}

impl LinuxBleRunner {
    pub fn start(mesh: BleMeshHandle) -> Self {
        let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
        let task = tokio::spawn(async move {
            if let Err(e) = run_ble_loop(mesh.clone(), stop_rx).await {
                mesh.emit(MeshEvent::Status(t!("BLE BlueZ error: {err}", err = e)));
            }
        });
        Self {
            stop_tx,
            task: Some(task),
        }
    }

    pub fn stop(&mut self) {
        let _ = self.stop_tx.send(true);
        if let Some(t) = self.task.take() {
            t.abort();
        }
    }
}

impl Drop for LinuxBleRunner {
    fn drop(&mut self) {
        self.stop();
    }
}

async fn start_advertising(adapter: &Adapter, uuid_main: Uuid, nick: &str) -> Option<AdvertisementHandle> {
    let mut service_uuids = BTreeSet::new();
    service_uuids.insert(uuid_main);
    let short_nick: String = nick.chars().take(12).collect();
    let adv = Advertisement {
        advertisement_type: AdvType::Peripheral,
        service_uuids,
        local_name: if short_nick.is_empty() { None } else { Some(short_nick) },
        ..Default::default()
    };
    adapter.advertise(adv).await.ok()
}

async fn run_ble_loop(
    mesh: BleMeshHandle,
    mut stop_rx: tokio::sync::watch::Receiver<bool>,
) -> Result<(), String> {
    let session = Session::new().await.map_err(|e| format!("D-Bus/BlueZ: {e}"))?;
    let adapter = session
        .default_adapter()
        .await
        .map_err(|e| t!("Bluetooth adapter not found: {err}", err = e))?;
    adapter
        .set_powered(true)
        .await
        .map_err(|e| t!("Failed to power on the adapter: {err}", err = e))?;

    let uuid_main = Uuid::parse_str(BITCHAT_SERVICE_UUID_MAINNET).unwrap();
    let uuid_test = Uuid::parse_str(BITCHAT_SERVICE_UUID_TESTNET).unwrap();
    let char_uuid = Uuid::parse_str(BITCHAT_CHAR_UUID).unwrap();

    let outbound = Arc::new(LinuxOutbound {
        central_chars: Mutex::new(HashMap::new()),
        local_txs: Mutex::new(Vec::new()),
        rt: tokio::runtime::Handle::current(),
    });
    mesh.set_outbound(outbound.clone());

    // Configura GATT Server local (Peripheral) idêntico ao kbitchat Python
    let (char_ctrl, char_handle) = characteristic_control();
    let mesh_rx = mesh.clone();
    // Escritas longas (Prepare/Execute Write) chegam em partes com offset:
    // remontamos por dispositivo antes de decodificar.
    let long_writes: Arc<Mutex<HashMap<String, Vec<u8>>>> = Arc::new(Mutex::new(HashMap::new()));

    let app = Application {
        services: vec![Service {
            uuid: uuid_main,
            primary: true,
            characteristics: vec![Characteristic {
                uuid: char_uuid,
                read: Some(CharacteristicRead {
                    read: true,
                    fun: Box::new(|_req| Box::pin(async move { Ok(Vec::new()) })),
                    ..Default::default()
                }),
                write: Some(CharacteristicWrite {
                    write: true,
                    write_without_response: true,
                    method: CharacteristicWriteMethod::Fun(Box::new(move |new_value, req| {
                        let m = mesh_rx.clone();
                        let lw = long_writes.clone();
                        Box::pin(async move {
                            let dev = req.device_address.to_string();
                            dlog!(
                                "GATT write de {dev}: {}B offset={} op={:?} mtu={} head={}",
                                new_value.len(), req.offset, req.op_type, req.mtu,
                                crate::debuglog::head(&new_value)
                            );
                            let complete: Option<Vec<u8>> = {
                                let mut bufs = lw.lock().unwrap();
                                if req.offset == 0 {
                                    if crate::packet::BitchatPacket::decode(&new_value).is_some() {
                                        bufs.remove(&dev);
                                        Some(new_value)
                                    } else {
                                        // Pode ser o início de uma escrita longa: guarda e espera o resto.
                                        bufs.insert(dev.clone(), new_value);
                                        None
                                    }
                                } else {
                                    match bufs.get_mut(&dev) {
                                        Some(buf) if buf.len() == req.offset as usize => {
                                            buf.extend_from_slice(&new_value);
                                            if crate::packet::BitchatPacket::decode(buf).is_some() {
                                                dlog!("GATT escrita longa de {dev} remontada: {}B", buf.len());
                                                bufs.remove(&dev)
                                            } else if buf.len() > 64 * 1024 {
                                                bufs.remove(&dev);
                                                None
                                            } else {
                                                None
                                            }
                                        }
                                        _ => {
                                            dlog!("GATT parte fora de ordem de {dev} (offset={}) descartada", req.offset);
                                            bufs.remove(&dev);
                                            None
                                        }
                                    }
                                }
                            };
                            if let Some(packet) = complete {
                                m.handle_raw_packet(&packet, Some(LOCAL_GATT_SOURCE));
                            } else if req.offset == 0 {
                                // Valor isolado que não decodifica: entrega mesmo assim para
                                // diagnóstico/aviso (o decodificador registra o motivo).
                                let snapshot = lw.lock().unwrap().get(&dev).cloned();
                                if let Some(v) = snapshot {
                                    if req.op_type != WriteOp::Request {
                                        lw.lock().unwrap().remove(&dev);
                                        m.handle_raw_packet(&v, Some(LOCAL_GATT_SOURCE));
                                    }
                                }
                            }
                            Ok(())
                        })
                    })),
                    ..Default::default()
                }),
                notify: Some(CharacteristicNotify {
                    notify: true,
                    method: CharacteristicNotifyMethod::Io,
                    ..Default::default()
                }),
                control_handle: char_handle,
                ..Default::default()
            }],
            ..Default::default()
        }],
        ..Default::default()
    };

    let _gatt_handle = adapter
        .serve_gatt_application(app)
        .await
        .map_err(|e| t!("GATT server failure: {err}", err = e))?;

    // Task para gerenciar notificações do GATT Server local (suporta múltiplos subscribers)
    let outbound_notif = outbound.clone();
    let mesh_notif = mesh.clone();
    tokio::spawn(async move {
        let mut ctrl = char_ctrl;
        while let Some(ev) = ctrl.next().await {
            if let CharacteristicControlEvent::Notify(mut notifier) = ev {
                let mtu = notifier.mtu();
                dlog!("Peer assinou nosso GATT (notify), MTU={mtu}");
                let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
                outbound_notif.local_txs.lock().unwrap().push(tx);
                mesh_notif.emit(MeshEvent::Status(
                    t!("Peer connected to our local GATT (Peripheral).").to_string(),
                ));

                let announce = mesh_notif.build_announce_wire();
                let _ = notifier.write_all(&announce).await;

                tokio::spawn(async move {
                    while let Some(data) = rx.recv().await {
                        if data.len() > mtu {
                            // Notificação maior que o MTU não cabe: descarta só este pacote
                            // (antes, a falha derrubava a assinatura inteira).
                            dlog!("TX notify descartado: {}B > MTU {mtu}", data.len());
                            continue;
                        }
                        if let Err(e) = notifier.write_all(&data).await {
                            dlog!("TX notify falhou ({}B): {e} — assinante removido", data.len());
                            break;
                        }
                    }
                });
            }
        }
    });

    let mut adv_handle = start_advertising(&adapter, uuid_main, &mesh.get_nick()).await;
    if adv_handle.is_some() {
        mesh.emit(MeshEvent::Status(
            t!("Peripheral GATT + Advertising #mesh active (BlueZ Rust).").to_string(),
        ));
    }

    let mut connecting: HashSet<String> = HashSet::new();
    let mut announce_tick = tokio::time::interval(Duration::from_secs(20));

    loop {
        if *stop_rx.borrow() {
            break;
        }

        tokio::select! {
            _ = stop_rx.changed() => {
                if *stop_rx.borrow() {
                    break;
                }
            }
            _ = announce_tick.tick() => {
                if mesh.has_connections() {
                    let wire = mesh.build_announce_wire();
                    outbound.write_to_all(wire, None);
                }
            }
            _ = tokio::time::sleep(Duration::from_secs(5)) => {
                mesh.sweep_fragments();
                // Se já temos conexões ativas (Central ou Peripheral) ou transferência fragmentada, não faz scan BLE
                if mesh.has_connections() || mesh.has_active_fragments() {
                    if !outbound.central_chars.lock().unwrap().is_empty() {
                        adv_handle.take();
                    }
                    continue;
                }

                // Coleta candidatos já em cache no BlueZ + burst scan (3s)
                let mut candidates: Vec<Address> = Vec::new();
                let mut seen_cand: HashSet<Address> = HashSet::new();

                if let Ok(addrs) = adapter.device_addresses().await {
                    for addr in addrs {
                        if inspect_bitchat_device(&adapter, addr, uuid_main, uuid_test).await.is_some()
                            && seen_cand.insert(addr)
                        {
                            candidates.push(addr);
                        }
                    }
                }

                // Pausa advertising antes do scan
                adv_handle.take();
                let _ = adapter
                    .set_discovery_filter(DiscoveryFilter {
                        transport: DiscoveryTransport::Le,
                        ..Default::default()
                    })
                    .await;

                if let Ok(mut events) = adapter.discover_devices_with_changes().await {
                    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
                    while tokio::time::Instant::now() < deadline {
                        let rem = deadline.saturating_duration_since(tokio::time::Instant::now());
                        match tokio::time::timeout(rem, events.next()).await {
                            Ok(Some(bluer::AdapterEvent::DeviceAdded(addr))) => {
                                if inspect_bitchat_device(&adapter, addr, uuid_main, uuid_test).await.is_some()
                                    && seen_cand.insert(addr)
                                {
                                    candidates.push(addr);
                                }
                            }
                            Ok(Some(_)) => {}
                            Ok(None) | Err(_) => break,
                        }
                    }
                }

                for addr in candidates {
                    let addr_str = addr.to_string();
                    if outbound.central_chars.lock().unwrap().contains_key(&addr_str)
                        || connecting.contains(&addr_str)
                    {
                        continue;
                    }
                    connecting.insert(addr_str.clone());
                    tokio::time::sleep(Duration::from_millis(150)).await;

                    if let Ok(dev) = adapter.device(addr) {
                        let connect_res = tokio::time::timeout(Duration::from_secs(8), dev.connect()).await;
                        if matches!(connect_res, Ok(Ok(()))) {
                            // Aguarda BlueZ concluir resolução de serviços GATT
                            let mut resolved = dev.is_services_resolved().await.unwrap_or(false);
                            if !resolved {
                                for _ in 0..25 {
                                    tokio::time::sleep(Duration::from_millis(150)).await;
                                    if dev.is_services_resolved().await.unwrap_or(false) {
                                        resolved = true;
                                        break;
                                    }
                                }
                            }
                            if !resolved {
                                mesh.emit(MeshEvent::Status(t!(
                                    "⚠ Timeout waiting for GATT services from {address}",
                                    address = addr_str
                                )));
                            } else if let Some(ch) = find_bitchat_char(&dev, uuid_main, uuid_test, char_uuid).await {
                                if let Ok(notify_stream) = ch.notify().await {
                                    outbound.central_chars.lock().unwrap().insert(addr_str.clone(), ch.clone());
                                    mesh.emit(MeshEvent::Status(t!(
                                        "Connected to BLE peer {address}",
                                        address = addr_str
                                    )));
                                    let announce = mesh.build_announce_wire();
                                    let req = CharacteristicWriteRequest {
                                        op_type: WriteOp::Command,
                                        ..Default::default()
                                    };
                                    if ch.write_ext(&announce, &req).await.is_err() {
                                        let _ = ch.write(&announce).await;
                                    }

                                    let mesh_peer = mesh.clone();
                                    let outbound_peer = outbound.clone();
                                    let addr_owned = addr_str.clone();
                                    tokio::spawn(async move {
                                        tokio::pin!(notify_stream);
                                        while let Some(data) = notify_stream.next().await {
                                            dlog!("Notify de {addr_owned}: {}B head={}", data.len(), crate::debuglog::head(&data));
                                            mesh_peer.handle_raw_packet(&data, Some(&addr_owned));
                                        }
                                        outbound_peer.central_chars.lock().unwrap().remove(&addr_owned);
                                        mesh_peer.emit(MeshEvent::Status(t!(
                                            "BLE peer disconnected: {address}",
                                            address = addr_owned
                                        )));
                                    });
                                } else {
                                    mesh.emit(MeshEvent::Status(t!(
                                        "⚠ Failed to subscribe to Notify on {address}",
                                        address = addr_str
                                    )));
                                }
                            } else {
                                mesh.emit(MeshEvent::Status(t!(
                                    "⚠ BitChat characteristic not found on {address}",
                                    address = addr_str
                                )));
                            }
                        }
                    }
                    connecting.remove(&addr_str);
                }

                // Se não temos conexões ativas, reativa Advertising para aceitar conexão Peripheral
                if !mesh.has_connections() && adv_handle.is_none() {
                    adv_handle = start_advertising(&adapter, uuid_main, &mesh.get_nick()).await;
                }
            }
        }
    }

    Ok(())
}

async fn find_bitchat_char(
    dev: &bluer::Device,
    uuid_main: Uuid,
    uuid_test: Uuid,
    char_uuid: Uuid,
) -> Option<RemoteChar> {
    let services = dev.services().await.ok()?;
    for svc in services {
        let suuid = svc.uuid().await.ok()?;
        if suuid == uuid_main || suuid == uuid_test {
            let chars = svc.characteristics().await.ok()?;
            for ch in chars {
                if ch.uuid().await.ok() == Some(char_uuid) {
                    return Some(ch);
                }
            }
        }
    }
    None
}
