//! Núcleo do KChat (BitChat: BLE Mesh + Nostr Geohash).
//!
//! * `kchat-core`          → chat no terminal (TUI) — o `kchat --no-ui` chama isto
//! * `kchat-core --ipc`    → sem terminal, para a interface gráfica (JSON Lines)
//! * `kchat-core --probe`  → diagnóstico de relays e Bluetooth

#[macro_use]
mod i18n;
#[macro_use]
mod debuglog;
mod ble;
mod crypto_nostr;
mod geohash;
mod globe;
mod ipc;
mod noise_xx;
mod nostr_client;
mod nostr_dm;
mod packet;
mod regions;
mod socks5;
mod tui;

use tokio::sync::mpsc;

use crate::nostr_client::BitChatClient;

/// Código de saída quando outra instância (interface ou terminal) já está aberta.
const EXIT_ALREADY_RUNNING: i32 = 3;

/// Garante uma única instância por usuário: interface e terminal usam o mesmo
/// adaptador Bluetooth e a mesma identidade, e brigariam entre si.
fn acquire_instance_lock() -> Result<std::fs::File, String> {
    let dir = nostr_client::default_data_dir();
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join(".instance.lock");
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|e| t!("could not create {path}: {err}", path = path.display(), err = e))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(std::fs::TryLockError::WouldBlock) => Err(t!(
            "KChat is already open (in the graphical interface or in another terminal). \
             Close the other window before opening this one."
        )
        .to_string()),
        Err(std::fs::TryLockError::Error(e)) => {
            // Sistema de arquivos sem suporte a trava: segue sem ela.
            eprintln!("{}", t!("Warning: instance lock unavailable ({err}).", err = e));
            Ok(file)
        }
    }
}

fn print_help() {
    println!("{}", t!("KChat — chat over Bluetooth (BitChat mesh) and the internet (Nostr geohash)"));
    println!();
    println!("{}", t!("Usage:"));
    println!("{}", t!("  kchat                       opens the graphical interface"));
    println!("{}", t!("  kchat --no-ui [channel]     terminal chat (channel: mesh or a geohash, e.g. 6g)"));
    println!("{}", t!("  kchat --probe               tests internet relays and looks for Bluetooth devices"));
    println!("{}", t!("  kchat --version             shows the version"));
    println!();
    println!("{}", t!("In the terminal, type /help to see the commands. Tab switches rooms, Ctrl+C quits."));
}

#[tokio::main]
async fn main() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    debuglog::init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut initial_channel: Option<String> = None;
    let mut probe = false;
    let mut ipc_mode = false;
    let mut unknown: Vec<String> = Vec::new();

    for arg in args {
        match arg.as_str() {
            "--probe" => probe = true,
            "--ipc" => ipc_mode = true,
            // Modo terminal é o padrão do núcleo; aceitos por compatibilidade com o lançador.
            "--no-ui" | "--no-iu" | "--tui" | "--terminal" => {}
            "--version" | "-V" => {
                println!(
                    "{}",
                    t!("KChat {version} (core, IPC protocol {protocol})", version = env!("CARGO_PKG_VERSION"), protocol = ipc::PROTOCOL_VERSION)
                );
                return;
            }
            "--help" | "-h" => {
                print_help();
                return;
            }
            // Undocumented: prints the built-in globe data as JSON (tools/screenshots.sh).
            "--globe-json" => {
                println!("{}", ipc::offline_globe_json());
                return;
            }
            other if !other.starts_with('-') => {
                initial_channel = Some(other.to_string());
            }
            other => unknown.push(other.to_string()),
        }
    }

    if !unknown.is_empty() {
        eprintln!("{}\n", t!("Unknown option: {options}", options = unknown.join(" ")));
        print_help();
        std::process::exit(2);
    }

    if probe {
        run_probe().await;
        return;
    }

    // Mantido aberto até o fim do processo (a trava some quando ele termina).
    let _instance_lock = match acquire_instance_lock() {
        Ok(f) => f,
        Err(msg) => {
            if ipc_mode {
                println!("{}", serde_json::json!({"t": "fatal", "code": "already_running", "text": msg}));
            } else {
                eprintln!("{msg}");
            }
            std::process::exit(EXIT_ALREADY_RUNNING);
        }
    };

    let (ui_tx, ui_rx) = mpsc::unbounded_channel();
    let (client, mesh_rx) = BitChatClient::new(initial_channel, ui_tx);
    client.start(mesh_rx);

    let mut code = 0;
    if ipc_mode {
        ipc::run_ipc(client.clone(), ui_rx).await;
    } else if let Err(e) = tui::run_tui(client.clone(), ui_rx).await {
        eprintln!("{}", t!("Terminal mode error: {err}", err = e));
        if !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
            eprintln!("{}", t!("Terminal mode needs an interactive terminal (use: kchat --no-ui in a terminal)."));
        }
        code = 1;
    }
    client.stop();
    // Tarefas de rede/BLE em segundo plano não devem segurar o processo.
    std::process::exit(code);
}

