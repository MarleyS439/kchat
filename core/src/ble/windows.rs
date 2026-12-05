//! Transporte BLE Mesh para Windows via WinRT (`windows` crate).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::task::JoinHandle;
use windows::core::GUID;
use windows::Devices::Bluetooth::Advertisement::{
    BluetoothLEAdvertisementDataSection, BluetoothLEAdvertisementPublisher,
    BluetoothLEAdvertisementReceivedEventArgs, BluetoothLEAdvertisementWatcher,
    BluetoothLEScanningMode,
};
use windows::Devices::Bluetooth::BluetoothLEDevice;
use windows::Devices::Bluetooth::GenericAttributeProfile::{
    GattCharacteristic, GattCharacteristicProperties, GattClientCharacteristicConfigurationDescriptorValue,
    GattLocalCharacteristicParameters, GattProtectionLevel, GattServiceProvider,
    GattValueChangedEventArgs, GattWriteRequestedEventArgs,
};
use windows::Foundation::TypedEventHandler;
use windows::Storage::Streams::{DataReader, DataWriter};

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

fn parse_guid(s: &str) -> GUID {
    let u = uuid::Uuid::parse_str(s).expect("valid UUID");
    GUID::from_u128(u.as_u128())
}

struct WindowsOutbound {
    central_chars: Mutex<HashMap<u64, GattCharacteristic>>,
}

// GattCharacteristic WinRT é thread-safe (agile) em WinRT
unsafe impl Send for WindowsOutbound {}
unsafe impl Sync for WindowsOutbound {}

impl BleOutboundSink for WindowsOutbound {
    fn write_to_all(&self, data: Vec<u8>, exclude_source: Option<&str>) -> usize {
        let chars: Vec<(u64, GattCharacteristic)> = self
            .central_chars
            .lock()
            .unwrap()
            .iter()
            .map(|(k, v)| (*k, v.clone()))
            .collect();
        let mut sent = 0;
        for (addr, ch) in chars {
            let addr_str = format!("{addr:012X}");
            if exclude_source == Some(addr_str.as_str()) {
                continue;
            }
            if let Ok(writer) = DataWriter::new() {
                if writer.WriteBytes(&data).is_ok() {
                    if let Ok(buf) = writer.DetachBuffer() {
                        let _ = ch.WriteValueAsync(&buf);
                        sent += 1;
                    }
                }
            }
        }
        sent
    }

    fn connection_count(&self) -> usize {
        self.central_chars.lock().unwrap().len()
    }
}

pub async fn scan_bitchat_ble(timeout_secs: f64) -> Result<Vec<BleDeviceInfo>, String> {
    let uuid_main = parse_guid(BITCHAT_SERVICE_UUID_MAINNET);
    let uuid_test = parse_guid(BITCHAT_SERVICE_UUID_TESTNET);

    let watcher = BluetoothLEAdvertisementWatcher::new().map_err(|e| format!("WinRT Watcher: {e}"))?;
    let _ = watcher.SetScanningMode(BluetoothLEScanningMode::Active);

    let found: Arc<Mutex<HashMap<u64, BleDeviceInfo>>> = Arc::new(Mutex::new(HashMap::new()));
    let found_cb = found.clone();

    watcher
        .Received(&TypedEventHandler::<
            BluetoothLEAdvertisementWatcher,
            BluetoothLEAdvertisementReceivedEventArgs,
        >::new(move |_sender, args| {
            if let Some(args) = args {
                let addr = args.BluetoothAddress().unwrap_or(0);
                let rssi = args.RawSignalStrengthInDBm().ok();
                if let Ok(adv) = args.Advertisement() {
                    if let Ok(uuids) = adv.ServiceUuids() {
                        let mut matched = false;
                        let mut uuid_strs = Vec::new();
                        for u in uuids {
                            if u == uuid_main || u == uuid_test {
                                matched = true;
                            }
                            uuid_strs.push(format!("{:?}", u));
                        }
                        if matched {
                            let name = adv
                                .LocalName()
                                .map(|s| s.to_string_lossy())
                                .unwrap_or_else(|_| format!("{addr:012X}"));
                            found_cb.lock().unwrap().insert(
                                addr,
                                BleDeviceInfo {
                                    address: format!("{addr:012X}"),
                                    name,
                                    rssi,
                                    uuids: uuid_strs,
                                },
                            );
                        }
                    }
                }
            }
            Ok(())
        }))
        .map_err(|e| format!("Watcher Received: {e}"))?;

    watcher.Start().map_err(|e| format!("Watcher Start: {e}"))?;
    tokio::time::sleep(Duration::from_secs_f64(timeout_secs.max(1.0))).await;
    let _ = watcher.Stop();

    Ok(found.lock().unwrap().values().cloned().collect())
}

