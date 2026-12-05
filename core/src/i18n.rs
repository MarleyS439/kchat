//! Translation of user-visible text (CLI, IPC notes/results, terminal UI).
//!
//! The source language is English. Every user-visible string is written in
//! English and wrapped in [`t!`]; the Brazilian Portuguese translation lives in
//! [`PT_BR`]. A missing entry falls back to the English text.
//!
//! Language selection (first non-empty value wins):
//! `KCHAT_LANG`, `LANGUAGE` (first entry of the colon-separated list),
//! `LC_ALL`, `LC_MESSAGES`, `LANG`. Values starting with `pt` (`pt_BR`,
//! `pt_PT.UTF-8`, `pt`) select Portuguese; anything else (`C`, `POSIX`,
//! `en_US.UTF-8`, …) selects English.
//!
//! ```ignore
//! t!("Message is empty.")                                   // -> &'static str
//! t!("Could not create {path}: {err}", path = p.display(), err = e) // -> String
//! ```

use std::collections::HashMap;
use std::fmt::Display;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::OnceLock;

/// Looks up a user-visible string.
///
/// * `t!("literal")` returns the translated `&'static str`.
/// * `t!("literal with {name}", name = expr, ...)` returns a `String` with each
///   `{name}` replaced by `expr.to_string()` (any `Display` value).
macro_rules! t {
    ($en:literal $(,)?) => {
        $crate::i18n::tr($en)
    };
    ($en:literal, $($name:ident = $val:expr),+ $(,)?) => {
        $crate::i18n::fill(
            $crate::i18n::tr($en),
            &[$((stringify!($name), &$val as &dyn ::std::fmt::Display)),+],
        )
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    En,
    PtBr,
}

/// 0 = not overridden, 1 = English, 2 = Portuguese.
static OVERRIDE: AtomicU8 = AtomicU8::new(0);
static DETECTED: OnceLock<Lang> = OnceLock::new();

/// Forces a language for the rest of the process (tests, future settings).
#[allow(dead_code)]
pub fn set_lang(lang: Lang) {
    OVERRIDE.store(
        match lang {
            Lang::En => 1,
            Lang::PtBr => 2,
        },
        Ordering::Relaxed,
    );
}

/// Language in use.
pub fn lang() -> Lang {
    match OVERRIDE.load(Ordering::Relaxed) {
        1 => Lang::En,
        2 => Lang::PtBr,
        _ => *DETECTED.get_or_init(detect_env),
    }
}

/// Unit tests always run in English, whatever the machine's locale, so that
/// assertions on user-visible text are deterministic.
#[cfg(test)]
fn detect_env() -> Lang {
    Lang::En
}

#[cfg(not(test))]
fn detect_env() -> Lang {
    let var = |k: &str| std::env::var(k).ok();
    detect(
        var("KCHAT_LANG").as_deref(),
        var("LANGUAGE").as_deref(),
        var("LC_ALL").as_deref(),
        var("LC_MESSAGES").as_deref(),
        var("LANG").as_deref(),
    )
}

/// Picks the language from the environment values, in gettext order
/// (`KCHAT_LANG` first). Pure function, so it can be tested.
pub fn detect(
    kchat_lang: Option<&str>,
    language: Option<&str>,
    lc_all: Option<&str>,
    lc_messages: Option<&str>,
    lang: Option<&str>,
) -> Lang {
    let language = language.and_then(|l| l.split(':').map(str::trim).find(|s| !s.is_empty()));
    let chosen = [kchat_lang, language, lc_all, lc_messages, lang]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|s| !s.is_empty());
    match chosen {
        Some(v) => parse_lang(v),
        None => Lang::En,
    }
}

/// `pt_BR.UTF-8`, `pt_PT@euro`, `pt-BR`, `pt` → Portuguese; anything else → English.
pub fn parse_lang(value: &str) -> Lang {
    let base = value
        .split(['.', '@'])
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let primary = base.split(['_', '-']).next().unwrap_or("");
    if primary == "pt" {
        Lang::PtBr
    } else {
        Lang::En
    }
}

fn pt_br_map() -> &'static HashMap<&'static str, &'static str> {
    static MAP: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    MAP.get_or_init(|| PT_BR.iter().copied().collect())
}

