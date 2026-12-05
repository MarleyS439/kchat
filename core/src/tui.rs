//! Interface TUI multiplataforma (Linux + Windows) usando `ratatui` + `crossterm`.

use std::io;
use std::process::Stdio;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use ratatui::Terminal;
use tokio::sync::mpsc;

use crate::ble::MediaMode;
use crate::geohash::{is_valid_geohash, normalize_geohash, precision_label};
use crate::globe::{Globe, GlobeAction};
use crate::nostr_client::{is_dm_channel, BitChatClient, UiNotification};

/// Commands offered by autocompletion, with a short description.
fn command_suggestions() -> [(&'static str, &'static str); 31] {
    [
        ("/mesh", t!("Go to Bluetooth LE (#mesh)")),
        ("/net", t!("Go to the Nostr internet (/net [#hash|default])")),
        ("/globe", t!("3D relay globe: search and choose a region (/globe [search])")),
        ("/dm", t!("Send a DM (/dm <nick|npub> <msg>)")),
        ("/chat", t!("Open a DM room (/chat <nick|npub>)")),
        ("/close", t!("Close the current DM room")),
        ("/nick", t!("Change your nickname (/nick <name>)")),
        ("/nome", t!("Change your nickname (/nome <name>)")),
        ("/npub", t!("Show your Nostr npub")),
        ("/tor", t!("Configure Tor SOCKS5 (/tor [auto|on|off])")),
        ("/who", t!("List BLE peers and participants")),
        ("/relays", t!("Nostr relay status")),
        ("/relay", t!("Your relays (/relay add|remove <address>)")),
        ("/blescan", t!("Scan for BitChat BLE devices")),
        ("/send", t!("Send a file over Bluetooth (/send <file>, up to 2 MB)")),
        ("/files", t!("Media mode (/files [on|ask|off])")),
        ("/accept", t!("Accept pending file")),
        ("/reject", t!("Reject pending file")),
        ("/open", t!("Open the last saved file")),
        ("/j", t!("Join a geohash (/j <#hash>)")),
        ("/tp", t!("Teleport to a geohash (/tp <hash>)")),
        ("/pow", t!("Set NIP-13 PoW (/pow <bits>)")),
        ("/fav", t!("Add a favorite (/fav <npub>)")),
        ("/favs", t!("List favorites")),
        ("/block", t!("Block a pubkey")),
        ("/unblock", t!("Unblock a pubkey")),
        ("/slap", t!("Action /slap <target>")),
        ("/clear", t!("Clear the room's messages")),
        ("/wipe", t!("Erase the local identity")),
        ("/help", t!("Show help")),
        ("/quit", t!("Quit")),
    ]
}

#[derive(Clone)]
struct SystemNote {
    timestamp: i64,
    text: String,
}

struct TuiState {
    input: String,
    cursor: usize,
    scroll_offset: u16,
    system_notes: Vec<SystemNote>,
    history: Vec<String>,
    hist_idx: Option<usize>,
    last_saved_file: Option<String>,
    show_sidebar: bool,
    globe: Option<Globe>,
    should_quit: bool,
}

fn now_sec() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn format_hhmm(ts: i64) -> String {
    let secs_in_day = ts.rem_euclid(86400);
    // Ajuste simples para fuso local aproximado usando std::time ou UTC? Melhor usar libc/local se disponível,
    // mas para portabilidade pura Linux+Windows sem crate extra, usamos localtime via chrono-free ou HH:MM UTC-3?
    // Vamos usar o offset do sistema ou UTC caso simples — ou `secs` formatado.
    let h = (secs_in_day / 3600) % 24;
    let m = (secs_in_day % 3600) / 60;
    format!("{h:02}:{m:02}")
}

impl TuiState {
    fn new() -> Self {
        let ts = now_sec();
        Self {
            input: String::new(),
            cursor: 0,
            scroll_offset: 0,
            system_notes: vec![
                SystemNote {
                    timestamp: ts,
                    text: t!("Welcome to KChat (terminal mode)! Type /help to see the commands.").to_string(),
                },
                SystemNote {
                    timestamp: ts,
                    text: t!("Starting channel: #mesh (Bluetooth LE). Use /net for the Nostr internet.").to_string(),
                },
            ],
            history: Vec::new(),
            hist_idx: None,
            last_saved_file: None,
            show_sidebar: true,
            globe: None,
            should_quit: false,
        }
    }

