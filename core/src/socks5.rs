//! Cliente SOCKS5 mínimo em Tokio puro para roteamento via Tor (127.0.0.1:9050 / 9150).

use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

pub async fn detect_tor_socks() -> Option<(String, u16)> {
    for port in [9050_u16, 9150_u16] {
        let addr = format!("127.0.0.1:{port}");
        if tokio::time::timeout(Duration::from_millis(350), TcpStream::connect(&addr))
            .await
            .is_ok_and(|r| r.is_ok())
        {
            return Some(("127.0.0.1".to_string(), port));
        }
    }
    None
}

pub async fn open_socks5_stream(
    proxy_host: &str,
    proxy_port: u16,
    target_host: &str,
    target_port: u16,
) -> Result<TcpStream, String> {
    let proxy_addr = format!("{proxy_host}:{proxy_port}");
    let mut stream = tokio::time::timeout(Duration::from_secs(6), TcpStream::connect(&proxy_addr))
        .await
        .map_err(|_| t!("Timeout connecting to the Tor SOCKS5 proxy").to_string())?
        .map_err(|e| t!("Error connecting to Tor SOCKS5: {err}", err = e))?;

    // Saudação SOCKS5 sem autenticação (0x05, 1 método, 0x00)
    stream
        .write_all(&[0x05, 0x01, 0x00])
        .await
        .map_err(|e| format!("SOCKS5 greeting write: {e}"))?;
    let mut auth_resp = [0u8; 2];
    stream
        .read_exact(&mut auth_resp)
        .await
        .map_err(|e| format!("SOCKS5 greeting read: {e}"))?;
    if auth_resp != [0x05, 0x00] {
        return Err(t!("SOCKS5 authentication rejected: {response}", response = format!("{auth_resp:?}")));
    }

    // CONNECT com domínio remoto (ATYP = 0x03) para evitar vazamento DNS local
    let host_bytes = target_host.as_bytes();
    if host_bytes.len() > 255 {
        return Err(t!("Hostname too long for SOCKS5").to_string());
    }
    let mut req = Vec::with_capacity(7 + host_bytes.len());
    req.push(0x05);
    req.push(0x01); // CONNECT
    req.push(0x00); // RSV
    req.push(0x03); // DOMAINNAME
    req.push(host_bytes.len() as u8);
    req.extend_from_slice(host_bytes);
    req.extend_from_slice(&target_port.to_be_bytes());

    stream
        .write_all(&req)
        .await
        .map_err(|e| format!("SOCKS5 connect write: {e}"))?;

    let mut head = [0u8; 4];
    stream
        .read_exact(&mut head)
        .await
        .map_err(|e| format!("SOCKS5 connect read: {e}"))?;
    if head[0] != 0x05 || head[1] != 0x00 {
        return Err(t!("SOCKS5 error code {code}", code = head[1]));
    }

    match head[3] {
        0x01 => {
            let mut rest = [0u8; 6];
            stream.read_exact(&mut rest).await.map_err(|e| e.to_string())?;
        }
        0x04 => {
            let mut rest = [0u8; 18];
            stream.read_exact(&mut rest).await.map_err(|e| e.to_string())?;
        }
        0x03 => {
            let mut len = [0u8; 1];
            stream.read_exact(&mut len).await.map_err(|e| e.to_string())?;
            let mut rest = vec![0u8; len[0] as usize + 2];
            stream.read_exact(&mut rest).await.map_err(|e| e.to_string())?;
        }
        _ => return Err("SOCKS5: unknown ATYP".to_string()),
    }

    Ok(stream)
}
