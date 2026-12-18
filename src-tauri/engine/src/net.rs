//! Downloads of verified files for the component manager and the Whisper model.
//!
//! * The OS network settings are used: the system HTTP/HTTPS proxy (`ProxyServer` in the Windows
//!   Internet settings), `HTTPS_PROXY`/`NO_PROXY`, the system DNS resolver and any active VPN.
//!   TLS is always verified against the Windows certificate store.
//! * Connect timeout 15 s. A stalled transfer (no bytes for 30 s) is cut and retried.
//! * Up to 3 attempts per source with growing pauses (or the server's `Retry-After`, at most 60 s),
//!   then the next official source. Permanent errors (404, refused redirect) skip to the next source
//!   at once. There are no endless retries.
//! * An interrupted file is continued with `Range` only when the server repeats the same strong
//!   `ETag` or `Last-Modified` (`If-Range`), otherwise it is downloaded again from the start.
//! * With `fetch_resumable` the partial file and a small sidecar (source, validator, expected size
//!   and SHA-256) survive the app being closed or the network failing; the next start continues the
//!   same file with `Range`/`If-Range`, never a different one (0.9.0).
//! * The trusted size and SHA-256 always come from the caller (compiled into the app or published
//!   by the official release). A file that does not match is deleted.
//! * Every attempt is written to the journal: component, host only (no path, query or credentials),
//!   attempt, HTTP code, error type, bytes, duration, checksum result.

use std::{
    error::Error as _,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::Path,
    time::{Duration, Instant},
};


use reqwest::{
    blocking::{Client, RequestBuilder, Response},
    header::{CONTENT_RANGE, ETAG, IF_RANGE, LAST_MODIFIED, RANGE, RETRY_AFTER},
    redirect, StatusCode,
};
use sha2::{Digest, Sha256};

use crate::diagnostics;

pub(crate) const ATTEMPTS: u32 = 3;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// No byte received for this long: the transfer is considered stalled.
const STALL_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_RETRY_AFTER: Duration = Duration::from_secs(60);

#[cfg(not(test))]
const PAUSES: [u64; 3] = [2_000, 5_000, 10_000];
#[cfg(test)]
const PAUSES: [u64; 3] = [10, 20, 30];

/// What went wrong, without guessing beyond what the error says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// The network itself is unreachable (no route, adapter down).
    Offline,
    Dns,
    /// The server refused the connection or answered 5xx/unexpected 4xx.
    Unavailable,
    Timeout,
    Interrupted,
    RateLimited,
    NotFound,
    Tls,
    Checksum,
    DiskSpace,
    Access,
    Redirect,
    /// The system proxy answered but refused the connection to the server.
    Proxy,
    Other,
}

impl Failure {
    /// Stable code for the UI and the report.
    pub fn code(self) -> &'static str {
        match self {
            Self::Offline => "offline",
            Self::Dns => "dns",
            Self::Unavailable => "unavailable",
            Self::Timeout => "timeout",
            Self::Interrupted => "interrupted",
            Self::RateLimited => "rate_limited",
            Self::NotFound => "not_found",
            Self::Tls => "tls",
            Self::Checksum => "checksum",
            Self::DiskSpace => "disk_space",
            Self::Access => "access",
            Self::Redirect => "redirect",
            Self::Proxy => "proxy",
            Self::Other => "other",
        }
    }

    /// Short Russian text for the "Подготовка компонентов" window.
    pub fn message(self) -> &'static str {
        match self {
            Self::Offline => "Нет подключения к интернету.",
            Self::Dns => "Не удалось найти сервер загрузки (ошибка DNS).",
            Self::Unavailable => "Сервер загрузки недоступен.",
            Self::Timeout => "Сервер загрузки слишком долго не отвечает.",
            Self::Interrupted => "Загрузка прервалась.",
            Self::RateLimited => "Сервер временно ограничил число запросов.",
            Self::NotFound => "Файл не найден на сервере загрузки.",
            Self::Tls => "Не удалось установить защищённое соединение (TLS, сертификат).",
            Self::Checksum => "Скачанный файл не прошёл проверку SHA-256 и удалён.",
            Self::DiskSpace => "Недостаточно места на диске.",
            Self::Access => "Нет доступа к папке компонентов.",
            Self::Redirect => "Сервер перенаправил загрузку на неизвестный адрес.",
            Self::Proxy => "Системный прокси или VPN не отвечает или отказал в соединении. Запустите VPN-клиент или отключите прокси в настройках Windows: в обход настроенного прокси Little Alexey не подключается.",
            Self::Other => "Не удалось скачать файл.",
        }
    }

    /// Worth another attempt at the same source.
    fn transient(self) -> bool {
        matches!(
            self,
            Self::Offline | Self::Dns | Self::Unavailable | Self::Timeout | Self::Interrupted | Self::RateLimited | Self::Tls | Self::Checksum
        )
    }

    /// Local problems: another source would not help.
    fn local(self) -> bool {
        matches!(self, Self::DiskSpace | Self::Access)
    }

    /// The network or the server, not the file or the disk: the Offline installer helps.
    pub fn network(self) -> bool {
        !matches!(self, Self::Checksum | Self::DiskSpace | Self::Access)
    }
}

#[derive(Debug)]
pub struct NetError {
    pub kind: Failure,
    /// For the journal only. Never contains URLs.
    pub detail: String,
    pub status: Option<u16>,
    retry_after: Option<Duration>,
}

impl NetError {
    fn new(kind: Failure, detail: impl Into<String>) -> Self {
        Self { kind, detail: detail.into(), status: None, retry_after: None }
    }

    pub fn user_message(&self) -> String {
        self.kind.message().to_owned()
    }
}

/// Through the system proxy (HTTP, HTTPS or SOCKS5 as Windows or `*_PROXY` set it) whenever one is
/// set. A proxy that does not answer or refuses is reported; the request never goes around it.
pub struct Http {
    client: Client,
}

impl Http {
    #[cfg(test)]
    pub(crate) fn from_client(client: Client) -> Self {
        Self { client }
    }

    pub fn send(&self, request: impl Fn(&Client) -> RequestBuilder) -> Result<Response, reqwest::Error> {
        let result = request(&self.client).send();
        if let Err(error) = &result {
            if proxy_failure(error) {
                diagnostics::warn(
                    "net.proxy",
                    format!(
                        "системный прокси не отвечает (приложение VPN или прокси закрыто); в обход прокси не подключаемся; detail={}",
                        diagnostics::scrub(&chain(error.without_url_ref()))
                    ),
                );
            }
        }
        result
    }
}