pub struct WindowsBleRunner {
    stop_tx: tokio::sync::watch::Sender<bool>,
    task: Option<JoinHandle<()>>,
}

impl WindowsBleRunner {
    pub fn start(mesh: BleMeshHandle) -> Self {
        let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
        let task = tokio::spawn(async move {
            if let Err(e) = run_windows_ble(mesh.clone(), stop_rx).await {
                mesh.emit(MeshEvent::Status(t!("BLE Windows error: {err}", err = e)));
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

impl Drop for WindowsBleRunner {
    fn drop(&mut self) {
        self.stop();
    }
}

async fn run_windows_ble(
    mesh: BleMeshHandle,
    mut stop_rx: tokio::sync::watch::Receiver<bool>,
) -> Result<(), String> {
    let uuid_main = parse_guid(BITCHAT_SERVICE_UUID_MAINNET);
    let uuid_test = parse_guid(BITCHAT_SERVICE_UUID_TESTNET);
    let char_uuid = parse_guid(BITCHAT_CHAR_UUID);

    let outbound = Arc::new(WindowsOutbound {
        central_chars: Mutex::new(HashMap::new()),
    });
    mesh.set_outbound(outbound.clone());

    // Tenta iniciar GATT Server (Peripheral) no Windows
    if let Ok(op) = GattServiceProvider::CreateAsync(uuid_main) {
        if let Ok(result) = op.get() {
            if let Ok(provider) = result.ServiceProvider() {
                if let Ok(params) = GattLocalCharacteristicParameters::new() {
                    let _ = params.SetCharacteristicProperties(
                        GattCharacteristicProperties::Read
                            | GattCharacteristicProperties::Write
                            | GattCharacteristicProperties::WriteWithoutResponse
                            | GattCharacteristicProperties::Notify,
                    );
                    let _ = params.SetWriteProtectionLevel(GattProtectionLevel::Plain);
                    if let Ok(svc) = provider.Service() {
                        if let Ok(cop) = svc.CreateCharacteristicAsync(char_uuid, &params) {
                            if let Ok(cres) = cop.get() {
                                if let Ok(local_char) = cres.Characteristic() {
                                    let mesh_w = mesh.clone();
                                    let _ = local_char.WriteRequested(&TypedEventHandler::<
                                        _,
                                        GattWriteRequestedEventArgs,
                                    >::new(
                                        move |_s, args| {
                                            if let Some(args) = args {
                                                if let Ok(def) = args.GetDeferral() {
                                                    if let Ok(req_op) = args.GetRequestAsync() {
                                                        if let Ok(req) = req_op.get() {
                                                            if let Ok(buf) = req.Value() {
                                                                if let Ok(reader) = DataReader::FromBuffer(&buf) {
                                                                    let len = reader.UnconsumedBufferLength().unwrap_or(0) as usize;
                                                                    let mut bytes = vec![0u8; len];
                                                                    if reader.ReadBytes(&mut bytes).is_ok() {
                                                                        mesh_w.handle_raw_packet(&bytes, Some(LOCAL_GATT_SOURCE));
                                                                    }
                                                                }
                                                            }
                                                            let _ = req.Respond();
                                                        }
                                                    }
                                                    let _ = def.Complete();
                                                }
                                            }
                                            Ok(())
                                        },
                                    ));
                                }
                            }
                        }
                    }
                }
                let _ = provider.StartAdvertising();
                mesh.emit(MeshEvent::Status(t!("WinRT GATT server started.").to_string()));
            }
        }
    }

    let _publisher = BluetoothLEAdvertisementPublisher::new().ok().map(|p| {
        if let Ok(adv) = p.Advertisement() {
            let _ = adv.SetLocalName(&"BitChat".into());
            let _ = adv.DataSections().and_then(|s| {
                let sec = BluetoothLEAdvertisementDataSection::new()?;
                s.Append(&sec)
            });
        }
        let _ = p.Start();
        p
    });

    let watcher = BluetoothLEAdvertisementWatcher::new().map_err(|e| format!("WinRT Watcher: {e}"))?;
    let _ = watcher.SetScanningMode(BluetoothLEScanningMode::Active);
    let (addr_tx, mut addr_rx) = mpsc::unbounded_channel::<u64>();

    watcher
        .Received(&TypedEventHandler::<
            BluetoothLEAdvertisementWatcher,
            BluetoothLEAdvertisementReceivedEventArgs,
        >::new(move |_sender, args| {
            if let Some(args) = args {
                if let Ok(adv) = args.Advertisement() {
                    if let Ok(uuids) = adv.ServiceUuids() {
                        if uuids.into_iter().any(|u| u == uuid_main || u == uuid_test) {
                            if let Ok(addr) = args.BluetoothAddress() {
                                let _ = addr_tx.send(addr);
                            }
                        }
                    }
                }
            }
            Ok(())
        }))
        .map_err(|e| format!("Watcher Received: {e}"))?;

    watcher.Start().map_err(|e| format!("Watcher Start: {e}"))?;
    mesh.emit(MeshEvent::Status(t!("WinRT BLE scanner active (#mesh).").to_string()));

    let mut announce_tick = tokio::time::interval(Duration::from_secs(12));

    loop {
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
            Some(addr) = addr_rx.recv() => {
                if outbound.central_chars.lock().unwrap().contains_key(&addr) {
                    continue;
                }
                if let Ok(op) = BluetoothLEDevice::FromBluetoothAddressAsync(addr) {
                    if let Ok(dev) = op.get() {
                        if let Ok(svcs_op) = dev.GetGattServicesAsync() {
                            if let Ok(svcs_res) = svcs_op.get() {
                                if let Ok(svcs) = svcs_res.Services() {
                                    for svc in svcs {
                                        let suuid = svc.Uuid().unwrap_or_default();
                                        if suuid == uuid_main || suuid == uuid_test {
                                            if let Ok(ch_op) = svc.GetCharacteristicsForUuidAsync(char_uuid) {
                                                if let Ok(ch_res) = ch_op.get() {
                                                    if let Ok(chs) = ch_res.Characteristics() {
                                                        if let Ok(ch) = chs.GetAt(0) {
                                                            let _ = ch.WriteClientCharacteristicConfigurationDescriptorAsync(
                                                                GattClientCharacteristicConfigurationDescriptorValue::Notify,
                                                            );
                                                            let mesh_rx = mesh.clone();
                                                            let addr_str = format!("{addr:012X}");
                                                            let _ = ch.ValueChanged(&TypedEventHandler::<
                                                                GattCharacteristic,
                                                                GattValueChangedEventArgs,
                                                            >::new(
                                                                move |_c, vargs| {
                                                                    if let Some(vargs) = vargs {
                                                                        if let Ok(buf) = vargs.CharacteristicValue() {
                                                                            if let Ok(reader) = DataReader::FromBuffer(&buf) {
                                                                                let len = reader.UnconsumedBufferLength().unwrap_or(0) as usize;
                                                                                let mut bytes = vec![0u8; len];
                                                                                if reader.ReadBytes(&mut bytes).is_ok() {
                                                                                    mesh_rx.handle_raw_packet(&bytes, Some(&addr_str));
                                                                                }
                                                                            }
                                                                        }
                                                                    }
                                                                    Ok(())
                                                                },
                                                            ));
                                                            outbound.central_chars.lock().unwrap().insert(addr, ch);
                                                            mesh.emit(MeshEvent::Status(t!(
                                                                "Connected to BLE peer {address}",
                                                                address = format!("{addr:012X}")
                                                            )));
                                                            let wire = mesh.build_announce_wire();
                                                            outbound.write_to_all(wire, None);
                                                            break;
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
            }
        }
    }

    let _ = watcher.Stop();
    Ok(())
}
