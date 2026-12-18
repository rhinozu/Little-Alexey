//! The proxy that Windows itself uses (Settings → Network → Proxy, or the one a VPN client sets),
//! handed to yt-dlp explicitly. yt-dlp only reads `HTTP(S)_PROXY` and does not understand the
//! Windows `socks=` entry, so without this it went around the user's VPN proxy while the browser
//! went through it (report of 16.12.2026: Pinterest answered HTTP 403).
//!
//! Nothing is changed in the system. A proxy set in Windows is never bypassed: when it does not
//! answer (the VPN client that set it is closed), yt-dlp still goes through it and reports the error,
//! and the window says what to do. The decision goes to the journal.

use std::{
    net::{TcpStream, ToSocketAddrs},
    time::Duration,
};

/// A proxy for yt-dlp's `--proxy`, as `scheme://host:port`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proxy {
    pub url: String,
    host: String,
    port: u16,
}

impl Proxy {
    /// For the journal: the kind and whether it is on this computer, never the address itself.
    pub fn describe(&self) -> String {
        let scheme = self.url.split("://").next().unwrap_or("?");
        let local = matches!(self.host.as_str(), "127.0.0.1" | "localhost" | "::1" | "[::1]");
        format!("{scheme}, {}", if local { "на этом компьютере" } else { "в сети" })
    }
}

/// Parses the Windows `ProxyServer` value:
/// `host:port` (one proxy for everything), or `http=host:port;https=host:port;socks=host:port`.
/// HTTPS is preferred, then HTTP, then SOCKS (as SOCKS5 with DNS on the proxy side, so a blocked
/// DNS name still resolves through the VPN).
pub fn parse(server: &str) -> Option<Proxy> {
    let server = server.trim();
    if server.is_empty() {
        return None;
    }
    let (scheme, address) = if server.contains('=') {
        let entries: Vec<(String, &str)> = server
            .split(';')
            .filter_map(|entry| entry.split_once('='))
            .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim()))
            .filter(|(_, value)| !value.is_empty())
            .collect();
        let find = |name: &str| entries.iter().find(|(key, _)| key == name).map(|(_, value)| *value);
        if let Some(address) = find("https").or_else(|| find("http")) {
            ("http", address)
        } else {
            ("socks5h", find("socks")?)
        }
    } else {
        ("http", server)
    };
    // `http://host:port` written into the field by some programs.
    let address = address.split("://").last().unwrap_or(address).trim_end_matches('/');
    // Credentials are never taken from the registry value.
    let address = address.rsplit('@').next().unwrap_or(address);
    let (host, port) = address.rsplit_once(':')?;
    let port: u16 = port.parse().ok().filter(|port| *port != 0)?;
    let host = host.trim();
    if host.is_empty() || host.contains(char::is_whitespace) {
        return None;
    }
    Some(Proxy { url: format!("{scheme}://{host}:{port}"), host: host.to_owned(), port })
}

fn answers(proxy: &Proxy) -> bool {
    let host = proxy.host.trim_start_matches('[').trim_end_matches(']');
    let Ok(addresses) = (host, proxy.port).to_socket_addrs() else { return false };
    addresses.take(2).any(|address| TcpStream::connect_timeout(&address, Duration::from_millis(800)).is_ok())
}

pub const UNREADABLE: &str = "Системный прокси Windows задан в формате, который Little Alexey не понимает, а в обход прокси подключаться нельзя. Проверьте настройки прокси Windows или VPN-клиента.";

/// The system proxy for yt-dlp; `Ok(None)` when no proxy is set (or one is already set in the
/// environment, which yt-dlp reads itself); `Err` when a proxy is set but cannot be read.
pub fn for_ytdlp() -> Result<Option<Proxy>, String> {
    let environment = ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy", "HTTP_PROXY", "http_proxy"];
    if environment.iter().any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty())) {
        crate::diagnostics::log("net.proxy_ytdlp", "прокси задан переменными окружения; yt-dlp возьмёт его сам");
        return Ok(None);
    }
    let Some(value) = system_value() else {
        crate::diagnostics::log("net.proxy_ytdlp", "системный прокси Windows не включён; yt-dlp подключается напрямую");
        return Ok(None);
    };
    decide(&value, answers).map(Some)
}

