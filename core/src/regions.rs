//! Mapa do mundo, regiões dos relays e busca de lugares, usados pelo `/globe`
//! no terminal (`globe.rs`) e na interface gráfica (`ipc.rs`).
//!
//! Os dados vêm do Natural Earth (domínio público); veja `core/map/gerar.py`.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use crate::geohash::{decode, haversine_km, is_valid_geohash, load_georelays, normalize_geohash, GeoRelay};

static WORLD_TXT: &str = include_str!("../map/world.txt");
static PLACES_CSV: &str = include_str!("../map/places.csv");

/// Polígonos e linhas em (lat, lon), em graus.
#[derive(Default)]
pub struct World {
    pub land: Vec<Vec<(f64, f64)>>,
    /// Mares internos (recortes na terra).
    pub water: Vec<Vec<(f64, f64)>>,
    pub borders: Vec<Vec<(f64, f64)>>,
}

pub struct Place {
    pub name: String,
    pub country: String,
    pub lat: f64,
    pub lon: f64,
    population: u64,
    is_country: bool,
    code: String,
    /// Nome e apelidos sem acento e em minúsculas.
    keys: Vec<String>,
}

/// Relays que ficam perto da mesma cidade.
pub struct RelayRegion {
    pub name: String,
    pub country: String,
    /// Centro dos relays (não da cidade).
    pub lat: f64,
    pub lon: f64,
    pub relays: Vec<GeoRelay>,
    place: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HitKind {
    Relays,
    City,
    Country,
    Geohash,
    Point,
}

impl HitKind {
    pub fn as_str(self) -> &'static str {
        match self {
            HitKind::Relays => "relays",
            HitKind::City => "city",
            HitKind::Country => "country",
            HitKind::Geohash => "geohash",
            HitKind::Point => "point",
        }
    }
}

/// Um lugar que pode ser escolhido no globo.
#[derive(Clone, Debug)]
pub struct Hit {
    pub kind: HitKind,
    pub name: String,
    pub country: String,
    pub lat: f64,
    pub lon: f64,
    /// Só em `HitKind::Geohash`: o canal digitado.
    pub geohash: String,
    /// Região de relays mais próxima (índice em `regions()`) e a distância até ela.
    pub nearest: usize,
    pub km: f64,
}

impl Hit {
    pub fn label(&self) -> String {
        if self.country.is_empty() || self.country == self.name {
            self.name.clone()
        } else {
            format!("{}, {}", self.name, self.country)
        }
    }
}

pub fn world() -> &'static World {
    static WORLD: OnceLock<World> = OnceLock::new();
    WORLD.get_or_init(|| {
        let mut w = World::default();
        for line in WORLD_TXT.lines() {
            let mut parts = line.split(' ');
            let tag = parts.next().unwrap_or("");
            let pts: Vec<(f64, f64)> = parts
                .filter_map(|p| {
                    let (lon, lat) = p.split_once(',')?;
                    Some((lat.parse::<f64>().ok()? / 100.0, lon.parse::<f64>().ok()? / 100.0))
                })
                .collect();
            match tag {
                "L" => w.land.push(pts),
                "W" => w.water.push(pts),
                "B" => w.borders.push(pts),
                _ => {}
            }
        }
        w
    })
}

fn places() -> &'static [Place] {
    static PLACES: OnceLock<Vec<Place>> = OnceLock::new();
    PLACES.get_or_init(|| {
        let mut countries: HashMap<&str, &str> = HashMap::new();
        let mut out = Vec::new();
        // Names follow the interface language: the CSV has the pt-BR name and, when it differs,
        // the English one (column nome_en). Both are searchable either way.
        let english = crate::i18n::lang() == crate::i18n::Lang::En;
        // Os países vêm antes das cidades no arquivo.
        for line in PLACES_CSV.lines().skip(1) {
            let f: Vec<&str> = line.split(';').collect();
            let (kind, code, name_pt, lat, lon, population, aliases, name_en) = match f[..] {
                [k, c, n, la, lo, p, a, e] => (k, c, n, la, lo, p, a, e),
                [k, c, n, la, lo, p, a] => (k, c, n, la, lo, p, a, ""),
                _ => continue,
            };
            let (Ok(lat), Ok(lon)) = (lat.parse(), lon.parse()) else { continue };
            let name = if english && !name_en.is_empty() { name_en } else { name_pt };
            let is_country = kind == "P";
            if is_country {
                countries.insert(code, name);
            }
            out.push(Place {
                name: name.to_string(),
                country: countries.get(code).copied().unwrap_or("").to_string(),
                lat,
                lon,
                population: population.parse().unwrap_or(0),
                is_country,
                code: code.to_string(),
                keys: [name_pt, name_en]
                    .into_iter()
                    .chain(aliases.split('|'))
                    .filter(|a| !a.is_empty())
                    .map(fold)
                    .collect(),
            });
        }
        out
    })
}

