//! Utilitários de Geohash e seleção de GeoRelays compatível com BitChat.

use std::collections::HashSet;

use tokio_tungstenite::tungstenite::http::Uri;

pub const BASE32_ALPHABET: &[u8; 32] = b"0123456789bcdefghjkmnpqrstuvwxyz";

pub const BUILTIN_RELAYS: &[&str] = &[
    "wss://relay.damus.io",
    "wss://nos.lol",
    "wss://relay.primal.net",
    "wss://offchain.pub",
    "wss://nostr21.com",
    "wss://relay.nostr.com",
    "wss://nostr.mom",
    "wss://purplerelay.com",
    "wss://no.str.cr",
    "wss://nostr.girino.org",
];

// Padrão: São Paulo / SP
pub const DEFAULT_LAT: f64 = -23.5505;
pub const DEFAULT_LON: f64 = -46.6333;

static EMBEDDED_RELAYS_CSV: &str = include_str!("../relays/online_relays_gps.csv");

#[derive(Debug, Clone)]
pub struct GeoRelay {
    pub url: String,
    pub lat: f64,
    pub lon: f64,
}

fn base32_index(ch: u8) -> Option<usize> {
    BASE32_ALPHABET.iter().position(|&b| b == ch)
}

pub fn normalize_geohash(gh: &str) -> String {
    gh.trim().to_lowercase().trim_start_matches('#').to_string()
}

pub fn is_valid_geohash(gh: &str) -> bool {
    let s = normalize_geohash(gh);
    (1..=12).contains(&s.len()) && s.bytes().all(|b| base32_index(b).is_some())
}

pub fn encode(lat: f64, lon: f64, precision: usize) -> String {
    let mut lat_min = -90.0_f64;
    let mut lat_max = 90.0_f64;
    let mut lon_min = -180.0_f64;
    let mut lon_max = 180.0_f64;
    let mut bits = 0_u8;
    let mut bit_val = 0_usize;
    let mut is_lon = true;
    let mut out = String::with_capacity(precision);

    while out.len() < precision {
        if is_lon {
            let mid = (lon_min + lon_max) / 2.0;
            if lon >= mid {
                bit_val = (bit_val << 1) | 1;
                lon_min = mid;
            } else {
                bit_val <<= 1;
                lon_max = mid;
            }
        } else {
            let mid = (lat_min + lat_max) / 2.0;
            if lat >= mid {
                bit_val = (bit_val << 1) | 1;
                lat_min = mid;
            } else {
                bit_val <<= 1;
                lat_max = mid;
            }
        }
        is_lon = !is_lon;
        bits += 1;
        if bits == 5 {
            out.push(BASE32_ALPHABET[bit_val] as char);
            bits = 0;
            bit_val = 0;
        }
    }
    out
}

pub fn decode_bbox(geohash: &str) -> (f64, f64, f64, f64) {
    let gh = normalize_geohash(geohash);
    let mut lat_min = -90.0_f64;
    let mut lat_max = 90.0_f64;
    let mut lon_min = -180.0_f64;
    let mut lon_max = 180.0_f64;
    let mut is_lon = true;

    for b in gh.bytes() {
        let Some(val) = base32_index(b) else {
            break;
        };
        for mask in [16_usize, 8, 4, 2, 1] {
            if is_lon {
                let mid = (lon_min + lon_max) / 2.0;
                if (val & mask) != 0 {
                    lon_min = mid;
                } else {
                    lon_max = mid;
                }
            } else {
                let mid = (lat_min + lat_max) / 2.0;
                if (val & mask) != 0 {
                    lat_min = mid;
                } else {
                    lat_max = mid;
                }
            }
            is_lon = !is_lon;
        }
    }
    (lat_min, lat_max, lon_min, lon_max)
}

pub fn decode(geohash: &str) -> (f64, f64) {
    let (lat_min, lat_max, lon_min, lon_max) = decode_bbox(geohash);
    ((lat_min + lat_max) / 2.0, (lon_min + lon_max) / 2.0)
}

pub fn precision_label(geohash: &str) -> &'static str {
    let norm = normalize_geohash(geohash);
    if norm == "mesh" {
        return "Bluetooth LE";
    }
    if norm.starts_with("dm:") || norm.starts_with("ble:") {
        return t!("Private");
    }
    match norm.len() {
        0..=2 => t!("Region"),
        3..=4 => t!("State/Province"),
        5 => t!("City"),
        6 => t!("Neighborhood"),
        _ => t!("Block"),
    }
}

pub fn allows_presence_broadcast(geohash: &str) -> bool {
    let norm = normalize_geohash(geohash);
    norm != "mesh" && !norm.starts_with("dm:") && !norm.starts_with("ble:") && norm.len() <= 5
}

pub fn haversine_km(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let r = 6371.0_f64;
    let phi1 = lat1.to_radians();
    let phi2 = lat2.to_radians();
    let dphi = (lat2 - lat1).to_radians();
    let dl = (lon2 - lon1).to_radians();
    let a = (dphi / 2.0).sin().powi(2) + phi1.cos() * phi2.cos() * (dl / 2.0).sin().powi(2);
    2.0 * r * a.sqrt().atan2((1.0 - a).sqrt())
}

