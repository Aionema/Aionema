//! Preview launcher, readiness check and corresponding-source access.

use super::HostError;
use axum::{
    body::Body,
    http::header,
    response::{IntoResponse, Redirect, Response},
};
use std::{
    io::{Read, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

pub fn source_url() -> String {
    std::env::var("AIONEMA_SOURCE_URL")
        .ok()
        .filter(|s| {
            s.parse::<axum::http::Uri>().ok().is_some_and(|u| {
                matches!(u.scheme_str(), Some("https" | "http")) && u.authority().is_some()
            })
        })
        .unwrap_or_else(|| env!("AIONEMA_COMPILED_SOURCE").into())
}
pub fn chat_source_offer() -> String {
    if let Some(origin) = std::env::var("AIONEMA_PUBLIC_ORIGIN").ok().filter(|s| {
        s.parse::<axum::http::Uri>().ok().is_some_and(|u| {
            matches!(u.scheme_str(), Some("https" | "http"))
                && u.authority().is_some()
                && u.query().is_none()
        })
    }) {
        return format!("{}/source", origin.trim_end_matches('/'));
    }
    source_url()
}
pub async fn source() -> Result<Response, HostError> {
    if let Some(path) = std::env::var_os("AIONEMA_SOURCE_ARCHIVE") {
        let file = tokio::fs::File::open(path)
            .await
            .map_err(|_| HostError::NotFound)?;
        let bytes = file.metadata().await?.len();
        let body = Body::from_stream(tokio_util::io::ReaderStream::new(file));
        return Ok((
            [
                (header::CONTENT_TYPE, "application/gzip".to_owned()),
                (header::CONTENT_LENGTH, bytes.to_string()),
                (
                    header::CONTENT_DISPOSITION,
                    "attachment; filename=\"aionema-source.tar.gz\"".to_owned(),
                ),
            ],
            body,
        )
            .into_response());
    }
    Ok(Redirect::temporary(&source_url()).into_response())
}

fn package_data(root: PathBuf) -> PathBuf {
    if env!("CARGO_PKG_VERSION_PRE").starts_with("alpha") {
        root.join(env!("CARGO_PKG_VERSION"))
    } else {
        root
    }
}

pub fn data_path(launcher: bool) -> PathBuf {
    if let Some(data) = std::env::var_os("AIONEMA_DATA") {
        return data.into();
    }
    if launcher {
        #[cfg(target_os = "windows")]
        if let Some(p) = std::env::var_os("LOCALAPPDATA") {
            return package_data(PathBuf::from(p).join("Aionema"));
        }
        #[cfg(target_os = "macos")]
        if let Some(p) = std::env::var_os("HOME") {
            return package_data(PathBuf::from(p).join("Library/Application Support/Aionema"));
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            if let Some(p) = std::env::var_os("XDG_DATA_HOME") {
                return package_data(PathBuf::from(p).join("aionema"));
            }
            if let Some(p) = std::env::var_os("HOME") {
                return package_data(PathBuf::from(p).join(".local/share/aionema"));
            }
        }
        return package_data(PathBuf::from("aionema-data"));
    }
    PathBuf::from("aionema-data")
}
pub fn local(addr: SocketAddr) -> SocketAddr {
    if !addr.ip().is_unspecified() {
        return addr;
    }
    let ip = if addr.is_ipv4() {
        IpAddr::V4(Ipv4Addr::LOCALHOST)
    } else {
        IpAddr::V6(Ipv6Addr::LOCALHOST)
    };
    SocketAddr::new(ip, addr.port())
}
pub fn instance_marker(data: &Path, life: aionema_life::LifeId) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    hash.update(b"aionema-local-launcher-v1\0");
    hash.update(life.to_string().as_bytes());
    hash.update(data.canonicalize()?.as_os_str().as_encoded_bytes());
    Ok(format!("{:x}", hash.finalize()))
}
pub fn pending_marker(data: &Path) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    hash.update(b"aionema-launcher-before-birth-v1\0");
    hash.update(data.canonicalize()?.as_os_str().as_encoded_bytes());
    Ok(format!("{:x}", hash.finalize()))
}

pub fn healthy(addr: SocketAddr) -> bool {
    health_probe(addr, None)
}
pub fn serving_data(addr: SocketAddr, data: &Path) -> bool {
    let marker = (|| {
        let path = super::life_path(data);
        if !path.try_exists().ok()? && super::config::Settings::path(data).is_file() {
            return pending_marker(data).ok();
        }
        let ledger = aionema_runtime::store::Ledger::open_read_only(path).ok()?;
        instance_marker(data, ledger.snapshot().ok()?.birth().life_id).ok()
    })();
    marker.is_some_and(|m| health_probe(addr, Some(&m)))
}
fn health_probe(addr: SocketAddr, marker: Option<&str>) -> bool {
    fn fetch(addr: SocketAddr, marker: Option<&str>) -> Option<bool> {
        let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).ok()?;
        stream.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
        let query = marker.map(|v| format!("?instance={v}")).unwrap_or_default();
        write!(
            stream,
            "GET /health{query} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
        )
        .ok()?;
        let mut response = String::new();
        stream.take(8192).read_to_string(&mut response).ok()?;
        let (head, body) = response.split_once("\r\n\r\n")?;
        let data: serde_json::Value = serde_json::from_str(body).ok()?;
        Some(
            head.starts_with("HTTP/1.1 200 ")
                && data["app"] == "aionema"
                && data["status"] == "ok"
                && (marker.is_none() || data["same_instance"] == true),
        )
    }
    fetch(local(addr), marker).unwrap_or(false)
}
pub fn open_browser(addr: SocketAddr) {
    if std::env::var_os("AIONEMA_NO_BROWSER").is_some() {
        return;
    }
    let url = format!("http://{}", local(addr));
    #[cfg(target_os = "macos")]
    let opened = Command::new("open").arg(&url).spawn();
    #[cfg(target_os = "windows")]
    let opened = Command::new("rundll32.exe")
        .args(["url.dll,FileProtocolHandler", &url])
        .spawn();
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let opened = Command::new("xdg-open").arg(&url).spawn();
    if opened.is_err() {
        eprintln!("Open the console in your browser: {url}");
    }
}
