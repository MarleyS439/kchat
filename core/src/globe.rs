//! Globo 3D em Braille do comando `/globe` (modo terminal): mostra as regiões
//! dos relays e deixa pesquisar ou escolher uma para entrar no canal dela.

use crossterm::event::{KeyCode, KeyModifiers};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::canvas::{Canvas, Line as CanvasLine, Points};
use ratatui::widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap};

use crate::geohash::{decode, encode, is_valid_geohash, precision_label};
use crate::regions::{regions, search, world, Hit, HitKind};

const MAX_RESULTS: usize = 40;
const MIN_ZOOM: f64 = 1.0;
const MAX_ZOOM: f64 = 6.0;

/// O que a interface deve fazer depois de uma tecla.
#[derive(Debug, PartialEq, Eq)]
pub enum GlobeAction {
    None,
    Close,
    Join { geohash: String, teleport: bool },
}

pub struct Globe {
    /// Longitude e latitude no centro da tela.
    yaw: f64,
    pitch: f64,
    zoom: f64,
    /// Canal em que a pessoa está (marcado com ★).
    home: String,
    query: String,
    typing: bool,
    hits: Vec<Hit>,
    selected: Option<usize>,
    precision: usize,
    teleport: bool,
}

/// Projeta (lat, lon) numa esfera unitária vista de frente para (pitch, yaw).
/// Retorna `None` para pontos do outro lado do globo.
fn project_3d(lat_deg: f64, lon_deg: f64, yaw_deg: f64, pitch_deg: f64) -> Option<(f64, f64)> {
    let lat = lat_deg.to_radians();
    let lon = (lon_deg - yaw_deg).to_radians();
    let pitch = pitch_deg.to_radians();

    let x0 = lat.cos() * lon.sin();
    let y0 = lat.sin();
    let z0 = lat.cos() * lon.cos();

    let y1 = y0 * pitch.cos() - z0 * pitch.sin();
    let z1 = y0 * pitch.sin() + z0 * pitch.cos();
    (z1 >= 0.0).then_some((x0, y1))
}

impl Globe {
    pub fn new(home: &str, query: &str) -> Self {
        let mut g = Globe {
            yaw: 0.0,
            pitch: 0.0,
            zoom: MIN_ZOOM,
            home: home.to_string(),
            query: query.trim().to_string(),
            typing: false,
            hits: Vec::new(),
            selected: None,
            precision: 2,
            teleport: false,
        };
        g.go_home();
        g.run_search();
        if !g.query.is_empty() {
            g.select(0);
            g.typing = g.hits.is_empty();
        }
        g
    }

    fn go_home(&mut self) {
        if is_valid_geohash(&self.home) {
            let (lat, lon) = decode(&self.home);
            self.look_at(lat, lon);
        }
    }

    fn look_at(&mut self, lat: f64, lon: f64) {
        self.yaw = lon;
        self.pitch = lat.clamp(-80.0, 80.0);
    }

    fn run_search(&mut self) {
        self.hits = search(&self.query, MAX_RESULTS);
        self.selected = None;
    }

    fn select(&mut self, i: usize) {
        if let Some(h) = self.hits.get(i) {
            let (lat, lon) = (h.lat, h.lon);
            self.selected = Some(i);
            self.look_at(lat, lon);
        }
    }

    fn step(&mut self, delta: isize) {
        let n = self.hits.len() as isize;
        if n > 0 {
            let next = match self.selected {
                Some(i) => (i as isize + delta).rem_euclid(n),
                None if delta > 0 => 0,
                None => n - 1,
            };
            self.select(next as usize);
        }
    }

    fn selected_hit(&self) -> Option<&Hit> {
        self.selected.and_then(|i| self.hits.get(i))
    }

    /// Canal da seleção atual.
    fn channel(&self) -> Option<String> {
        self.selected_hit().map(|h| match h.kind {
            HitKind::Geohash => h.geohash.clone(),
            _ => encode(h.lat, h.lon, self.precision),
        })
    }