    /// Progresso de arquivos no terminal: só os marcos (início, fim, falha).
    fn note_transfer(&mut self, t: &crate::ble::TransferUpdate) {
        match t.state.as_str() {
            "waiting" => self.add_note(format!("📤 {} — {}", t.filename, t.detail)),
            "sending" if t.sent == 1 || t.sent * 4 / t.total.max(1) != (t.sent - 1) * 4 / t.total.max(1) => {
                self.add_note(format!("📤 {}: {}%", t.filename, t.sent * 100 / t.total.max(1)))
            }
            "done" => self.add_note(format!("✓ {} — {}", t.filename, t.detail)),
            "failed" => self.add_note(format!("✗ {} — {}", t.filename, t.detail)),
            "receiving" if t.sent == 1 => self.add_note(t!("📥 Receiving file ({total} parts)…", total = t.total)),
            "incomplete" => {
                self.add_note(t!("⚠ Incomplete file ({received}/{total} parts).", received = t.sent, total = t.total))
            }
            _ => {}
        }
    }

    fn add_note(&mut self, msg: impl Into<String>) {
        self.system_notes.push(SystemNote {
            timestamp: now_sec(),
            text: msg.into(),
        });
        if self.system_notes.len() > 150 {
            let excess = self.system_notes.len() - 150;
            self.system_notes.drain(..excess);
        }
    }
}

pub async fn run_tui(
    client: BitChatClient,
    mut ui_rx: mpsc::UnboundedReceiver<UiNotification>,
) -> io::Result<()> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut state = TuiState::new();
    let res = run_loop(&mut terminal, &client, &mut ui_rx, &mut state).await;

    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;
    res
}

async fn run_loop(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    client: &BitChatClient,
    ui_rx: &mut mpsc::UnboundedReceiver<UiNotification>,
    state: &mut TuiState,
) -> io::Result<()> {
    let mut tick = tokio::time::interval(Duration::from_millis(120));

    while !state.should_quit {
        while let Ok(notif) = ui_rx.try_recv() {
            match notif {
                UiNotification::Redraw => {}
                UiNotification::SystemNote(txt) => state.add_note(txt),
                UiNotification::IncomingDmAlert(txt) => {
                    state.add_note(txt.clone());
                    desktop_notify(t!("KChat — private message"), &txt);
                }
                UiNotification::FileSaved(path) => {
                    state.last_saved_file = Some(path);
                }
                UiNotification::Transfer(t) => state.note_transfer(&t),
            }
        }

        terminal.draw(|f| draw_ui(f, client, state))?;

        tokio::select! {
            _ = tick.tick() => {
                while event::poll(Duration::from_millis(0))? {
                    if let Event::Key(key) = event::read()? {
                        if key.kind == KeyEventKind::Press {
                            handle_key(key.code, key.modifiers, client, state).await;
                        }
                    }
                }
            }
            Some(notif) = ui_rx.recv() => {
                match notif {
                    UiNotification::Redraw => {}
                    UiNotification::SystemNote(txt) => state.add_note(txt),
                    UiNotification::IncomingDmAlert(txt) => {
                        state.add_note(txt.clone());
                        desktop_notify(t!("KChat — private message"), &txt);
                    }
                    UiNotification::FileSaved(path) => {
                        state.last_saved_file = Some(path);
                    }
                    UiNotification::Transfer(t) => state.note_transfer(&t),
                }
            }
        }
    }
    Ok(())
}