/// Cidade mais próxima de um ponto (índice em `places()`).
fn nearest_city(lat: f64, lon: f64) -> Option<(usize, f64)> {
    places()
        .iter()
        .enumerate()
        .filter(|(_, p)| !p.is_country)
        .map(|(i, p)| (i, haversine_km(lat, lon, p.lat, p.lon)))
        .min_by(|a, b| a.1.total_cmp(&b.1))
}

/// Regiões dos relays, da que tem mais relays para a que tem menos.
pub fn regions() -> &'static [RelayRegion] {
    static REGIONS: OnceLock<Vec<RelayRegion>> = OnceLock::new();
    REGIONS.get_or_init(|| group_relays(load_georelays()))
}

fn group_relays(relays: Vec<GeoRelay>) -> Vec<RelayRegion> {
    let mut by_city: HashMap<usize, Vec<GeoRelay>> = HashMap::new();
    for r in relays {
        if let Some((city, _)) = nearest_city(r.lat, r.lon) {
            by_city.entry(city).or_default().push(r);
        }
    }
    let mut out: Vec<RelayRegion> = by_city
        .into_iter()
        .map(|(place, relays)| {
            let p = &places()[place];
            // Todos estão perto da mesma cidade: a média simples basta, menos na
            // linha de data, onde a longitude muda de sinal.
            let n = relays.len() as f64;
            let dlon = |lon: f64| (lon - p.lon + 540.0).rem_euclid(360.0) - 180.0;
            let lat = relays.iter().map(|r| r.lat).sum::<f64>() / n;
            let lon = p.lon + relays.iter().map(|r| dlon(r.lon)).sum::<f64>() / n;
            RelayRegion {
                name: p.name.clone(),
                country: p.country.clone(),
                lat,
                lon: (lon + 540.0).rem_euclid(360.0) - 180.0,
                relays,
                place,
            }
        })
        .collect();
    out.sort_by(|a, b| b.relays.len().cmp(&a.relays.len()).then_with(|| a.name.cmp(&b.name)));
    out
}

pub fn host(url: &str) -> &str {
    url.trim_start_matches("wss://").trim_start_matches("ws://")
}