/// Translation of `en` into `lang` (the English text itself if there is none).
pub fn lookup(lang: Lang, en: &'static str) -> &'static str {
    match lang {
        Lang::En => en,
        Lang::PtBr => pt_br_map().get(en).copied().unwrap_or(en),
    }
}

/// Translation of `en` into the current language.
pub fn tr(en: &'static str) -> &'static str {
    lookup(lang(), en)
}

/// Replaces each `{name}` in `template` with the matching argument.
/// Unknown placeholders are kept verbatim; nothing is interpreted as a format string.
pub fn fill(template: &str, args: &[(&str, &dyn Display)]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let replaced = after.find('}').and_then(|close| {
            let name = &after[..close];
            args.iter()
                .find(|(n, _)| *n == name)
                .map(|(_, v)| (v.to_string(), close))
        });
        match replaced {
            Some((value, close)) => {
                out.push_str(&value);
                rest = &after[close + 1..];
            }
            None => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// English → Brazilian Portuguese.
static PT_BR: &[(&str, &str)] = &[
    // main.rs (CLI)
    ("could not create {path}: {err}", "não foi possível criar {path}: {err}"),
    (
        "KChat is already open (in the graphical interface or in another terminal). Close the other window before opening this one.",
        "O KChat já está aberto (na interface gráfica ou em outro terminal). Feche a outra janela antes de abrir esta.",
    ),
    (
        "Warning: instance lock unavailable ({err}).",
        "Aviso: trava de instância indisponível ({err}).",
    ),
    (
        "KChat — chat over Bluetooth (BitChat mesh) and the internet (Nostr geohash)",
        "KChat — chat por Bluetooth (BitChat mesh) e internet (Nostr geohash)",
    ),
    ("Usage:", "Uso:"),
    (
        "  kchat                       opens the graphical interface",
        "  kchat                       abre a interface gráfica",
    ),
    (
        "  kchat --no-ui [channel]     terminal chat (channel: mesh or a geohash, e.g. 6g)",
        "  kchat --no-ui [canal]       chat no terminal (canal: mesh ou um geohash, ex. 6g)",
    ),
    (
        "  kchat --probe               tests internet relays and looks for Bluetooth devices",
        "  kchat --probe               testa relays da internet e procura dispositivos Bluetooth",
    ),
    (
        "  kchat --version             shows the version",
        "  kchat --version             mostra a versão",
    ),
    (
        "In the terminal, type /help to see the commands. Tab switches rooms, Ctrl+C quits.",
        "No terminal, digite /help para ver os comandos. Tab troca de sala, Ctrl+C sai.",
    ),
    (
        "KChat {version} (core, IPC protocol {protocol})",
        "KChat {version} (núcleo, protocolo IPC {protocol})",
    ),
    ("Unknown option: {options}", "Opção desconhecida: {options}"),
    ("Terminal mode error: {err}", "Erro no modo terminal: {err}"),
    (
        "Terminal mode needs an interactive terminal (use: kchat --no-ui in a terminal).",
        "O modo terminal precisa de um terminal interativo (use: kchat --no-ui num terminal).",
    ),
    ("Built-in GeoRelays: {count}", "GeoRelays embutidos: {count}"),
    ("Relays selected for #6g: {relays}", "Relays selecionados para #6g: {relays}"),
    ("BitChat BLE devices found: {count}", "Dispositivos BitChat BLE encontrados: {count}"),
    ("BLE probe error: {err}", "Erro na sondagem BLE: {err}"),
    // ipc.rs
    ("Room '{room}' does not exist.", "A sala '{room}' não existe."),
    ("Channel #mesh (Bluetooth LE).", "Canal #mesh (Bluetooth LE)."),
    ("Invalid geohash: '{geohash}'", "Geohash inválido: '{geohash}'"),
    ("Teleported to #{geohash} ({precision})", "Teleportado para #{geohash} ({precision})"),
    ("Joined channel #{geohash} ({precision})", "Conectado ao canal #{geohash} ({precision})"),
    ("Media reception: automatic.", "Recebimento de mídia: automático."),
    ("Media reception: ask.", "Recebimento de mídia: perguntar."),
    ("Media reception: off.", "Recebimento de mídia: desligado."),
    (
        "Invalid media mode (use auto, ask or off).",
        "Modo de mídia inválido (use auto, ask ou off).",
    ),
    ("BLE unavailable", "BLE indisponível"),
    ("No BitChat BLE device found.", "Nenhum dispositivo BitChat BLE encontrado."),
    ("{count} BitChat device(s) found.", "{count} dispositivo(s) BitChat encontrado(s)."),
    ("BLE scan error: {err}", "Erro no scan BLE: {err}"),
    (
        "* slaps {target} around a bit with a large trout *",
        "* dá um tapa com uma truta em {target} *",
    ),
    ("Message is empty.", "Mensagem vazia."),
    (
        "Message too long (max. {max} characters).",
        "Mensagem longa demais (máx. {max} caracteres).",
    ),
    ("Specify the file.", "Informe o arquivo."),
    ("Default internet channel: #{geohash}", "Canal padrão da internet: #{geohash}"),
    ("Your nickname: {nick}", "Seu apelido: {nick}"),
    ("Nickname changed to {nick}", "Apelido alterado para {nick}"),
    ("Usage: /dm <nickname|npub> <message>", "Uso: /dm <apelido|npub> <mensagem>"),
    ("Specify the contact's nickname, npub or id.", "Informe o apelido, npub ou id do contato."),
    ("Invalid contact.", "Contato inválido."),
    ("Conversation closed.", "Conversa fechada."),
    ("Only private conversations can be closed.", "Só conversas privadas podem ser fechadas."),
    ("Your npub: {npub}", "Seu npub: {npub}"),
    ("Bluetooth ({count}): {names}", "Bluetooth ({count}): {names}"),
    ("Relays online: {up}/{total}", "Relays online: {up}/{total}"),
    ("Invalid coordinates.", "Coordenadas inválidas."),
    ("Proof of work: {bits} bits.", "Prova de trabalho: {bits} bits."),
    ("Use a value from 0 to 24.", "Use um valor de 0 a 24."),
    ("Favorite added: {npub}", "Favorito adicionado: {npub}"),
    ("Specify whom to block.", "Informe quem bloquear."),
    ("Contact blocked.", "Contato bloqueado."),
    ("Contact unblocked.", "Contato desbloqueado."),
    ("Contact was not blocked.", "O contato não estava bloqueado."),
    ("Media: {mode} — folder {folder}", "Mídia: {mode} — pasta {folder}"),
    (
        "Looking for BitChat devices over Bluetooth (4 s)…",
        "Procurando dispositivos BitChat por Bluetooth (4 s)…",
    ),
    (
        "Identity and local data erased. Restarting the core…",
        "Identidade e dados locais apagados. Reiniciando o núcleo…",
    ),
    (
        "Commands: /mesh, /net [geohash], /j <geohash>, /tp <geohash>, /nick <name>, /dm <target> <msg>, /chat <target>, /close, /npub, /who, /relays, /relay add|remove <address>, /globe [search], /blescan, /tor [auto|on|off], /pow <bits>, /fav <npub>, /block <id>, /unblock <id>, /files [auto|ask|off], /accept, /reject, /clear",
        "Comandos: /mesh, /net [geohash], /j <geohash>, /tp <geohash>, /nick <nome>, /dm <alvo> <msg>, /chat <alvo>, /close, /npub, /who, /relays, /relay add|remove <endereço>, /globe [busca], /blescan, /tor [auto|on|off], /pow <bits>, /fav <npub>, /block <id>, /unblock <id>, /files [auto|ask|off], /accept, /reject, /clear",
    ),
    ("Unknown command: {name} (use /help)", "Comando desconhecido: {name} (use /help)"),
    ("Invalid command: '{name}'", "Comando inválido: '{name}'"),
    ("Command ignored: too large.", "Comando ignorado: grande demais."),
    ("Command ignored: invalid JSON.", "Comando ignorado: JSON inválido."),
    // geohash.rs
    ("Private", "Privado"),
    ("Region", "Região"),
    ("State/Province", "Estado/Província"),
    ("City", "Cidade"),
    ("Neighborhood", "Bairro"),
    ("Block", "Quarteirão"),
    (
        "Invalid relay address: '{address}' (e.g. wss://relay.example.com)",
        "Endereço de relay inválido: '{address}' (ex.: wss://relay.exemplo.com)",
    ),
    // regions.rs
    ("Near {place}", "Perto de {place}"),
    ("Point on the map", "Ponto no mapa"),
    // globe.rs (terminal globe)
    (
        " Type a city, country, relay or #geohash | ↑↓: choose | Enter: confirm | Esc: clear",
        " Digite cidade, país, relay ou #geohash | ↑↓: escolher | Enter: confirmar | Esc: limpar",
    ),
    (
        " /: search | Tab: next | Enter: join | Arrows: rotate | +/-: zoom | 2-7: size | T: teleport | R: center | Q: quit",
        " /: buscar | Tab: próxima | Enter: entrar | Setas: girar | +/-: zoom | 2-7: tamanho | T: teleportar | R: centralizar | Q: sair",
    ),
    (" Relay globe ", " Globo dos relays "),
    ("press / to search", "tecle / para pesquisar"),
    (" Search ", " Buscar "),
    (" Regions with relays ", " Regiões com relays "),
    (" Results ", " Resultados "),
    ("Nothing found.", "Nada encontrado."),
    ("{count} relay(s), {up} connected", "{count} relay(s), {up} conectado(s)"),
    ("Nearest relays: {region} ({km} km)", "Relays mais perto: {region} ({km} km)"),
    ("Channel: ", "Canal: "),
    ("Teleport: yes", "Teleportar: sim"),
    ("Teleport: no", "Teleportar: não"),
    (
        "Choose a region with Tab or search with /.",
        "Escolha uma região com Tab ou pesquise com /.",
    ),
    (" Selection ", " Seleção "),
    // tui.rs (command suggestions)
    ("Go to Bluetooth LE (#mesh)", "Ir para Bluetooth LE (#mesh)"),
    (
        "Go to the Nostr internet (/net [#hash|default])",
        "Ir para internet Nostr (/net [#hash|default])",
    ),
    (
        "3D relay globe: search and choose a region (/globe [search])",
        "Globo 3D dos relays: buscar e escolher região (/globe [busca])",
    ),
    ("Send a DM (/dm <nick|npub> <msg>)", "Enviar DM (/dm <nick|npub> <msg>)"),
    ("Open a DM room (/chat <nick|npub>)", "Abrir sala DM (/chat <nick|npub>)"),
    ("Close the current DM room", "Fechar sala DM atual"),
    ("Change your nickname (/nick <name>)", "Mudar seu apelido (/nick <nome>)"),
    ("Change your nickname (/nome <name>)", "Mudar seu apelido (/nome <nome>)"),
    ("Show your Nostr npub", "Mostrar seu npub Nostr"),
    ("Configure Tor SOCKS5 (/tor [auto|on|off])", "Configurar Tor SOCKS5 (/tor [auto|on|off])"),
    ("List BLE peers and participants", "Listar peers BLE e participantes"),
    ("Nostr relay status", "Status dos relays Nostr"),
    ("Your relays (/relay add|remove <address>)", "Seus relays (/relay add|remove <endereço>)"),
    ("Scan for BitChat BLE devices", "Escanear dispositivos BitChat BLE"),
    (
        "Send a file over Bluetooth (/send <file>, up to 2 MB)",
        "Enviar arquivo por Bluetooth (/send <arquivo>, até 2 MB)",
    ),
    ("Media mode (/files [on|ask|off])", "Modo de mídia (/files [on|ask|off])"),
    ("Accept pending file", "Aceitar arquivo pendente"),
    ("Reject pending file", "Recusar arquivo pendente"),
    ("Open the last saved file", "Abrir último arquivo salvo"),
    ("Join a geohash (/j <#hash>)", "Entrar em geohash (/j <#hash>)"),
    ("Teleport to a geohash (/tp <hash>)", "Teleportar para geohash (/tp <hash>)"),
    ("Set NIP-13 PoW (/pow <bits>)", "Ajustar PoW NIP-13 (/pow <bits>)"),
    ("Add a favorite (/fav <npub>)", "Adicionar favorito (/fav <npub>)"),
    ("List favorites", "Listar favoritos"),
    ("Block a pubkey", "Bloquear pubkey"),
    ("Unblock a pubkey", "Desbloquear pubkey"),
    ("Action /slap <target>", "Ação /slap <alvo>"),
    ("Clear the room's messages", "Limpar mensagens da sala"),
    ("Erase the local identity", "Apagar identidade local"),
    ("Show help", "Mostrar ajuda"),
    ("Quit", "Sair"),
    // tui.rs
    (
        "Welcome to KChat (terminal mode)! Type /help to see the commands.",
        "Bem-vindo ao KChat (modo terminal)! Digite /help para ver os comandos.",
    ),
    (
        "Starting channel: #mesh (Bluetooth LE). Use /net for the Nostr internet.",
        "Canal inicial: #mesh (Bluetooth LE). Use /net para a internet Nostr.",
    ),
    ("📥 Receiving file ({total} parts)…", "📥 Recebendo arquivo ({total} partes)…"),
    (
        "⚠ Incomplete file ({received}/{total} parts).",
        "⚠ Arquivo incompleto ({received}/{total} partes).",
    ),
    ("KChat — private message", "KChat — mensagem privada"),
    ("No messages in this channel yet.", "Nenhuma mensagem neste canal ainda."),
    ("Chat #{room}", "Chat #{room}"),
    ("CHANNELS (Tab / Ctrl+←→)", "CANAIS (Tab / Ctrl+←→)"),
    ("BLE PEERS (#mesh)", "PEERS BLE (#mesh)"),
    (" (no BLE peers)", " (nenhum peer BLE)"),
    ("ONLINE IN CHANNEL", "ONLINE NO CANAL"),
    (" (nobody seen)", " (ninguém visto)"),
    ("SYSTEM (latest)", "SISTEMA (últimos)"),
    ("Panel (F2: hide)", "Painel (F2: ocultar)"),
    (" No matching command. Use /help", " Nenhum comando correspondente. Use /help"),
    (" Tab completes: ", " Tab completa: "),
    (" Tips: ", " Dicas: "),
    (
        "/mesh | /net [#hash] | /globe | /tor | /dm <target> <msg> | /chat <target> | /nick | /files | /help | Tab: rooms",
        "/mesh | /net [#hash] | /globe | /tor | /dm <alvo> <msg> | /chat <alvo> | /nick | /files | /help | Tab: salas",
    ),
    (
        "Commands: /mesh | /net [hash|default] | /globe [search] | /j <#hash> | /tp <hash> | /nick <name> | /dm <target> <msg> | /chat <target> | /close | /npub | /who | /relays | /relay add|remove <address> | /blescan | /pow <bits> | /files [on|ask|off] | /accept | /reject | /open | /clear | /quit",
        "Comandos: /mesh | /net [hash|default] | /globe [busca] | /j <#hash> | /tp <hash> | /nick <nome> | /dm <alvo> <msg> | /chat <alvo> | /close | /npub | /who | /relays | /relay add|remove <endereço> | /blescan | /pow <bits> | /files [on|ask|off] | /accept | /reject | /open | /clear | /quit",
    ),
    ("Switched to #mesh (Bluetooth LE).", "Trocado para #mesh (Bluetooth LE)."),
    (
        "Default /net geohash: #{geohash} ({precision})",
        "Geohash padrão do /net: #{geohash} ({precision})",
    ),
    (
        "Default /net geohash changed to #{geohash}",
        "Geohash padrão do /net atualizado para #{geohash}",
    ),
    (
        "Switched to internet channel #{geohash} ({precision})",
        "Trocado para o canal de internet #{geohash} ({precision})",
    ),
    ("Usage: /j <#geohash> or /j mesh", "Uso: /j <#geohash> ou /j mesh"),
    ("Teleported to #{geohash}", "Teleportado para #{geohash}"),
    ("Usage: /tp <geohash>", "Uso: /tp <geohash>"),
    ("Your current nick: {nick}", "Seu nick atual: {nick}"),
    ("Nick changed to {nick}", "Nick alterado para {nick}"),
    ("Your npub (Nostr DM): {npub}", "Seu npub (DM Nostr): {npub}"),
    ("Usage: /dm <nick|peer_id|npub> <message>", "Uso: /dm <nick|peer_id|npub> <mensagem>"),
    ("Usage: /chat <nick|peer_id|npub>", "Uso: /chat <nick|peer_id|npub>"),
    ("Use /close inside a DM room.", "Use /close dentro de uma sala DM."),
    (
        "BLE peers ({count}): [{peers}] | Participants in #{room}: {participants}",
        "Peers BLE ({count}): [{peers}] | Participantes em #{room}: {participants}",
    ),
    ("Relays online: {up}/{total} ({relays})", "Relays online: {up}/{total} ({relays})"),
    ("Scanning for BitChat BLE devices (4 s)…", "Escaneando dispositivos BitChat BLE (4 s)…"),
    ("NIP-13 PoW set to {bits} bits.", "PoW NIP-13 configurado para {bits} bits."),
    ("Usage: /pow <0..24>", "Uso: /pow <0..24>"),
    ("Usage: /fav <npub|hex>", "Uso: /fav <npub|hex>"),
    ("Favorites ({count}): {list}", "Favoritos ({count}): {list}"),
    ("Blocked: {target}", "Bloqueado: {target}"),
    ("Unblocked: {target}", "Desbloqueado: {target}"),
    (
        "Usage: /send <file path> (up to 2 MB; in #mesh or in a Bluetooth conversation)",
        "Uso: /send <caminho do arquivo> (até 2 MB; no #mesh ou numa conversa Bluetooth)",
    ),
    (
        "Media reception: AUTO (saved automatically).",
        "Recebimento de mídia: AUTO (salva automaticamente).",
    ),
    (
        "Media reception: ASK (asks for /accept or /reject).",
        "Recebimento de mídia: ASK (pede /accept ou /reject).",
    ),
    ("Media reception: OFF.", "Recebimento de mídia: OFF."),
    (
        "Media: mode={mode}, pending={pending}, folder={folder}",
        "Mídia: modo={mode}, pendentes={pending}, pasta={folder}",
    ),
    ("Opening: {path}", "Abrindo: {path}"),
    ("No file saved in this session to open.", "Nenhum arquivo salvo nesta sessão para abrir."),
    ("Identity and local data erased!", "Identidade e dados locais apagados!"),
    // tui.rs (status bar)
    (" | Files:ON", " | Arq:ON"),
    (" | Files:OFF", " | Arq:OFF"),
    (" | Files:ASK({count})", " | Arq:ASK({count})"),
    (" | Files:ASK", " | Arq:ASK"),
    // nostr_client.rs
    (
        "✓ Tor SOCKS5 active ({host}:{port}) — relays routed through Tor.",
        "✓ Tor SOCKS5 ativo ({host}:{port}) — relays roteados via Tor.",
    ),
    (
        "⚠ Strict Tor (Tor:WAIT): waiting for the Tor daemon on 127.0.0.1:9050/9150.",
        "⚠ Tor estrito (Tor:WAIT): aguardando o daemon Tor em 127.0.0.1:9050/9150.",
    ),
    ("The relay {url} is already in your list.", "O relay {url} já está na sua lista."),
    ("Limit of {max} relays: remove one first.", "Limite de {max} relays: remova um antes."),
    ("The relay {url} is not in your list.", "O relay {url} não está na sua lista."),
    ("{url} (connected)", "{url} (conectado)"),
    ("{url} (not connected)", "{url} (sem conexão)"),
    (
        "You have not added any relays. Use /relay add <address>.",
        "Você não adicionou relays. Use /relay add <endereço>.",
    ),
    ("Your relays: {list}", "Seus relays: {list}"),
    ("Relay added: {url}", "Relay adicionado: {url}"),
    ("Relay removed: {url}", "Relay removido: {url}"),
    (
        "Usage: /relay add <address> | /relay remove <address> | /relay",
        "Uso: /relay add <endereço> | /relay remove <endereço> | /relay",
    ),
    ("Tor disabled (direct TLS connection).", "Tor desativado (conexão TLS direta)."),
    ("STRICT Tor active via {host}:{port}.", "Tor ESTRITO ativo via {host}:{port}."),
    (
        "STRICT Tor: waiting for Tor on 127.0.0.1:9050/9150 (no IP leak).",
        "Tor ESTRITO: aguardando Tor em 127.0.0.1:9050/9150 (sem vazar IP).",
    ),
    ("AUTO Tor: connected via {host}:{port}.", "Tor AUTO: conectado via {host}:{port}."),
    (
        "AUTO Tor: Tor not detected locally (using direct TLS).",
        "Tor AUTO: Tor não detectado localmente (usando TLS direto).",
    ),
    ("invalid npub/pubkey", "npub/pubkey inválido"),
    ("No BLE peer connected in #mesh yet.", "Nenhum peer BLE conectado no #mesh ainda."),
    ("Error signing the Nostr event.", "Erro ao assinar o evento Nostr."),
    ("No Nostr relay connected to publish to.", "Nenhum relay Nostr conectado para publicar."),
    ("Error creating the private Nostr envelope.", "Erro ao criar o envelope privado Nostr."),
    ("No Nostr relay connected to send the DM.", "Nenhum relay Nostr conectado para enviar a DM."),
    (
        "Files can only be sent over Bluetooth (#mesh or a Bluetooth conversation).",
        "Arquivos só podem ser enviados por Bluetooth (#mesh ou conversa Bluetooth).",
    ),
    ("That is not a file.", "Isso não é um arquivo."),
    ("Could not read the file: {err}", "Não foi possível ler o arquivo: {err}"),
    (
        "File too large ({size}). The limit is 2 MB.",
        "Arquivo grande demais ({size}). O limite é 2 MB.",
    ),
    ("Nostr DM room opened with {name}", "Sala DM Nostr aberta com {name}"),
    ("BLE DM room opened with {name}", "Sala DM BLE aberta com {name}"),
    (
        "Recipient '{target}' not found in the channel/BLE (use nick, nick#hex, npub or hex).",
        "Destinatário '{target}' não encontrado no canal/BLE (use nick, nick#hex, npub ou hex).",
    ),
    ("Nostr DM sent to {name}", "DM Nostr enviada para {name}"),
    (
        "📩 New BLE DM from {nick} (use /chat {nick} or Ctrl+Right)",
        "📩 Nova DM BLE de {nick} (use /chat {nick} ou Ctrl+Right)",
    ),
    (
        "📥 File #{id} '{name}' ({size}B, {mime}) from {nick} — /accept {id} or /reject {id}",
        "📥 Arquivo #{id} '{name}' ({size}B, {mime}) de {nick} — /accept {id} ou /reject {id}",
    ),
    ("📩 New Nostr DM from {name}", "📩 Nova DM Nostr de {name}"),
    ("Invalid WebSocket URL", "URL WebSocket inválida"),
    ("WS/Tor error: {err}", "Erro WS/Tor: {err}"),
    ("Strict Tor waiting for the daemon", "Tor estrito aguardando o daemon"),
    ("address not found", "endereço não encontrado"),
    ("rejected (no reason given)", "rejeitado (sem motivo)"),
    ("⚠ Relay {url} rejected an event: {reason}", "⚠ O relay {url} rejeitou um evento: {reason}"),
    // ble/mod.rs
    ("Peer '{target}' not found in #mesh.", "Peer '{target}' não encontrado no #mesh."),
    ("No active BLE connections.", "Sem conexões BLE ativas."),
    ("Error encrypting the Noise DM.", "Erro ao criptografar a DM Noise."),
    ("Error starting the Noise XX handshake.", "Erro ao iniciar o handshake Noise XX."),
    (
        "Starting Noise XX handshake with {nick}; the DM will be sent when it completes.",
        "Iniciando handshake Noise XX com {nick}; a DM será enviada ao concluir.",
    ),
    ("Noise DM sent to {nick} ({peer_id}).", "DM Noise enviada para {nick} ({peer_id})."),
    ("No active BLE connection to send the DM.", "Nenhuma conexão BLE ativa para enviar a DM."),
    ("Empty file.", "Arquivo vazio."),
    (
        "File too large ({size} MB). The Bluetooth limit is 2 MB.",
        "Arquivo grande demais ({size} MB). O limite por Bluetooth é 2 MB.",
    ),
    ("Bluetooth is not ready yet.", "O Bluetooth ainda não está pronto."),
    ("Nobody is connected over Bluetooth right now.", "Ninguém conectado por Bluetooth agora."),
    (
        "This person is no longer connected over Bluetooth.",
        "Essa pessoa não está mais conectada por Bluetooth.",
    ),
    ("Invalid Bluetooth id.", "Id Bluetooth inválido."),
    ("Error encrypting the file.", "Erro ao criptografar o arquivo."),
    ("Creating a secure channel with {nick}…", "Criando canal seguro com {nick}…"),
    (
        "Creating a secure channel with {nick}; the file will be sent next.",
        "Criando canal seguro com {nick}; o arquivo será enviado em seguida.",
    ),
    ("Sending to {name}…", "Enviando para {name}…"),
    ("Sent to {name}.", "Enviado para {name}."),
    ("Bluetooth connection lost.", "Conexão Bluetooth perdida."),
    ("File exceeds the maximum number of fragments.", "O arquivo excede o máximo de fragmentos."),
    (
        "Bluetooth connection lost ({sent}/{total} parts).",
        "Conexão Bluetooth perdida ({sent}/{total} partes).",
    ),
    ("Sent to {name} ({total} parts).", "Enviado para {name} ({total} partes)."),
    (
        "⚠ Incomplete file received: {lost} of {total} parts were lost over Bluetooth. Ask for it to be resent.",
        "⚠ Arquivo recebido incompleto: {lost} de {total} partes se perderam no Bluetooth. Peça para reenviar.",
    ),
    ("No pending file to accept.", "Nenhum arquivo pendente para aceitar."),
    ("Pending file not found.", "Arquivo pendente não encontrado."),
    ("No pending file to reject.", "Nenhum arquivo pendente para recusar."),
    (
        "✗ File #{id} ('{name}') from {nick} rejected and discarded.",
        "✗ Arquivo #{id} ('{name}') de {nick} recusado e descartado.",
    ),
    ("Failed to create the media folder: {err}", "Falha ao criar a pasta de mídia: {err}"),
    ("Failed to save media: {err}", "Falha ao salvar a mídia: {err}"),
    ("File saved to: {path}", "Arquivo salvo em: {path}"),
    (
        "⚠ Incomplete Bluetooth packet received ({bytes} bytes) — part of a file may have been lost.",
        "⚠ Pacote Bluetooth incompleto recebido ({bytes} bytes) — parte de um arquivo pode ter se perdido.",
    ),
    (
        "⚠ Invalid signature on MSG_FILE_TRANSFER from {nick} ({size}B)",
        "⚠ Assinatura inválida em MSG_FILE_TRANSFER de {nick} ({size}B)",
    ),
    (
        "⚠ Failed to decode FilePacket ({size}B, head={head})",
        "⚠ Falha ao decodificar FilePacket ({size}B, head={head})",
    ),
    (
        "Noise XX session established with {peer_id}.",
        "Sessão Noise XX estabelecida com {peer_id}.",
    ),
    (
        "🔐 A private message from {nick} arrived that could not be opened (the secure channel had expired). Channel renewed — ask for it to be resent.",
        "🔐 Chegou uma mensagem privada de {nick} que não deu para abrir (o canal seguro tinha expirado). Canal renovado — peça para reenviar.",
    ),
    (
        "🔐 The secure channel with {nick} went out of sync and was renewed — recent messages from this person may need to be resent.",
        "🔐 O canal seguro com {nick} dessincronizou e foi renovado — mensagens recentes dessa pessoa podem precisar ser reenviadas.",
    ),
    ("⚠ Short BLE fragment ({size}B)", "⚠ Fragmento BLE curto ({size}B)"),
    (
        "⚠ Invalid BLE fragment (idx={index}, total={total}, orig=0x{orig})",
        "⚠ Fragmento BLE inválido (idx={index}, total={total}, orig=0x{orig})",
    ),
    (
        "⚠ Invalid reassembled packet ({size}B, head={head})",
        "⚠ Pacote remontado inválido ({size}B, head={head})",
    ),
    (
        "🚫 File '{name}' from {nick} rejected (reception OFF).",
        "🚫 Arquivo '{name}' de {nick} recusado (recebimento OFF).",
    ),
    // ble/linux.rs, ble/windows.rs
    ("Bluetooth adapter missing: {err}", "Adaptador Bluetooth ausente: {err}"),
    ("Error powering on the adapter: {err}", "Erro ao ligar o adaptador: {err}"),
    ("Failed to start the BLE scan: {err}", "Falha ao iniciar o scan BLE: {err}"),
    ("BLE BlueZ error: {err}", "Erro no BLE BlueZ: {err}"),
    ("Bluetooth adapter not found: {err}", "Adaptador Bluetooth não encontrado: {err}"),
    ("Failed to power on the adapter: {err}", "Falha ao ligar o adaptador: {err}"),
    ("GATT server failure: {err}", "Falha no servidor GATT: {err}"),
    (
        "Peer connected to our local GATT (Peripheral).",
        "Peer conectado ao nosso GATT local (Peripheral).",
    ),
    (
        "Peripheral GATT + Advertising #mesh active (BlueZ Rust).",
        "Peripheral GATT + Advertising #mesh ativos (BlueZ Rust).",
    ),
    (
        "⚠ Timeout waiting for GATT services from {address}",
        "⚠ Tempo esgotado aguardando os serviços GATT de {address}",
    ),
    ("Connected to BLE peer {address}", "Conectado ao peer BLE {address}"),
    ("BLE peer disconnected: {address}", "Peer BLE desconectado: {address}"),
    ("⚠ Failed to subscribe to Notify on {address}", "⚠ Falha ao assinar Notify em {address}"),
    (
        "⚠ BitChat characteristic not found on {address}",
        "⚠ Característica BitChat não encontrada em {address}",
    ),
    ("BLE Windows error: {err}", "Erro no BLE Windows: {err}"),
    ("WinRT GATT server started.", "Servidor GATT WinRT iniciado."),
    ("WinRT BLE scanner active (#mesh).", "Scanner BLE WinRT ativo (#mesh)."),
    // socks5.rs
    (
        "Timeout connecting to the Tor SOCKS5 proxy",
        "Tempo esgotado ao conectar ao proxy Tor SOCKS5",
    ),
    ("Error connecting to Tor SOCKS5: {err}", "Erro ao conectar ao Tor SOCKS5: {err}"),
    ("SOCKS5 authentication rejected: {response}", "Autenticação SOCKS5 rejeitada: {response}"),
    ("Hostname too long for SOCKS5", "Nome de host longo demais para SOCKS5"),
    ("SOCKS5 error code {code}", "Erro SOCKS5, código {code}"),
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeSet, HashSet};
    use std::path::Path;

    #[test]
    fn catalog_has_no_duplicate_keys() {
        let mut seen = HashSet::new();
        for (en, _) in PT_BR {
            assert!(seen.insert(*en), "duplicate catalog key: {en:?}");
        }
    }

    #[test]
    fn catalog_entries_are_not_empty() {
        for (en, pt) in PT_BR {
            assert!(
                !en.trim().is_empty() && !pt.trim().is_empty(),
                "empty entry: {en:?}"
            );
        }
    }

    #[test]
    fn lookup_is_pure_and_falls_back_to_english() {
        assert_eq!(lookup(Lang::PtBr, "Message is empty."), "Mensagem vazia.");
        assert_eq!(lookup(Lang::En, "Message is empty."), "Message is empty.");
        assert_eq!(
            lookup(Lang::PtBr, "no such key, really"),
            "no such key, really"
        );
        assert_eq!(
            fill(
                lookup(Lang::PtBr, "Noise XX session established with {peer_id}."),
                &[("peer_id", &"ab12")]
            ),
            "Sessão Noise XX estabelecida com ab12."
        );
        assert_eq!(lookup(Lang::PtBr, "Neighborhood"), "Bairro");
    }

    #[test]
    fn fill_replaces_named_placeholders_only() {
        let n = 3;
        assert_eq!(fill("{a} and {b}", &[("a", &"x"), ("b", &n)]), "x and 3");
        assert_eq!(fill("{a}{a} {unknown} {", &[("a", &1)]), "11 {unknown} {");
        assert_eq!(fill("no braces", &[]), "no braces");
        // Values are never re-interpreted.
        assert_eq!(fill("{a}", &[("a", &"{a}")]), "{a}");
        assert_eq!(t!("Message is empty."), "Message is empty.");
        assert_eq!(
            t!("Your nickname: {nick}", nick = "bob"),
            "Your nickname: bob"
        );
    }

    #[test]
    fn language_detection() {
        use Lang::*;
        assert_eq!(detect(None, None, None, None, None), En);
        assert_eq!(detect(None, None, None, None, Some("pt_BR.UTF-8")), PtBr);
        assert_eq!(detect(None, None, None, None, Some("en_US.UTF-8")), En);
        assert_eq!(detect(None, None, None, None, Some("C")), En);
        assert_eq!(detect(None, None, None, None, Some("POSIX")), En);
        assert_eq!(detect(None, None, None, None, Some("")), En);
        // KCHAT_LANG wins over everything.
        assert_eq!(
            detect(
                Some("pt_BR"),
                Some("en"),
                Some("C"),
                None,
                Some("en_US.UTF-8")
            ),
            PtBr
        );
        assert_eq!(
            detect(Some("en"), None, None, None, Some("pt_BR.UTF-8")),
            En
        );
        assert_eq!(
            detect(Some(""), None, None, None, Some("pt_BR.UTF-8")),
            PtBr
        );
        // LANGUAGE: first non-empty entry of the list.
        assert_eq!(
            detect(None, Some(":pt_PT:en"), None, None, Some("en_US.UTF-8")),
            PtBr
        );
        assert_eq!(
            detect(None, Some("en_GB:pt_BR"), None, None, Some("pt_BR.UTF-8")),
            En
        );
        assert_eq!(
            detect(None, Some(""), None, None, Some("pt_BR.UTF-8")),
            PtBr
        );
        // gettext order: LC_ALL, LC_MESSAGES, LANG.
        assert_eq!(
            detect(
                None,
                None,
                Some("en_US.UTF-8"),
                Some("pt_BR"),
                Some("pt_BR")
            ),
            En
        );
        assert_eq!(
            detect(None, None, None, Some("pt_BR.utf8"), Some("en_US.UTF-8")),
            PtBr
        );
        // Normalization.
        assert_eq!(parse_lang("pt"), PtBr);
        assert_eq!(parse_lang("pt_PT@euro"), PtBr);
        assert_eq!(parse_lang("pt-BR"), PtBr);
        assert_eq!(parse_lang("PT_br.UTF-8"), PtBr);
        assert_eq!(parse_lang("ptx"), En);
        assert_eq!(parse_lang("es_ES.UTF-8"), En);
    }

    // ---------------------------------------------------------------
    // Coverage: every t!("...") literal in src/ has a translation with
    // the same placeholders, and every call passes exactly those names.
    // ---------------------------------------------------------------

    struct Call {
        file: String,
        key: String,
        args: BTreeSet<String>,
    }

    fn placeholders(s: &str) -> BTreeSet<String> {
        let mut set = BTreeSet::new();
        let mut rest = s;
        while let Some(open) = rest.find('{') {
            rest = &rest[open + 1..];
            if let Some(close) = rest.find('}') {
                let name = &rest[..close];
                let valid = !name.is_empty()
                    && name
                        .chars()
                        .next()
                        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                    && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
                if valid {
                    set.insert(name.to_string());
                    rest = &rest[close + 1..];
                }
            }
        }
        set
    }

    /// Parses a Rust string literal starting at `b[i] == '"'`; returns (value, index after it).
    fn parse_str_lit(b: &[char], mut i: usize) -> (String, usize) {
        assert_eq!(b[i], '"');
        i += 1;
        let mut s = String::new();
        while i < b.len() {
            match b[i] {
                '"' => return (s, i + 1),
                '\\' => {
                    i += 1;
                    match b[i] {
                        'n' => s.push('\n'),
                        't' => s.push('\t'),
                        'r' => s.push('\r'),
                        '0' => s.push('\0'),
                        '\\' => s.push('\\'),
                        '"' => s.push('"'),
                        '\'' => s.push('\''),
                        'u' => {
                            // \u{XXXX}
                            let close = (i..b.len()).find(|&k| b[k] == '}').unwrap();
                            let hex: String = b[i + 2..close].iter().collect();
                            s.push(char::from_u32(u32::from_str_radix(&hex, 16).unwrap()).unwrap());
                            i = close;
                        }
                        'x' => {
                            let hex: String = b[i + 1..i + 3].iter().collect();
                            s.push(u8::from_str_radix(&hex, 16).unwrap() as char);
                            i += 2;
                        }
                        '\n' => {
                            // Line continuation: skip the newline and leading whitespace.
                            while i + 1 < b.len() && b[i + 1].is_whitespace() {
                                i += 1;
                            }
                        }
                        other => panic!("unknown escape \\{other}"),
                    }
                    i += 1;
                }
                c => {
                    s.push(c);
                    i += 1;
                }
            }
        }
        panic!("unterminated string literal");
    }

    /// Named arguments (`name = expr`) of the macro call; `i` points just after the literal.
    fn parse_args(b: &[char], mut i: usize) -> BTreeSet<String> {
        let mut names = BTreeSet::new();
        let mut depth = 0i32;
        let mut at_arg_start = false;
        while i < b.len() {
            let c = b[i];
            match c {
                '"' => {
                    i = parse_str_lit(b, i).1;
                    at_arg_start = false;
                    continue;
                }
                '\'' => {
                    // char literal ('x', '\n', '\u{..}') or lifetime
                    if i + 2 < b.len() && b[i + 1] != '\\' && b[i + 2] == '\'' {
                        i += 3;
                        continue;
                    }
                    if b.get(i + 1) == Some(&'\\') {
                        let close = (i + 2..b.len()).find(|&k| b[k] == '\'').unwrap();
                        i = close + 1;
                        continue;
                    }
                }
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => {
                    if depth == 0 {
                        return names;
                    }
                    depth -= 1;
                }
                ',' if depth == 0 => {
                    at_arg_start = true;
                    i += 1;
                    continue;
                }
                _ => {}
            }
            if at_arg_start && !c.is_whitespace() {
                at_arg_start = false;
                if c.is_ascii_alphabetic() || c == '_' {
                    let start = i;
                    while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == '_') {
                        i += 1;
                    }
                    let ident: String = b[start..i].iter().collect();
                    let mut j = i;
                    while j < b.len() && b[j].is_whitespace() {
                        j += 1;
                    }
                    if b.get(j) == Some(&'=') && b.get(j + 1) != Some(&'=') {
                        names.insert(ident);
                    }
                    continue;
                }
            }
            i += 1;
        }
        panic!("unterminated t! call");
    }

    fn scan_file(path: &Path, calls: &mut Vec<Call>) {
        let src = std::fs::read_to_string(path).unwrap();
        let b: Vec<char> = src.chars().collect();
        let mut i = 0;
        while i + 2 < b.len() {
            let is_call = b[i] == 't'
                && b[i + 1] == '!'
                && b[i + 2] == '('
                && (i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == '_'));
            if !is_call {
                i += 1;
                continue;
            }
            let mut j = i + 3;
            while b[j].is_whitespace() {
                j += 1;
            }
            assert_eq!(
                b[j],
                '"',
                "t!( must be followed by a string literal in {}",
                path.display()
            );
            let (key, after) = parse_str_lit(&b, j);
            let args = parse_args(&b, after);
            calls.push(Call {
                file: path.display().to_string(),
                key,
                args,
            });
            i = after;
        }
    }

    fn scan_dir(dir: &Path, calls: &mut Vec<Call>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                scan_dir(&path, calls);
            } else if path.extension().is_some_and(|e| e == "rs")
                && path.file_name().is_some_and(|n| n != "i18n.rs")
            {
                scan_file(&path, calls);
            }
        }
    }

    #[test]
    fn scanner_understands_rust_literals() {
        let src: Vec<char> = "\"a \\\"b\\\" \\\n     c {x}\", x = f(1, \"),\"), y = 'a', z == 1)"
            .chars()
            .collect();
        let (s, after) = parse_str_lit(&src, 0);
        assert_eq!(s, "a \"b\" c {x}");
        let args: Vec<String> = parse_args(&src, after).into_iter().collect();
        assert_eq!(args, vec!["x".to_string(), "y".to_string()]);
    }

    #[test]
    fn every_t_call_is_translated_with_matching_placeholders() {
        let mut calls = Vec::new();
        scan_dir(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut calls,
        );
        assert!(
            calls.len() > 100,
            "scanner found only {} t! calls",
            calls.len()
        );
        let map: HashMap<&str, &str> = PT_BR.iter().copied().collect();
        let mut problems = Vec::new();
        let mut used = HashSet::new();
        for c in &calls {
            used.insert(c.key.clone());
            let key_ph = placeholders(&c.key);
            match map.get(c.key.as_str()) {
                None => problems.push(format!("{}: missing pt_BR entry for {:?}", c.file, c.key)),
                Some(pt) => {
                    if placeholders(pt) != key_ph {
                        problems.push(format!(
                            "{}: placeholders differ in translation of {:?}",
                            c.file, c.key
                        ));
                    }
                }
            }
            if c.args != key_ph {
                problems.push(format!(
                    "{}: t!({:?}) passes {:?}, template uses {:?}",
                    c.file, c.key, c.args, key_ph
                ));
            }
        }
        for (en, _) in PT_BR {
            if !used.contains(*en) {
                problems.push(format!("unused catalog entry {en:?}"));
            }
        }
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }
}