fn draw_ui(f: &mut ratatui::Frame, client: &BitChatClient, state: &TuiState) {
    let size = f.area();
    if let Some(globe) = &state.globe {
        let g = client.inner.lock().unwrap();
        globe.draw(f, &|url| g.relays.get(url).is_some_and(|r| r.connected));
        return;
    }

    let v_chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1), // Barra superior compacta
            Constraint::Min(6),    // Área principal (Chat + Barra Lateral)
            Constraint::Length(1), // Dicas de comandos sempre visíveis
            Constraint::Length(3), // Caixa de input
        ])
        .split(size);

    let (
        nick,
        active,
        pow_bits,
        ble_conns,
        ble_peers,
        ble_peer_list,
        relays_up,
        relays_total,
        pending_files,
        media_mode,
        tor_tag,
        unread_dms,
        rooms_data,
        messages,
        participants_data,
    ) = {
        let g = client.inner.lock().unwrap();
        let active = g.active_geohash.clone();
        let relays_total = g.relays.len();
        let relays_up = g.relays.values().filter(|r| r.connected).count();
        let unread_dms: usize = g
            .rooms
            .iter()
            .filter(|(k, _)| is_dm_channel(k))
            .map(|(_, r)| r.unread)
            .sum();

        let rooms_data: Vec<(String, String, usize, bool)> = g
            .room_order
            .iter()
            .map(|rk| {
                if let Some(r) = g.rooms.get(rk) {
                    let lbl = if r.is_dm {
                        format!("🔒 @{}", r.dm_label)
                    } else {
                        format!("#{} ({})", rk, r.participants.len())
                    };
                    (rk.clone(), lbl, r.unread, *rk == active)
                } else {
                    (rk.clone(), format!("#{rk}"), 0, *rk == active)
                }
            })
            .collect();

        let msgs = g
            .rooms
            .get(&active)
            .map(|r| r.messages.clone())
            .unwrap_or_default();
        let parts: Vec<(String, String)> = g
            .rooms
            .get(&active)
            .map(|r| {
                r.participants
                    .iter()
                    .map(|(pk, p)| {
                        let name = p
                            .nick
                            .clone()
                            .unwrap_or_else(|| format!("anon#{}", &pk[..4.min(pk.len())]));
                        (name, pk[..6.min(pk.len())].to_string())
                    })
                    .collect()
            })
            .unwrap_or_default();

        let ble_conns = g.mesh.connection_count();
        let ble_peer_list = g.mesh.peers_snapshot();
        let ble_peers = ble_peer_list.len();
        let pending_files = g.mesh.pending_files_snapshot().len();
        let media_mode = g.mesh.media_mode();
        let tor_tag = if g.tor_proxy.is_some() {
            " | Tor:ON"
        } else if g.config.tor_mode == "strict" {
            " | Tor:WAIT"
        } else {
            " | Tor:OFF"
        };

        (
            g.config.nick.clone(),
            active,
            g.config.pow_bits,
            ble_conns,
            ble_peers,
            ble_peer_list,
            relays_up,
            relays_total,
            pending_files,
            media_mode,
            tor_tag,
            unread_dms,
            rooms_data,
            msgs,
            parts,
        )
    };

    // 1. Barra superior estilo kbitchat Python
    let prec = precision_label(&active);
    let media_tag = match media_mode {
        MediaMode::Auto => t!(" | Files:ON").to_string(),
        MediaMode::Off => t!(" | Files:OFF").to_string(),
        MediaMode::Ask => {
            if pending_files > 0 {
                t!(" | Files:ASK({count})", count = pending_files)
            } else {
                t!(" | Files:ASK").to_string()
            }
        }
    };
    let mut header_spans = vec![
        Span::styled(
            " KChat ",
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(" #{active} ({prec}) "),
            Style::default().fg(Color::Green).add_modifier(Modifier::BOLD),
        ),
        Span::raw(format!(
            "| BLE:{ble_conns}c/{ble_peers}p | relays {relays_up}/{relays_total}{tor_tag} | PoW:{pow_bits}{media_tag}"
        )),
    ];
    if unread_dms > 0 {
        header_spans.push(Span::styled(
            format!(" | 📩 DM:{unread_dms}!"),
            Style::default().fg(Color::Magenta).add_modifier(Modifier::BOLD),
        ));
    }
    header_spans.push(Span::styled(
        format!(" | @{nick}"),
        Style::default().fg(Color::Cyan),
    ));
    f.render_widget(
        Paragraph::new(Line::from(header_spans)).style(Style::default().bg(Color::DarkGray)),
        v_chunks[0],
    );

    // 2. Corpo: Chat à esquerda + Painel lateral à direita (se terminal >= 76 colunas)
    let use_sidebar = state.show_sidebar && size.width >= 76;
    let (chat_area, sidebar_area) = if use_sidebar {
        let h_chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Min(40), Constraint::Length(28)])
            .split(v_chunks[1]);
        (h_chunks[0], Some(h_chunks[1]))
    } else {
        (v_chunks[1], None)
    };

    // Timeline unificada (mensagens do canal + notas do sistema em ordem cronológica)
    enum TimelineItem {
        Msg {
            ts: i64,
            nick: String,
            content: String,
            tp: bool,
            is_self: bool,
        },
        Sys {
            ts: i64,
            text: String,
        },
    }
    let mut timeline: Vec<TimelineItem> = Vec::with_capacity(messages.len() + state.system_notes.len());
    for m in messages {
        timeline.push(TimelineItem::Msg {
            ts: m.timestamp,
            nick: m.nick,
            content: m.content,
            tp: m.teleported,
            is_self: m.is_self,
        });
    }
    for s in &state.system_notes {
        timeline.push(TimelineItem::Sys {
            ts: s.timestamp,
            text: s.text.clone(),
        });
    }
    timeline.sort_by_key(|item| match item {
        TimelineItem::Msg { ts, .. } => *ts,
        TimelineItem::Sys { ts, .. } => *ts,
    });

    let msg_lines: Vec<Line> = if timeline.is_empty() {
        vec![Line::from(Span::styled(
            t!("No messages in this channel yet."),
            Style::default().fg(Color::DarkGray),
        ))]
    } else {
        timeline
            .iter()
            .map(|item| match item {
                TimelineItem::Msg {
                    ts,
                    nick,
                    content,
                    tp,
                    is_self,
                } => {
                    let tstr = format_hhmm(*ts);
                    let nick_style = if *is_self {
                        Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)
                    };
                    let tp_str = if *tp { " [tp]" } else { "" };
                    Line::from(vec![
                        Span::styled(format!("[{tstr}] "), Style::default().fg(Color::DarkGray)),
                        Span::styled(format!("<{nick}{tp_str}> "), nick_style),
                        Span::raw(content.as_str()),
                    ])
                }
                TimelineItem::Sys { ts, text } => {
                    let tstr = format_hhmm(*ts);
                    let color = if text.starts_with('✗') || text.starts_with('⚠') || text.starts_with('🚫') {
                        Color::Red
                    } else if text.starts_with('✓') || is_connected_note(text) {
                        Color::Green
                    } else {
                        Color::LightBlue
                    };
                    Line::from(vec![
                        Span::styled(format!("[{tstr}] * "), Style::default().fg(Color::DarkGray)),
                        Span::styled(text.as_str(), Style::default().fg(color)),
                    ])
                }
            })
            .collect()
    };

    let msg_height = chat_area.height.saturating_sub(2);
    let total_lines = msg_lines.len() as u16;
    let max_scroll = total_lines.saturating_sub(msg_height);
    let scroll_y = max_scroll.saturating_sub(state.scroll_offset);

    let chat_box = Paragraph::new(msg_lines)
        .block(Block::default().borders(Borders::ALL).title(t!("Chat #{room}", room = active)))
        .wrap(Wrap { trim: false })
        .scroll((scroll_y, 0));
    f.render_widget(chat_box, chat_area);

    // Painel lateral: Canais + Peers BLE / Online + Sistema recente
    if let Some(sb_area) = sidebar_area {
        let mut sb_lines: Vec<Line> = Vec::new();
        sb_lines.push(Line::from(Span::styled(
            t!("CHANNELS (Tab / Ctrl+←→)"),
            Style::default().fg(Color::Magenta).add_modifier(Modifier::BOLD),
        )));
        for (_, label, unread, is_cur) in &rooms_data {
            let marker = if *is_cur { ">" } else { " " };
            let badge = if *unread > 0 {
                format!(" [{unread}!]")
            } else {
                String::new()
            };
            let style = if *is_cur {
                Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)
            } else if *unread > 0 {
                Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Color::White)
            };
            sb_lines.push(Line::from(Span::styled(format!("{marker} {label}{badge}"), style)));
        }

        sb_lines.push(Line::from(""));
        sb_lines.push(Line::from(Span::styled(
            t!("BLE PEERS (#mesh)"),
            Style::default().fg(Color::Magenta).add_modifier(Modifier::BOLD),
        )));
        if ble_peer_list.is_empty() {
            sb_lines.push(Line::from(Span::styled(
                t!(" (no BLE peers)"),
                Style::default().fg(Color::DarkGray),
            )));
        } else {
            for p in &ble_peer_list {
                let short_id = &p.peer_id_hex[..6.min(p.peer_id_hex.len())];
                sb_lines.push(Line::from(Span::styled(
                    format!(" • {} ({short_id})", p.nickname),
                    Style::default().fg(Color::Green),
                )));
            }
        }

        if active != "mesh" && !is_dm_channel(&active) {
            sb_lines.push(Line::from(""));
            sb_lines.push(Line::from(Span::styled(
                t!("ONLINE IN CHANNEL"),
                Style::default().fg(Color::Magenta).add_modifier(Modifier::BOLD),
            )));
            if participants_data.is_empty() {
                sb_lines.push(Line::from(Span::styled(
                    t!(" (nobody seen)"),
                    Style::default().fg(Color::DarkGray),
                )));
            } else {
                for (name, short_pk) in participants_data.iter().take(12) {
                    sb_lines.push(Line::from(Span::styled(
                        format!(" • {name}#{short_pk}"),
                        Style::default().fg(Color::Gray),
                    )));
                }
            }
        }

        sb_lines.push(Line::from(""));
        sb_lines.push(Line::from(Span::styled(
            t!("SYSTEM (latest)"),
            Style::default().fg(Color::Magenta).add_modifier(Modifier::BOLD),
        )));
        for s in state.system_notes.iter().rev().take(4).rev() {
            sb_lines.push(Line::from(Span::styled(
                format!(" * {}", s.text),
                Style::default().fg(Color::DarkGray),
            )));
        }

        let sb_box = Paragraph::new(sb_lines)
            .block(Block::default().borders(Borders::ALL).title(t!("Panel (F2: hide)")))
            .wrap(Wrap { trim: true });
        f.render_widget(sb_box, sb_area);
    }

    // 3. Barra de autocomplete (quando digitando '/') ou dicas de comandos
    let hints = if state.input.starts_with('/') && !state.input.contains(' ') {
        let prefix = state.input.to_lowercase();
        let matches: Vec<String> = command_suggestions()
            .iter()
            .filter(|(cmd, _)| cmd.starts_with(&prefix))
            .take(5)
            .map(|(cmd, desc)| format!("{cmd} ({desc})"))
            .collect();
        if matches.is_empty() {
            Line::from(Span::styled(
                t!(" No matching command. Use /help"),
                Style::default().fg(Color::DarkGray),
            ))
        } else {
            Line::from(vec![
                Span::styled(t!(" Tab completes: "), Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)),
                Span::styled(matches.join(" | "), Style::default().fg(Color::Yellow)),
            ])
        }
    } else {
        Line::from(vec![
            Span::styled(t!(" Tips: "), Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)),
            Span::styled(
                t!("/mesh | /net [#hash] | /globe | /tor | /dm <target> <msg> | /chat <target> | /nick | /files | /help | Tab: rooms"),
                Style::default().fg(Color::Gray),
            ),
        ])
    };
    f.render_widget(Paragraph::new(hints), v_chunks[2]);

    // 4. Input
    let input_box = Paragraph::new(state.input.as_str())
        .block(Block::default().borders(Borders::ALL).title(format!("[#{active}] >")));
    f.render_widget(input_box, v_chunks[3]);

    let cursor_x = v_chunks[3].x + 1 + state.cursor as u16;
    let cursor_y = v_chunks[3].y + 1;
    f.set_cursor_position((cursor_x.min(v_chunks[3].right().saturating_sub(2)), cursor_y));
}