fn decide(value: &str, answers: impl Fn(&Proxy) -> bool) -> Result<Proxy, String> {
    let Some(proxy) = parse(value) else {
        crate::diagnostics::warn("net.proxy_ytdlp", "системный прокси Windows задан в непонятном формате; загрузка остановлена, в обход прокси не подключаемся");
        return Err(UNREADABLE.into());
    };
    if answers(&proxy) {
        crate::diagnostics::log("net.proxy_ytdlp", format!("системный прокси ({}) передан yt-dlp", proxy.describe()));
    } else {
        crate::diagnostics::warn("net.proxy_ytdlp", format!("системный прокси ({}) не отвечает; yt-dlp всё равно идёт через него, в обход прокси не подключаемся", proxy.describe()));
    }
    Ok(proxy)
}

#[cfg(windows)]
fn system_value() -> Option<String> {
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RRF_RT_REG_SZ};
    let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let key = wide(r"Software\Microsoft\Windows\CurrentVersion\Internet Settings");
    let mut enabled: u32 = 0;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: valid null-terminated strings and a buffer of the size passed.
    let status = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), wide("ProxyEnable").as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), (&mut enabled as *mut u32).cast(), &mut size)
    };
    if status != 0 || enabled == 0 {
        return None;
    }
    let mut buffer = vec![0_u16; 1024];
    let mut size = (buffer.len() * 2) as u32;
    // SAFETY: as above; the size is in bytes.
    let status = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), wide("ProxyServer").as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buffer.as_mut_ptr().cast(), &mut size)
    };
    if status != 0 {
        return None;
    }
    let length = buffer.iter().position(|&unit| unit == 0).unwrap_or(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..length]))
}

#[cfg(not(windows))]
fn system_value() -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_proxy_values_become_ytdlp_proxies() {
        let url = |value: &str| parse(value).map(|proxy| proxy.url);
        assert_eq!(url("127.0.0.1:10809").as_deref(), Some("http://127.0.0.1:10809"));
        assert_eq!(url("socks=127.0.0.1:10808").as_deref(), Some("socks5h://127.0.0.1:10808"));
        assert_eq!(url("http=127.0.0.1:8080;https=127.0.0.1:8443;socks=127.0.0.1:1080").as_deref(), Some("http://127.0.0.1:8443"));
        assert_eq!(url("http=proxy.local:3128;ftp=x:21").as_deref(), Some("http://proxy.local:3128"));
        assert_eq!(url("http://127.0.0.1:7890/").as_deref(), Some("http://127.0.0.1:7890"));
        assert_eq!(url("user:secret@127.0.0.1:7890").as_deref(), Some("http://127.0.0.1:7890"), "credentials are dropped");
        assert_eq!(url("[::1]:1080").as_deref(), Some("http://[::1]:1080"));
        for bad in ["", "   ", "127.0.0.1", "127.0.0.1:0", "127.0.0.1:port", "ftp=x:21", "socks="] {
            assert_eq!(url(bad), None, "{bad:?}");
        }
        assert_eq!(parse("socks=127.0.0.1:10808").unwrap().describe(), "socks5h, на этом компьютере");
        assert_eq!(parse("proxy.corp:3128").unwrap().describe(), "http, в сети");
    }

    #[test]
    fn a_proxy_that_does_not_answer_is_still_used_never_bypassed() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(answers(&parse(&format!("127.0.0.1:{port}")).unwrap()));
        drop(listener);
        assert!(!answers(&parse(&format!("127.0.0.1:{port}")).unwrap()));
        let value = format!("socks=127.0.0.1:{port}");
        assert_eq!(decide(&value, answers).unwrap().url, format!("socks5h://127.0.0.1:{port}"), "a dead proxy is passed on, not dropped");
        assert_eq!(decide("garbage", |_| true).unwrap_err(), UNREADABLE, "an unreadable proxy stops the download");
    }
}