    pub fn handle_key(&mut self, code: KeyCode, mods: KeyModifiers) -> GlobeAction {
        if code == KeyCode::Char('c') && mods.contains(KeyModifiers::CONTROL) {
            return GlobeAction::Close;
        }
        match code {
            KeyCode::Tab => self.step(1),
            KeyCode::BackTab => self.step(-1),
            _ if self.typing => self.typing_key(code),
            KeyCode::Esc if !self.query.is_empty() => {
                self.query.clear();
                self.run_search();
            }
            KeyCode::Esc | KeyCode::Char('q') => return GlobeAction::Close,
            KeyCode::Enter => {
                if let Some(geohash) = self.channel() {
                    return GlobeAction::Join { geohash, teleport: self.teleport };
                }
            }
            KeyCode::Char('/') => self.typing = true,
            KeyCode::Left | KeyCode::Char('h') => self.yaw -= 10.0 / self.zoom,
            KeyCode::Right | KeyCode::Char('l') => self.yaw += 10.0 / self.zoom,
            KeyCode::Up | KeyCode::Char('k') => self.pitch = (self.pitch + 8.0 / self.zoom).min(80.0),
            KeyCode::Down | KeyCode::Char('j') => self.pitch = (self.pitch - 8.0 / self.zoom).max(-80.0),
            KeyCode::Char('+') | KeyCode::Char('=') => self.zoom = (self.zoom * 1.4).min(MAX_ZOOM),
            KeyCode::Char('-') => self.zoom = (self.zoom / 1.4).max(MIN_ZOOM),
            KeyCode::Char('r') => self.go_home(),
            KeyCode::Char('t') => self.teleport = !self.teleport,
            KeyCode::Char(c @ '2'..='7') => self.precision = c as usize - '0' as usize,
            _ => {}
        }
        GlobeAction::None
    }

    fn typing_key(&mut self, code: KeyCode) {
        match code {
            KeyCode::Up => self.step(-1),
            KeyCode::Down => self.step(1),
            KeyCode::Enter => {
                if self.selected.is_none() && !self.query.is_empty() {
                    self.select(0);
                }
                self.typing = false;
            }
            KeyCode::Esc => {
                self.query.clear();
                self.typing = false;
                self.run_search();
            }
            KeyCode::Backspace => {
                self.query.pop();
                self.run_search();
            }
            KeyCode::Char(c) if self.query.chars().count() < 60 => {
                self.query.push(c);
                self.run_search();
            }
            _ => {}
        }
    }