async fn handle_key(
    code: KeyCode,
    mods: KeyModifiers,
    client: &BitChatClient,
    state: &mut TuiState,
) {
    if let Some(globe) = &mut state.globe {
        match globe.handle_key(code, mods) {
            GlobeAction::None => {}
            GlobeAction::Close => state.globe = None,
            GlobeAction::Join { geohash, teleport } => {
                state.globe = None;
                state.scroll_offset = 0;
                client.join_channel(&geohash, teleport);
                client.refresh_relays();
                let precision = precision_label(&geohash);
                state.add_note(if teleport {
                    t!("Teleported to #{geohash} ({precision})", geohash = geohash, precision = precision)
                } else {
                    t!("Joined channel #{geohash} ({precision})", geohash = geohash, precision = precision)
                });
            }
        }
        return;
    }

    match code {
        KeyCode::Char('c') if mods.contains(KeyModifiers::CONTROL) => {
            state.should_quit = true;
        }
        KeyCode::F(2) => {
            state.show_sidebar = !state.show_sidebar;
        }
        KeyCode::Tab => {
            if state.input.starts_with('/') && !state.input.contains(' ') {
                let prefix = state.input.to_lowercase();
                if let Some((cmd, _)) = command_suggestions().iter().find(|(c, _)| c.starts_with(&prefix)) {
                    state.input = format!("{cmd} ");
                    state.cursor = state.input.chars().count();
                }
            } else {
                client.cycle_room(1);
                state.scroll_offset = 0;
            }
        }
        KeyCode::Left if mods.contains(KeyModifiers::CONTROL) => {
            client.cycle_room(-1);
            state.scroll_offset = 0;
        }
        KeyCode::Right if mods.contains(KeyModifiers::CONTROL) => {
            client.cycle_room(1);
            state.scroll_offset = 0;
        }
        KeyCode::PageUp => {
            state.scroll_offset = state.scroll_offset.saturating_add(5);
        }
        KeyCode::PageDown => {
            state.scroll_offset = state.scroll_offset.saturating_sub(5);
        }
        KeyCode::Up => {
            if !state.history.is_empty() {
                let idx = match state.hist_idx {
                    None => state.history.len() - 1,
                    Some(i) => i.saturating_sub(1),
                };
                state.hist_idx = Some(idx);
                state.input = state.history[idx].clone();
                state.cursor = state.input.chars().count();
            }
        }
        KeyCode::Down => {
            if let Some(i) = state.hist_idx {
                if i + 1 < state.history.len() {
                    let next = i + 1;
                    state.hist_idx = Some(next);
                    state.input = state.history[next].clone();
                    state.cursor = state.input.chars().count();
                } else {
                    state.hist_idx = None;
                    state.input.clear();
                    state.cursor = 0;
                }
            }
        }
        KeyCode::Left => {
            state.cursor = state.cursor.saturating_sub(1);
        }
        KeyCode::Right => {
            let max = state.input.chars().count();
            if state.cursor < max {
                state.cursor += 1;
            }
        }
        KeyCode::Backspace => {
            if state.cursor > 0 {
                let byte_idx = char_to_byte_idx(&state.input, state.cursor - 1);
                let next_byte = char_to_byte_idx(&state.input, state.cursor);
                state.input.replace_range(byte_idx..next_byte, "");
                state.cursor -= 1;
            }
        }
        KeyCode::Enter => {
            let line = state.input.trim().to_string();
            state.input.clear();
            state.cursor = 0;
            state.hist_idx = None;
            state.scroll_offset = 0;
            if !line.is_empty() {
                state.history.push(line.clone());
                if state.history.len() > 100 {
                    state.history.remove(0);
                }
                execute_input(&line, client, state).await;
            }
        }
        KeyCode::Char(c) => {
            let byte_idx = char_to_byte_idx(&state.input, state.cursor);
            state.input.insert(byte_idx, c);
            state.cursor += 1;
        }
        _ => {}
    }
}