fn normalize_relay_url(raw: &str) -> String {
    let mut u = raw.trim().trim_end_matches('/').to_string();
    if !u.starts_with("ws://") && !u.starts_with("wss://") {
        u = format!("wss://{u}");
    }
    if u.starts_with("wss://") && u.ends_with(":443") {
        u.truncate(u.len() - 4);
    }
    u
}

/// Confere e padroniza um endereço digitado: `Relay.Example.com/` → `wss://relay.example.com`.
pub fn parse_relay_url(raw: &str) -> Result<String, String> {
    let raw = raw.trim();
    let invalid = || t!("Invalid relay address: '{address}' (e.g. wss://relay.example.com)", address = raw);
    let (scheme, rest) = match raw.split_once("://") {
        Some((s, r)) => (s.to_lowercase(), r),
        None => ("wss".to_string(), raw),
    };
    if (scheme != "wss" && scheme != "ws") || raw.len() > 200 {
        return Err(invalid());
    }
    let uri: Uri = format!("{scheme}://{rest}").parse().map_err(|_| invalid())?;
    let host = uri.host().unwrap_or("").to_lowercase();
    // "relay" sozinho quase sempre é engano; numa rede local, a porta deixa claro.
    let complete = host.contains('.') || host.starts_with('[') || host == "localhost" || uri.port().is_some();
    // O endereço tem de ser só host[:porta]: recusa usuário@ e porta fora da faixa.
    let typed_port = uri.port().map(|p| format!(":{p}")).unwrap_or_default();
    let clean = uri.authority().is_some_and(|a| a.as_str().to_lowercase() == format!("{host}{typed_port}"));
    if host.trim_matches('.').is_empty() || !complete || !clean {
        return Err(invalid());
    }
    let default_port = if scheme == "wss" { 443 } else { 80 };
    let port = uri.port_u16().filter(|p| *p != default_port).map(|p| format!(":{p}")).unwrap_or_default();
    let path = uri.path_and_query().map(|p| p.as_str().trim_end_matches('/')).unwrap_or("");
    Ok(format!("{scheme}://{host}{port}{path}"))
}

pub fn load_georelays() -> Vec<GeoRelay> {
    let mut relays = Vec::new();
    for line in EMBEDDED_RELAYS_CSV.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let parts: Vec<&str> = trimmed.split(',').collect();
        if parts.len() < 3 {
            continue;
        }
        if parts[0].trim().eq_ignore_ascii_case("relay url") {
            continue;
        }
        if let (Ok(lat), Ok(lon)) = (parts[1].trim().parse::<f64>(), parts[2].trim().parse::<f64>()) {
            relays.push(GeoRelay {
                url: normalize_relay_url(parts[0]),
                lat,
                lon,
            });
        }
    }
    relays
}

pub fn select_relays_for_geohash(
    geohash: &str,
    georelays: &[GeoRelay],
    nearest_count: usize,
) -> Vec<String> {
    let mut urls: Vec<String> = BUILTIN_RELAYS.iter().map(|s| (*s).to_string()).collect();
    let mut seen: HashSet<String> = urls.iter().cloned().collect();

    let bitchat_relay = "wss://bitchat.nostr1.com".to_string();
    if seen.insert(bitchat_relay.clone()) {
        urls.push(bitchat_relay);
    }

    if !georelays.is_empty() && is_valid_geohash(geohash) {
        let (lat, lon) = decode(geohash);
        let mut ranked: Vec<(&GeoRelay, f64)> = georelays
            .iter()
            .map(|r| (r, haversine_km(lat, lon, r.lat, r.lon)))
            .collect();
        ranked.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
        let mut added = 0;
        for (r, _) in ranked {
            if seen.insert(r.url.clone()) {
                urls.push(r.url.clone());
                added += 1;
                if added >= nearest_count {
                    break;
                }
            }
        }
    }
    urls
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relay_addresses_are_normalized_or_refused() {
        for (typed, url) in [
            ("relay.example.com", "wss://relay.example.com"),
            ("  WSS://Relay.Example.com:443/ ", "wss://relay.example.com"),
            ("wss://example.com/Room/?k=1", "wss://example.com/Room/?k=1"),
            ("ws://localhost:7777", "ws://localhost:7777"),
            ("ws://192.0.2.5:80", "ws://192.0.2.5"),
            ("myhost:7777", "wss://myhost:7777"),
        ] {
            assert_eq!(parse_relay_url(typed).as_deref(), Ok(url), "{typed}");
        }
        for bad in ["", "relay", "https://example.com", "wss://", "a b.com", "wss://user:pass@x.com", "x.com:99999", "."] {
            assert!(parse_relay_url(bad).is_err(), "{bad}");
        }
        // Os endereços embutidos já estão no formato padrão: adicionar um deles não duplica.
        for r in load_georelays() {
            assert_eq!(parse_relay_url(&r.url).as_ref(), Ok(&r.url));
        }
    }
}