    /// `is_up(url)` diz se o relay está conectado agora.
    pub fn draw(&self, f: &mut ratatui::Frame, is_up: &dyn Fn(&str) -> bool) {
        let size = f.area();
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(6), Constraint::Length(1)])
            .split(size);
        // Em terminal estreito a lista fica embaixo do globo.
        let (dir, side) = if size.width >= 90 {
            (Direction::Horizontal, Constraint::Length(40))
        } else {
            (Direction::Vertical, Constraint::Length(rows[0].height / 2))
        };
        let cols = Layout::default()
            .direction(dir)
            .constraints([Constraint::Min(8), side])
            .split(rows[0]);

        self.draw_globe(f, cols[0], is_up);
        self.draw_side(f, cols[1], is_up);
        let hints = if self.typing {
            t!(" Type a city, country, relay or #geohash | ↑↓: choose | Enter: confirm | Esc: clear")
        } else {
            t!(" /: search | Tab: next | Enter: join | Arrows: rotate | +/-: zoom | 2-7: size | T: teleport | R: center | Q: quit")
        };
        f.render_widget(Paragraph::new(hints).style(Style::default().fg(Color::Gray)), rows[1]);
    }

    fn draw_globe(&self, f: &mut ratatui::Frame, area: Rect, is_up: &dyn Fn(&str) -> bool) {
        // Cada célula tem 2×4 pontos Braille: ajusta os eixos para o globo ficar redondo.
        let w = f64::from(area.width.saturating_sub(2).max(1)) * 2.0;
        let h = f64::from(area.height.saturating_sub(2).max(1)) * 4.0;
        let half = 1.06 / self.zoom;
        let (hx, hy) = (half * (w / h).max(1.0), half * (h / w).max(1.0));
        let proj = |lat: f64, lon: f64| project_3d(lat, lon, self.yaw, self.pitch);

        let regs = regions();
        let online: Vec<bool> = regs.iter().map(|r| r.relays.iter().any(|x| is_up(&x.url))).collect();
        let canvas = Canvas::default()
            .block(Block::default().borders(Borders::ALL).title(t!(" Relay globe ")))
            .x_bounds([-hx, hx])
            .y_bounds([-hy, hy])
            .paint(move |ctx| {
                let mut dots: Vec<(f64, f64)> = Vec::new();
                for lon in (-180..180).step_by(30) {
                    dots.extend((-80..=80).step_by(4).filter_map(|lat| proj(f64::from(lat), f64::from(lon))));
                }
                for lat in (-60..=60).step_by(30) {
                    dots.extend((-180..180).step_by(4).filter_map(|lon| proj(f64::from(lat), f64::from(lon))));
                }
                ctx.draw(&Points { coords: &dots, color: Color::Rgb(50, 50, 70) });
                let rim: Vec<(f64, f64)> = (0..720).map(|i| f64::from(i).to_radians() / 2.0).map(|a| (a.cos(), a.sin())).collect();
                ctx.draw(&Points { coords: &rim, color: Color::DarkGray });

                let w = world();
                let lines = |ctx: &mut ratatui::widgets::canvas::Context, set: &[Vec<(f64, f64)>], color: Color| {
                    for line in set {
                        for p in line.windows(2) {
                            if is_map_edge(p[0], p[1]) {
                                continue;
                            }
                            if let (Some((x1, y1)), Some((x2, y2))) = (proj(p[0].0, p[0].1), proj(p[1].0, p[1].1)) {
                                ctx.draw(&CanvasLine { x1, y1, x2, y2, color });
                            }
                        }
                    }
                };
                lines(ctx, &w.borders, Color::Rgb(40, 80, 40));
                ctx.layer();
                lines(ctx, &w.land, Color::Green);
                lines(ctx, &w.water, Color::Green);
                ctx.layer();

                // Da menor para a maior, para as principais ficarem por cima.
                for (i, r) in regs.iter().enumerate().rev() {
                    if let Some((x, y)) = proj(r.lat, r.lon) {
                        let symbol = if r.relays.len() >= 5 { "●" } else { "•" };
                        let color = if online[i] { Color::LightGreen } else { Color::Cyan };
                        ctx.print(x, y, Span::styled(symbol, Style::default().fg(color)));
                    }
                }
                if is_valid_geohash(&self.home) {
                    let (lat, lon) = decode(&self.home);
                    if let Some((x, y)) = proj(lat, lon) {
                        ctx.print(x, y, Span::styled("★", Style::default().fg(Color::Yellow)));
                    }
                }
                if let Some(h) = self.selected_hit() {
                    if let Some((x, y)) = proj(h.lat, h.lon) {
                        let style = Style::default().fg(Color::Black).bg(Color::Yellow);
                        ctx.print(x, y, Span::styled(format!("◉ {}", h.name), style));
                    }
                }
            });
        f.render_widget(canvas, area);
    }

    fn draw_side(&self, f: &mut ratatui::Frame, area: Rect, is_up: &dyn Fn(&str) -> bool) {
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(3), Constraint::Min(3), Constraint::Length(7)])
            .split(area);

        let (text, color) = match (self.typing, self.query.is_empty()) {
            (true, _) => (format!("{}▏", self.query), Color::Yellow),
            (false, true) => (t!("press / to search").to_string(), Color::DarkGray),
            (false, false) => (self.query.clone(), Color::White),
        };
        f.render_widget(
            Paragraph::new(text)
                .style(Style::default().fg(color))
                .block(Block::default().borders(Borders::ALL).title(t!(" Search "))),
            rows[0],
        );

        let items: Vec<ListItem> = self
            .hits
            .iter()
            .map(|h| {
                let info = match h.kind {
                    HitKind::Relays => format!(" ({})", regions()[h.nearest].relays.len()),
                    _ => String::new(),
                };
                ListItem::new(Line::from(vec![
                    Span::raw(h.label()),
                    Span::styled(info, Style::default().fg(Color::Cyan)),
                ]))
            })
            .collect();
        let title = if self.query.is_empty() { t!(" Regions with relays ") } else { t!(" Results ") };
        let block = Block::default().borders(Borders::ALL).title(title);
        if items.is_empty() {
            f.render_widget(Paragraph::new(t!("Nothing found.")).block(block), rows[1]);
        } else {
            let list = List::new(items)
                .block(block)
                .highlight_symbol("▶ ")
                .highlight_style(Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD));
            let mut st = ListState::default().with_selected(self.selected);
            f.render_stateful_widget(list, rows[1], &mut st);
        }

        let mut lines = Vec::new();
        match (self.selected_hit(), self.channel()) {
            (Some(h), Some(ch)) => {
                let r = &regions()[h.nearest];
                let up = r.relays.iter().filter(|x| is_up(&x.url)).count();
                lines.push(Line::from(Span::styled(h.label(), Style::default().add_modifier(Modifier::BOLD))));
                lines.push(Line::from(if h.kind == HitKind::Relays {
                    t!("{count} relay(s), {up} connected", count = r.relays.len(), up = up)
                } else {
                    t!("Nearest relays: {region} ({km} km)", region = r.name, km = format!("{:.0}", h.km))
                }));
                lines.push(Line::from(vec![
                    Span::raw(t!("Channel: ")),
                    Span::styled(format!("#{ch}"), Style::default().fg(Color::Yellow)),
                    Span::raw(format!(" ({})", precision_label(&ch))),
                ]));
                lines.push(Line::from(if self.teleport { t!("Teleport: yes") } else { t!("Teleport: no") }));
            }
            _ => lines.push(Line::from(t!("Choose a region with Tab or search with /."))),
        }
        f.render_widget(
            Paragraph::new(lines)
                .wrap(Wrap { trim: true })
                .block(Block::default().borders(Borders::ALL).title(t!(" Selection "))),
            rows[2],
        );
    }
}