async fn run_probe() {
    println!("KChat --probe:");
    let georelays = geohash::load_georelays();
    let selected = geohash::select_relays_for_geohash("6g", &georelays, 6);
    println!("{}", t!("Built-in GeoRelays: {count}", count = georelays.len()));
    println!("{}", t!("Relays selected for #6g: {relays}", relays = selected.join(", ")));

    #[cfg(target_os = "linux")]
    match ble::linux::scan_bitchat_ble(4.0).await {
        Ok(devs) => println!("{}", t!("BitChat BLE devices found: {count}", count = devs.len())),
        Err(e) => println!("{}", t!("BLE probe error: {err}", err = e)),
    }
    #[cfg(target_os = "windows")]
    match ble::windows::scan_bitchat_ble(4.0).await {
        Ok(devs) => println!("{}", t!("BitChat BLE devices found: {count}", count = devs.len())),
        Err(e) => println!("{}", t!("BLE probe error: {err}", err = e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto_nostr::{
        build_signed_event, leading_zero_bits, pubkey_from_seckey, schnorr_sign, schnorr_verify,
        verify_event, NostrIdentity,
    };
    use crate::geohash::{
        decode, encode, load_georelays, select_relays_for_geohash, DEFAULT_LAT, DEFAULT_LON,
    };
    use crate::noise_xx::{
        decode_file_packet, decode_private_message_payload, encode_private_message_payload,
        NoiseXXHandshake, NOISE_PAYLOAD_FILE_TRANSFER,
    };
    use crate::nostr_dm::{create_private_envelope, decode_npub, encode_npub, open_private_envelope};
    use crate::packet::{
        decode_announcement_tlv, encode_announcement_tlv, verify_packet_signature, BitchatPacket,
        MeshIdentity, MSG_MESSAGE,
    };
    use x25519_dalek::StaticSecret;

    #[test]
    fn test_bip340_official_vector_0() {
        let seckey: [u8; 32] = hex::decode(
            "0000000000000000000000000000000000000000000000000000000000000003",
        )
        .unwrap()
        .try_into()
        .unwrap();
        let pub_expected = "f9308a019258c31049344f85f89d5229b531c845836f99b08601f113bce036f9";
        let aux = [0u8; 32];
        let msg = [0u8; 32];
        let sig_expected = "e907831f80848d1069a5371b402410364bdf1c5f8307b0084c55f1ce2dca821525f66a4a85ea8b71e482a74f382d2ce5ebeee8fdb2172f477df4900d310536c0";

        let pub_bytes = pubkey_from_seckey(&seckey).unwrap();
        assert_eq!(hex::encode(pub_bytes), pub_expected);
        let sig = schnorr_sign(&msg, &seckey, Some(&aux)).unwrap();
        assert_eq!(hex::encode(sig), sig_expected);
        assert!(schnorr_verify(&msg, &pub_bytes, &sig));
        let mut bad_msg = msg;
        bad_msg[0] = 0x01;
        assert!(!schnorr_verify(&bad_msg, &pub_bytes, &sig));
    }

    #[test]
    fn test_nostr_event_and_pow() {
        let seed = [0x11_u8; 32];
        let id_a = NostrIdentity::from_seed(&seed, "u4pru").unwrap();
        let id_b = NostrIdentity::from_seed(&seed, "u4pr").unwrap();
        assert_ne!(id_a.pubkey_hex, id_b.pubkey_hex);

        let ev = build_signed_event(
            &id_a,
            20000,
            vec![
                vec!["g".to_string(), "u4pru".to_string()],
                vec!["n".to_string(), "alice".to_string()],
            ],
            "hello bitchat!",
            None,
            8,
            2.0,
        )
        .unwrap();
        assert!(verify_event(&ev));
        let id_bytes = hex::decode(&ev.id).unwrap();
        assert!(leading_zero_bits(&id_bytes) >= 8);
        assert!(ev.tags.iter().any(|t| t.first().map(|s| s.as_str()) == Some("nonce")));
    }

    #[test]
    fn test_geohash_and_relays() {
        let gh = encode(DEFAULT_LAT, DEFAULT_LON, 5);
        let (lat, lon) = decode(&gh);
        assert!((lat - DEFAULT_LAT).abs() < 0.05);
        assert!((lon - DEFAULT_LON).abs() < 0.05);

        let georelays = load_georelays();
        assert!(georelays.len() > 100);
        let selected = select_relays_for_geohash(&gh, &georelays, 4);
        assert!(selected.iter().any(|u| u == "wss://relay.damus.io"));
        assert!(selected.iter().any(|u| u == "wss://bitchat.nostr1.com"));
        assert!(selected.len() >= 6);
    }

    #[test]
    fn test_ble_mesh_packet_and_tlv() {
        let seed = [0x22_u8; 32];
        let ident = MeshIdentity::from_seed(&seed);
        let tlv = encode_announcement_tlv("alice", &ident.noise_pub_bytes, &ident.signing_pub_bytes);
        let (nick, n_pub, s_pub) = decode_announcement_tlv(&tlv).unwrap();
        assert_eq!(nick, "alice");
        assert_eq!(n_pub, ident.noise_pub_bytes);
        assert_eq!(s_pub, ident.signing_pub_bytes);

        let pkt = BitchatPacket::new(
            MSG_MESSAGE,
            ident.peer_id,
            b"hi over mesh!".to_vec(),
            1700000000000,
        );
        let wire = pkt.encode(Some(&ident.signing_priv), false);
        let mut decoded = BitchatPacket::decode(&wire).unwrap();
        assert_eq!(decoded.msg_type, MSG_MESSAGE);
        assert_eq!(String::from_utf8_lossy(&decoded.payload), "hi over mesh!");
        decoded.ttl = 5;
        assert!(verify_packet_signature(&ident.signing_pub_bytes, &decoded));
    }

    #[test]
    fn test_noise_xx_handshake_and_dm() {
        let alice_s = StaticSecret::random_from_rng(rand::rngs::OsRng);
        let bob_s = StaticSecret::random_from_rng(rand::rngs::OsRng);

        let mut alice = NoiseXXHandshake::new(true, alice_s);
        let mut bob = NoiseXXHandshake::new(false, bob_s);

        let m1 = alice.write_message(&[]).unwrap();
        bob.read_message(&m1).unwrap();
        let m2 = bob.write_message(&[]).unwrap();
        alice.read_message(&m2).unwrap();
        let m3 = alice.write_message(&[]).unwrap();
        bob.read_message(&m3).unwrap();

        assert!(alice.finished && bob.finished);
        let mut a_send = alice.send_cipher.unwrap();
        let mut b_recv = bob.recv_cipher.unwrap();

        let pt = encode_private_message_payload("msg-1", "end-to-end secret!");
        let ct = a_send.encrypt_with_ad(&[], &pt).unwrap();
        let dec = b_recv.decrypt_with_ad(&[], &ct).unwrap();
        let parsed = decode_private_message_payload(&dec);
        assert_eq!(
            parsed,
            Some(("msg-1".to_string(), "end-to-end secret!".to_string()))
        );
        assert!(b_recv.decrypt_with_ad(&[], &ct).is_err());
    }

    #[test]
    fn test_nostr_v2_private_envelope_and_npub() {
        let alice = NostrIdentity::from_seed(&[0x33_u8; 32], "_dm").unwrap();
        let bob = NostrIdentity::from_seed(&[0x44_u8; 32], "_dm").unwrap();
        let npub = encode_npub(&bob.pubkey_hex).unwrap();
        assert!(npub.starts_with("npub1"));
        assert_eq!(decode_npub(&npub), Some(bob.pubkey_hex.clone()));

        let wrap = create_private_envelope("private hello over nostr v2!", &bob.pubkey_hex, &alice).unwrap();
        assert_eq!(wrap.kind, 1059);
        assert_eq!(wrap.tags, vec![vec!["p".to_string(), bob.pubkey_hex.clone()]]);
        let opened = open_private_envelope(&wrap, &bob).unwrap();
        assert_eq!(opened.0, "private hello over nostr v2!");
        assert_eq!(opened.1, alice.pubkey_hex);
    }

    #[test]
    fn test_decode_file_packet() {
        let name = b"foto.jpg";
        let mime = b"image/jpeg";
        let content = b"\xff\xd8\xff\xe0TESTDATA";
        let mut buf = vec![NOISE_PAYLOAD_FILE_TRANSFER];
        buf.push(0x01);
        buf.extend_from_slice(&(name.len() as u16).to_be_bytes());
        buf.extend_from_slice(name);
        buf.push(0x03);
        buf.extend_from_slice(&(mime.len() as u16).to_be_bytes());
        buf.extend_from_slice(mime);
        buf.push(0x04);
        buf.extend_from_slice(&(content.len() as u32).to_be_bytes());
        buf.extend_from_slice(content);

        let (f, m, c) = decode_file_packet(&buf).unwrap();
        assert_eq!(f, "foto.jpg");
        assert_eq!(m, "image/jpeg");
        assert_eq!(c, content);
    }

    #[test]
    fn test_nostr_dm_target_resolution_and_geohash_dm_rx() {
        use crate::nostr_client::DmTarget;

        let (ui_tx, _ui_rx) = mpsc::unbounded_channel();
        let (client, _mesh_rx) = BitChatClient::new(Some("6g".to_string()), ui_tx);

        let peer_id = NostrIdentity::from_seed(&[0x55_u8; 32], "6g").unwrap();
        let ev = build_signed_event(
            &peer_id,
            20000,
            vec![
                vec!["g".to_string(), "6g".to_string()],
                vec!["n".to_string(), "bob".to_string()],
            ],
            "hello from 6g",
            None,
            0,
            0.0,
        )
        .unwrap();
        client.handle_nostr_event(ev);

        // Resolve by nick, @nick, nick#short, and hex prefix
        let short6 = &peer_id.pubkey_hex[..6];
        for query in [
            "bob".to_string(),
            "@bob".to_string(),
            format!("bob#{short6}"),
            short6.to_string(),
        ] {
            let resolved = client.resolve_dm_target(&query);
            assert_eq!(
                resolved,
                Some(DmTarget::Nostr {
                    pubkey_hex: peer_id.pubkey_hex.clone(),
                    label: format!("bob#{short6}"),
                    source_geohash: Some("6g".to_string()),
                }),
                "failed to resolve query {query}"
            );
        }

        // build_req_filters must subscribe to both dm_identity and geohash identity
        let local_6g = client.ensure_identity("6g");
        let local_dm = client.inner.lock().unwrap().dm_identity.clone();
        let (_, dm_req) = client.build_req_filters();
        assert!(dm_req.contains(&local_dm.pubkey_hex));
        assert!(dm_req.contains(&local_6g.pubkey_hex));

        // Incoming DM addressed to local #6g identity must decrypt and open DM room
        let dm_wrap = create_private_envelope("hi straight through the relay!", &local_6g.pubkey_hex, &peer_id).unwrap();
        client.handle_nostr_event(dm_wrap);

        let g = client.inner.lock().unwrap();
        let room_key = format!("dm:{}", peer_id.pubkey_hex);
        let room = g.rooms.get(&room_key).expect("DM room should be created");
        assert_eq!(room.dm_source_geohash.as_deref(), Some("6g"));
        assert_eq!(room.dm_label, format!("bob#{short6}"));
        assert_eq!(room.messages.len(), 1);
        assert_eq!(room.messages[0].content, "hi straight through the relay!");
    }

    #[test]
    fn test_official_bitchat_hkdf_and_embedded_bitchat1_format() {
        use base64::engine::general_purpose::URL_SAFE_NO_PAD;
        use base64::Engine;
        use chacha20poly1305::aead::{Aead, KeyInit};
        use chacha20poly1305::XChaCha20Poly1305;

        let alice = NostrIdentity::from_seed(&[0x33_u8; 32], "6g").unwrap();
        let bob = NostrIdentity::from_seed(&[0x44_u8; 32], "6g").unwrap();

        // 1. Official BitChat HKDF: 33-byte compressed shared point, salt = "", info = "nip44-v2"
        // Verify odd-Y parity mismatch case too: Alice->Bob and Bob->Alice must decrypt
        // regardless of which Y parity Bob's or Alice's real pubkey has.
        let k_ab = crate::nostr_dm::derive_shared_key(&alice.seckey, &bob.pubkey_hex).unwrap();
        assert_eq!(k_ab.len(), 32);

        // 2. Embedded bitchat1: packet structure matches NostrEmbeddedBitChat.encodePMForNostrNoRecipient
        let embedded = crate::nostr_dm::encode_embedded_pm_for_nostr("hello official bitchat!");
        assert!(embedded.starts_with("bitchat1:"));
        let raw = URL_SAFE_NO_PAD
            .decode(embedded.strip_prefix("bitchat1:").unwrap())
            .unwrap();
        let pkt = BitchatPacket::decode(&raw).unwrap();
        assert_eq!(pkt.version, 1);
        assert_eq!(pkt.msg_type, crate::packet::MSG_NOISE_ENCRYPTED);
        assert!(pkt.recipient_id.is_none());
        assert!(pkt.signature.is_none());
        let (mid, decoded_msg) = decode_private_message_payload(&pkt.payload).unwrap();
        assert!(!mid.is_empty());
        assert_eq!(decoded_msg, "hello official bitchat!");

        // 3. Full gift wrap created by create_private_envelope decrypts cleanly with 33-byte compressed ECDH point
        let wrap = create_private_envelope("test 6g", &bob.pubkey_hex, &alice).unwrap();
        assert!(wrap.created_at <= crate::crypto_nostr::unix_timestamp());
        let opened = open_private_envelope(&wrap, &bob).unwrap();
        assert_eq!(opened.0, "test 6g");
        assert_eq!(opened.1, alice.pubkey_hex);

        // Also test reverse direction (Bob -> Alice) across multiple keys to cover odd/even Y parity
        for seed_byte in 1_u8..=8 {
            let sender = NostrIdentity::from_seed(&[seed_byte; 32], "6g").unwrap();
            let receiver = NostrIdentity::from_seed(&[seed_byte + 100; 32], "6g").unwrap();
            let w = create_private_envelope("ping", &receiver.pubkey_hex, &sender).unwrap();
            let res = open_private_envelope(&w, &receiver).unwrap();
            assert_eq!(res.0, "ping");
            assert_eq!(res.1, sender.pubkey_hex);
        }
        let _ = (URL_SAFE_NO_PAD, XChaCha20Poly1305::new(&k_ab.into()));
    }

    // ---------------------------------------------------------------
    // Envio de mídia de ponta a ponta entre dois "dispositivos" ligados
    // por um cabo virtual (mesmo caminho do Bluetooth: fragmentos,
    // assinatura, Noise XX, remontagem).
    // ---------------------------------------------------------------
    use crate::ble::{BleMeshHandle, BleOutboundSink, MediaMode, MeshEvent};
    use std::sync::Arc;

    struct Pipe(mpsc::UnboundedSender<Vec<u8>>);
    impl BleOutboundSink for Pipe {
        fn write_to_all(&self, data: Vec<u8>, _exclude: Option<&str>) -> usize {
            usize::from(self.0.send(data).is_ok())
        }
        fn connection_count(&self) -> usize {
            1
        }
    }

    fn device(seed: u8, nick: &str) -> (BleMeshHandle, mpsc::UnboundedReceiver<MeshEvent>) {
        let (tx, rx) = mpsc::unbounded_channel();
        (BleMeshHandle::new(MeshIdentity::from_seed(&[seed; 32]), nick.to_string(), tx), rx)
    }

    /// Liga A↔B: o que A escreve chega em B (e vice-versa).
    fn wire(a: &BleMeshHandle, b: &BleMeshHandle) {
        for (from, to) in [(a.clone(), b.clone()), (b.clone(), a.clone())] {
            let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
            from.set_outbound(Arc::new(Pipe(tx)));
            tokio::spawn(async move {
                while let Some(w) = rx.recv().await {
                    to.handle_raw_packet(&w, Some("wire"));
                }
            });
        }
        a.handle_raw_packet(&b.build_announce_wire(), Some("wire"));
        b.handle_raw_packet(&a.build_announce_wire(), Some("wire"));
    }

    async fn wait_file(rx: &mut mpsc::UnboundedReceiver<MeshEvent>) -> crate::ble::PendingFile {
        loop {
            match tokio::time::timeout(std::time::Duration::from_secs(60), rx.recv()).await {
                Ok(Some(MeshEvent::FileRequest(pf))) => return pf,
                Ok(Some(_)) => continue,
                other => panic!("arquivo não chegou: {other:?}"),
            }
        }
    }

    fn sample(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i.wrapping_mul(31) ^ (i >> 7)) as u8).collect()
    }

    #[test]
    fn test_file_packet_roundtrip_matches_official_layout() {
        use crate::noise_xx::encode_file_packet;
        let content = sample(70_000); // > 65535: exige tamanho de conteúdo em 4 bytes
        let pkt = encode_file_packet("foto.jpg", "image/jpeg", &content, false);
        // 0x01 nome (u16) · 0x02 tamanho (u16=4 + u32) · 0x03 mime (u16) · 0x04 conteúdo (u32)
        assert_eq!(&pkt[..3], &[0x01, 0x00, 0x08]);
        assert_eq!(&pkt[11..14], &[0x02, 0x00, 0x04]);
        assert_eq!(u32::from_be_bytes(pkt[14..18].try_into().unwrap()), 70_000);
        let (f, m, c) = decode_file_packet(&pkt).unwrap();
        assert_eq!((f.as_str(), m.as_str()), ("foto.jpg", "image/jpeg"));
        assert_eq!(c, content);
        let dm = encode_file_packet("voz.m4a", "audio/mp4", &content[..500], true);
        assert_eq!(dm[0], NOISE_PAYLOAD_FILE_TRANSFER);
        assert_eq!(decode_file_packet(&dm).unwrap().2, &content[..500]);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn test_media_public_2mb_photo_over_virtual_ble() {
        let (a, _ea) = device(0x61, "alice");
        let (b, mut eb) = device(0x62, "bob");
        b.set_media_mode(MediaMode::Ask); // mantém em memória (não grava em ~/Downloads)
        wire(&a, &b);

        let photo = sample(crate::ble::MAX_FILE_BYTES); // exatamente 2 MB
        a.send_file(None, "t1", "foto.jpg", "image/jpeg", photo.clone()).unwrap();
        let got = wait_file(&mut eb).await;
        assert_eq!(got.filename, "foto.jpg");
        assert_eq!(got.mime_type, "image/jpeg");
        assert!(!got.is_dm);
        assert_eq!(got.content.len(), photo.len());
        assert!(got.content == photo, "conteúdo da foto corrompido");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn test_media_private_voice_note_with_noise_handshake() {
        let (a, _ea) = device(0x71, "alice");
        let (b, mut eb) = device(0x72, "bob");
        b.set_media_mode(MediaMode::Ask);
        wire(&a, &b);

        // Sem sessão ainda: o arquivo espera o handshake Noise XX e sai criptografado.
        let voice = sample(95_000); // ~38 s de voz a 20 kbps, como o app BitChat grava
        let note = a
            .send_file(Some(&b.identity().peer_id_hex()), "t2", "voz.m4a", "audio/mp4", voice.clone())
            .unwrap();
        assert!(note.contains("secure channel"), "{note}");
        let got = wait_file(&mut eb).await;
        assert!(got.is_dm);
        assert_eq!(got.mime_type, "audio/mp4");
        assert!(got.content == voice);

        // Com sessão pronta, um PDF vai direto.
        let pdf = sample(300_000);
        a.send_file(Some(&b.identity().peer_id_hex()), "t3", "doc.pdf", "application/pdf", pdf.clone())
            .unwrap();
        let got = wait_file(&mut eb).await;
        assert_eq!(got.filename, "doc.pdf");
        assert!(got.content == pdf);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn test_media_limits() {
        let (a, _ea) = device(0x41, "alice");
        let (b, _eb) = device(0x42, "bob");
        // Sem conexão: recusa com mensagem clara
        assert!(a.send_file(None, "x", "a.txt", "text/plain", b"oi".to_vec()).is_err());
        wire(&a, &b);
        let too_big = vec![0u8; crate::ble::MAX_FILE_BYTES + 1];
        let err = a.send_file(None, "y", "grande.bin", "application/octet-stream", too_big).unwrap_err();
        assert!(err.contains("2 MB"), "{err}");
        assert!(a.send_file(None, "z", "vazio.txt", "text/plain", Vec::new()).is_err());
        assert!(a.send_file(Some("00112233aabbccdd"), "w", "a.txt", "text/plain", b"oi".to_vec()).is_err());
    }


    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn test_truncated_packet_is_reported_not_silently_dropped() {
        let (a, _ea) = device(0x51, "alice");
        let (b, mut eb) = device(0x52, "bob");
        // Pacote de arquivo de verdade, cortado como se o MTU fosse pequeno.
        let pkt = BitchatPacket::new(MSG_MESSAGE, a.identity().peer_id, vec![7u8; 450], 1700000000000);
        let wire = pkt.encode(None, false);
        b.handle_raw_packet(&wire[..300], Some("wire"));
        let mut warned = false;
        while let Ok(Some(ev)) = tokio::time::timeout(std::time::Duration::from_millis(300), eb.recv()).await {
            if let MeshEvent::Status(t) = ev {
                warned |= t.contains("Incomplete Bluetooth packet");
            }
        }
        assert!(warned, "pacote cortado deveria gerar aviso visível");
    }


    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn test_private_photo_after_receiver_restart_recovers_secure_channel() {
        let (a, _ea) = device(0x81, "phone");
        let (b, mut eb) = device(0x82, "pc");
        b.set_media_mode(MediaMode::Ask);
        wire(&a, &b);
        let b_id = b.identity().peer_id_hex();

        // 1. Canal seguro formado e funcionando.
        a.send_file(Some(&b_id), "t1", "a.jpg", "image/jpeg", sample(20_000)).unwrap();
        assert!(wait_file(&mut eb).await.is_dm);

        // 2. O PC "reinicia": mesma identidade (mesma seed), nenhuma sessão na memória.
        let (b2, mut eb2) = device(0x82, "pc");
        b2.set_media_mode(MediaMode::Ask);
        wire(&a, &b2);

        // 3. O celular ainda usa a sessão antiga: o PC não consegue abrir, mas renova o canal.
        let photo = sample(60_000);
        a.send_file(Some(&b_id), "t2", "foto.jpg", "image/jpeg", photo.clone()).unwrap();
        let mut renewed = false;
        while let Ok(Some(ev)) = tokio::time::timeout(std::time::Duration::from_secs(5), eb2.recv()).await {
            match ev {
                MeshEvent::Status(t) if t.contains("Channel renewed") => renewed = true,
                MeshEvent::Status(t) if t.contains("Noise XX session established") && renewed => break,
                MeshEvent::FileRequest(_) => panic!("não deveria abrir com chave antiga"),
                _ => {}
            }
        }
        assert!(renewed, "o PC deveria renovar o canal seguro sozinho");

        // 4. Reenvio chega certinho pelo canal novo.
        a.send_file(Some(&b_id), "t3", "foto.jpg", "image/jpeg", photo.clone()).unwrap();
        let got = wait_file(&mut eb2).await;
        assert!(got.is_dm && got.content == photo);
    }


    /// Foto pública exatamente como o app Android manda (BluetoothMeshService.sendFileBroadcast
    /// + FragmentManager): FILE_TRANSFER versão 2, destinatário broadcast FF..FF, assinado,
    /// TTL 7, fragmentos de 469 bytes (versão 1, sem assinatura, mesmo destinatário/TTL).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn test_public_photo_in_official_android_format() {
        use crate::noise_xx::encode_file_packet;
        use crate::packet::{MSG_FILE_TRANSFER, MSG_FRAGMENT};
        let phone = MeshIdentity::from_seed(&[0x91; 32]);
        let (b, mut eb) = device(0x92, "pc");
        b.set_media_mode(MediaMode::Ask);
        // O celular se anuncia (como faria ao conectar).
        let tlv = encode_announcement_tlv("phone", &phone.noise_pub_bytes, &phone.signing_pub_bytes);
        let ann = BitchatPacket::new(crate::packet::MSG_ANNOUNCE, phone.peer_id, tlv, 1700000000000);
        b.handle_raw_packet(&ann.encode(Some(&phone.signing_priv), true), Some("phone"));

        let photo = sample(48_000); // JPEG 512 px típico
        let mut pkt = BitchatPacket::new(MSG_FILE_TRANSFER, phone.peer_id,
            encode_file_packet("img_1700000000000.jpg", "image/jpeg", &photo, false), 1700000001000);
        pkt.version = 2;
        pkt.ttl = 7;
        pkt.recipient_id = Some([0xFF; 8]);
        let wire = pkt.encode(Some(&phone.signing_priv), false);

        let chunks: Vec<&[u8]> = wire.chunks(469).collect();
        let fid = [0xAB_u8; 8];
        for (idx, c) in chunks.iter().enumerate() {
            let mut fp = fid.to_vec();
            fp.extend_from_slice(&(idx as u16).to_be_bytes());
            fp.extend_from_slice(&(chunks.len() as u16).to_be_bytes());
            fp.push(MSG_FILE_TRANSFER);
            fp.extend_from_slice(c);
            let mut frag = BitchatPacket::new(MSG_FRAGMENT, phone.peer_id, fp, 1700000001000 + idx as u64);
            frag.ttl = 7;
            frag.recipient_id = Some([0xFF; 8]);
            b.handle_raw_packet(&frag.encode(None, false), Some("phone"));
        }
        let got = wait_file(&mut eb).await;
        assert_eq!(got.mime_type, "image/jpeg");
        assert!(!got.is_dm);
        assert!(got.content == photo);
    }


    /// O app oficial comprime (DEFLATE cru + tamanho original) os pacotes em que compensa,
    /// inclusive fragmentos de foto. Antes, esses fragmentos eram descartados e a foto
    /// travava em ~88%.
    #[test]
    fn test_decompress_official_raw_deflate_payloads() {
        use crate::packet::decompress_payload;
        use flate2::write::{DeflateEncoder, ZlibEncoder};
        use flate2::Compression;
        use std::io::Write;
        let original: Vec<u8> = b"BitChat ".iter().cycle().take(3000).copied().collect();
        let raw = {
            let mut e = DeflateEncoder::new(Vec::new(), Compression::default());
            e.write_all(&original).unwrap();
            e.finish().unwrap()
        };
        let zlib = {
            let mut e = ZlibEncoder::new(Vec::new(), Compression::default());
            e.write_all(&original).unwrap();
            e.finish().unwrap()
        };
        let with_u16 = |body: &[u8]| [&(original.len() as u16).to_be_bytes()[..], body].concat();
        let with_u32 = |body: &[u8]| [&(original.len() as u32).to_be_bytes()[..], body].concat();
        assert_eq!(decompress_payload(&with_u16(&raw), 1).unwrap(), original); // Android v1
        assert_eq!(decompress_payload(&with_u32(&raw), 2).unwrap(), original); // Android v2
        assert_eq!(decompress_payload(&with_u16(&zlib), 1).unwrap(), original); // legado
        // Tamanho declarado errado ou lixo: recusa.
        let mut wrong = with_u16(&raw);
        wrong[1] ^= 0x01;
        assert!(decompress_payload(&wrong, 1).is_none(), "tamanho declarado errado deve ser recusado");
        assert!(decompress_payload(&[0x00, 0x10, 0xde, 0xad, 0xbe, 0xef], 1).is_none());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn test_public_photo_with_compressed_fragments_like_android() {
        use crate::noise_xx::encode_file_packet;
        use crate::packet::{MSG_FILE_TRANSFER, MSG_FRAGMENT};
        use flate2::write::DeflateEncoder;
        use flate2::Compression;
        use std::io::Write;
        let phone = MeshIdentity::from_seed(&[0xA1; 32]);
        let (b, mut eb) = device(0xA2, "pc");
        b.set_media_mode(MediaMode::Ask);
        let tlv = encode_announcement_tlv("phone", &phone.noise_pub_bytes, &phone.signing_pub_bytes);
        let ann = BitchatPacket::new(crate::packet::MSG_ANNOUNCE, phone.peer_id, tlv, 1700000000000);
        b.handle_raw_packet(&ann.encode(Some(&phone.signing_priv), true), Some("phone"));

        // Foto com trechos compressíveis (como cabeçalhos/áreas lisas de um JPEG).
        let mut photo = sample(30_000);
        photo.extend(std::iter::repeat_n(0u8, 8_000));
        photo.extend(sample(10_000));
        let mut pkt = BitchatPacket::new(MSG_FILE_TRANSFER, phone.peer_id,
            encode_file_packet("img.jpg", "image/jpeg", &photo, false), 1700000001000);
        pkt.version = 2;
        pkt.recipient_id = Some([0xFF; 8]);
        let wire = pkt.encode(Some(&phone.signing_priv), false);
        let chunks: Vec<&[u8]> = wire.chunks(469).collect();
        let mut compressed = 0;
        for (idx, c) in chunks.iter().enumerate() {
            let mut fp = [0xCD_u8; 8].to_vec();
            fp.extend_from_slice(&(idx as u16).to_be_bytes());
            fp.extend_from_slice(&(chunks.len() as u16).to_be_bytes());
            fp.push(MSG_FILE_TRANSFER);
            fp.extend_from_slice(c);
            let mut frag = BitchatPacket::new(MSG_FRAGMENT, phone.peer_id, fp.clone(), 1700000001000 + idx as u64);
            frag.ttl = 7;
            frag.recipient_id = Some([0xFF; 8]);
            // Comprime quando compensa, como o app: DEFLATE cru + tamanho original (u16).
            let mut e = DeflateEncoder::new(Vec::new(), Compression::default());
            e.write_all(&fp).unwrap();
            let body = e.finish().unwrap();
            if body.len() + 2 < fp.len() {
                frag.is_compressed = true;
                frag.raw_payload = Some([&(fp.len() as u16).to_be_bytes()[..], &body].concat());
                compressed += 1;
            }
            b.handle_raw_packet(&frag.encode(None, false), Some("phone"));
        }
        assert!(compressed > 0, "o teste precisa de fragmentos comprimidos");
        let got = wait_file(&mut eb).await;
        assert!(got.content == photo, "foto com fragmentos comprimidos deveria chegar inteira");
    }


    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn test_missing_last_fragment_is_reported_as_incomplete() {
        use crate::packet::{MSG_FILE_TRANSFER, MSG_FRAGMENT};
        let phone = MeshIdentity::from_seed(&[0xB1; 32]);
        let (b, mut eb) = device(0xB2, "pc");
        let total: u16 = 12;
        for idx in 0..total - 1 {
            // o último (idx = total-1) "se perde no rádio"
            let mut fp = [0xEE_u8; 8].to_vec();
            fp.extend_from_slice(&idx.to_be_bytes());
            fp.extend_from_slice(&total.to_be_bytes());
            fp.push(MSG_FILE_TRANSFER);
            fp.extend_from_slice(&[idx as u8; 400]);
            let frag = BitchatPacket::new(MSG_FRAGMENT, phone.peer_id, fp, 1700000002000 + idx as u64);
            b.handle_raw_packet(&frag.encode(None, false), Some("phone"));
        }
        // Simula o tempo passando sem novos pedaços.
        tokio::time::sleep(std::time::Duration::from_secs(crate::ble::fragment_timeout_secs() + 1)).await;
        b.sweep_fragments();
        let mut incomplete = None;
        while let Ok(Some(ev)) = tokio::time::timeout(std::time::Duration::from_millis(300), eb.recv()).await {
            if let MeshEvent::Transfer(t) = ev {
                if t.state == "incomplete" {
                    incomplete = Some((t.sent, t.total));
                }
            }
        }
        assert_eq!(incomplete, Some((11, 12)));
    }

}
