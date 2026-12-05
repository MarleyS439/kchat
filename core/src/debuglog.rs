//! Registro de diagnóstico do Bluetooth (opcional).
//!
//! Ativado pela variável KCHAT_DEBUG_LOG=<arquivo> (a edição de teste do KChat
//! liga sozinha). Registra o que chega e sai pelo Bluetooth: tamanhos, tipos de
//! pacote, fragmentos e falhas — nunca o conteúdo das mensagens.

use std::io::Write;
use std::sync::{Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

static LOG: Mutex<Option<std::fs::File>> = Mutex::new(None);
static ENABLED: OnceLock<bool> = OnceLock::new();
const MAX_BYTES: u64 = 5 * 1024 * 1024;

pub fn init() {
    let enabled = match std::env::var("KCHAT_DEBUG_LOG") {
        Ok(path) if !path.trim().is_empty() => {
            if let Some(dir) = std::path::Path::new(&path).parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            if std::fs::metadata(&path).map(|m| m.len() > MAX_BYTES).unwrap_or(false) {
                let _ = std::fs::rename(&path, format!("{path}.1"));
            }
            match std::fs::OpenOptions::new().create(true).append(true).open(&path) {
                Ok(f) => {
                    *LOG.lock().unwrap() = Some(f);
                    true
                }
                Err(_) => false,
            }
        }
        _ => false,
    };
    let _ = ENABLED.set(enabled);
    if enabled {
        write(&format!("==== kchat-core {} iniciado ====", env!("CARGO_PKG_VERSION")));
    }
}

pub fn enabled() -> bool {
    *ENABLED.get().unwrap_or(&false)
}

pub fn write(msg: &str) {
    let ms = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    if let Some(f) = LOG.lock().unwrap().as_mut() {
        let _ = writeln!(f, "{}.{:03} {msg}", ms / 1000, ms % 1000);
        let _ = f.flush();
    }
}

/// Primeiros bytes em hex (cabeçalho), para identificar o formato sem expor conteúdo.
pub fn head(data: &[u8]) -> String {
    hex::encode(&data[..data.len().min(16)])
}

/// Limita avisos repetidos ao usuário (no máx. 1 a cada `secs`).
pub fn throttle(slot: &Mutex<Option<Instant>>, secs: u64) -> bool {
    let mut g = slot.lock().unwrap();
    if g.is_some_and(|t| t.elapsed().as_secs() < secs) {
        return false;
    }
    *g = Some(Instant::now());
    true
}

#[macro_export]
macro_rules! dlog {
    ($($t:tt)*) => {
        if $crate::debuglog::enabled() {
            $crate::debuglog::write(&format!($($t)*));
        }
    };
}