/// The proxy itself cannot be used: nothing listens at its address (the VPN client that set it is
/// closed), its name does not resolve, or its scheme is unknown. A proxy that answers and refuses a
/// connection is a decision of whoever configured it: that is reported, never bypassed.
fn proxy_failure(error: &reqwest::Error) -> bool {
    if !error.is_connect() {
        return false;
    }
    proxy_unreachable(&chain(error.without_url_ref()))
}

fn proxy_unreachable(text: &str) -> bool {
    let text = text.to_lowercase();
    let at_proxy = text.contains("tunnel error") || text.contains("socks");
    (at_proxy && text.contains("failed to create underlying connection")) || text.contains("unsupported scheme")
}

/// HTTPS-only client following at most five redirects to `allowed` hosts.
pub fn client(allowed: fn(&str) -> bool) -> Result<Http, String> {
    Ok(Http { client: builder(allowed).build().map_err(|error| error.to_string())? })
}

fn builder(allowed: fn(&str) -> bool) -> reqwest::blocking::ClientBuilder {
    let builder = Client::builder();
    // Tests must not depend on the machine they run on: no system proxy (Windows reads it from the
    // registry), and names under .invalid fail at once as RFC 6761 requires — the Windows resolver
    // can spend 10 s and more on LLMNR/NetBIOS before it gives up on such a name.
    #[cfg(test)]
    let builder = builder.no_proxy().dns_resolver(std::sync::Arc::new(tests::RfcResolver));
    builder
        .user_agent(concat!("Little-Alexey/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(CONNECT_TIMEOUT)
        // Blocking client: applies to connecting, to the response headers and to every single read,
        // i.e. it is an inactivity limit, not a limit for the whole file.
        .timeout(STALL_TIMEOUT)
        .https_only(!cfg!(test))
        .redirect(redirect::Policy::custom(move |attempt| {
            let ok_scheme = attempt.url().scheme() == "https" || cfg!(test);
            if attempt.previous().len() < 5 && ok_scheme && attempt.url().host_str().is_some_and(allowed) {
                attempt.follow()
            } else {
                attempt.error("redirect to a host outside the allow list")
            }
        }))
}

/// Host part only, for the journal.
pub fn host(url: &str) -> String {
    url::Url::parse(url).ok().and_then(|url| url.host_str().map(str::to_owned)).unwrap_or_else(|| "?".into())
}

fn chain(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(inner) = source {
        text.push_str(": ");
        text.push_str(&inner.to_string());
        source = inner.source();
    }
    text
}

fn classify_text(text: &str) -> Option<Failure> {
    let lower = text.to_lowercase();
    let any = |words: &[&str]| words.iter().any(|word| lower.contains(word));
    if any(&["tunnel error", "socks error", "error connecting to socks proxy"]) {
        Some(Failure::Proxy)
    } else if any(&["dns error", "failed to lookup address", "no such host", "name or service not known", "nodename nor servname", "os error 11001", "os error 11004"]) {
        Some(Failure::Dns)
    } else if any(&["certificate", "invalid peer", "tls handshake", "handshake failure", "unknownissuer", "bad certificate", "received fatal alert"]) {
        Some(Failure::Tls)
    } else if any(&["network is unreachable", "os error 10051", "os error 10065", "no route to host", "os error 101)", "os error 113)"]) {
        Some(Failure::Offline)
    } else if any(&["redirect to a host outside"]) {
        Some(Failure::Redirect)
    } else if any(&["os error 112", "no space left", "not enough space", "storagefull", "disk full"]) {
        Some(Failure::DiskSpace)
    } else if any(&["timed out", "timeout", "os error 10060"]) {
        Some(Failure::Timeout)
    } else if any(&["connection reset", "connection aborted", "unexpected eof", "broken pipe", "connection closed", "os error 10054", "os error 10053", "end of file before message length"]) {
        Some(Failure::Interrupted)
    } else if any(&["connection refused", "os error 10061"]) {
        Some(Failure::Unavailable)
    } else {
        None
    }
}

pub(crate) fn classify(error: &reqwest::Error) -> NetError {
    let text = diagnostics::scrub(&chain(error.without_url_ref()));
    let kind = classify_text(&text).unwrap_or(if error.is_timeout() {
        Failure::Timeout
    } else if error.is_redirect() {
        Failure::Redirect
    } else if error.is_connect() {
        Failure::Unavailable
    } else if error.is_body() || error.is_decode() {
        Failure::Interrupted
    } else {
        Failure::Other
    });
    NetError::new(kind, text)
}

trait WithoutUrlRef {
    fn without_url_ref(&self) -> &dyn std::error::Error;
}
impl WithoutUrlRef for reqwest::Error {
    fn without_url_ref(&self) -> &dyn std::error::Error {
        // `Display` of reqwest::Error includes the URL; the chain below it does not.
        self.source().unwrap_or(self)
    }
}

fn classify_io(error: &io::Error, writing: bool) -> NetError {
    let text = diagnostics::scrub(&chain(error));
    let kind = match error.kind() {
        io::ErrorKind::StorageFull => Failure::DiskSpace,
        io::ErrorKind::PermissionDenied if writing => Failure::Access,
        io::ErrorKind::TimedOut => Failure::Timeout,
        _ => classify_text(&text).unwrap_or(if writing { Failure::Access } else { Failure::Interrupted }),
    };
    NetError::new(kind, text)
}

fn retry_after(response: &Response) -> Option<Duration> {
    let value = response.headers().get(RETRY_AFTER)?.to_str().ok()?.trim().parse::<u64>().ok()?;
    Some(Duration::from_secs(value).min(MAX_RETRY_AFTER))
}

pub(crate) fn status_error(response: &Response) -> NetError {
    let status = response.status();
    let kind = match status {
        StatusCode::TOO_MANY_REQUESTS => Failure::RateLimited,
        StatusCode::FORBIDDEN
            if response.headers().get("x-ratelimit-remaining").and_then(|v| v.to_str().ok()) == Some("0") =>
        {
            Failure::RateLimited
        }
        StatusCode::NOT_FOUND | StatusCode::GONE => Failure::NotFound,
        status if status.is_server_error() => Failure::Unavailable,
        StatusCode::REQUEST_TIMEOUT => Failure::Timeout,
        _ => Failure::Unavailable,
    };
    let mut error = NetError::new(kind, format!("HTTP {}", status.as_u16()));
    error.status = Some(status.as_u16());
    error.retry_after = retry_after(response);
    error
}

/// The same file on the same server: a strong ETag, or Last-Modified when there is no ETag.
#[derive(Clone, Default, PartialEq, Eq)]
struct Validator(Option<String>);

fn validator(response: &Response) -> Validator {
    let header = |name| response.headers().get(name).and_then(|value: &reqwest::header::HeaderValue| value.to_str().ok());
    let etag = header(ETAG).filter(|tag| tag.starts_with('"'));
    Validator(etag.or_else(|| header(LAST_MODIFIED)).map(str::to_owned))
}

/// `bytes START-END/TOTAL` that continues exactly at `start` and ends with the expected size.
fn range_continues(response: &Response, start: u64, size: u64) -> bool {
    let Some(value) = response.headers().get(CONTENT_RANGE).and_then(|value| value.to_str().ok()) else { return false };
    let Some(rest) = value.strip_prefix("bytes ") else { return false };
    let Some((span, total)) = rest.split_once('/') else { return false };
    let Some((first, last)) = span.split_once('-') else { return false };
    first.parse::<u64>().ok() == Some(start) && last.parse::<u64>().ok() == Some(size - 1) && total.parse::<u64>().ok() == Some(size)
}

pub struct Download<'a> {
    pub component: &'a str,
    pub sources: &'a [String],
    pub size: u64,
    pub sha256: &'a str,
    pub destination: &'a Path,
    pub progress: &'a dyn Fn(u64),
    /// Called before a pause between attempts, with the reason shown to the user.
    pub retrying: &'a dyn Fn(&NetError, u32),
}

struct Partial {
    source: usize,
    validator: Validator,
}

/// Scenario C of the TEST build: LITTLE_ALEXEY_TEST_FAIL_OFFICIAL=dns|refused|timeout|http503 makes
/// every attempt at a source other than the reserve mirror fail that way before any network use, so
/// the normal switching to the reserve runs. Compiled out of normal builds.
fn injected_failure(url: &str) -> Option<(NetError, Option<u16>)> {
    #[cfg(feature = "test-build")]
    {
        let spec = std::env::var("LITTLE_ALEXEY_TEST_FAIL_OFFICIAL").ok()?;
        if url::Url::parse(url).ok()?.host_str() == Some(crate::components::RESERVE_HOST) {
            return None;
        }
        injected(&spec)
    }
    #[cfg(not(feature = "test-build"))]
    {
        let _ = url;
        None
    }
}

/// The failure a test asks for, as the network layer would report it.
#[cfg_attr(not(feature = "test-build"), allow(dead_code))]
pub(crate) fn injected(spec: &str) -> Option<(NetError, Option<u16>)> {
    let (kind, text, status) = match spec.trim() {
        "dns" => (Failure::Dns, "тест: искусственная ошибка DNS основного источника", None),
        "refused" => (Failure::Unavailable, "тест: искусственный отказ соединения основного источника", None),
        "timeout" => (Failure::Timeout, "тест: искусственный таймаут основного источника", None),
        "http503" => (Failure::Unavailable, "тест: искусственный ответ HTTP 503 основного источника", Some(503)),
        _ => return None,
    };
    let mut error = NetError::new(kind, text);
    error.status = status;
    Some((error, status))
}

/// Downloads to `destination` and returns only after size and SHA-256 match.
#[cfg(test)]
pub fn fetch(client: &Http, download: &Download) -> Result<(), NetError> {
    fetch_with(client, download, &injected_failure, None)
}

/// Like `fetch`, but an interrupted file stays at `download.destination` with `sidecar` next to it
/// and is continued by the next call for the same file (same size and SHA-256), also after a restart.
pub fn fetch_resumable(client: &Http, download: &Download, sidecar: &Path) -> Result<(), NetError> {
    fetch_with(client, download, &injected_failure, Some(sidecar))
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Sidecar {
    url: String,
    validator: Option<String>,
    size: u64,
    sha256: String,
}

/// The partial file left by an earlier run, when it belongs to exactly this download.
fn restore_partial(download: &Download, sidecar: &Path) -> Option<Partial> {
    let saved: Sidecar = serde_json::from_slice(&fs::read(sidecar).ok()?).ok()?;
    let length = fs::metadata(download.destination).ok()?.len();
    let source = download.sources.iter().position(|url| *url == saved.url)?;
    (saved.size == download.size
        && saved.sha256.eq_ignore_ascii_case(download.sha256)
        && saved.validator.is_some()
        && length > 0
        && length < download.size)
        .then(|| {
            diagnostics::info("net.resume", format!("component={}; продолжение с {length} байт; host={}", download.component, host(&saved.url)));
            Partial { source, validator: Validator(saved.validator) }
        })
}

fn save_partial(download: &Download, sidecar: &Path, partial: &Partial) {
    let saved = Sidecar {
        url: download.sources[partial.source].clone(),
        validator: partial.validator.0.clone(),
        size: download.size,
        sha256: download.sha256.to_owned(),
    };
    if let Ok(bytes) = serde_json::to_vec(&saved) {
        let _ = fs::write(sidecar, bytes);
    }
}

type Inject<'a> = &'a dyn Fn(&str) -> Option<(NetError, Option<u16>)>;

fn fetch_with(client: &Http, download: &Download, inject: Inject, sidecar: Option<&Path>) -> Result<(), NetError> {
    let count = download.sources.len();
    let mut partial: Option<Partial> = match sidecar {
        Some(sidecar) => {
            let restored = restore_partial(download, sidecar);
            if restored.is_none() {
                // A different or broken leftover is never continued.
                let _ = fs::remove_file(download.destination);
                let _ = fs::remove_file(sidecar);
            }
            restored
        }
        None => None,
    };
    let mut last = NetError::new(Failure::Other, "no source");
    let mut last_answered = false;
    // Up to ATTEMPTS per source. A source that answered (HTTP status or some bytes) is retried
    // first, with a pause, so an interrupted file is continued there. A source that could not be
    // reached at all (DNS, refused, TLS, no answer) hands over to the next one at once, so a blocked
    // official server costs seconds, not minutes, before the reserve is used.
    let mut left = vec![ATTEMPTS; count];
    let mut index = 0;
    let mut number = 0;
    while let Some(current) = (0..count).map(|offset| (index + offset) % count).find(|&candidate| left[candidate] > 0) {
        index = current;
        let url = &download.sources[index];
        let attempt = ATTEMPTS - left[index] + 1;
        left[index] -= 1;
        number += 1;
        let started = Instant::now();
        let resume = partial.as_ref().filter(|partial| partial.source == index && partial.validator.0.is_some());
        let resume_from = resume
            .and_then(|_| fs::metadata(download.destination).ok())
            .map(|meta| meta.len())
            .filter(|&len| len > 0 && len < download.size)
            .unwrap_or(0);
        let validator = resume.map(|partial| partial.validator.clone()).unwrap_or_default();
        let mut received = 0;
        let mut status = None;
        let result = match inject(url) {
            Some((error, code)) => {
                status = code;
                Err(error)
            }
            None => once(client, url, download, resume_from, &validator, &mut received, &mut status, &mut partial, index),
        };
        let elapsed = started.elapsed().as_millis();
        let (outcome, checksum) = match &result {
            Ok(()) => ("ok".to_owned(), "ok"),
            Err(error) if error.kind == Failure::Checksum => (error.kind.code().to_owned(), "mismatch"),
            Err(error) => (error.kind.code().to_owned(), "-"),
        };
        let line = format!(
            "component={}; host={}; stage=download; source={}/{count}; attempt={attempt}/{ATTEMPTS}; http={}; result={outcome}; resumed_from={resume_from}; bytes={received}; ms={elapsed}; checksum={checksum}",
            download.component,
            host(url),
            index + 1,
            status.map_or("-".into(), |code: u16| code.to_string()),
        );
        let error = match result {
            Ok(()) => {
                diagnostics::info("net.attempt", line);
                if let Some(sidecar) = sidecar {
                    let _ = fs::remove_file(sidecar);
                }
                return Ok(());
            }
            Err(error) => error,
        };
        if let (Some(sidecar), Some(kept)) = (sidecar, partial.as_ref()) {
            save_partial(download, sidecar, kept);
        }
        diagnostics::warn("net.attempt", format!("{line}; detail={}", error.detail));
        let kind = error.kind;
        let answered = status.is_some() || received > 0 || kind == Failure::Checksum;
        // The message shown at the end: what a server said beats "could not reach" another one.
        if answered || !last_answered {
            last = error;
            last_answered = answered;
        }
        if kind == Failure::Checksum {
            partial = None;
            let _ = fs::remove_file(download.destination);
            if let Some(sidecar) = sidecar {
                let _ = fs::remove_file(sidecar);
            }
        }
        if kind.local() {
            return Err(last);
        }
        if !kind.transient() {
            left[index] = 0;
        }
        if answered && left[index] > 0 {
            // Same source again after a pause: it is up, just busy or the transfer broke.
            (download.retrying)(&last, number + 1);
            let pause = last.retry_after.unwrap_or(Duration::from_millis(PAUSES[(attempt - 1) as usize]));
            std::thread::sleep(pause);
            continue;
        }
        let next = (1..=count).map(|offset| (index + offset) % count).find(|&candidate| left[candidate] > 0);
        if let Some(next) = next.filter(|&next| next != index) {
            diagnostics::warn(
                "net.source",
                format!(
                    "component={}; переход к источнику {}/{count} ({}); причина: {} ({}); попыток на источнике {}: {attempt}",
                    download.component,
                    next + 1,
                    host(&download.sources[next]),
                    kind.code(),
                    last.detail,
                    host(url)
                ),
            );
        }
        match next {
            None => break,
            Some(next) if next == index || next < index => {
                // Every source has been tried in this round: pause before the next round.
                (download.retrying)(&last, number + 1);
                std::thread::sleep(Duration::from_millis(PAUSES[(attempt - 1).min(2) as usize]));
                index = next;
            }
            Some(next) => {
                (download.retrying)(&last, number + 1);
                index = next;
            }
        }
    }
    if let (Some(sidecar), Some(kept)) = (sidecar, partial.take()) {
        // Kept for the next start: same file, same server, continued where it stopped.
        if kept.validator.0.is_some() && fs::metadata(download.destination).is_ok_and(|meta| meta.len() > 0) {
            save_partial(download, sidecar, &kept);
            return Err(last);
        }
        let _ = fs::remove_file(sidecar);
    }
    let _ = fs::remove_file(download.destination);
    Err(last)
}

#[allow(clippy::too_many_arguments)]
fn once(
    client: &Http,
    url: &str,
    download: &Download,
    resume_from: u64,
    validator: &Validator,
    received: &mut u64,
    status: &mut Option<u16>,
    partial: &mut Option<Partial>,
    index: usize,
) -> Result<(), NetError> {
    let response = client
        .send(|client| {
            let request = client.get(url);
            match &validator.0 {
                Some(value) if resume_from > 0 => request.header(RANGE, format!("bytes={resume_from}-")).header(IF_RANGE, value),
                _ => request,
            }
        })
        .map_err(|error| classify(&error))?;
    *status = Some(response.status().as_u16());
    let start = match response.status() {
        StatusCode::PARTIAL_CONTENT if resume_from > 0 && range_continues(&response, resume_from, download.size) => resume_from,
        StatusCode::OK => 0,
        StatusCode::RANGE_NOT_SATISFIABLE => {
            *partial = None;
            let _ = fs::remove_file(download.destination);
            return Err(NetError::new(Failure::Interrupted, "HTTP 416, начать заново"));
        }
        status if status.is_success() => {
            *partial = None;
            let _ = fs::remove_file(download.destination);
            return Err(NetError::new(Failure::Interrupted, format!("неожиданный ответ HTTP {}", status.as_u16())));
        }
        _ => return Err(status_error(&response)),
    };
    if response.content_length().is_some_and(|length| start + length != download.size) {
        return Err(NetError::new(Failure::Checksum, "размер ответа не совпадает с ожидаемым"));
    }
    *partial = Some(Partial { source: index, validator: validator_or(&response, validator, start) });

    let mut file = if start > 0 {
        OpenOptions::new().append(true).open(download.destination)
    } else {
        File::create(download.destination)
    }
    .map_err(|error| classify_io(&error, true))?;
    let mut input = response.take(download.size - start + 1);
    let mut buffer = vec![0_u8; 128 * 1024];
    let mut last_report = 0;
    loop {
        let size = match input.read(&mut buffer) {
            Ok(size) => size,
            Err(error) => {
                let _ = file.flush();
                return Err(classify_io(&error, false));
            }
        };
        if size == 0 {
            break;
        }
        file.write_all(&buffer[..size]).map_err(|error| classify_io(&error, true))?;
        *received += size as u64;
        let have = start + *received;
        if have - last_report >= 256 * 1024 || have == download.size {
            last_report = have;
            (download.progress)(have);
        }
    }
    file.flush().and_then(|()| file.sync_all()).map_err(|error| classify_io(&error, true))?;
    drop(file);
    let have = start + *received;
    if have < download.size {
        return Err(NetError::new(Failure::Interrupted, format!("получено {have} из {} байт", download.size)));
    }
    if have > download.size || !sha256(download.destination).map_err(|error| classify_io(&error, false))?.eq_ignore_ascii_case(download.sha256) {
        return Err(NetError::new(Failure::Checksum, "размер или SHA-256 не совпадает с доверенным значением"));
    }
    Ok(())
}

fn validator_or(response: &Response, previous: &Validator, start: u64) -> Validator {
    let current = validator(response);
    if start > 0 && current.0.is_none() { previous.clone() } else { current }
}

pub fn sha256(path: &Path) -> io::Result<String> {
    let mut sha = Sha256::new();
    io::copy(&mut File::open(path)?, &mut sha)?;
    Ok(format!("{:x}", sha.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader},
        net::TcpListener,
        sync::{
            atomic::{AtomicUsize, Ordering},
            Arc, Mutex,
        },
    };

    fn sha_hex(bytes: &[u8]) -> String {
        format!("{:x}", Sha256::digest(bytes))
    }

    /// A small HTTP/1.1 server. `serve(request_number, range_start)` returns the raw response.
    fn server(serve: impl Fn(usize, Option<u64>) -> Vec<u8> + Send + 'static) -> (String, Arc<AtomicUsize>, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/file", listener.local_addr().unwrap());
        let count = Arc::new(AtomicUsize::new(0));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (counter, log) = (count.clone(), seen.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut range = None;
                let mut head = String::new();
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some(value) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                        range = value.trim().trim_end_matches('-').parse().ok();
                    }
                    head.push_str(&line);
                }
                log.lock().unwrap().push(head);
                let number = counter.fetch_add(1, Ordering::SeqCst);
                let _ = stream.write_all(&serve(number, range));
            }
        });
        (address, count, seen)
    }

    fn response(status: &str, headers: &str, body: &[u8], declared: usize) -> Vec<u8> {
        let mut out = format!("HTTP/1.1 {status}\r\nContent-Length: {declared}\r\nConnection: close\r\n{headers}\r\n").into_bytes();
        out.extend_from_slice(body);
        out
    }

    fn run(url: &str, body: &[u8], dir: &Path) -> (Result<(), NetError>, Vec<u32>) {
        let client = client(|_| true).unwrap();
        let destination = dir.join("file.part");
        let sources = vec![url.to_owned()];
        let retries = Mutex::new(Vec::new());
        let result = fetch(
            &client,
            &Download {
                component: "test",
                sources: &sources,
                size: body.len() as u64,
                sha256: &sha_hex(body),
                destination: &destination,
                progress: &|_| {},
                retrying: &|_, number| retries.lock().unwrap().push(number),
            },
        );
        (result, retries.into_inner().unwrap())
    }

    #[test]
    fn interrupted_download_resumes_with_range_when_the_etag_matches() {
        let _guard = diagnostics::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let body: Vec<u8> = (0..600_000u32).map(|i| (i % 251) as u8).collect();
        let copy = body.clone();
        let (url, count, seen) = server(move |number, range| match (number, range) {
            // Cut after 200 000 bytes, but declare the full length.
            (0, _) => response("200 OK", "ETag: \"v1\"\r\nAccept-Ranges: bytes\r\n", &copy[..200_000], copy.len()),
            (_, Some(start)) => {
                let start = start as usize;
                let headers = format!("ETag: \"v1\"\r\nContent-Range: bytes {start}-{}/{}\r\n", copy.len() - 1, copy.len());
                response("206 Partial Content", &headers, &copy[start..], copy.len() - start)
            }
            _ => response("200 OK", "ETag: \"v1\"\r\n", &copy, copy.len()),
        });
        let dir = tempfile::tempdir().unwrap();
        let (result, retries) = run(&url, &body, dir.path());
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(count.load(Ordering::SeqCst), 2);
        assert_eq!(retries, vec![2]);
        let requests = seen.lock().unwrap();
        assert!(requests[1].to_ascii_lowercase().contains("range: bytes=200000-"));
        assert!(requests[1].to_ascii_lowercase().contains("if-range: \"v1\""));
        assert_eq!(fs::read(dir.path().join("file.part")).unwrap(), body);
    }

    #[test]
    fn an_interrupted_file_is_continued_by_the_next_run_with_its_sidecar() {
        let _guard = diagnostics::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let body: Vec<u8> = (0..400_000u32).map(|i| (i % 241) as u8).collect();
        let copy = body.clone();
        let (url, count, seen) = server(move |number, range| match (number, range) {
            (0, _) => response("200 OK", "ETag: \"v7\"\r\nAccept-Ranges: bytes\r\n", &copy[..150_000], copy.len()),
            // The rest of the first run: the network is gone (the server answers 503).
            (1 | 2, _) => response("503 Service Unavailable", "Retry-After: 0\r\n", b"", 0),
            (_, Some(start)) => {
                let start = start as usize;
                let headers = format!("ETag: \"v7\"\r\nContent-Range: bytes {start}-{}/{}\r\n", copy.len() - 1, copy.len());
                response("206 Partial Content", &headers, &copy[start..], copy.len() - start)
            }
            _ => response("200 OK", "ETag: \"v7\"\r\n", &copy, copy.len()),
        });
        let dir = tempfile::tempdir().unwrap();
        let destination = dir.path().join("big.part");
        let sidecar = dir.path().join("big.part.json");
        let sources = vec![url];
        let hash = sha_hex(&body);
        let client = client(|_| true).unwrap();
        let download = Download {
            component: "test",
            sources: &sources,
            size: body.len() as u64,
            sha256: &hash,
            destination: &destination,
            progress: &|_| {},
            retrying: &|_, _| {},
        };
        assert!(fetch_resumable(&client, &download, &sidecar).is_err());
        assert_eq!(fs::metadata(&destination).unwrap().len(), 150_000, "the partial file stays");
        assert!(sidecar.is_file(), "the sidecar stays");
        // «Next start»: a new call continues the same file.
        assert!(fetch_resumable(&client, &download, &sidecar).is_ok());
        assert_eq!(count.load(Ordering::SeqCst), 4);
        let requests = seen.lock().unwrap();
        assert!(requests[3].to_ascii_lowercase().contains("range: bytes=150000-"), "{}", requests[3]);
        assert!(requests[3].to_ascii_lowercase().contains("if-range: \"v7\""));
        assert_eq!(fs::read(&destination).unwrap(), body);
        assert!(!sidecar.exists(), "removed after success");
        // A sidecar for another file is never continued.
        fs::write(&destination, &body[..1000]).unwrap();
        fs::write(&sidecar, br#"{"url":"http://elsewhere/x","validator":"\"v7\"","size":400000,"sha256":"00"}"#).unwrap();
        let other = Download { sha256: &"a".repeat(64), ..download };
        let _ = fetch_resumable(&client, &other, &sidecar);
        assert!(!sidecar.exists() || fs::read_to_string(&sidecar).unwrap().contains(&"a".repeat(64)));
    }

    #[test]
    fn without_a_validator_the_file_is_downloaded_again_from_the_start() {
        let _guard = diagnostics::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let body = b"0123456789abcdef".repeat(10_000);
        let copy = body.clone();
        let (url, count, seen) = server(move |number, _| {
            if number == 0 { response("200 OK", "", &copy[..50_000], copy.len()) } else { response("200 OK", "", &copy, copy.len()) }
        });
        let dir = tempfile::tempdir().unwrap();
        let (result, _) = run(&url, &body, dir.path());
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(count.load(Ordering::SeqCst), 2);
        assert!(!seen.lock().unwrap()[1].to_ascii_lowercase().contains("range:"));
    }

    #[test]
    fn server_ignoring_range_restarts_cleanly() {
        let _guard = diagnostics::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let body = b"xyz".repeat(70_000);
        let copy = body.clone();
        let (url, _, _) = server(move |number, _| {
            if number == 0 {
                response("200 OK", "ETag: \"a\"\r\n", &copy[..1000], copy.len())
            } else {
                // Full body again with 200: must replace, not append.
                response("200 OK", "ETag: \"a\"\r\n", &copy, copy.len())
            }
        });
        let dir = tempfile::tempdir().unwrap();
        let (result, _) = run(&url, &body, dir.path());
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(fs::read(dir.path().join("file.part")).unwrap(), body);
    }

    #[test]
    fn rate_limit_honours_retry_after_and_stops_after_three_attempts() {
        let _guard = diagnostics::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (url, count, _) = server(|_, _| response("429 Too Many Requests", "Retry-After: 1\r\n", b"", 0));
        let dir = tempfile::tempdir().unwrap();
        let started = Instant::now();
        let (result, retries) = run(&url, b"data", dir.path());
        let error = result.unwrap_err();
        assert_eq!(error.kind, Failure::RateLimited);
        assert_eq!(error.status, Some(429));
        assert_eq!(count.load(Ordering::SeqCst), 3);
        assert_eq!(retries.len(), 2);
        assert!(started.elapsed() >= Duration::from_secs(2), "Retry-After was not honoured");
    }

    #[test]
    fn not_found_is_not_retried_and_server_errors_are() {
        let _guard = diagnostics::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (url, count, _) = server(|_, _| response("404 Not Found", "", b"", 0));
        let dir = tempfile::tempdir().unwrap();
        let error = run(&url, b"data", dir.path()).0.unwrap_err();
        assert_eq!((error.kind, count.load(Ordering::SeqCst)), (Failure::NotFound, 1));

        let (url, count, _) = server(|number, _| {
            if number < 2 { response("503 Service Unavailable", "", b"", 0) } else { response("200 OK", "", b"data", 4) }
        });
        assert!(run(&url, b"data", dir.path()).0.is_ok());
        assert_eq!(count.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn wrong_bytes_are_deleted_and_reported_as_checksum() {
        let _guard = diagnostics::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (url, count, _) = server(|_, _| response("200 OK", "", b"evil", 4));
        let dir = tempfile::tempdir().unwrap();
        let error = run(&url, b"good", dir.path()).0.unwrap_err();
        assert_eq!(error.kind, Failure::Checksum);
        assert_eq!(count.load(Ordering::SeqCst), 3);
        assert!(!dir.path().join("file.part").exists());
    }

    #[test]
    fn next_source_is_used_after_the_first_fails() {
        let _guard = diagnostics::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (bad, _, _) = server(|_, _| response("404 Not Found", "", b"", 0));
        let (good, count, _) = server(|_, _| response("200 OK", "", b"data", 4));
        let dir = tempfile::tempdir().unwrap();
        let client = client(|_| true).unwrap();
        let sources = vec![bad, good];
        let destination = dir.path().join("f");
        let result = fetch(&client, &Download {
            component: "test",
            sources: &sources,
            size: 4,
            sha256: &sha_hex(b"data"),
            destination: &destination,
            progress: &|_| {},
            retrying: &|_, _| {},
        });
        assert!(result.is_ok());
        assert_eq!(count.load(Ordering::SeqCst), 1);
    }

    /// Resolver of the test client: `*.invalid` is answered "no such host" without asking the
    /// system, everything else goes to the system resolver.
    pub(super) struct RfcResolver;

    impl reqwest::dns::Resolve for RfcResolver {
        fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
            let host = name.as_str().trim_end_matches('.').to_ascii_lowercase();
            Box::pin(async move {
                if host == "invalid" || host.ends_with(".invalid") {
                    return Err(Box::new(io::Error::new(io::ErrorKind::NotFound, format!("dns error: no such host is known ({host})")))
                        as Box<dyn std::error::Error + Send + Sync>);
                }
                use std::net::ToSocketAddrs;
                let addrs: Vec<std::net::SocketAddr> = (host.as_str(), 0).to_socket_addrs()?.collect();
                Ok(Box::new(addrs.into_iter()) as reqwest::dns::Addrs)
            })
        }
    }

    fn fetch_from(sources: Vec<String>, body: &[u8], dir: &Path) -> Result<(), NetError> {
        let client = client(|_| true).unwrap();
        let destination = dir.join("f");
        fetch(&client, &Download {
            component: "test",
            sources: &sources,
            size: body.len() as u64,
            sha256: &sha_hex(body),
            destination: &destination,
            progress: &|_| {},
            retrying: &|_, _| {},
        })
    }

    #[test]
    fn an_unreachable_official_source_hands_over_to_the_reserve_at_once() {
        let _guard = diagnostics::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (reserve, count, _) = server(|_, _| response("200 OK", "", b"data", 4));
        let dir = tempfile::tempdir().unwrap();
        // DNS failure on the official host: one try, no pause, then the reserve.
        let started = Instant::now();
        assert!(fetch_from(vec!["http://github.invalid/x".into(), reserve.clone()], b"data", dir.path()).is_ok());
        assert_eq!(count.load(Ordering::SeqCst), 1);
        assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
        // Refused connection: the same.
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        assert!(fetch_from(vec![format!("http://127.0.0.1:{port}/x"), reserve], b"data", dir.path()).is_ok());
        assert_eq!(count.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_busy_official_source_is_retried_before_the_reserve_and_both_failing_ends() {
        let _guard = diagnostics::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (official, official_count, _) = server(|_, _| response("503 Service Unavailable", "", b"", 0));
        let (reserve, reserve_count, _) = server(|_, _| response("200 OK", "", b"data", 4));
        let dir = tempfile::tempdir().unwrap();
        assert!(fetch_from(vec![official.clone(), reserve], b"data", dir.path()).is_ok());
        assert_eq!((official_count.load(Ordering::SeqCst), reserve_count.load(Ordering::SeqCst)), (3, 1));
        // Wrong bytes everywhere: limited attempts, checksum error, nothing left on disk.
        let (bad, bad_count, _) = server(|_, _| response("200 OK", "", b"evil", 4));
        let error = fetch_from(vec!["http://github.invalid/x".into(), bad], b"good", dir.path()).unwrap_err();
        assert_eq!(error.kind, Failure::Checksum);
        assert_eq!(bad_count.load(Ordering::SeqCst), 3);
        assert!(!dir.path().join("f").exists());
    }

    #[test]
    fn refused_connection_and_dns_are_classified() {
        let _guard = diagnostics::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let dir = tempfile::tempdir().unwrap();
        let error = run(&format!("http://127.0.0.1:{port}/x"), b"data", dir.path()).0.unwrap_err();
        assert_eq!(error.kind, Failure::Unavailable, "{}", error.detail);
        assert!(!error.detail.contains("127.0.0.1"), "URL leaked: {}", error.detail);
        let error = run("http://host.invalid/x", b"data", dir.path()).0.unwrap_err();
        assert_eq!(error.kind, Failure::Dns, "{}", error.detail);
        assert_eq!(classify_text("invalid peer certificate: UnknownIssuer"), Some(Failure::Tls));
        assert_eq!(classify_text("os error 112"), Some(Failure::DiskSpace));
        assert_eq!(classify_text("os error 10051"), Some(Failure::Offline));
    }

    #[test]
    fn redirect_outside_the_allow_list_is_refused() {
        let _guard = diagnostics::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (url, _, _) = server(|_, _| response("302 Found", "Location: http://evil.example/x\r\n", b"", 0));
        let client = client(|host| host == "127.0.0.1").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let sources = vec![url];
        let destination = dir.path().join("f");
        let error = fetch(&client, &Download {
            component: "test",
            sources: &sources,
            size: 4,
            sha256: &sha_hex(b"data"),
            destination: &destination,
            progress: &|_| {},
            retrying: &|_, _| {},
        })
        .unwrap_err();
        assert_eq!(error.kind, Failure::Redirect, "{}", error.detail);
    }

    #[test]
    fn an_unreachable_proxy_is_reported_and_never_bypassed() {
        let _guard = diagnostics::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (url, count, _) = server(|_, _| response("200 OK", "", b"data", 4));
        // A proxy nobody listens on, like a closed VPN client that left the system proxy set.
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let dead = Client::builder().proxy(reqwest::Proxy::all(format!("socks5://127.0.0.1:{port}")).unwrap()).build().unwrap();
        let client = Http::from_client(dead);
        let dir = tempfile::tempdir().unwrap();
        let sources = vec![url];
        let destination = dir.path().join("f");
        let download = Download {
            component: "test",
            sources: &sources,
            size: 4,
            sha256: &sha_hex(b"data"),
            destination: &destination,
            progress: &|_| {},
            retrying: &|_, _| {},
        };
        let error = fetch(&client, &download).unwrap_err();
        assert_eq!(error.kind, Failure::Proxy, "{}", error.detail);
        assert_eq!(count.load(Ordering::SeqCst), 0, "no request went around the proxy");
    }

    #[test]
    fn injected_official_failures_switch_to_the_reserve_like_real_ones() {
        let _guard = diagnostics::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let body = b"component".to_vec();
        let copy = body.clone();
        let (reserve, served, _) = server(move |_, _| response("200 OK", "", &copy, copy.len()));
        let client = client(|_| true).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let destination = dir.path().join("f");
        let sources = vec!["https://github.com/official/file".to_owned(), reserve];
        let retries = Mutex::new(Vec::new());
        for spec in ["dns", "refused", "timeout", "http503"] {
            served.store(0, Ordering::SeqCst);
            retries.lock().unwrap().clear();
            let download = Download {
                component: "test",
                sources: &sources,
                size: body.len() as u64,
                sha256: &sha_hex(&body),
                destination: &destination,
                progress: &|_| {},
                retrying: &|_, number| retries.lock().unwrap().push(number),
            };
            let inject = |url: &str| if url.contains("github.com") { injected(spec) } else { None };
            assert!(fetch_with(&client, &download, &inject, None).is_ok(), "{spec}");
            assert_eq!(served.load(Ordering::SeqCst), 1, "{spec}: one download from the reserve");
            // An unreachable source hands over at once; one that answers 503 gets its 3 attempts.
            let expected = if spec == "http503" { 3 } else { 1 };
            assert_eq!(retries.lock().unwrap().len(), expected, "{spec}");
        }
        assert!(injected("other").is_none());
    }

    #[test]
    fn a_proxy_that_refuses_is_reported_and_never_bypassed() {
        let _guard = diagnostics::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (url, count, _) = server(|_, _| response("200 OK", "", b"data", 4));
        // An HTTP proxy that is up and answers CONNECT with 403, like a corporate filter.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut head = [0_u8; 1024];
                let _ = stream.read(&mut head);
                let _ = stream.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n");
            }
        });
        let refusing = Client::builder().proxy(reqwest::Proxy::all(format!("http://127.0.0.1:{port}")).unwrap()).build().unwrap();
        let client = Http::from_client(refusing);
        let dir = tempfile::tempdir().unwrap();
        // HTTPS, as every component download: the proxy is asked for a CONNECT tunnel.
        let sources = vec![url.replacen("http://", "https://", 1)];
        let destination = dir.path().join("f");
        let download = Download {
            component: "test",
            sources: &sources,
            size: 4,
            sha256: &sha_hex(b"data"),
            destination: &destination,
            progress: &|_| {},
            retrying: &|_, _| {},
        };
        let error = fetch(&client, &download).unwrap_err();
        assert_eq!(error.kind, Failure::Proxy, "{}", error.detail);
        assert_eq!(count.load(Ordering::SeqCst), 0, "a request reached the server around the proxy");
    }

    #[test]
    fn only_an_unreachable_proxy_counts_as_unusable() {
        let dead = "client error (Connect): tunnel error: failed to create underlying connection: tcp connect error: Connection refused (os error 111)";
        let dead_socks = "client error (Connect): error connecting to socks proxy: SOCKS error: failed to create underlying connection";
        let dead_name = "client error (Connect): tunnel error: failed to create underlying connection: dns error: failed to lookup address information";
        let refusing = "client error (Connect): tunnel error: unsuccessful";
        let socks_refusing = "client error (Connect): error connecting to socks proxy: SOCKS error: connection not allowed by ruleset";
        let server_down = "client error (Connect): tcp connect error: Connection refused (os error 111)";
        assert!(proxy_unreachable(dead) && proxy_unreachable(dead_socks) && proxy_unreachable(dead_name));
        assert!(!proxy_unreachable(refusing) && !proxy_unreachable(socks_refusing) && !proxy_unreachable(server_down));
        assert_eq!(classify_text(refusing), Some(Failure::Proxy));
        assert_eq!(classify_text(dead), Some(Failure::Proxy));
        assert_eq!(classify_text(dead_socks), Some(Failure::Proxy));
        assert_eq!(classify_text(socks_refusing), Some(Failure::Proxy));
        assert_eq!(classify_text(server_down), Some(Failure::Unavailable));
    }

    #[test]
    fn a_server_ignoring_a_stale_if_range_cannot_install_a_mixed_file() {
        // Yandex Object Storage answers 206 even when If-Range does not match. If the file behind the
        // URL changed between attempts, the glued file fails SHA-256, is deleted, and the next attempt
        // starts from byte 0 — a bounded number of attempts, never an installed broken file.
        let _guard = diagnostics::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let new = b"new-file-bytes..".repeat(20_000);
        let old = b"old-file-bytes..".repeat(20_000);
        let copy = new.clone();
        let (url, count, seen) = server(move |number, range| match (number, range) {
            // The old file, cut after 200 000 bytes.
            (0, _) => response("200 OK", "ETag: \"old\"\r\n", &old[..200_000], old.len()),
            // Resume with If-Range "old": the server ignores it and sends the rest of the NEW file.
            (_, Some(start)) => {
                let start = start as usize;
                let headers = format!("ETag: \"new\"\r\nContent-Range: bytes {start}-{}/{}\r\n", copy.len() - 1, copy.len());
                response("206 Partial Content", &headers, &copy[start..], copy.len() - start)
            }
            _ => response("200 OK", "ETag: \"new\"\r\n", &copy, copy.len()),
        });
        let dir = tempfile::tempdir().unwrap();
        let (result, _) = run(&url, &new, dir.path());
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(count.load(Ordering::SeqCst), 3, "old part, mixed resume rejected, clean full download");
        let requests = seen.lock().unwrap();
        assert!(requests[1].to_ascii_lowercase().contains("if-range: \"old\""));
        assert!(!requests[2].to_ascii_lowercase().contains("range:"), "after a SHA-256 mismatch the file starts from byte 0");
        assert_eq!(fs::read(dir.path().join("file.part")).unwrap(), new);
    }

    #[test]
    fn socks5_system_proxy_is_supported() {
        // The report from 15.12.2026: Windows proxy `socks=127.0.0.1:…` gave "unsupported scheme socks5".
        assert!(reqwest::Proxy::all("socks5://127.0.0.1:1080").is_ok());
        let error = Client::builder()
            .proxy(reqwest::Proxy::all("socks5://127.0.0.1:9").unwrap())
            .build()
            .unwrap()
            .get("http://example.invalid/")
            .send()
            .unwrap_err();
        assert!(!chain(&error).contains("unsupported scheme"), "{}", chain(&error));
    }

    /// Minimal SOCKS5 server (no auth, CONNECT by IPv4 or domain), like a local VPN client.
    fn socks5_proxy() -> (u16, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let used = Arc::new(AtomicUsize::new(0));
        let counter = used.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let counter = counter.clone();
                std::thread::spawn(move || {
                    let mut client = stream;
                    let mut head = [0_u8; 2];
                    client.read_exact(&mut head).unwrap();
                    let mut methods = vec![0_u8; head[1] as usize];
                    client.read_exact(&mut methods).unwrap();
                    client.write_all(&[5, 0]).unwrap();
                    let mut request = [0_u8; 4];
                    client.read_exact(&mut request).unwrap();
                    let host = match request[3] {
                        1 => {
                            let mut ip = [0_u8; 4];
                            client.read_exact(&mut ip).unwrap();
                            std::net::Ipv4Addr::from(ip).to_string()
                        }
                        3 => {
                            let mut len = [0_u8; 1];
                            client.read_exact(&mut len).unwrap();
                            let mut name = vec![0_u8; len[0] as usize];
                            client.read_exact(&mut name).unwrap();
                            String::from_utf8(name).unwrap()
                        }
                        _ => return,
                    };
                    let mut port = [0_u8; 2];
                    client.read_exact(&mut port).unwrap();
                    let target = std::net::TcpStream::connect((host.as_str(), u16::from_be_bytes(port))).unwrap();
                    counter.fetch_add(1, Ordering::SeqCst);
                    client.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).unwrap();
                    let (mut a, mut b) = (client.try_clone().unwrap(), target.try_clone().unwrap());
                    std::thread::spawn(move || { let _ = io::copy(&mut a, &mut b); });
                    let (mut c, mut d) = (target, client);
                    let _ = io::copy(&mut c, &mut d);
                });
            }
        });
        (port, used)
    }

    #[test]
    fn download_goes_through_a_working_socks5_proxy() {
        let _guard = diagnostics::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (url, _, _) = server(|_, _| response("200 OK", "", b"data", 4));
        let (port, used) = socks5_proxy();
        let proxied = Client::builder().proxy(reqwest::Proxy::all(format!("socks5://127.0.0.1:{port}")).unwrap()).build().unwrap();
        let client = Http::from_client(proxied);
        let dir = tempfile::tempdir().unwrap();
        let sources = vec![url];
        let destination = dir.path().join("f");
        let download = Download {
            component: "test",
            sources: &sources,
            size: 4,
            sha256: &sha_hex(b"data"),
            destination: &destination,
            progress: &|_| {},
            retrying: &|_, _| {},
        };
        assert!(fetch(&client, &download).is_ok());
        assert_eq!(used.load(Ordering::SeqCst), 1, "the request did not go through the proxy");
    }

    #[test]
    fn stalled_transfer_times_out() {
        // The real limit is 30 s; this checks that a silent server ends as Timeout, not a hang.
        let _guard = diagnostics::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/x", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let mut kept = Vec::new();
            for stream in listener.incoming().flatten() {
                let mut stream = stream;
                // Read the request first: answering before it arrives can make the client drop it.
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                while reader.read_line(&mut line).unwrap_or(0) > 0 && line != "\r\n" {
                    line.clear();
                }
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nab");
                kept.push(stream);
            }
        });
        let quick = Client::builder().no_proxy().timeout(Duration::from_millis(1500)).build().unwrap();
        let client = Http::from_client(quick);
        let dir = tempfile::tempdir().unwrap();
        let destination = dir.path().join("f");
        let mut received = 0;
        let mut status = None;
        let mut partial = None;
        let error = once(&client, &url, &Download {
            component: "test",
            sources: &[],
            size: 10,
            sha256: "00",
            destination: &destination,
            progress: &|_| {},
            retrying: &|_, _| {},
        }, 0, &Validator::default(), &mut received, &mut status, &mut partial, 0)
        .unwrap_err();
        assert_eq!(error.kind, Failure::Timeout, "{}", error.detail);
        assert_eq!(received, 2);
    }
}