/// Arestas artificiais do arquivo: o corte em ±180° e a base da Antártida.
fn is_map_edge(a: (f64, f64), b: (f64, f64)) -> bool {
    (a.1.abs() >= 179.9 && b.1.abs() >= 179.9) || (a.0 <= -89.9 && b.0 <= -89.9)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    fn press(g: &mut Globe, code: KeyCode) -> GlobeAction {
        g.handle_key(code, KeyModifiers::NONE)
    }

    fn type_text(g: &mut Globe, text: &str) {
        press(g, KeyCode::Char('/'));
        for c in text.chars() {
            press(g, KeyCode::Char(c));
        }
    }

    fn screen(g: &Globe, w: u16, h: u16) -> String {
        let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
        t.draw(|f| g.draw(f, &|url| url == "wss://nos.lol")).unwrap();
        let buf = t.backend().buffer().clone();
        (0..h)
            .map(|y| (0..w).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>() + "\n")
            .collect()
    }

    #[test]
    fn looking_at_a_place_centers_it() {
        for (lat, lon) in [(-23.5, -46.6), (60.2, 24.9), (0.0, 179.0)] {
            let mut g = Globe::new("", "");
            g.look_at(lat, lon);
            let (x, y) = project_3d(lat, lon, g.yaw, g.pitch).expect("visível");
            assert!(x.abs() < 1e-9 && y.abs() < 1e-9, "({lat}, {lon}) → ({x}, {y})");
            assert!(project_3d(-lat, lon + 180.0, g.yaw, g.pitch).is_none(), "o outro lado não aparece");
        }
    }

    #[test]
    fn search_select_and_join() {
        let mut g = Globe::new("6g", "");
        assert_eq!(press(&mut g, KeyCode::Enter), GlobeAction::None, "sem seleção não entra em nada");
        type_text(&mut g, "helsinque");
        assert_eq!(press(&mut g, KeyCode::Enter), GlobeAction::None, "o 1º Enter só confirma a busca");
        assert_eq!(g.selected_hit().unwrap().name, "Helsinki");
        press(&mut g, KeyCode::Char('4'));
        press(&mut g, KeyCode::Char('t'));
        let expected = encode(60.1699, 24.9384, 4);
        assert_eq!(press(&mut g, KeyCode::Enter), GlobeAction::Join { geohash: expected, teleport: true });
    }

    #[test]
    fn letters_typed_in_the_search_are_not_shortcuts() {
        let mut g = Globe::new("6g", "");
        type_text(&mut g, "quito");
        assert_eq!(g.query, "quito");
        assert!(g.typing);
        press(&mut g, KeyCode::Esc);
        assert!(!g.typing && g.query.is_empty());
        assert_eq!(press(&mut g, KeyCode::Char('q')), GlobeAction::Close);
    }

    #[test]
    fn typed_geohash_keeps_its_own_size() {
        let mut g = Globe::new("6g", "#u4pru");
        let join = GlobeAction::Join { geohash: "u4pru".into(), teleport: false };
        assert_eq!(press(&mut g, KeyCode::Enter), join);
    }

    #[test]
    fn draws_in_any_terminal_size() {
        let g = Globe::new("6g", "toronto");
        let s = screen(&g, 130, 40);
        println!("{s}");
        for expected in ["◉ Toronto", "Toronto, Canada (42)", "#dp", "42 relay(s)"] {
            assert!(s.contains(expected), "faltou '{expected}'");
        }
        for (w, h) in [(80, 24), (20, 8), (1, 1)] {
            screen(&g, w, h);
            screen(&Globe::new("mesh", "nada disso existe"), w, h);
        }
    }
}