/// Minúsculas e sem acentos: "São Paulo" → "sao paulo".
fn fold(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.trim().chars().flat_map(char::to_lowercase) {
        match c {
            'á' | 'à' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' | 'ả' | 'ạ' | 'ầ' => out.push('a'),
            'ç' | 'ć' | 'č' => out.push('c'),
            'ḑ' | 'ď' | 'đ' | 'ḍ' => out.push('d'),
            'é' | 'è' | 'ê' | 'ë' | 'ē' | 'ė' | 'ę' | 'ě' | 'ế' | 'ệ' | 'ə' => out.push('e'),
            'ğ' | 'ġ' => out.push('g'),
            'ḩ' | 'ḥ' | 'ħ' => out.push('h'),
            'í' | 'ì' | 'î' | 'ï' | 'ī' | 'į' | 'ı' | 'ị' => out.push('i'),
            'ķ' => out.push('k'),
            'ł' | 'ļ' => out.push('l'),
            'ñ' | 'ń' | 'ň' | 'ņ' => out.push('n'),
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ő' | 'ồ' | 'ộ' | 'ơ' => out.push('o'),
            'ř' => out.push('r'),
            'ś' | 'š' | 'ş' | 'ș' | 'ṣ' => out.push('s'),
            'ţ' | 'ț' | 'ť' | 'ṭ' => out.push('t'),
            'ú' | 'ù' | 'û' | 'ü' | 'ū' | 'ů' | 'ű' | 'ư' => out.push('u'),
            'ý' | 'ÿ' => out.push('y'),
            'ź' | 'ż' | 'ž' | 'ẕ' => out.push('z'),
            'æ' => out.push_str("ae"),
            'ß' => out.push_str("ss"),
            // Acentos soltos (forma decomposta) e apóstrofos não contam.
            '\u{300}'..='\u{36f}' | '\'' | '’' | '‘' | '`' | 'ʻ' | 'ʿ' => {}
            '-' => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

/// 0 = igual, 1 = começa com, 2 = alguma palavra começa com, 3 = contém.
fn score(key: &str, query: &str) -> Option<u8> {
    if key == query {
        Some(0)
    } else if key.starts_with(query) {
        Some(1)
    } else if key.split([' ', '(', '.']).any(|w| w.starts_with(query)) || key.contains(&format!(" {query}")) {
        Some(2)
    } else if query.chars().count() >= 3 && key.contains(query) {
        Some(3)
    } else {
        None
    }
}

fn best_score(keys: &[String], query: &str) -> Option<u8> {
    keys.iter().filter_map(|k| score(k, query)).min()
}

fn make_hit(kind: HitKind, name: &str, country: &str, lat: f64, lon: f64) -> Hit {
    let (nearest, km) = regions()
        .iter()
        .enumerate()
        .map(|(i, r)| (i, haversine_km(lat, lon, r.lat, r.lon)))
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap_or((0, 0.0));
    Hit {
        kind,
        name: name.to_string(),
        country: country.to_string(),
        lat,
        lon,
        geohash: String::new(),
        nearest,
        km,
    }
}

pub fn region_hit(i: usize) -> Hit {
    let r = &regions()[i];
    Hit { nearest: i, km: 0.0, ..make_hit(HitKind::Relays, &r.name, &r.country, r.lat, r.lon) }
}

/// Ponto qualquer do globo, descrito pela cidade mais próxima.
pub fn point_hit(lat: f64, lon: f64) -> Hit {
    let (name, country) = match nearest_city(lat, lon) {
        Some((i, km)) if km <= 400.0 => (t!("Near {place}", place = places()[i].name), places()[i].country.as_str()),
        _ => (t!("Point on the map").to_string(), ""),
    };
    make_hit(HitKind::Point, &name, country, lat, lon)
}

pub fn geohash_hit(gh: &str) -> Hit {
    let gh = normalize_geohash(gh);
    let (lat, lon) = decode(&gh);
    let near = point_hit(lat, lon);
    Hit { kind: HitKind::Geohash, name: format!("#{gh}"), country: near.label(), geohash: gh, ..near }
}

/// Busca por cidade, país, endereço de relay ou geohash (`#6gyf`).
/// Sem texto, devolve todas as regiões de relays.
pub fn search(query: &str, limit: usize) -> Vec<Hit> {
    let raw = query.trim();
    if raw.is_empty() {
        return (0..regions().len()).map(region_hit).collect();
    }
    if let Some(gh) = raw.strip_prefix('#') {
        return if is_valid_geohash(gh) { vec![geohash_hit(gh)] } else { Vec::new() };
    }
    let q = fold(raw);
    if q.is_empty() {
        return Vec::new();
    }

    let mut country_scores: HashMap<&str, u8> = HashMap::new();
    for p in places().iter().filter(|p| p.is_country) {
        if let Some(s) = best_score(&p.keys, &q) {
            country_scores.insert(&p.code, s);
        }
    }

    // (pontuação, tipo, -tamanho): regiões com relays na frente em caso de empate.
    let mut found: Vec<((u8, u8, i64), Hit)> = Vec::new();
    let mut used: HashSet<usize> = HashSet::new();
    for (i, r) in regions().iter().enumerate() {
        let p = &places()[r.place];
        let by_name = best_score(&p.keys, &q);
        // Pelo país, entra logo depois do próprio país.
        let by_country = country_scores.get(p.code.as_str()).copied();
        let by_host = r.relays.iter().filter_map(|x| score(host(&x.url), &q)).min().map(|s| s.max(1));
        let rank = [by_name.map(|s| (s, 0)), by_country.map(|s| (s, 2)), by_host.map(|s| (s, 3))];
        if let Some((s, t)) = rank.into_iter().flatten().min() {
            used.insert(r.place);
            found.push(((s, t, -(r.relays.len() as i64)), region_hit(i)));
        }
    }
    for (i, p) in places().iter().enumerate() {
        if used.contains(&i) {
            continue;
        }
        let Some(s) = best_score(&p.keys, &q) else { continue };
        let kind = if p.is_country { HitKind::Country } else { HitKind::City };
        found.push(((s, 1, -(p.population as i64)), make_hit(kind, &p.name, &p.country, p.lat, p.lon)));
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    // Cidades-Estado aparecem como país e como cidade: fica a primeira.
    let mut seen = HashSet::new();
    let mut hits: Vec<Hit> = found.into_iter().map(|(_, h)| h).filter(|h| seen.insert(h.label())).collect();
    hits.truncate(limit);
    if hits.is_empty() && is_valid_geohash(raw) {
        hits.push(geohash_hit(raw));
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(q: &str) -> Vec<String> {
        search(q, 30).iter().map(Hit::label).collect()
    }

    #[test]
    fn embedded_map_is_complete() {
        let w = world();
        assert_eq!((w.land.len(), w.water.len(), w.borders.len()), (127, 1, 333));
        for (lat, lon) in w.land.iter().chain(&w.water).chain(&w.borders).flatten() {
            assert!(lat.abs() <= 90.0 && lon.abs() <= 180.0);
        }
        assert_eq!(places().len(), PLACES_CSV.lines().count() - 1, "nenhuma linha pode ser descartada");
        assert!(places().iter().all(|p| !p.country.is_empty()));
    }

    #[test]
    fn every_place_can_be_typed_without_accents() {
        for p in places() {
            for k in &p.keys {
                assert!(k.is_ascii(), "{} → {k}", p.name);
            }
        }
    }

    #[test]
    fn every_relay_belongs_to_exactly_one_region() {
        let total: usize = regions().iter().map(|r| r.relays.len()).sum();
        assert_eq!(total, load_georelays().len());
        assert_eq!(regions()[0].name, "Toronto");
        for r in regions() {
            for x in &r.relays {
                assert!(haversine_km(r.lat, r.lon, x.lat, x.lon) < 150.0, "{} longe de {}", x.url, r.name);
            }
        }
    }

    #[test]
    fn regions_across_the_date_line_are_not_averaged_to_greenwich() {
        let relay = |lon| GeoRelay { url: "wss://x".into(), lat: -18.1, lon };
        let g = group_relays(vec![relay(179.9), relay(-179.9)]);
        assert_eq!(g.len(), 1);
        assert!(g[0].lon.abs() > 179.0, "lon = {}", g[0].lon);
    }

    #[test]
    fn search_finds_cities_countries_relays_and_geohashes() {
        assert_eq!(search("", 5).len(), regions().len());
        assert_eq!(labels("sao paulo")[0], "São Paulo, Brazil");
        assert_eq!(labels("SÃO PAULO")[0], "São Paulo, Brazil");
        assert_eq!(labels("new york")[0], "New York, United States");
        assert_eq!(labels("holanda")[0], "Netherlands");

        let canada = labels("canadá");
        assert_eq!(canada[0], "Canada");
        assert!(canada.contains(&"Toronto, Canada".to_string()) && canada.contains(&"Montreal, Canada".to_string()));

        let nos = search("nos.lol", 30);
        assert_eq!(nos[0].kind, HitKind::Relays);
        assert!(regions()[nos[0].nearest].relays.iter().any(|r| r.url == "wss://nos.lol"));

        let gh = search("#6gyf", 30);
        assert_eq!((gh.len(), gh[0].kind, gh[0].geohash.as_str()), (1, HitKind::Geohash, "6gyf"));
        assert!(gh[0].country.contains("Brazil"));

        assert_eq!(labels("singapura"), ["Singapore"]);
        for nothing in ["#ail", "zzqqxx!", "#"] {
            assert!(search(nothing, 30).is_empty(), "{nothing}");
        }
        assert!(search("a", 30).len() == 30);
    }

    #[test]
    fn hits_point_to_the_nearest_relays() {
        let sp = &search("são paulo", 1)[0];
        assert_eq!(sp.kind, HitKind::City);
        assert_eq!(regions()[sp.nearest].name, "Ipatinga");
        assert!((400.0..800.0).contains(&sp.km));
        assert!(point_hit(-23.5, -46.5).name.starts_with("Near "));
        assert_eq!(point_hit(-40.0, -130.0).name, "Point on the map");
    }
}