fn char_to_byte_idx(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(i, _)| i)
        .unwrap_or(s.len())
}

async fn execute_input(line: &str, client: &BitChatClient, state: &mut TuiState) {
    if !line.starts_with('/') {
        let (ok, note) = client.send_message(line);
        if (!note.is_empty() || !ok) && !note.is_empty() {
            state.add_note(note);
        }
        return;
    }

    let trimmed_line = line.trim();
    let (cmd_raw, rest) = match trimmed_line.find(char::is_whitespace) {
        Some(idx) => (&trimmed_line[..idx], trimmed_line[idx..].trim_start()),
        None => (trimmed_line, ""),
    };
    let cmd = cmd_raw.to_lowercase();
    let (arg1, arg2) = match rest.find(char::is_whitespace) {
        Some(idx) => (&rest[..idx], rest[idx..].trim_start()),
        None => (rest, ""),
    };

    match cmd.as_str() {
        "/quit" | "/exit" | "/q" => {
            state.should_quit = true;
        }
        "/help" => {
            state.add_note(
                t!("Commands: /mesh | /net [hash|default] | /globe [search] | /j <#hash> | /tp <hash> | /nick <name> | /dm <target> <msg> | /chat <target> | /close | /npub | /who | /relays | /relay add|remove <address> | /blescan | /pow <bits> | /files [on|ask|off] | /accept | /reject | /open | /clear | /quit"),
            );
        }
        "/mesh" => {
            client.join_channel("mesh", false);
            state.add_note(t!("Switched to #mesh (Bluetooth LE)."));
        }
        "/globe" | "/globo" | "/mapa" => {
            state.globe = Some(Globe::new(&client.region_geohash(), rest));
        }
        "/tor" => {
            let mode = if arg1.is_empty() { "auto" } else { arg1 };
            let msg = client.set_tor_mode(mode).await;
            state.add_note(msg);
        }
        "/net" | "/rede" => {
            if arg1.eq_ignore_ascii_case("default") {
                if arg2.is_empty() {
                    let cur = client.inner.lock().unwrap().fallback_geohash.clone();
                    state.add_note(t!("Default /net geohash: #{geohash} ({precision})", geohash = cur, precision = precision_label(&cur)));
                } else {
                    match client.set_default_net(arg2) {
                        Ok(norm) => state.add_note(t!("Default /net geohash changed to #{geohash}", geohash = norm)),
                        Err(e) => state.add_note(e),
                    }
                }
            } else if !arg1.is_empty() {
                let norm = normalize_geohash(arg1);
                if is_valid_geohash(&norm) {
                    client.join_channel(&norm, false);
                    client.refresh_relays();
                    state.add_note(t!("Joined channel #{geohash} ({precision})", geohash = norm, precision = precision_label(&norm)));
                } else {
                    state.add_note(t!("Invalid geohash: '{geohash}'", geohash = arg1));
                }
            } else {
                let fb = client.inner.lock().unwrap().fallback_geohash.clone();
                client.join_channel(&fb, false);
                state.add_note(t!("Switched to internet channel #{geohash} ({precision})", geohash = fb, precision = precision_label(&fb)));
            }
        }
        "/j" | "/join" => {
            if arg1.is_empty() {
                state.add_note(t!("Usage: /j <#geohash> or /j mesh"));
            } else if normalize_geohash(arg1) == "mesh" {
                client.join_channel("mesh", false);
            } else {
                let norm = normalize_geohash(arg1);
                if is_valid_geohash(&norm) {
                    client.join_channel(&norm, false);
                    client.refresh_relays();
                } else {
                    state.add_note(t!("Invalid geohash: '{geohash}'", geohash = arg1));
                }
            }
        }
        "/tp" | "/teleport" => {
            let norm = normalize_geohash(arg1);
            if is_valid_geohash(&norm) {
                client.join_channel(&norm, true);
                client.refresh_relays();
                state.add_note(t!("Teleported to #{geohash}", geohash = norm));
            } else {
                state.add_note(t!("Usage: /tp <geohash>"));
            }
        }
        "/nick" | "/nome" | "/name" => {
            if arg1.is_empty() {
                state.add_note(t!("Your current nick: {nick}", nick = client.nick()));
            } else {
                let full = if arg2.is_empty() {
                    arg1.to_string()
                } else {
                    format!("{arg1} {arg2}")
                };
                client.set_nick(&full);
                state.add_note(t!("Nick changed to {nick}", nick = client.nick()));
            }
        }
        "/npub" => {
            state.add_note(t!("Your npub (Nostr DM): {npub}", npub = client.dm_npub()));
        }
        "/dm" | "/msg" => {
            if arg1.is_empty() || arg2.is_empty() {
                state.add_note(t!("Usage: /dm <nick|peer_id|npub> <message>"));
            } else {
                let (_, note) = client.send_dm_by_target(arg1, arg2);
                if !note.is_empty() {
                    state.add_note(note);
                }
            }
        }
        "/chat" | "/pv" => {
            if arg1.is_empty() {
                state.add_note(t!("Usage: /chat <nick|peer_id|npub>"));
            } else {
                let (_, note) = client.open_dm_by_target(arg1);
                if !note.is_empty() {
                    state.add_note(note);
                }
            }
        }
        "/close" => {
            let active = client.active_geohash();
            if !client.close_room(&active) {
                state.add_note(t!("Use /close inside a DM room."));
            }
        }
        "/who" => {
            let ble_peers = client.mesh().peers_snapshot();
            let ble_list: Vec<String> = ble_peers
                .iter()
                .map(|p| format!("{}({})", p.nickname, &p.peer_id_hex[..6.min(p.peer_id_hex.len())]))
                .collect();
            let active = client.active_geohash();
            let nostr_count = client
                .inner
                .lock()
                .unwrap()
                .rooms
                .get(&active)
                .map(|r| r.participants.len())
                .unwrap_or(0);
            state.add_note(t!(
                "BLE peers ({count}): [{peers}] | Participants in #{room}: {participants}",
                count = ble_list.len(),
                peers = ble_list.join(", "),
                room = active,
                participants = nostr_count
            ));
        }
        "/relay" => {
            let (_, msg) = client.relay_command(rest);
            state.add_note(msg);
        }
        "/relays" => {
            let summary = {
                let g = client.inner.lock().unwrap();
                let up = g.relays.values().filter(|r| r.connected).count();
                let total = g.relays.len();
                let sample: Vec<String> = g
                    .relays
                    .values()
                    .filter(|r| r.connected)
                    .take(5)
                    .map(|r| r.url.clone())
                    .collect();
                t!("Relays online: {up}/{total} ({relays})", up = up, total = total, relays = sample.join(", "))
            };
            state.add_note(summary);
        }
        "/blescan" => {
            state.add_note(t!("Scanning for BitChat BLE devices (4 s)…"));
            #[cfg(target_os = "linux")]
            match crate::ble::linux::scan_bitchat_ble(4.0).await {
                Ok(devs) if devs.is_empty() => state.add_note(t!("No BitChat BLE device found.")),
                Ok(devs) => {
                    for d in devs {
                        state.add_note(format!("BLE: {} ({}) RSSI={:?}", d.name, d.address, d.rssi));
                    }
                }
                Err(e) => state.add_note(t!("BLE scan error: {err}", err = e)),
            }
            #[cfg(target_os = "windows")]
            match crate::ble::windows::scan_bitchat_ble(4.0).await {
                Ok(devs) if devs.is_empty() => state.add_note(t!("No BitChat BLE device found.")),
                Ok(devs) => {
                    for d in devs {
                        state.add_note(format!("BLE: {} ({}) RSSI={:?}", d.name, d.address, d.rssi));
                    }
                }
                Err(e) => state.add_note(t!("BLE scan error: {err}", err = e)),
            }
        }
        "/pow" => {
            if let Ok(bits) = arg1.parse::<u32>() {
                client.set_pow(bits);
                state.add_note(t!("NIP-13 PoW set to {bits} bits.", bits = bits));
            } else {
                state.add_note(t!("Usage: /pow <0..24>"));
            }
        }
        "/fav" => {
            if arg1.is_empty() {
                state.add_note(t!("Usage: /fav <npub|hex>"));
            } else {
                match client.add_fav(arg1) {
                    Ok(npub) => state.add_note(t!("Favorite added: {npub}", npub = npub)),
                    Err(e) => state.add_note(e),
                }
            }
        }
        "/favs" => {
            let favs = client.inner.lock().unwrap().config.favorites.clone();
            state.add_note(t!("Favorites ({count}): {list}", count = favs.len(), list = favs.join(", ")));
        }
        "/block" => {
            if !arg1.is_empty() {
                client.block_pk(arg1);
                state.add_note(t!("Blocked: {target}", target = arg1));
            }
        }
        "/unblock" => {
            if !arg1.is_empty() && client.unblock_pk(arg1) {
                state.add_note(t!("Unblocked: {target}", target = arg1));
            }
        }
        "/send" | "/enviar" => {
            if rest.is_empty() {
                state.add_note(t!("Usage: /send <file path> (up to 2 MB; in #mesh or in a Bluetooth conversation)"));
            } else {
                let path = rest.trim().trim_matches('"').trim_matches('\'');
                let expanded = if let Some(r) = path.strip_prefix("~/") {
                    dirs::home_dir().map(|h| h.join(r).to_string_lossy().to_string()).unwrap_or(path.to_string())
                } else {
                    path.to_string()
                };
                let room = client.active_geohash();
                let (_, note, _) = client.send_file(&room, &expanded, None);
                state.add_note(note);
            }
        }
        "/slap" => {
            if !arg1.is_empty() {
                let (_, note) = client.send_message(&t!("* slaps {target} around a bit with a large trout *", target = arg1));
                if !note.is_empty() {
                    state.add_note(note);
                }
            }
        }
        "/files" | "/arquivos" | "/file" => {
            let mesh = client.mesh();
            match arg1.to_lowercase().as_str() {
                "on" | "auto" => {
                    mesh.set_media_mode(MediaMode::Auto);
                    state.add_note(t!("Media reception: AUTO (saved automatically)."));
                }
                "ask" | "perguntar" => {
                    mesh.set_media_mode(MediaMode::Ask);
                    state.add_note(t!("Media reception: ASK (asks for /accept or /reject)."));
                }
                "off" => {
                    mesh.set_media_mode(MediaMode::Off);
                    state.add_note(t!("Media reception: OFF."));
                }
                _ => {
                    let pending = mesh.pending_files_snapshot();
                    state.add_note(t!(
                        "Media: mode={mode}, pending={pending}, folder={folder}",
                        mode = mesh.media_mode().as_str(),
                        pending = pending.len(),
                        folder = mesh.media_dir().display()
                    ));
                }
            }
        }
        "/accept" | "/aceitar" => {
            let req = if arg1.is_empty() { None } else { Some(arg1) };
            let (_, msg) = client.mesh().accept_pending_file(req);
            state.add_note(msg);
        }
        "/reject" | "/recusar" => {
            let req = if arg1.is_empty() { None } else { Some(arg1) };
            let (_, msg) = client.mesh().reject_pending_file(req);
            state.add_note(msg);
        }
        "/open" | "/abrir" => {
            let target = if !arg1.is_empty() {
                Some(arg1.to_string())
            } else {
                state.last_saved_file.clone()
            };
            if let Some(path) = target {
                open_file_external(&path);
                state.add_note(t!("Opening: {path}", path = path));
            } else {
                state.add_note(t!("No file saved in this session to open."));
            }
        }
        "/clear" => {
            let active = client.active_geohash();
            if let Some(r) = client.inner.lock().unwrap().rooms.get_mut(&active) {
                r.messages.clear();
            }
        }
        "/wipe" => {
            client.inner.lock().unwrap().store.wipe();
            state.add_note(t!("Identity and local data erased!"));
        }
        _ => {
            state.add_note(t!("Unknown command: {name} (use /help)", name = cmd));
        }
    }
}

/// Notes that report a new connection (shown in green).
fn is_connected_note(text: &str) -> bool {
    [
        crate::i18n::tr("Joined channel #{geohash} ({precision})"),
        crate::i18n::tr("Connected to BLE peer {address}"),
    ]
    .iter()
    .filter_map(|template| template.split('{').next())
    .any(|prefix| !prefix.is_empty() && text.starts_with(prefix))
}

fn desktop_notify(title: &str, body: &str) {
    #[cfg(target_os = "linux")]
    {
        let _ = std::process::Command::new("notify-send")
            .args([title, body])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (title, body);
    }
}

fn open_file_external(path: &str) {
    #[cfg(target_os = "linux")]
    {
        let _ = std::process::Command::new("xdg-open")
            .arg(path)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("cmd")
            .args(["/C", "start", "", path])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
}
