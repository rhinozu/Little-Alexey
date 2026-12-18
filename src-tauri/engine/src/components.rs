//! Checks, repairs and updates the external programs Little Alexey runs:
//! yt-dlp, FFmpeg/FFprobe, Deno and whisper.cpp (and, through `model`, the Whisper model).
//!
//! 0.9.0: every start checks the official release pages and installs the newest stable compatible
//! version (`check(update = true)`); a missing component is installed in its newest version too,
//! and only when that cannot be found or downloaded the tested version pinned below is installed
//! (from the official page or, for exactly that version and hash, Little Alexey's reserve copy) and
//! reported as such. Hashes: the developer's own checksum file when the project publishes one
//! (yt-dlp SHA2-256SUMS, FFmpeg-Builds checksums.sha256, Deno *.sha256sum), cross-checked with
//! GitHub's digest; whisper.cpp publishes none, so GitHub's digest of the uploaded asset is used and
//! recorded as such. A SHA-256 computed here is never taken as proof of origin.
//!
//! Since 0.6.0 the installer no longer carries the programs (they made it ~140 MB). On first start the
//! window installs the tested versions pinned below; their SHA-256 values are compiled into the app,
//! so the download host alone can never vouch for a file. Manual updates use GitHub's published
//! SHA-256 as before. An older installation may still have a bundled set in `<install>/tools/<name>`,
//! which keeps working. Updates and downloaded copies live in
//! `%LOCALAPPDATA%\com.rhinozu.littlealexey\components\<name>\asset-*\payload`. A new copy becomes
//! active only after its size and published SHA-256 match and the program starts. `active.json`
//! is then replaced atomically, so a download that is already running keeps its own copy.

use std::{
    ffi::OsStr,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

use reqwest::blocking::Response;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tempfile::{Builder, NamedTempFile};

use crate::{
    diagnostics,
    net::{self, Download, Failure},
    process::{args, capture},
    Tools,
};

/// An error for the window: Russian text plus the network failure kind when there was one.
#[derive(Debug, Clone)]
pub(crate) struct Problem {
    text: String,
    code: Option<&'static str>,
    network: bool,
}

impl Problem {
    fn net(text: String, kind: Failure) -> Self {
        Self { text, code: Some(kind.code()), network: kind.network() }
    }
}

impl From<String> for Problem {
    fn from(text: String) -> Self {
        Self { text, code: None, network: false }
    }
}

impl From<&str> for Problem {
    fn from(text: &str) -> Self {
        text.to_owned().into()
    }
}

impl std::ops::Deref for Problem {
    type Target = str;
    fn deref(&self) -> &str {
        &self.text
    }
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

const API: &str = "https://api.github.com/repos";
const MAX_DOWNLOAD: u64 = 512 * 1024 * 1024;
const MAX_CHECKSUM_LIST: u64 = 1024 * 1024;
const ACTIVE: &str = "active.json";
/// Written by `scripts/prepare-windows-tools.ps1` next to every bundled tool.
const BUNDLE_MANIFEST: &str = "component.json";
const PROBE_TIMEOUT: Duration = Duration::from_secs(90);
const WHISPER_FLAGS: [&str; 7] = [
    "--no-gpu",
    "--language",
    "--output-srt",
    "--no-prints",
    "--model",
    "--file",
    "--output-file",
];
const VC_RUNTIME: [&str; 4] = [
    "msvcp140.dll",
    "vcruntime140.dll",
    "vcruntime140_1.dll",
    "vcomp140.dll",
];

/// Folder with the Visual C++ runtime DLLs shipped in the installer for whisper.cpp
/// (its official ZIP does not contain them).
const RUNTIME_DIR: &str = "runtime";

/// A tested release: what the first installation downloads. The hash is the trust anchor.
struct Pinned {
    tag: &'static str,
    asset: &'static str,
    size: u64,
    sha256: &'static str,
}

/// Progress of a component check or installation, for the "Подготовка компонентов" window.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Step {
    pub name: &'static str,
    /// check, download, verify, extract, probe, ready, optional, retry, error
    pub stage: &'static str,
    pub received: Option<u64>,
    pub total: Option<u64>,
    pub message: Option<String>,
}

impl Step {
    pub(crate) fn new(name: &'static str, stage: &'static str) -> Self {
        Self { name, stage, received: None, total: None, message: None }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    YtDlp,
    Ffmpeg,
    Deno,
    Whisper,
}

impl Kind {
    pub const ALL: [Self; 4] = [Self::YtDlp, Self::Ffmpeg, Self::Deno, Self::Whisper];

    pub fn key(self) -> &'static str {
        match self {
            Self::YtDlp => "yt-dlp",
            Self::Ffmpeg => "ffmpeg",
            Self::Deno => "deno",
            Self::Whisper => "whisper",
        }
    }

    fn repo(self) -> &'static str {
        match self {
            Self::YtDlp => "yt-dlp/yt-dlp",
            // BtbN/FFmpeg-Builds moved here; GitHub redirects the old name.
            Self::Ffmpeg => "FFmpeg-Builds/FFmpeg-Builds",
            Self::Deno => "denoland/deno",
            Self::Whisper => "ggml-org/whisper.cpp",
        }
    }

    pub fn exe(self) -> &'static str {
        match self {
            Self::YtDlp => "yt-dlp.exe",
            Self::Ffmpeg => "ffmpeg.exe",
            Self::Deno => "deno.exe",
            Self::Whisper => "whisper-cli.exe",
        }
    }

    fn required(self) -> &'static [&'static str] {
        match self {
            Self::YtDlp => &["yt-dlp.exe"],
            Self::Ffmpeg => &["ffmpeg.exe", "ffprobe.exe"],
            Self::Deno => &["deno.exe"],
            Self::Whisper => &["whisper-cli.exe", "whisper.dll", "ggml.dll", "ggml-base.dll"],
        }
    }

    /// Whisper is only needed for speech recognition; videos download without it.
    pub fn essential(self) -> bool {
        self != Self::Whisper
    }

    /// Versions tested with this release of Little Alexey (the same files 0.5.0 shipped).
    fn pinned(self) -> Pinned {
        match self {
            Self::YtDlp => Pinned {
                tag: "2026.12.12",
                asset: "yt-dlp.exe",
                size: 23_676_803,
                sha256: "4ecf269cf8d492df9a1e5c8b52658a2b531bb18cb7739045229707fa3d8c76b6",
            },
            // Shared build: ffmpeg.exe and ffprobe.exe use the same DLLs, about 155 MiB instead of 256.
            Self::Ffmpeg => Pinned {
                tag: "autobuild-2026-12-15-12-47",
                asset: "ffmpeg-n9.1-36-g6a99270c64-win64-lgpl-shared-9.1.zip",
                size: 82_625_906,
                sha256: "4a4ab99b0c347f704b1fbe8da31b162f58c336dfd19e4b1a496f63496cad70a0",
            },
            Self::Deno => Pinned {
                tag: "v2.9.9",
                asset: "deno-x86_64-pc-windows-msvc.zip",
                size: 44_360_302,
                sha256: "efdeb5d780faba02b4af2dddaaae6b360c188f97f0e43774df56e0240b7aeade",
            },
            Self::Whisper => Pinned {
                tag: "b5907",
                asset: "whisper-bin-x64.zip",
                size: 9_168_428,
                sha256: "ecca07b277d943e9b9f4712856a144b857271a6b333104e511e1988e80db582b",
            },
        }
    }

    /// Further sources for the same file, after the official release page:
    /// Deno's own second host, then Little Alexey's reserve copy in Yandex Object Storage (only for
    /// the tested versions, the only files kept there). The trusted size and SHA-256 do not change
    /// with the source, so no source can change what gets installed.
    #[cfg(test)]
    fn mirrors(self, tag: &str, asset: &str) -> Vec<String> {
        self.mirrors_from(RESERVE_BASE, tag, asset, self.pinned().sha256, self.pinned().sha256)
    }

    /// `hash`: what is about to be downloaded; `tested`: the hash of the file kept in the reserve.
    fn mirrors_from(self, reserve: &str, tag: &str, asset: &str, hash: &str, tested: &str) -> Vec<String> {
        let mut urls = Vec::new();
        if self == Self::Deno && safe_segment(tag) && safe_segment(asset) {
            // Tests never leave the machine: there the second host is an RFC 6761 name that fails at once.
            let host = if cfg!(test) { "https://dl.deno.invalid" } else { "https://dl.deno.land" };
            urls.push(format!("{host}/release/{tag}/{asset}"));
        }
        let pinned = self.pinned();
        // The reserve keeps only the tested files: used for exactly that version and hash, never
        // in place of a newer official one.
        if self.has_reserve() && pinned.tag == tag && pinned.asset == asset && tested.eq_ignore_ascii_case(hash) {
            urls.push(format!("{reserve}/{}/{tag}/{asset}", self.key()));
        }
        urls
    }

    /// Whether Little Alexey's reserve copy is published. FFmpeg is not mirrored for now (its LGPL
    /// source obligations are not settled), so it comes only from its official release page.
    fn has_reserve(self) -> bool {
        !matches!(self, Self::Ffmpeg)
    }

    /// Download size of the pinned file, for the window before the download starts.
    pub fn download_size(self) -> u64 {
        self.pinned().size
    }

    fn fallback_tag(self) -> &'static str {
        match self {
            Self::YtDlp => "2026.12.12",
            Self::Ffmpeg => "autobuild-2026-12-15-12-47",
            Self::Deno => "v2.9.9",
            Self::Whisper => "b5907",
        }
    }

    fn asset_matches(self, name: &str) -> bool {
        match self {
            Self::YtDlp => name == "yt-dlp.exe",
            Self::Ffmpeg => ffmpeg_shared_lgpl(name),
            Self::Deno => name == "deno-x86_64-pc-windows-msvc.zip",
            Self::Whisper => name == "whisper-bin-x64.zip",
        }
    }

    /// The developer's own checksum file in the release: a list with `sha256  name` lines, or one
    /// file per asset (Deno: `<asset>.sha256sum`, written by PowerShell's Get-FileHash).
    fn checksum_source(self) -> Checksums {
        match self {
            Self::YtDlp => Checksums::List("SHA2-256SUMS"),
            Self::Ffmpeg => Checksums::List("checksums.sha256"),
            Self::Deno => Checksums::PerAsset(".sha256sum"),
            Self::Whisper => Checksums::None,
        }
    }

    /// Checks that the files are present and that the program starts. Returns the reported version.
    fn probe(self, directory: &Path) -> Result<Option<String>, String> {
        if let Some(missing) = self.required().iter().find(|name| !directory.join(name).is_file()) {
            return Err(format!("Не найден файл {missing}."));
        }
        let exe = directory.join(self.exe());
        match self {
            Self::YtDlp => {
                let output = capture(&exe, &args(["--ignore-config", "--version"]), "проверка yt-dlp", PROBE_TIMEOUT)?;
                output
                    .lines()
                    .map(str::trim)
                    .find(|line| DateVersion::parse(line).is_some())
                    .map(|line| Some(line.to_owned()))
                    .ok_or_else(|| "yt-dlp не сообщил номер версии.".to_owned())
            }
            Self::Ffmpeg => {
                let output = capture(&exe, &args(["-version"]), "проверка FFmpeg", PROBE_TIMEOUT)?;
                let version = ffmpeg_version(&output).ok_or("FFmpeg не сообщил номер версии.")?;
                if output.contains("--enable-gpl") {
                    return Err("Сборка FFmpeg не относится к LGPL.".into());
                }
                let probe = capture(
                    &directory.join("ffprobe.exe"),
                    &args(["-version"]),
                    "проверка FFprobe",
                    PROBE_TIMEOUT,
                )?;
                if !probe.contains("ffprobe version") {
                    return Err("FFprobe не сообщил номер версии.".into());
                }
                Ok(Some(version))
            }
            Self::Deno => {
                let output = capture(&exe, &args(["--version"]), "проверка Deno", PROBE_TIMEOUT)?;
                deno_version(&output)
                    .map(Some)
                    .ok_or_else(|| "Deno не сообщил номер версии.".to_owned())
            }
            Self::Whisper => {
                let has_cpu_backend = fs::read_dir(directory)
                    .map_err(|error| error.to_string())?
                    .flatten()
                    .any(|entry| {
                        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
                        name.starts_with("ggml-cpu") && name.ends_with(".dll")
                    });
                if !has_cpu_backend {
                    return Err("В комплекте Whisper нет CPU-библиотеки ggml-cpu.".into());
                }
                let output = capture(&exe, &args(["--help"]), "проверка Whisper", PROBE_TIMEOUT)?;
                if let Some(flag) = WHISPER_FLAGS.iter().find(|flag| !output.contains(*flag)) {
                    return Err(format!("whisper-cli не поддерживает параметр {flag}."));
                }
                Ok(None)
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Checksums {
    List(&'static str),
    PerAsset(&'static str),
    None,
}

/// Stable-branch LGPL build for Windows x64 with shared libraries (`…-win64-lgpl-shared-9.1.zip`).
fn ffmpeg_shared_lgpl(name: &str) -> bool {
    name.starts_with("ffmpeg-n") && name.ends_with(".zip") && name.contains("-win64-lgpl-shared")
}

/// `ffmpeg-n9.1-34-g0cad0744d7-win64-lgpl-9.1.zip` → [9, 1].
fn ffmpeg_branch(name: &str) -> Vec<u32> {
    name.split('-')
        .nth(1)
        .unwrap_or_default()
        .trim_start_matches('n')
        .split('.')
        .map(|part| part.parse().unwrap_or_default())
        .collect()
}

/// `ffmpeg-n9.1-34-g0cad0744d7-win64-lgpl-9.1.zip` → `n9.1-34-g0cad0744d7`, `None` for rolling `-latest-` files.
fn ffmpeg_build(name: &str) -> Option<&str> {
    let build = name.strip_prefix("ffmpeg-")?.split("-win64").next()?;
    (!build.ends_with("-latest")).then_some(build)
}

fn ffmpeg_version(output: &str) -> Option<String> {
    output
        .lines()
        .find_map(|line| line.trim().strip_prefix("ffmpeg version "))
        .and_then(|rest| rest.split_whitespace().next())
        .map(str::to_owned)
}

fn deno_version(output: &str) -> Option<String> {
    output
        .lines()
        .find_map(|line| line.trim().strip_prefix("deno "))
        .and_then(|rest| rest.split_whitespace().next())
        .filter(|version| SemVer::parse(version).is_some())
        .map(str::to_owned)
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct DateVersion([u32; 4]);

impl DateVersion {
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let parts: Vec<_> = text.split('.').collect();
        if !(3..=4).contains(&parts.len())
            || parts[0].len() != 4
            || parts[1].len() != 2
            || parts[2].len() != 2
            || parts.iter().any(|part| part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()))
        {
            return None;
        }
        let mut values = [0; 4];
        for (index, part) in parts.iter().enumerate() {
            values[index] = part.parse().ok()?;
        }
        if !(1..=12).contains(&values[1]) || !(1..=31).contains(&values[2]) {
            return None;
        }
        Some(Self(values))
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct SemVer([u64; 3]);

impl SemVer {
    fn parse(text: &str) -> Option<Self> {
        let parts: Vec<_> = text.trim_start_matches('v').split('.').collect();
        if parts.len() != 3 {
            return None;
        }
        let mut values = [0; 3];
        for (index, part) in parts.iter().enumerate() {
            values[index] = part.parse().ok()?;
        }
        Some(Self(values))
    }
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Clone, Deserialize)]
struct Asset {
    name: String,
    size: u64,
    digest: Option<String>,
    browser_download_url: String,
}

struct Package {
    tag: String,
    asset: Asset,
    hash: String,
    /// Where the trusted hash comes from: developer, github, pinned.
    provenance: &'static str,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Receipt {
    slot: String,
    /// What the program itself reports, or the release tag when it reports nothing.
    version: String,
    tag: String,
    sha256: String,
    #[serde(default)]
    previous_slot: Option<String>,
    #[serde(default)]
    provenance: Option<String>,
}

#[derive(Default, Deserialize)]
struct BundleManifest {
    version: Option<String>,
    tag: Option<String>,
    sha256: Option<String>,
}

#[derive(Clone, Debug)]
struct Active {
    directory: PathBuf,
    version: String,
    tag: String,
    sha256: Option<String>,
    slot: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Item {
    pub name: &'static str,
    /// Where the trusted hash of the installed copy came from: developer, github, pinned, huggingface.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provenance: Option<String>,
    pub version: Option<String>,
    pub previous: Option<String>,
    /// available, current, updated, warning, missing
    pub status: &'static str,
    pub message: Option<String>,
    /// Network failure kind (offline, dns, timeout, …) when the last attempt failed on the network.
    pub code: Option<&'static str>,
    /// The Offline installer would help: the failure was in the network, not on this computer.
    pub network: bool,
}

impl Item {
    pub(crate) fn failed(message: &str) -> Self {
        Item { name: "?", provenance: None, version: None, previous: None, status: "missing", message: Some(message.into()), code: None, network: false }
    }
}

/// Download size of the tested Whisper model (for the setup window before its download starts).
pub const MODEL_DOWNLOAD_BYTES: u64 = 147_951_465;

/// At most this many component files are downloaded at the same time.
const DOWNLOADS_AT_ONCE: usize = 3;

/// A counting gate for parallel downloads.
pub(crate) struct Gate {
    free: std::sync::Mutex<usize>,
    wake: std::sync::Condvar,
}

pub(crate) struct Pass<'a>(&'a Gate);

impl Gate {
    pub(crate) fn single() -> Self {
        Self::new(1)
    }

    pub(crate) fn new(count: usize) -> Self {
        Self { free: std::sync::Mutex::new(count), wake: std::sync::Condvar::new() }
    }

    pub(crate) fn enter(&self) -> Pass<'_> {
        let mut free = self.free.lock().unwrap_or_else(|e| e.into_inner());
        while *free == 0 {
            free = self.wake.wait(free).unwrap_or_else(|e| e.into_inner());
        }
        *free -= 1;
        Pass(self)
    }
}

impl Drop for Pass<'_> {
    fn drop(&mut self) {
        *self.0.free.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        self.0.wake.notify_one();
    }
}

#[derive(Debug, Serialize)]
pub struct Report {
    /// Everything video downloads need (yt-dlp, FFmpeg, Deno) works.
    pub ready: bool,
    /// Everything works, speech recognition (whisper.cpp and the model) included.
    pub complete: bool,
    pub items: Vec<Item>,
    pub model_installed: bool,
}

#[derive(Debug)]
enum Outcome {
    Current,
    /// The new active copy and where its trusted hash came from.
    Updated(Active, &'static str),
}

#[derive(Clone)]
pub struct Components {
    bundled: PathBuf,
    data: PathBuf,
    api: String,
    /// `https://github.com`; tests point it at a local server.
    downloads: String,
    /// Base of the reserve copies; tests point it at a local server or an unreachable address.
    reserve: String,
    /// Tests replace the pinned file (name, size, SHA-256).
    test_pinned: Option<(String, u64, String)>,
    /// Hugging Face and the reserve copy of the Whisper model; tests point them elsewhere.
    model_sources: crate::model::Sources,
}

impl Components {
    pub fn new(bundled: PathBuf, data: PathBuf) -> Self {
        Self { bundled, data, api: API.to_owned(), downloads: "https://github.com".to_owned(), reserve: RESERVE_BASE.to_owned(), test_pinned: None, model_sources: crate::model::Sources::default() }
    }

    fn home(&self, kind: Kind) -> PathBuf {
        self.data.join("components").join(kind.key())
    }

    /// yt-dlp downloaded by Little Alexey 0.2.0.
    fn legacy_ytdlp(&self) -> PathBuf {
        self.data.join("tools").join("yt-dlp.exe")
    }

    fn receipt(&self, kind: Kind) -> Option<Receipt> {
        let receipt: Receipt = serde_json::from_slice(&fs::read(self.home(kind).join(ACTIVE)).ok()?).ok()?;
        (receipt.slot.starts_with("asset-") && safe_segment(&receipt.slot) && valid_hash(&receipt.sha256))
            .then_some(receipt)
    }

    fn local(&self, kind: Kind) -> Option<Active> {
        let receipt = self.receipt(kind)?;
        let directory = self.home(kind).join(&receipt.slot).join("payload");
        kind.required()
            .iter()
            .all(|name| directory.join(name).is_file())
            .then(|| Active {
                directory,
                version: receipt.version,
                tag: receipt.tag,
                sha256: Some(receipt.sha256),
                slot: Some(receipt.slot),
            })
    }

    fn bundle(&self, kind: Kind) -> Active {
        let directory = self.bundled.join(kind.key());
        let manifest: BundleManifest = fs::read(directory.join(BUNDLE_MANIFEST))
            .ok()
            .and_then(|bytes| {
                let text = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
                serde_json::from_slice(text).ok()
            })
            .unwrap_or_default();
        let tag = manifest.tag.unwrap_or_else(|| kind.fallback_tag().to_owned());
        Active {
            directory,
            version: manifest.version.unwrap_or_else(|| tag.clone()),
            tag,
            sha256: manifest.sha256.filter(|hash| valid_hash(hash)),
            slot: None,
        }
    }

    fn active(&self, kind: Kind) -> Active {
        self.local(kind).unwrap_or_else(|| self.bundle(kind))
    }

    /// Paths for the next download. Reads only small files; never starts programs or uses the network.
    pub fn tools(&self) -> Tools {
        let mut tools = Tools::from_bundle(&self.bundled, self.data.join("models"));
        tools.yt_dlp = self.active(Kind::YtDlp).directory.join(Kind::YtDlp.exe());
        tools.ffmpeg = self.active(Kind::Ffmpeg).directory.join(Kind::Ffmpeg.exe());
        tools.deno = self.active(Kind::Deno).directory.join(Kind::Deno.exe());
        tools.whisper = self.active(Kind::Whisper).directory.join(Kind::Whisper.exe());
        tools
    }

    /// Without `update`: verifies the active set and installs what is missing or broken (in its
    /// newest version, the tested one when that fails). With `update` (every start and «Проверить
    /// компоненты»): also replaces outdated components by the newest stable compatible release.
    /// The four programs and the Whisper model are checked in parallel; at most `DOWNLOADS_AT_ONCE`
    /// files are downloaded at the same time. `busy` tells whether a download task is running: a new
    /// copy then becomes active only for the next task (running ones keep their files) and the old
    /// copies and the model file are not touched.
    pub fn check(&self, update: bool, busy: impl Fn() -> bool + Sync, progress: impl Fn(Step) + Sync) -> Report {
        diagnostics::log(
            "components.start",
            if update { "проверка обновлений и готовности" } else { "проверка готовности" },
        );
        let progress = &progress;
        let busy = &busy;
        let gate = Gate::new(DOWNLOADS_AT_ONCE);
        let (mut items, model) = std::thread::scope(|scope| {
            let jobs: Vec<_> = Kind::ALL
                .iter()
                .map(|&kind| {
                    let gate = &gate;
                    scope.spawn(move || {
                        progress(Step::new(kind.key(), "check"));
                        let mut client = None;
                        let item = self.check_one(kind, update, &mut client, progress, gate);
                        progress(Step {
                            stage: if item.status == "missing" { "error" } else { "ready" },
                            message: item.message.clone(),
                            ..Step::new(kind.key(), "")
                        });
                        item
                    })
                })
                .collect();
            let gate = &gate;
            let model = scope.spawn(move || {
                progress(Step::new(crate::model::KEY, "check"));
                let item = crate::model::check(
                    &self.data.join("models"),
                    &self.bundled.join("models"),
                    &self.model_sources,
                    update,
                    busy(),
                    &|step| progress(step),
                    gate,
                );
                progress(Step {
                    stage: if item.status == "missing" { "error" } else { "ready" },
                    message: item.message.clone(),
                    ..Step::new(crate::model::KEY, "")
                });
                item
            });
            let items: Vec<Item> = jobs.into_iter().map(|job| job.join().unwrap_or_else(|_| Item::failed("ошибка проверки"))).collect();
            (items, model.join().unwrap_or_else(|_| Item::failed("ошибка проверки")))
        });
        if !busy() {
            for kind in Kind::ALL {
                self.prune(kind);
            }
        } else {
            diagnostics::log("components.prune", "пропущено: идёт загрузка видео");
        }
        let model_installed = model.version.is_some();
        let ready = items
            .iter()
            .zip(Kind::ALL)
            .filter(|(_, kind)| kind.essential())
            .all(|(item, _)| item.version.is_some());
        let complete = ready && model_installed && items.iter().all(|item| item.version.is_some());
        items.push(model);
        diagnostics::log("components.finish", format!("ready={ready}; complete={complete}"));
        Report { ready, complete, items, model_installed }
    }

    /// Installs one component now (Whisper before the first speech recognition). Does nothing
    /// when a working copy is already present.
    pub fn ensure(&self, kind: Kind, progress: impl Fn(Step)) -> Item {
        diagnostics::info("components.ensure", kind.key());
        let mut client = None;
        progress(Step::new(kind.key(), "check"));
        let gate = Gate::new(1);
        let item = self.check_one(kind, false, &mut client, &progress, &gate);
        progress(Step {
            stage: if item.version.is_some() { "ready" } else { "error" },
            message: item.message.clone(),
            ..Step::new(kind.key(), "")
        });
        item
    }

    /// For the built-in check: every component starts and reports its version; files that are the
    /// downloaded file itself (yt-dlp.exe, the Whisper model) are hashed again and compared.
    pub(crate) fn integrity(&self) -> Vec<crate::selftest::Integrity> {
        let mut list = Vec::new();
        for kind in Kind::ALL {
            let active = self.active(kind);
            let receipt = self.receipt(kind).filter(|r| Some(&r.slot) == active.slot.as_ref());
            let (status, version, details) = match kind.probe(&active.directory) {
                Err(error) => ("FAIL", None, error),
                Ok(version) => {
                    let version = version.unwrap_or_else(|| active.tag.clone());
                    let source = receipt.as_ref().and_then(|r| r.provenance.clone()).unwrap_or_else(|| "до 0.9.0".into());
                    if kind == Kind::YtDlp && receipt.is_some() {
                        let expected = receipt.as_ref().map(|r| r.sha256.clone()).unwrap_or_default();
                        match file_sha256(&active.directory.join(kind.exe())) {
                            Ok(hash) if hash.eq_ignore_ascii_case(&expected) => ("PASS", Some(version), format!("запускается; SHA-256 файла совпадает с проверенным при установке ({source})")),
                            Ok(_) => ("FAIL", Some(version), "SHA-256 файла не совпадает с проверенным при установке".into()),
                            Err(error) => ("FAIL", Some(version), error.to_string()),
                        }
                    } else {
                        ("PASS", Some(version), format!("запускается, все файлы на месте; архив проверен при установке (SHA-256: {source})"))
                    }
                }
            };
            // A copy older than the tested version is a defect (0.9.0 replaced whisper.cpp b5907 by b4938).
            let (status, details) = if status == "PASS" && older_release(kind, &active.tag, kind.pinned().tag) {
                ("FAIL", format!("установлена {} — старше проверенной {}; {details}", active.tag, kind.pinned().tag))
            } else {
                (status, details)
            };
            list.push(crate::selftest::Integrity { name: kind.key(), version, status, details });
        }
        list.push(crate::model::integrity(&self.data.join("models"), &self.bundled.join("models")));
        list
    }

    /// Whether a Whisper model is installed (by size and receipt; no hashing, no network).
    pub fn model_present(&self) -> bool {
        crate::model::present(&self.data.join("models")) || crate::model::present(&self.bundled.join("models"))
    }

    /// Quick look without starting programs or using the network: is a copy present at all?
    pub fn present(&self, kind: Kind) -> bool {
        let active = self.active(kind);
        kind.required().iter().all(|name| active.directory.join(name).is_file())
    }

    fn check_one(
        &self,
        kind: Kind,
        update: bool,
        client: &mut Option<Result<net::Http, String>>,
        progress: &dyn Fn(Step),
        gate: &Gate,
    ) -> Item {
        let name = kind.key();
        let mut problem = None;
        let mut current = None;

        if let Some(local) = self.local(kind) {
            match kind.probe(&local.directory) {
                Ok(version) => current = Some(with_version(local, version)),
                Err(error) => {
                    diagnostics::log("components.broken", format!("{name} {}: {error}", local.version));
                    problem = Some(error);
                    // Stop selecting the broken copy. Its files stay for diagnostics until cleanup.
                    let home = self.home(kind);
                    let _ = fs::rename(home.join(ACTIVE), home.join("active.broken.json"));
                }
            }
        } else if self.home(kind).join(ACTIVE).is_file() {
            diagnostics::log("components.broken", format!("{name}: запись active.json повреждена или файлы удалены"));
        }

        // The Online installer has no copies of the tools: their absence before the first
        // installation is the normal path, not an error. A copy that is there but does not start is.
        let mut first_install = false;
        if current.is_none() {
            let bundle = self.bundle(kind);
            if kind.required().iter().any(|file| bundle.directory.join(file).is_file()) {
                match kind.probe(&bundle.directory) {
                    Ok(version) => current = Some(with_version(bundle, version)),
                    Err(error) => {
                        diagnostics::log("components.bundle_error", format!("{name}: {error}"));
                        problem.get_or_insert(error);
                    }
                }
            } else {
                first_install = problem.is_none() && !self.home(kind).join(ACTIVE).is_file();
            }
        }

        if kind == Kind::YtDlp && current.as_ref().is_some_and(|active| active.slot.is_none()) {
            if let Some(migrated) = self.adopt_legacy_ytdlp(current.as_ref()) {
                current = Some(migrated);
            }
        }

        let provenance = current.as_ref().and_then(|active| self.receipt(kind).filter(|r| Some(&r.slot) == active.slot.as_ref())).and_then(|r| r.provenance);
        if let Some(active) = current.as_ref() {
            diagnostics::log("components.present", format!("{name} {}", active.version));
            if !update {
                return Item {
                    name,
                    provenance,
                    version: Some(active.version.clone()),
                    previous: None,
                    status: "available",
                    message: problem.map(|error| format!("Испорченная копия отключена: {error}")),
                    code: None,
                    network: false,
                };
            }
        } else if first_install {
            diagnostics::info("components.install", format!("{name}: ещё не установлен, установка актуальной версии"));
        } else {
            diagnostics::log("components.missing", format!("{name}: установка актуальной версии"));
        }

        let http = match client.get_or_insert_with(http) {
            Ok(client) => client,
            Err(error) => {
                let error = Problem::from(error.clone());
                return match current {
                    Some(active) => Item { name, provenance, version: Some(active.version), previous: None, status: "warning",
                        message: Some(format!("Обновление не проверено, работает установленная версия. {error}")), code: None, network: false },
                    None => Item { name, provenance: None, version: None, previous: None, status: "missing",
                        message: Some(format!("Установить не удалось: {error}")), code: None, network: false },
                };
            }
        };
        // Newest official release first, also for a missing component.
        let result = self.refresh(kind, http, current.as_ref(), progress, gate);
        let (result, fallback) = match (result, current.is_none()) {
            (Err(error), true) => {
                // Nothing works and the newest version could not be found or downloaded: install the
                // tested version (hash compiled into the app; official page, then the reserve copy).
                diagnostics::log("components.fallback", format!("{name}: актуальная версия недоступна ({error}); установка проверенной"));
                (self.install_pinned(kind, http, progress, gate), Some(error))
            }
            (result, _) => (result, None),
        };
        match (result, current) {
            (Ok(Outcome::Current), Some(active)) => {
                diagnostics::log("components.current", format!("{name} {}", active.version));
                Item { name, provenance, version: Some(active.version), previous: None, status: "current", message: None, code: None, network: false }
            }
            (Ok(Outcome::Updated(new, provenance)), previous) => {
                let previous = previous.map(|active| active.version);
                diagnostics::log(
                    "components.updated",
                    format!("{name} {} -> {} (SHA-256: {provenance})", previous.as_deref().unwrap_or("нет"), new.version),
                );
                let message = match (&fallback, &problem) {
                    (Some(reason), _) => Some(format!(
                        "Установлена проверенная версия: актуальную получить не удалось. {reason}"
                    )),
                    (None, Some(error)) if previous.is_none() => Some(format!("Компонент восстановлен. Причина: {error}")),
                    _ => None,
                };
                Item {
                    name,
                    provenance: Some(provenance.to_owned()),
                    version: Some(new.version),
                    status: if fallback.is_some() { "fallback" } else { "updated" },
                    message,
                    previous,
                    code: fallback.as_ref().and_then(|error| error.code),
                    network: fallback.as_ref().is_some_and(|error| error.network),
                }
            }
            (Ok(Outcome::Current), None) => Item {
                name,
                provenance: None,
                version: None,
                previous: None,
                status: "missing",
                message: Some("Компонент недоступен.".into()),
                code: None,
                network: false,
            },
            (Err(error), Some(active)) => {
                diagnostics::log("components.update_error", format!("{name}: {error}"));
                Item {
                    name,
                    provenance,
                    version: Some(active.version),
                    previous: None,
                    status: "warning",
                    message: Some(format!("Обновление не проверено, работает установленная версия. {error}")),
                    code: error.code,
                    network: error.network,
                }
            }
            (Err(error), None) => {
                diagnostics::log("components.error", format!("{name}: {error}"));
                let reason = fallback.map(|first| format!(" Актуальная версия: {first}")).unwrap_or_default();
                let message = match problem {
                    Some(broken) => format!("{broken} Восстановить не удалось: {error}{reason}"),
                    None => format!("Установить не удалось: {error}{reason}"),
                };
                Item { name, provenance: None, version: None, previous: None, status: "missing", message: Some(message), code: error.code, network: error.network }
            }
        }
    }

    fn install_pinned(&self, kind: Kind, client: &net::Http, progress: &dyn Fn(Step), gate: &Gate) -> Result<Outcome, Problem> {
        let pinned = kind.pinned();
        let (asset_name, size, sha256) = self
            .test_pinned
            .clone()
            .unwrap_or_else(|| (pinned.asset.to_owned(), pinned.size, pinned.sha256.to_owned()));
        let asset = Asset {
            name: asset_name.clone(),
            size,
            digest: None,
            browser_download_url: format!("{}/{}/releases/download/{}/{}", self.downloads, kind.repo(), pinned.tag, asset_name),
        };
        let package = Package { tag: pinned.tag.to_owned(), asset, hash: sha256, provenance: "pinned" };
        diagnostics::info(
            "components.pinned",
            format!("{} {}: {} ({} байт)", kind.key(), package.tag, package.asset.name, package.asset.size),
        );
        self.install(kind, client, package, None, progress, gate)
    }

    fn refresh(&self, kind: Kind, client: &net::Http, current: Option<&Active>, progress: &dyn Fn(Step), gate: &Gate) -> Result<Outcome, Problem> {
        let package = fetch_package(client, &self.api, kind)?;
        diagnostics::log(
            "components.release",
            format!("{} {}: {} ({} байт)", kind.key(), package.tag, package.asset.name, package.asset.size),
        );
        if let Some(current) = current {
            if is_current(kind, current, &package) {
                return Ok(Outcome::Current);
            }
        }
        // Never go back: a release older than the installed copy or than the tested version is
        // refused (the working copy stays; with nothing installed the tested version is used).
        let floor = current.map_or(kind.pinned().tag, |current| current.tag.as_str());
        if older_release(kind, &package.tag, floor) || older_release(kind, &package.tag, kind.pinned().tag) {
            diagnostics::warn("components.older_release", format!("{} {} < {floor}", kind.key(), package.tag));
            return Err(format!(
                "Официальный источник предложил версию {} — она старше {}. Обновление пропущено.",
                package.tag,
                if current.is_some() { format!("установленной {floor}") } else { format!("проверенной {floor}") }
            )
            .into());
        }
        self.install(kind, client, package, current, progress, gate)
    }

    fn install(
        &self,
        kind: Kind,
        client: &net::Http,
        package: Package,
        current: Option<&Active>,
        progress: &dyn Fn(Step),
        gate: &Gate,
    ) -> Result<Outcome, Problem> {
        diagnostics::log("components.download", format!("{} {}", kind.key(), package.asset.name));
        let home = self.home(kind);
        fs::create_dir_all(&home).map_err(|error| format!("Не удалось создать папку компонентов. {error}"))?;
        let stage = Builder::new()
            .prefix("asset-")
            .tempdir_in(&home)
            .map_err(|error| format!("Не удалось создать папку обновления. {error}"))?;
        // The download itself waits in `pending/`, outside the temporary slot, so an interrupted
        // file (app closed, network lost) is continued on the next start instead of starting over.
        let pending = home.join("pending");
        fs::create_dir_all(&pending).map_err(|error| format!("Не удалось создать папку загрузки. {error}"))?;
        let partial = pending.join(format!("{}.part", package.asset.name));
        let sidecar = pending.join(format!("{}.part.json", package.asset.name));
        let download = stage.path().join("download.part");
        let name = kind.key();
        let size = package.asset.size;
        let mut sources = vec![package.asset.browser_download_url.clone()];
        let tested = self.test_pinned.as_ref().map_or(kind.pinned().sha256, |(_, _, hash)| hash.as_str());
        sources.extend(kind.mirrors_from(&self.reserve, &package.tag, &package.asset.name, &package.hash, tested));
        let sources = test_reserve_only(name, sources);
        if sources.is_empty() {
            return Err(format!("Для {name} нет резервной копии.").into());
        }
        progress(Step { received: Some(0), total: Some(size), ..Step::new(name, "download") });
        let report = |received| progress(Step { received: Some(received), total: Some(size), ..Step::new(name, "download") });
        let retrying = |error: &net::NetError, attempt: u32| {
            progress(Step {
                message: Some(format!("{} Попытка {attempt}.", error.user_message())),
                ..Step::new(name, "retry")
            });
        };
        {
            let _pass = gate.enter();
            net::fetch_resumable(client, &Download {
                component: name,
                sources: &sources,
                size,
                sha256: &package.hash,
                destination: &partial,
                progress: &report,
                retrying: &retrying,
            }, &sidecar)
            .map_err(|error| Problem::net(format!("Не удалось скачать {}. {}", package.asset.name, error.user_message()), error.kind))?;
        }
        fs::rename(&partial, &download).map_err(|error| error.to_string())?;
        // Leftovers of other files (an older version that was never finished) are not continued.
        if let Ok(entries) = fs::read_dir(&pending) {
            for entry in entries.flatten() {
                let _ = fs::remove_file(entry.path());
            }
        }
        progress(Step::new(name, "verify"));
        diagnostics::log("components.verified", format!("{} размер и SHA-256 совпали", kind.key()));

        let payload = stage.path().join("payload");
        fs::create_dir(&payload).map_err(|error| error.to_string())?;
        if kind == Kind::YtDlp {
            fs::rename(&download, payload.join(kind.exe())).map_err(|error| error.to_string())?;
        } else {
            let unpacked = stage.path().join("unpacked");
            progress(Step::new(name, "extract"));
            extract(&download, &unpacked)?;
            fs::remove_file(&download).map_err(|error| error.to_string())?;
            collect_payload(kind, &unpacked, &payload)?;
            fs::remove_dir_all(&unpacked).map_err(|error| error.to_string())?;
            if kind == Kind::Whisper {
                self.add_vc_runtime(&payload, current)?;
            }
        }

        progress(Step::new(name, "probe"));
        let version = kind
            .probe(&payload)
            .map_err(|error| format!("Новая версия не прошла проверку запуска. {error}"))?;
        let version = version.unwrap_or_else(|| package.tag.clone());
        if kind == Kind::YtDlp && version != package.tag {
            return Err(format!("Скачанный yt-dlp сообщил версию {version} вместо {}.", package.tag).into());
        }
        let same_variant = |current: &Active| {
            kind != Kind::Ffmpeg || ffmpeg_has_shared_libraries(&current.directory) == ffmpeg_has_shared_libraries(&payload)
        };
        if let Some(current) = current.filter(|current| current.version == version && same_variant(current)) {
            // Rolling builds (FFmpeg "latest") can be repacked without code changes. Keep the active copy.
            diagnostics::log("components.same_version", format!("{} {}", kind.key(), current.version));
            return Ok(Outcome::Current);
        }

        let slot = stage
            .path()
            .file_name()
            .and_then(OsStr::to_str)
            .ok_or("Некорректная папка обновления.")?
            .to_owned();
        let receipt = Receipt {
            slot,
            version,
            tag: package.tag,
            sha256: package.hash,
            previous_slot: current.and_then(|active| active.slot.clone()),
            provenance: Some(package.provenance.to_owned()),
        };
        let installed = stage.keep();
        if let Err(error) = self.activate(kind, &receipt) {
            let _ = fs::remove_dir_all(installed);
            return Err(error.into());
        }
        Ok(Outcome::Updated(Active {
            directory: self.home(kind).join(&receipt.slot).join("payload"),
            version: receipt.version,
            tag: receipt.tag,
            sha256: Some(receipt.sha256),
            slot: Some(receipt.slot),
        }, package.provenance))
    }

    fn activate(&self, kind: Kind, receipt: &Receipt) -> Result<(), String> {
        let home = self.home(kind);
        let mut pointer = NamedTempFile::new_in(&home).map_err(|error| error.to_string())?;
        serde_json::to_writer_pretty(&mut pointer, receipt).map_err(|error| error.to_string())?;
        pointer.flush().map_err(|error| error.to_string())?;
        pointer.as_file().sync_all().map_err(|error| error.to_string())?;
        pointer
            .persist(home.join(ACTIVE))
            .map_err(|error| format!("Не удалось переключиться на новую версию. {}", error.error))?;
        diagnostics::log("components.activated", format!("{} {} ({})", kind.key(), receipt.version, receipt.slot));
        Ok(())
    }

    /// Whisper's official ZIP does not contain the Visual C++ runtime. Reuse the tested copies.
    fn add_vc_runtime(&self, payload: &Path, current: Option<&Active>) -> Result<(), String> {
        let sources = [
            Some(self.bundled.join(RUNTIME_DIR)),
            Some(self.bundled.join(Kind::Whisper.key())),
            current.map(|active| active.directory.clone()),
        ];
        for dll in VC_RUNTIME {
            if payload.join(dll).is_file() {
                continue;
            }
            if let Some(from) = sources.iter().flatten().map(|dir| dir.join(dll)).find(|path| path.is_file()) {
                fs::copy(from, payload.join(dll)).map_err(|error| error.to_string())?;
            }
        }
        Ok(())
    }

    /// Moves a working yt-dlp left by 0.2.0 into the component store when it is newer than the bundled one.
    fn adopt_legacy_ytdlp(&self, bundled: Option<&Active>) -> Option<Active> {
        let legacy = self.legacy_ytdlp();
        if !legacy.is_file() {
            return None;
        }
        let result = (|| -> Result<Option<Active>, String> {
            let home = self.home(Kind::YtDlp);
            fs::create_dir_all(&home).map_err(|error| error.to_string())?;
            let stage = Builder::new().prefix("asset-").tempdir_in(&home).map_err(|error| error.to_string())?;
            let payload = stage.path().join("payload");
            fs::create_dir(&payload).map_err(|error| error.to_string())?;
            fs::copy(&legacy, payload.join("yt-dlp.exe")).map_err(|error| error.to_string())?;
            let version = Kind::YtDlp.probe(&payload)?.ok_or("нет версии")?;
            let newer = match (DateVersion::parse(&version), bundled.and_then(|active| DateVersion::parse(&active.version))) {
                (Some(legacy), Some(bundled)) => legacy > bundled,
                (Some(_), None) => true,
                _ => false,
            };
            if !newer {
                return Ok(None);
            }
            let sha256 = file_sha256(&payload.join("yt-dlp.exe")).map_err(|error| error.to_string())?;
            let slot = stage.path().file_name().and_then(OsStr::to_str).ok_or("slot")?.to_owned();
            let receipt = Receipt { slot, version: version.clone(), tag: version, sha256, previous_slot: None, provenance: None };
            let installed = stage.keep();
            if let Err(error) = self.activate(Kind::YtDlp, &receipt) {
                let _ = fs::remove_dir_all(installed);
                return Err(error);
            }
            Ok(self.local(Kind::YtDlp))
        })();
        match result {
            Ok(adopted) => {
                if let Some(active) = adopted.as_ref() {
                    diagnostics::log("components.legacy", format!("yt-dlp {} из версии 0.2.0 перенесён", active.version));
                }
                adopted
            }
            Err(error) => {
                diagnostics::log("components.legacy_error", format!("yt-dlp из версии 0.2.0 не используется: {error}"));
                None
            }
        }
    }

    /// Keeps the active and the previous copy. Files that are still open stay until the next check.
    fn prune(&self, kind: Kind) {
        let home = self.home(kind);
        let Ok(entries) = fs::read_dir(&home) else { return };
        let receipt = self.receipt(kind);
        let keep: Vec<&str> = receipt
            .iter()
            .flat_map(|receipt| [Some(receipt.slot.as_str()), receipt.previous_slot.as_deref()])
            .flatten()
            .collect();
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with("asset-") && !keep.contains(&name.as_str()) && entry.path().is_dir() {
                match fs::remove_dir_all(entry.path()) {
                    Ok(()) => diagnostics::log("components.prune", format!("{} {name} удалена", kind.key())),
                    Err(error) => diagnostics::log("components.prune", format!("{} {name} пока занята: {error}", kind.key())),
                }
            }
        }
    }
}

fn with_version(mut active: Active, version: Option<String>) -> Active {
    if let Some(version) = version {
        active.version = version;
    }
    active
}

/// Release order from the tag: yt-dlp `2026.12.12`, Deno `v2.9.9`, whisper.cpp `b5907`, FFmpeg-Builds
/// `autobuild-2026-12-15-12-47`. None when the tag has another form (then nothing is compared).
fn release_order(kind: Kind, tag: &str) -> Option<Vec<u64>> {
    let rest = match kind {
        Kind::YtDlp => tag,
        Kind::Deno => tag.strip_prefix('v')?,
        Kind::Whisper => tag.strip_prefix('b')?,
        Kind::Ffmpeg => tag.strip_prefix("autobuild-")?,
    };
    let separator = if kind == Kind::Ffmpeg { '-' } else { '.' };
    rest.split(separator).map(|part| part.parse::<u64>().ok()).collect()
}

/// True only when both tags are understood and `candidate` is the older release.
fn older_release(kind: Kind, candidate: &str, than: &str) -> bool {
    matches!((release_order(kind, candidate), release_order(kind, than)), (Some(a), Some(b)) if a < b)
}

fn is_current(kind: Kind, current: &Active, package: &Package) -> bool {
    if current.sha256.as_deref().is_some_and(|hash| hash.eq_ignore_ascii_case(&package.hash)) {
        return true;
    }
    match kind {
        Kind::YtDlp => match (DateVersion::parse(&package.tag), DateVersion::parse(&current.version)) {
            (Some(latest), Some(installed)) => latest <= installed,
            _ => false,
        },
        Kind::Deno => match (SemVer::parse(&package.tag), SemVer::parse(&current.version)) {
            (Some(latest), Some(installed)) => latest <= installed,
            _ => false,
        },
        Kind::Whisper => package.tag == current.tag,
        // A static copy of the same version is replaced by the smaller shared build.
        Kind::Ffmpeg => {
            ffmpeg_build(&package.asset.name).is_some_and(|build| current.version.starts_with(build))
                && (!ffmpeg_shared_lgpl(&package.asset.name) || ffmpeg_has_shared_libraries(&current.directory))
        }
    }
}

/// The shared FFmpeg build keeps its libraries next to ffmpeg.exe (`avcodec-63.dll`, …).
fn ffmpeg_has_shared_libraries(directory: &Path) -> bool {
    fs::read_dir(directory).is_ok_and(|entries| {
        entries.flatten().any(|entry| {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            name.starts_with("avcodec-") && name.ends_with(".dll")
        })
    })
}

fn safe_segment(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 150
        && value != "."
        && value != ".."
        && value.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn valid_hash(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn allowed_host(host: Option<&str>) -> bool {
    matches!(
        host,
        Some(
            "api.github.com"
                | "github.com"
                | "release-assets.githubusercontent.com"
                | "objects.githubusercontent.com"
                | "dl.deno.land"
                | RESERVE_HOST
        )
    )
}

/// Little Alexey's reserve copies of the tested component files (public read, plain HTTPS, no keys).
pub(crate) const RESERVE_HOST: &str = "storage.yandexcloud.net";
pub(crate) const RESERVE_BASE: &str = "https://storage.yandexcloud.net/little-alexey-components/components/v1";

/// `<base>/<component>/<tag>/<file>`, the layout of the bucket (see Yandex_Storage/README_UPLOAD.txt).
/// Scenario B of the TEST build: with LITTLE_ALEXEY_TEST_RESERVE_ONLY=1 in the environment of this
/// process the official sources are left out of the list and only Little Alexey's reserve copies are
/// used. Logged; never adds a source. Compiled out of normal builds.
pub(crate) fn test_reserve_only(component: &str, sources: Vec<String>) -> Vec<String> {
    #[cfg(feature = "test-build")]
    let enabled = std::env::var_os("LITTLE_ALEXEY_TEST_RESERVE_ONLY").is_some_and(|value| value == "1");
    #[cfg(not(feature = "test-build"))]
    let enabled = false;
    keep_reserve_only(enabled, component, sources)
}

fn keep_reserve_only(enabled: bool, component: &str, sources: Vec<String>) -> Vec<String> {
    if !enabled {
        return sources;
    }
    let kept: Vec<String> = sources
        .into_iter()
        .filter(|source| url::Url::parse(source).ok().is_some_and(|url| url.host_str() == Some(RESERVE_HOST)))
        .collect();
    diagnostics::warn("net.source", format!("тестовый режим: {component} только из резервной копии ({} источн.)", kept.len()));
    kept
}

pub(crate) fn reserve_url(key: &str, tag: &str, asset: &str) -> String {
    format!("{RESERVE_BASE}/{key}/{tag}/{asset}")
}

fn http() -> Result<net::Http, String> {
    net::client(|host| allowed_host(Some(host)))
}

fn get_json<T: for<'de> Deserialize<'de>>(client: &net::Http, url: &str) -> Result<T, Problem> {
    let failed = |error: net::NetError| {
        diagnostics::warn("net.metadata", format!("host={}; http={:?}; result={}; detail={}", net::host(url), error.status, error.kind.code(), error.detail));
        Problem::net(format!("Не удалось получить сведения о выпусках. {}", error.user_message()), error.kind)
    };
    let response = client
        .send(|client| client.get(url).header("Accept", "application/vnd.github+json").header("X-GitHub-Api-Version", "2022-11-28"))
        .map_err(|error| failed(net::classify(&error)))?;
    if !response.status().is_success() {
        return Err(failed(net::status_error(&response)));
    }
    response.json::<T>().map_err(|error| failed(net::classify(&error)))
}

fn fetch_package(client: &net::Http, api: &str, kind: Kind) -> Result<Package, Problem> {
    let repo = kind.repo();
    if kind == Kind::Whisper {
        return whisper_package(client, api);
    }
    let releases: Vec<Release> = match kind {
        // GitHub's "latest" FFmpeg-Builds release is the rolling one whose file names carry no build
        // (`ffmpeg-n9.1-latest-…`), so the installed build could only be compared after downloading
        // 80 MB. The newest dated autobuild names the exact build (`ffmpeg-n9.1-36-g6a99270c64-…`)
        // and is compared before any download.
        Kind::Ffmpeg => {
            let mut builds: Vec<Release> = get_json::<Vec<Release>>(client, &format!("{api}/{repo}/releases?per_page=10"))?
                .into_iter()
                .filter(|release| release.tag_name.starts_with("autobuild-"))
                .collect();
            // Newest first whatever order the list comes in.
            builds.sort_by_key(|release| std::cmp::Reverse(release_order(Kind::Ffmpeg, &release.tag_name)));
            builds
        }
        _ => vec![get_json(client, &format!("{api}/{repo}/releases/latest"))?],
    };
    if let Some(package) = select_package(client, kind, releases)? {
        return Ok(package);
    }
    if kind == Kind::Ffmpeg {
        // The rolling "latest" release has the same builds under stable names.
        let latest: Release = get_json(client, &format!("{api}/{repo}/releases/tags/latest"))?;
        if let Some(package) = select_package(client, kind, vec![latest])? {
            return Ok(package);
        }
    }
    Err(format!("В официальных выпусках {} нет подходящего архива Windows x64.", kind.key()).into())
}

/// whisper.cpp: the stable release (`releases/latest`, e.g. v1.9.6) usually carries only sources;
/// its Windows binaries are attached to a b* build that the developers name in the release notes
/// ("Nightly build: [b5907](https://github.com/ggml-org/whisper.cpp/releases/tag/b5907)"). The build
/// may be marked pre-release and may sit on another commit than the stable tag, so neither the
/// pre-release mark nor the commit decides. Order: a Windows binary in the stable release itself,
/// then the build named in its notes. Never the first unmarked b* in the list (that picked the old
/// b4938 in 0.9.0).
fn whisper_package(client: &net::Http, api: &str) -> Result<Package, Problem> {
    let repo = Kind::Whisper.repo();
    let stable: Release = get_json(client, &format!("{api}/{repo}/releases/latest"))?;
    if stable.prerelease || stable.draft {
        return Err("GitHub не указал стабильный выпуск whisper.cpp.".into());
    }
    let stable_tag = stable.tag_name.clone();
    let named = stable.body.as_deref().and_then(whisper_build_named_in);
    if pick_asset(Kind::Whisper, &stable).is_some() {
        if let Some(package) = select_from(client, Kind::Whisper, vec![stable], false)? {
            return Ok(package);
        }
    }
    let build = named.ok_or_else(|| format!("В описании стабильного выпуска whisper.cpp {stable_tag} не указана сборка Windows."))?;
    let release: Release = get_json(client, &format!("{api}/{repo}/releases/tags/{build}"))?;
    if release.tag_name != build || release.draft {
        return Err(format!("Сборка whisper.cpp {build}, указанная в выпуске {stable_tag}, не найдена.").into());
    }
    diagnostics::log("components.whisper_stable", format!("{stable_tag} → {build}"));
    select_from(client, Kind::Whisper, vec![release], true)?
        .ok_or_else(|| format!("В сборке whisper.cpp {build} нет архива whisper-bin-x64.zip.").into())
}

/// The b* build named in whisper.cpp release notes: a link to `releases/tag/b<number>` of the
/// official repository (the highest number if there are several). Without such a link, a build
/// written as plain text (`b5907`) is accepted only if the notes name exactly one.
fn whisper_build_named_in(body: &str) -> Option<String> {
    let marker = format!("github.com/{}/releases/tag/b", Kind::Whisper.repo());
    let linked = body
        .match_indices(&marker)
        .filter_map(|(at, _)| {
            let digits: String = body[at + marker.len()..].chars().take_while(char::is_ascii_digit).collect();
            digits.parse::<u64>().ok()
        })
        .max();
    if let Some(number) = linked {
        return Some(format!("b{number}"));
    }
    let mut plain: Vec<u64> = body
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter_map(|word| word.strip_prefix('b').filter(|digits| digits.len() >= 4 && digits.bytes().all(|b| b.is_ascii_digit())))
        .filter_map(|digits| digits.parse().ok())
        .collect();
    plain.sort_unstable();
    plain.dedup();
    (plain.len() == 1).then(|| format!("b{}", plain[0]))
}

fn pick_asset(kind: Kind, release: &Release) -> Option<Asset> {
    release
        .assets
        .iter()
        .filter(|asset| kind.asset_matches(&asset.name))
        .max_by_key(|asset| if kind == Kind::Ffmpeg { ffmpeg_branch(&asset.name) } else { Vec::new() })
        .cloned()
}

fn select_package(client: &net::Http, kind: Kind, releases: Vec<Release>) -> Result<Option<Package>, Problem> {
    select_from(client, kind, releases, false)
}

/// `build_of_stable`: the release is the binary build of a stable release (whisper.cpp), so its
/// pre-release mark is not a reason to skip it.
fn select_from(client: &net::Http, kind: Kind, releases: Vec<Release>, build_of_stable: bool) -> Result<Option<Package>, Problem> {
    for release in releases.into_iter().filter(|release| !release.draft && (build_of_stable || !release.prerelease)) {
        let Some(asset) = pick_asset(kind, &release) else { continue };
        let github = asset.digest.as_deref().and_then(|value| value.strip_prefix("sha256:")).map(str::to_ascii_lowercase);
        let developer = match kind.checksum_source() {
            Checksums::List(list) => published_checksum(client, kind, &release, list, &asset.name)?,
            Checksums::PerAsset(suffix) => published_checksum(client, kind, &release, &format!("{}{suffix}", asset.name), &asset.name)?,
            Checksums::None => None,
        };
        let (hash, provenance) = choose_hash(developer, github).map_err(Problem::from)?;
        return make_package(kind, release.tag_name, asset, hash, provenance).map(Some).map_err(Problem::from);
    }
    Ok(None)
}

/// The developer's checksum is the trust anchor when there is one; GitHub's digest must agree with
/// it. Without a developer checksum GitHub's digest is used and recorded as such.
fn choose_hash(developer: Option<String>, github: Option<String>) -> Result<(Option<String>, &'static str), String> {
    match (developer, github) {
        (Some(developer), Some(github)) if !developer.eq_ignore_ascii_case(&github) => {
            Err("Контрольная сумма разработчика не совпадает с контрольной суммой GitHub.".into())
        }
        (Some(developer), _) => Ok((Some(developer), "developer")),
        (None, Some(github)) => Ok((Some(github), "github")),
        (None, None) => Ok((None, "none")),
    }
}

fn published_checksum(client: &net::Http, kind: Kind, release: &Release, list: &str, name: &str) -> Result<Option<String>, Problem> {
    let Some(asset) = release.assets.iter().find(|asset| asset.name == list) else { return Ok(None) };
    if asset.browser_download_url != download_url(kind, &release.tag_name, list) || asset.size > MAX_CHECKSUM_LIST {
        return Err(Problem::from("Метаданные списка контрольных сумм не прошли проверку."));
    }
    let mut text = String::new();
    client
        .send(|client| client.get(&asset.browser_download_url))
        .and_then(Response::error_for_status)
        .map_err(|error| {
            let error = net::classify(&error);
            Problem::net(format!("Не удалось получить список SHA-256. {}", error.user_message()), error.kind)
        })?
        .take(MAX_CHECKSUM_LIST)
        .read_to_string(&mut text)
        .map_err(|error| error.to_string())?;
    Ok(checksum_for(&text, name))
}

fn checksum_for(list: &str, name: &str) -> Option<String> {
    let listed = list.lines().find_map(|line| {
        let (hash, file) = line.trim().split_once(char::is_whitespace)?;
        (file.trim().trim_start_matches('*') == name && valid_hash(hash)).then(|| hash.to_ascii_lowercase())
    });
    listed.or_else(|| {
        // A per-asset file of PowerShell's Get-FileHash ("Hash : <HEX>"): exactly one hash in it.
        let hashes: Vec<&str> = list
            .split(|c: char| !c.is_ascii_hexdigit())
            .filter(|token| valid_hash(token))
            .collect();
        (list.contains("SHA256") && hashes.len() == 1).then(|| hashes[0].to_ascii_lowercase())
    })
}

fn download_url(kind: Kind, tag: &str, name: &str) -> String {
    format!("https://github.com/{}/releases/download/{tag}/{name}", kind.repo())
}

fn make_package(kind: Kind, tag: String, asset: Asset, hash: Option<String>, provenance: &'static str) -> Result<Package, String> {
    if !safe_segment(&tag)
        || !safe_segment(&asset.name)
        || !(1..=MAX_DOWNLOAD).contains(&asset.size)
        || asset.browser_download_url != download_url(kind, &tag, &asset.name)
    {
        return Err("Метаданные официального архива не прошли проверку.".into());
    }
    if kind == Kind::YtDlp && DateVersion::parse(&tag).is_none() {
        return Err("GitHub вернул неизвестный формат версии yt-dlp.".into());
    }
    let hash = hash
        .filter(|value| valid_hash(value))
        .ok_or("В официальном выпуске отсутствует SHA-256.")?
        .to_ascii_lowercase();
    Ok(Package { tag, asset, hash, provenance })
}

fn file_sha256(path: &Path) -> io::Result<String> {
    let mut sha = Sha256::new();
    io::copy(&mut File::open(path)?, &mut sha)?;
    Ok(format!("{:x}", sha.finalize()))
}

#[cfg(test)]
/// Saves at most `size + 1` bytes and accepts the file only if both size and SHA-256 match.
fn receive_verified(input: impl Read, path: &Path, size: u64, hash: &str) -> io::Result<()> {
    struct Hashing<W> {
        inner: W,
        sha: Sha256,
    }
    impl<W: Write> Write for Hashing<W> {
        fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
            let written = self.inner.write(buffer)?;
            self.sha.update(&buffer[..written]);
            Ok(written)
        }
        fn flush(&mut self) -> io::Result<()> {
            self.inner.flush()
        }
    }
    let mut output = Hashing { inner: io::BufWriter::new(File::create(path)?), sha: Sha256::new() };
    let written = io::copy(&mut input.take(size + 1), &mut output)?;
    output.flush()?;
    let Hashing { inner, sha } = output;
    inner.into_inner().map_err(|error| error.into_error())?.sync_all()?;
    if written != size {
        let _ = fs::remove_file(path);
        return Err(io::Error::other(format!("Размер {written} байт не совпадает с опубликованным ({size}).")));
    }
    if !format!("{:x}", sha.finalize()).eq_ignore_ascii_case(hash) {
        let _ = fs::remove_file(path);
        return Err(io::Error::other("SHA-256 не совпадает с опубликованным."));
    }
    Ok(())
}

fn find_file(directory: &Path, name: &str) -> Option<PathBuf> {
    let mut directories = Vec::new();
    for entry in fs::read_dir(directory).ok()?.flatten() {
        let kind = entry.file_type().ok()?;
        if kind.is_file() && entry.file_name().to_string_lossy().eq_ignore_ascii_case(name) {
            return Some(entry.path());
        }
        if kind.is_dir() {
            directories.push(entry.path());
        }
    }
    directories.sort();
    directories.into_iter().find_map(|child| find_file(&child, name))
}

fn collect_payload(kind: Kind, unpacked: &Path, payload: &Path) -> Result<(), String> {
    let executable = find_file(unpacked, kind.exe()).ok_or_else(|| format!("В архиве отсутствует {}.", kind.exe()))?;
    let source = executable.parent().ok_or("Некорректная структура архива.")?;
    let mut sources = vec![source.to_path_buf()];
    // FFmpeg keeps LICENSE.txt one level above bin/.
    if let Some(parent) = source.parent().filter(|parent| parent.starts_with(unpacked)) {
        sources.push(parent.to_path_buf());
    }
    for (index, directory) in sources.iter().enumerate() {
        for entry in fs::read_dir(directory).map_err(|error| error.to_string())?.flatten() {
            if !entry.file_type().is_ok_and(|file| file.is_file()) {
                continue;
            }
            let name = entry.file_name();
            let text = name.to_string_lossy().to_ascii_lowercase();
            let wanted = if index == 0 {
                kind.required().iter().any(|value| text == value.to_ascii_lowercase())
                    || (matches!(kind, Kind::Whisper | Kind::Ffmpeg) && text.ends_with(".dll"))
                    || text.starts_with("license")
            } else {
                text.starts_with("license") || text.starts_with("copying")
            };
            if wanted && !payload.join(&name).exists() {
                fs::copy(entry.path(), payload.join(&name)).map_err(|error| error.to_string())?;
            }
        }
    }
    Ok(())
}

fn extract(archive: &Path, destination: &Path) -> Result<(), String> {
    let error = |details: String| format!("Не удалось распаковать архив. {details}");
    let mut zip = zip::ZipArchive::new(File::open(archive).map_err(|e| error(e.to_string()))?)
        .map_err(|e| error(e.to_string()))?;
    if zip.len() > 10_000 {
        return Err(error("Слишком много файлов.".into()));
    }
    let mut total = 0_u64;
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index).map_err(|e| error(e.to_string()))?;
        let relative = entry.enclosed_name().ok_or_else(|| error("Недопустимый путь в архиве.".into()))?;
        let target = destination.join(relative);
        if entry.is_dir() {
            fs::create_dir_all(&target).map_err(|e| error(e.to_string()))?;
            continue;
        }
        let size = entry.size();
        total += size;
        if total > 4 * MAX_DOWNLOAD {
            return Err(error("Распакованные файлы слишком большие.".into()));
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| error(e.to_string()))?;
        }
        let mut output = File::create(&target).map_err(|e| error(e.to_string()))?;
        let copied = io::copy(&mut (&mut entry).take(size + 1), &mut output).map_err(|e| error(e.to_string()))?;
        if copied != size {
            return Err(error("Размер файла в архиве не совпадает.".into()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asset(name: &str, tag: &str, repo: &str) -> Asset {
        Asset {
            name: name.to_owned(),
            size: 12,
            digest: Some(format!("sha256:{}", "a".repeat(64))),
            browser_download_url: format!("https://github.com/{repo}/releases/download/{tag}/{name}"),
        }
    }

    #[test]
    fn the_developer_checksum_is_the_anchor_and_github_must_agree() {
        let a = "a".repeat(64);
        let b = "b".repeat(64);
        assert_eq!(choose_hash(Some(a.clone()), Some(a.clone())).unwrap(), (Some(a.clone()), "developer"));
        assert_eq!(choose_hash(Some(a.clone()), None).unwrap(), (Some(a.clone()), "developer"));
        assert_eq!(choose_hash(None, Some(b.clone())).unwrap(), (Some(b.clone()), "github"));
        assert!(choose_hash(Some(a), Some(b)).is_err(), "a mismatch stops the update");
        assert_eq!(choose_hash(None, None).unwrap().0, None);
    }

    #[test]
    fn deno_checksum_file_of_get_filehash_is_read() {
        // The real deno-x86_64-pc-windows-msvc.zip.sha256sum of v2.9.9.
        let text = "\r\nAlgorithm : SHA256\r\nHash      : EFDEB5D780FABA02B4AF2DDDAAAE6B360C188F97F0E43774DF56E0240B7AEADE\r\nPath      : C:\\a\\deno\\deno\\target\\release\\deno-x86_64-pc-windows-msvc.zip\r\n";
        assert_eq!(checksum_for(text, "deno-x86_64-pc-windows-msvc.zip").as_deref(), Some(Kind::Deno.pinned().sha256));
        assert_eq!(checksum_for("Hash: 1234", "x"), None);
    }

    #[test]
    fn the_reserve_copy_is_offered_only_for_the_tested_file() {
        let pinned = Kind::YtDlp.pinned();
        let reserve = |tag: &str, hash: &str| Kind::YtDlp.mirrors_from("https://reserve", tag, "yt-dlp.exe", hash, pinned.sha256);
        assert_eq!(reserve(pinned.tag, pinned.sha256).len(), 1);
        assert!(reserve("2027.01.01", pinned.sha256).is_empty(), "a newer version never comes from the reserve");
        assert!(reserve(pinned.tag, &"c".repeat(64)).is_empty(), "nor a different file under the same name");
        assert!(Kind::Ffmpeg.mirrors_from("https://reserve", Kind::Ffmpeg.pinned().tag, Kind::Ffmpeg.pinned().asset, Kind::Ffmpeg.pinned().sha256, Kind::Ffmpeg.pinned().sha256).is_empty(), "FFmpeg has no reserve");
    }

    /// A tiny API server: path → JSON body; unknown paths answer 404.
    fn api_server(routes: Vec<(&'static str, serde_json::Value)>) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        use std::{io::{BufRead, BufReader}, net::TcpListener, sync::{Arc, Mutex}};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let log = Arc::clone(&seen);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut first = String::new();
                let _ = reader.read_line(&mut first);
                let mut line = String::new();
                while reader.read_line(&mut line).is_ok_and(|n| n > 2) { line.clear(); }
                let path = first.split_whitespace().nth(1).unwrap_or("").to_owned();
                log.lock().unwrap().push(path.clone());
                let mut stream = stream;
                match routes.iter().find(|(route, _)| path.ends_with(route)) {
                    Some((_, body)) => {
                        let body = body.to_string();
                        let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                    }
                    None => { let _ = write!(stream, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"); }
                }
            }
        });
        (address, seen)
    }

    #[test]
    fn whisper_takes_the_build_named_in_the_stable_release_notes() {
        // Real metadata of 17.12.2026 (commits from `git ls-remote --tags`): v1.9.6 (Latest, sources
        // only, commit 96ec4d98…) names its Windows build b5907 (pre-release, commit 5eaee0cc… —
        // another commit) in its notes; b4938
        // (v1.9.3) is an older build without the pre-release mark — what 0.9.0 wrongly installed.
        let repo = Kind::Whisper.repo();
        let build = |tag: &str, prerelease: bool, commit: &str| serde_json::json!({"tag_name": tag, "target_commitish": commit,
            "draft": false, "prerelease": prerelease, "assets": [{
            "name": "whisper-bin-x64.zip", "size": 9_168_428_u64, "digest": format!("sha256:{}", "e".repeat(64)),
            "browser_download_url": format!("https://github.com/{repo}/releases/download/{tag}/whisper-bin-x64.zip")}]});
        let stable = serde_json::json!({"tag_name": "v1.9.6", "target_commitish": "96ec4d9823e9d0211944172da35f9f29134af990", "draft": false, "prerelease": false,
            "body": "## Overview\n...\n**Nightly build:** [b5907](https://github.com/ggml-org/whisper.cpp/releases/tag/b5907)\n",
            "assets": [{"name": "whisper-v1.9.6-src.tar.gz", "size": 100_u64, "digest": null,
                        "browser_download_url": format!("https://github.com/{repo}/releases/download/v1.9.6/whisper-v1.9.6-src.tar.gz")}]});
        let (address, seen) = api_server(vec![
            ("/releases/latest", stable),
            ("/releases/tags/b5907", build("b5907", true, "5eaee0cc9024eb9e9a99469199920c8b7f5cb9ec")),
            ("/releases/tags/b4938", build("b4938", false, "371b5a7561823ab2bb32142d2751e35e7534727b")),
            ("/releases?per_page=100", serde_json::json!([build("b5910", true, "aaaaaaa"), build("b5907", true, "5eaee0cc9024eb9e9a99469199920c8b7f5cb9ec"), build("b4938", false, "371b5a7561823ab2bb32142d2751e35e7534727b")])),
        ]);
        let client = http().unwrap();
        let package = fetch_package(&client, &address, Kind::Whisper).unwrap();
        assert_eq!(package.tag, "b5907", "the build named by v1.9.6, despite another commit and the pre-release mark");
        assert_eq!(package.provenance, "github");
        let paths = seen.lock().unwrap().clone();
        assert!(!paths.iter().any(|path| path.contains("b4938") || path.contains("/releases?per_page")), "{paths:?}");

        // With b4938 installed, the check offers b5907 (an update, not "current", not refused).
        let data = tempfile::tempdir().unwrap();
        let mut components = Components::new(data.path().join("bundle"), data.path().to_owned());
        components.api = address.clone();
        let installed = Active { directory: data.path().join("w"), version: "b4938".into(), tag: "b4938".into(), sha256: Some("d".repeat(64)), slot: Some("asset-x".into()) };
        assert!(!is_current(Kind::Whisper, &installed, &package));
        assert!(!older_release(Kind::Whisper, &package.tag, &installed.tag) && !older_release(Kind::Whisper, &package.tag, Kind::Whisper.pinned().tag));
        // And with b5907 installed nothing is downloaded.
        let current = Active { tag: "b5907".into(), version: "b5907".into(), sha256: Some("e".repeat(64)), ..installed };
        assert!(matches!(components.refresh(Kind::Whisper, &client, Some(&current), &|_| {}, &Gate::single()), Ok(Outcome::Current)));

        // A future stable release with its own Windows binary is taken directly.
        let (address, _) = api_server(vec![("/releases/latest", serde_json::json!({"tag_name": "v1.9.7", "draft": false, "prerelease": false, "body": "", "assets": [{
            "name": "whisper-bin-x64.zip", "size": 9_200_000_u64, "digest": format!("sha256:{}", "f".repeat(64)),
            "browser_download_url": format!("https://github.com/{repo}/releases/download/v1.9.7/whisper-bin-x64.zip")}]}))]);
        assert_eq!(fetch_package(&client, &address, Kind::Whisper).unwrap().tag, "v1.9.7");

        // Notes that name no build: an error (the working copy stays), never a guess.
        let (address, _) = api_server(vec![("/releases/latest", serde_json::json!({"tag_name": "v1.9.6", "draft": false, "prerelease": false, "body": "Overview", "assets": []}))]);
        assert!(fetch_package(&client, &address, Kind::Whisper).is_err());
        assert_eq!(whisper_build_named_in("x https://github.com/ggml-org/whisper.cpp/releases/tag/b5454 y b9999"), Some("b5454".into()));
        assert_eq!(whisper_build_named_in("https://github.com/other/repo/releases/tag/b9999 b9999 b1234"), None, "two plain builds: no guess");
        assert_eq!(whisper_build_named_in("Windows binaries: b5907 (nightly)"), Some("b5907".into()));
        assert_eq!(whisper_build_named_in("Overview, ggml-base.bin, sha256"), None);
    }

    #[test]
    fn an_older_release_never_replaces_a_newer_copy() {
        assert!(older_release(Kind::Whisper, "b4938", "b5907"));
        assert!(!older_release(Kind::Whisper, "b5907", "b4938"));
        assert!(older_release(Kind::YtDlp, "2026.11.30", "2026.12.12"));
        assert!(!older_release(Kind::YtDlp, "2026.12.12.1", "2026.12.12"));
        assert!(older_release(Kind::Deno, "v2.9.8", "v2.9.9"));
        assert!(!older_release(Kind::Deno, "v2.10.0", "v2.9.9"));
        assert!(older_release(Kind::Ffmpeg, "autobuild-2026-12-14-12-45", "autobuild-2026-12-15-12-47"));
        assert!(!older_release(Kind::Whisper, "v1.9.6", "b5907"), "tags of another form are not compared");

        // refresh() refuses the older one and leaves the installed copy active.
        let repo = Kind::Whisper.repo();
        let (address, _) = api_server(vec![
            ("/releases/latest", serde_json::json!({"tag_name": "v1.9.3", "draft": false, "prerelease": false, "assets": [],
                "body": "**Nightly build:** [b4938](https://github.com/ggml-org/whisper.cpp/releases/tag/b4938)"})),
            ("/releases/tags/b4938", serde_json::json!({"tag_name": "b4938", "draft": false, "prerelease": false, "assets": [{
                "name": "whisper-bin-x64.zip", "size": 9_000_000_u64, "digest": format!("sha256:{}", "d".repeat(64)),
                "browser_download_url": format!("https://github.com/{repo}/releases/download/b4938/whisper-bin-x64.zip")}]})),
        ]);
        let data = tempfile::tempdir().unwrap();
        let mut components = Components::new(data.path().join("bundle"), data.path().to_owned());
        components.api = address;
        let active = Active { directory: data.path().join("w"), version: "b5907".into(), tag: "b5907".into(), sha256: Some("e".repeat(64)), slot: Some("asset-x".into()) };
        let error = match components.refresh(Kind::Whisper, &http().unwrap(), Some(&active), &|_| {}, &Gate::single()) {
            Err(problem) => problem.text,
            Ok(_) => panic!("an older release must not be installed"),
        };
        assert!(error.contains("b4938") && error.contains("старше"), "{error}");
        assert!(!data.path().join("components").join("whisper").exists(), "nothing was downloaded");
    }

    #[test]
    fn ffmpeg_autobuilds_are_taken_newest_first_whatever_the_list_order() {
        let mut tags = vec!["autobuild-2026-12-14-12-45", "autobuild-2026-12-16-12-48", "autobuild-2026-12-15-12-47"];
        tags.sort_by_key(|tag| std::cmp::Reverse(release_order(Kind::Ffmpeg, tag)));
        assert_eq!(tags[0], "autobuild-2026-12-16-12-48");
    }

    #[test]
    fn prereleases_are_skipped() {
        let client = http().unwrap();
        let release = |tag: &str, prerelease: bool| Release {
            tag_name: tag.into(),
            body: None,
            draft: false,
            prerelease,
            assets: vec![asset("whisper-bin-x64.zip", tag, Kind::Whisper.repo())],
        };
        let package = select_package(&client, Kind::Whisper, vec![release("b9999", true), release("b9000", false)]).unwrap().unwrap();
        assert_eq!(package.tag, "b9000");
        assert_eq!(package.provenance, "github", "whisper.cpp publishes no checksum file of its own");
    }

    #[test]
    fn ffmpeg_selects_newest_shared_lgpl_asset_from_real_release_names() {
        // Asset names from FFmpeg-Builds checksums.sha256, releases "latest" and autobuild-2026-12-14-12-45.
        for (tag, names, expected) in [
            ("latest", vec![
                "ffmpeg-master-latest-win64-lgpl.zip", "ffmpeg-master-latest-win64-lgpl-shared.zip",
                "ffmpeg-n8.1-latest-win64-gpl-8.1.zip", "ffmpeg-n8.1-latest-win64-lgpl-8.1.zip",
                "ffmpeg-n8.1-latest-win64-lgpl-shared-8.1.zip", "ffmpeg-n9.1-latest-win64-gpl-9.1.zip",
                "ffmpeg-n9.1-latest-win64-lgpl-9.1.zip", "ffmpeg-n9.1-latest-win64-lgpl-shared-9.1.zip",
                "ffmpeg-n9.1-latest-linux64-lgpl-9.1.tar.xz", "checksums.sha256",
            ], "ffmpeg-n9.1-latest-win64-lgpl-shared-9.1.zip"),
            ("autobuild-2026-12-14-12-45", vec![
                "ffmpeg-N-129980-g60a52807d7-win64-lgpl.zip", "ffmpeg-N-129980-g60a52807d7-win64-lgpl-shared.zip",
                "ffmpeg-n8.1.4-24-ge1b5b997de-win64-lgpl-8.1.zip", "ffmpeg-n9.1-34-g0cad0744d7-win64-lgpl-9.1.zip",
                "ffmpeg-n9.1-34-g0cad0744d7-win64-lgpl-shared-9.1.zip", "ffmpeg-n9.1-34-g0cad0744d7-win64-gpl-9.1.zip",
                "ffmpeg-n9.1-34-g0cad0744d7-winarm64-lgpl-shared-9.1.zip", "ffmpeg-n9.1-34-g0cad0744d7-win64-gpl-shared-9.1.zip",
                "ffmpeg-n8.1.4-24-ge1b5b997de-win64-lgpl-shared-8.1.zip",
            ], "ffmpeg-n9.1-34-g0cad0744d7-win64-lgpl-shared-9.1.zip"),
        ] {
            let release = Release {
                tag_name: tag.into(), body: None,
                draft: false, prerelease: false,
                assets: names.iter().map(|name| asset(name, tag, Kind::Ffmpeg.repo())).collect(),
            };
            assert_eq!(pick_asset(Kind::Ffmpeg, &release).unwrap().name, expected);
        }
        assert_eq!(ffmpeg_build("ffmpeg-n9.1-34-g0cad0744d7-win64-lgpl-9.1.zip"), Some("n9.1-34-g0cad0744d7"));
        assert_eq!(ffmpeg_build("ffmpeg-n9.1-latest-win64-lgpl-9.1.zip"), None);
    }

    #[cfg(unix)]
    #[test]
    fn an_unchanged_ffmpeg_build_is_recognised_before_any_download() {
        // Writes components.* lines to the shared journal that other tests read.
        let _serial = diagnostics::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        use std::{io::{BufRead, BufReader}, net::TcpListener, sync::{Arc, Mutex}};
        // The release list as GitHub returns it: the rolling "latest" release first, then the dated
        // autobuilds, newest first. The newest one has the same build as the installed copy.
        let shared = |tag: &str, build: &str| asset(&format!("ffmpeg-{build}-win64-lgpl-shared-9.1.zip"), tag, Kind::Ffmpeg.repo());
        let release = |tag: &str, build: &str| serde_json::json!({"tag_name": tag, "draft": false, "assets": [{
            "name": shared(tag, build).name, "size": 82_625_906_u64, "digest": format!("sha256:{}", "b".repeat(64)),
            "browser_download_url": shared(tag, build).browser_download_url}]});
        let serve = |list: serde_json::Value| {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = format!("http://{}", listener.local_addr().unwrap());
            let seen = Arc::new(Mutex::new(Vec::<String>::new()));
            let log = Arc::clone(&seen);
            std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut first = String::new();
                    let _ = reader.read_line(&mut first);
                    let mut line = String::new();
                    while reader.read_line(&mut line).is_ok_and(|n| n > 2) { line.clear(); }
                    log.lock().unwrap().push(first.clone());
                    let body = list.to_string();
                    let mut stream = stream;
                    let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                }
            });
            (address, seen)
        };
        let data = tempfile::tempdir().unwrap();
        let installed = data.path().join("payload");
        fs::create_dir_all(&installed).unwrap();
        fs::write(installed.join("avcodec-62.dll"), b"").unwrap();
        let active = Active {
            directory: installed,
            version: "n9.1-36-g6a99270c64-20261215".into(),
            tag: "autobuild-2026-12-15-12-47".into(),
            sha256: Some("a".repeat(64)),
            slot: Some("asset-x".into()),
        };
        let client = http().unwrap();
        let list = serde_json::json!([
            {"tag_name": "latest", "draft": false, "assets": [{"name": "ffmpeg-n9.1-latest-win64-lgpl-shared-9.1.zip", "size": 82_000_000_u64,
              "digest": format!("sha256:{}", "c".repeat(64)),
              "browser_download_url": "https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases/download/latest/ffmpeg-n9.1-latest-win64-lgpl-shared-9.1.zip"}]},
            release("autobuild-2026-12-16-12-48", "n9.1-36-g6a99270c64"),
            release("autobuild-2026-12-15-12-47", "n9.1-36-g6a99270c64")
        ]);
        let (address, seen) = serve(list);
        let mut components = Components::new(data.path().join("bundle"), data.path().to_owned());
        components.api = address;
        let outcome = components.refresh(Kind::Ffmpeg, &client, Some(&active), &|_| {}, &Gate::single()).unwrap();
        assert!(matches!(outcome, Outcome::Current), "same build, rebuilt the next day: nothing to download");
        let requests = seen.lock().unwrap().clone();
        assert_eq!(requests.len(), 1, "one release list request, no archive: {requests:?}");
        assert!(requests[0].contains("/releases?per_page=10"), "{requests:?}");

        // A newer build on the same branch is an update (the archive itself is then downloaded).
        let package = fetch_package(&client, &components.api, Kind::Ffmpeg).unwrap();
        assert_eq!(package.tag, "autobuild-2026-12-16-12-48");
        let (address, _) = serve(serde_json::json!([release("autobuild-2026-12-20-12-50", "n9.1-41-g0123456789")]));
        components.api = address;
        let package = fetch_package(&client, &components.api, Kind::Ffmpeg).unwrap();
        assert!(!is_current(Kind::Ffmpeg, &active, &package), "a new build is offered");
    }

    #[test]
    fn other_components_select_their_official_windows_files() {
        let release = Release {
            tag_name: "b5907".into(),
            body: None,
            draft: false, prerelease: false,
            assets: ["whisper-bin-Win32.zip", "whisper-blas-bin-x64.zip", "whisper-cublas-12.4.0-bin-x64.zip", "whisper-bin-x64.zip"]
                .iter()
                .map(|name| asset(name, "b5907", Kind::Whisper.repo()))
                .collect(),
        };
        assert_eq!(pick_asset(Kind::Whisper, &release).unwrap().name, "whisper-bin-x64.zip");
        let source_only = Release { tag_name: "v1.9.6".into(), body: None, draft: false, prerelease: false, assets: Vec::new() };
        assert!(pick_asset(Kind::Whisper, &source_only).is_none());
        assert!(Kind::Deno.asset_matches("deno-x86_64-pc-windows-msvc.zip"));
        assert!(!Kind::Deno.asset_matches("denort-x86_64-pc-windows-msvc.zip"));
        assert!(Kind::YtDlp.asset_matches("yt-dlp.exe"));
        assert!(!Kind::YtDlp.asset_matches("yt-dlp_x86.exe"));
    }

    #[test]
    fn rejects_wrong_archive_host_digest_or_tag() {
        let good = || asset("deno-x86_64-pc-windows-msvc.zip", "v2.0.0", "denoland/deno");
        let hash = || Some("a".repeat(64));
        assert!(make_package(Kind::Deno, "v2.0.0".into(), good(), hash(), "developer").is_ok());
        let mut bad = good();
        bad.browser_download_url = "https://example.test/deno.zip".into();
        assert!(make_package(Kind::Deno, "v2.0.0".into(), bad, hash(), "developer").is_err());
        assert!(make_package(Kind::Deno, "v2.0.0".into(), good(), None, "developer").is_err());
        assert!(make_package(Kind::Deno, "../v2".into(), good(), hash(), "developer").is_err());
        let yt = asset("yt-dlp.exe", "nightly", "yt-dlp/yt-dlp");
        assert!(make_package(Kind::YtDlp, "nightly".into(), yt, hash(), "developer").is_err());
    }

    #[test]
    fn checksum_lists_are_parsed_by_exact_name() {
        let list = "c3a3e9847329b8ad0a31a1fb0835aae26e3f6f79eb9581148769a637fb104af0  ffmpeg-n9.1-latest-win64-lgpl-shared-9.1.zip\n\
                    68d1bbc966903e294c7b69d3a901718b80f380dcb9c727cbcf9ba641a416b30a  ffmpeg-n9.1-latest-win64-lgpl-9.1.zip\n\
                    4ecf269cf8d492df9a1e5c8b52658a2b531bb18cb7739045229707fa3d8c76b6 *yt-dlp.exe\n";
        assert_eq!(
            checksum_for(list, "ffmpeg-n9.1-latest-win64-lgpl-9.1.zip").as_deref(),
            Some("68d1bbc966903e294c7b69d3a901718b80f380dcb9c727cbcf9ba641a416b30a")
        );
        assert!(checksum_for(list, "yt-dlp.exe").is_some());
        assert!(checksum_for(list, "ffmpeg.zip").is_none());
    }

    #[test]
    fn versions_decide_whether_an_update_is_needed() {
        // Writes components.* lines to the shared journal that other tests read.
        let _serial = diagnostics::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let active = |version: &str, tag: &str| Active {
            directory: PathBuf::new(),
            version: version.into(),
            tag: tag.into(),
            sha256: None,
            slot: None,
        };
        let package = |kind: Kind, tag: &str, name: &str| Package {
            tag: tag.into(),
            asset: asset(name, tag, kind.repo()),
            hash: "b".repeat(64),
            provenance: "developer",
        };
        assert!(is_current(Kind::YtDlp, &active("2026.12.12", "2026.12.12"), &package(Kind::YtDlp, "2026.12.12", "yt-dlp.exe")));
        assert!(!is_current(Kind::YtDlp, &active("2026.12.06", "2026.12.06"), &package(Kind::YtDlp, "2026.12.12", "yt-dlp.exe")));
        assert!(is_current(Kind::Deno, &active("2.9.9", "v2.9.9"), &package(Kind::Deno, "v2.9.9", "deno-x86_64-pc-windows-msvc.zip")));
        assert!(!is_current(Kind::Deno, &active("2.9.9", "v2.9.9"), &package(Kind::Deno, "v2.10.0", "deno-x86_64-pc-windows-msvc.zip")));
        assert!(is_current(Kind::Whisper, &active("b5907", "b5907"), &package(Kind::Whisper, "b5907", "whisper-bin-x64.zip")));
        let ffmpeg = active("n8.1.3-1018-g945159fc5b-20261130", "autobuild-2026-11-30-12-45");
        assert!(!is_current(Kind::Ffmpeg, &ffmpeg, &package(Kind::Ffmpeg, "latest", "ffmpeg-n9.1-latest-win64-lgpl-9.1.zip")));
        assert!(is_current(
            Kind::Ffmpeg,
            &ffmpeg,
            &package(Kind::Ffmpeg, "autobuild-2026-11-30-12-45", "ffmpeg-n8.1.3-1018-g945159fc5b-win64-lgpl-8.1.zip")
        ));
        let mut same_hash = active("x", "y");
        same_hash.sha256 = Some("B".repeat(64));
        assert!(is_current(Kind::Ffmpeg, &same_hash, &package(Kind::Ffmpeg, "latest", "ffmpeg-n9.1-latest-win64-lgpl-9.1.zip")));
        // Same version, but the installed copy is static: the shared build replaces it.
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("ffmpeg.exe"), b"exe").unwrap();
        let mut static_copy = active("n9.1-36-g6a99270c64-20261215", "latest");
        static_copy.directory = dir.path().to_path_buf();
        let shared = package(Kind::Ffmpeg, "autobuild-2026-12-15-12-47", "ffmpeg-n9.1-36-g6a99270c64-win64-lgpl-shared-9.1.zip");
        assert!(!is_current(Kind::Ffmpeg, &static_copy, &shared));
        fs::write(dir.path().join("avcodec-63.dll"), b"dll").unwrap();
        assert!(is_current(Kind::Ffmpeg, &static_copy, &shared));
    }

    #[test]
    fn program_versions_are_read_from_output() {
        assert_eq!(
            ffmpeg_version("ffmpeg version n8.1.3-1018-g945159fc5b-20261130 Copyright (c) 2000-2026 the FFmpeg developers\nbuilt with gcc").as_deref(),
            Some("n8.1.3-1018-g945159fc5b-20261130")
        );
        assert_eq!(deno_version("deno 2.9.9 (stable, release, x86_64-pc-windows-msvc)\nv8 14.0").as_deref(), Some("2.9.9"));
        assert!(DateVersion::parse("2026.12.12.1") > DateVersion::parse("2026.12.12"));
        assert!(DateVersion::parse("2027.01.01") > DateVersion::parse("2026.12.31"));
        for invalid in ["stable@2026.12.12", "../2026.12.12", "2026.12.12.1.1", "2026.13.12"] {
            assert!(DateVersion::parse(invalid).is_none());
        }
        assert!(SemVer::parse("v2.10.0") > SemVer::parse("2.9.9"));
    }

    #[test]
    fn invalid_downloads_are_rejected_and_removed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("download.part");
        let data = b"new version";
        let hash = format!("{:x}", Sha256::digest(data));
        assert!(receive_verified(&b"bad version"[..], &path, 11, &hash).is_err());
        assert!(!path.exists());
        assert!(receive_verified(&b"new version with extra bytes"[..], &path, 11, &hash).is_err());
        assert!(receive_verified(&b"short"[..], &path, 11, &hash).is_err());
        receive_verified(&data[..], &path, 11, &hash).unwrap();
        assert_eq!(fs::read(&path).unwrap(), data);
    }

    fn write_zip(path: &Path, files: &[(&str, &[u8])]) {
        let mut zip = zip::ZipWriter::new(File::create(path).unwrap());
        for (name, data) in files {
            zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn the_reserve_only_test_switch_keeps_just_the_reserve_copy() {
        let pinned = Kind::YtDlp.pinned();
        let mut all = vec![download_url(Kind::YtDlp, pinned.tag, pinned.asset)];
        all.extend(Kind::YtDlp.mirrors(pinned.tag, pinned.asset));
        assert_eq!(keep_reserve_only(false, "yt-dlp", all.clone()), all);
        assert_eq!(keep_reserve_only(true, "yt-dlp", all.clone()), vec![reserve_url("yt-dlp", pinned.tag, pinned.asset)]);
        let pinned = Kind::Ffmpeg.pinned();
        let ffmpeg = [vec![download_url(Kind::Ffmpeg, pinned.tag, pinned.asset)], Kind::Ffmpeg.mirrors(pinned.tag, pinned.asset)].concat();
        assert!(keep_reserve_only(true, "ffmpeg", ffmpeg).is_empty(), "FFmpeg has no reserve copy");
        let model = crate::model::sources().to_vec();
        assert_eq!(keep_reserve_only(true, "whisper-model", model.clone()), vec![model[1].clone()]);
    }

    #[test]
    fn trusted_manifest_matches_the_pinned_values_and_reserve_urls() {
        let manifest: serde_json::Value = serde_json::from_str(include_str!("../components-manifest.json")).unwrap();
        assert_eq!(manifest["reserve_base"], RESERVE_BASE);
        let entry = |key: &str| manifest["components"].as_array().unwrap().iter().find(|c| c["key"] == key).unwrap().clone();
        for kind in Kind::ALL {
            let pinned = kind.pinned();
            let item = entry(kind.key());
            assert_eq!(item["tag"], pinned.tag, "{}", kind.key());
            assert_eq!(item["asset"], pinned.asset);
            assert_eq!(item["size"], pinned.size);
            assert_eq!(item["sha256"], pinned.sha256);
            assert_eq!(item["official"][0], download_url(kind, pinned.tag, pinned.asset));
            let mirrors = kind.mirrors(pinned.tag, pinned.asset);
            if !kind.has_reserve() {
                assert!(item["reserve"].is_null(), "{}: no reserve copy is published", kind.key());
                assert!(mirrors.iter().all(|url| !url.contains(RESERVE_HOST)), "{}: {mirrors:?}", kind.key());
                continue;
            }
            assert_eq!(mirrors.last().unwrap(), item["reserve"].as_str().unwrap(), "reserve is the last source");
            assert!(item["reserve"].as_str().unwrap().starts_with("https://storage.yandexcloud.net/little-alexey-components/components/v1/"));
            assert!(allowed_host(url::Url::parse(mirrors.last().unwrap()).unwrap().host_str()));
        }
        // A newer, untested release is not looked for in the reserve.
        assert!(Kind::YtDlp.mirrors("2027.01.01", "yt-dlp.exe").is_empty());
        assert_eq!(Kind::Deno.mirrors("v2.10.0", "deno-x86_64-pc-windows-msvc.zip").len(), 1);
        let model = entry("whisper-model");
        let (name, size, sha) = crate::model::pinned();
        assert_eq!((model["asset"].as_str().unwrap(), model["size"].as_u64().unwrap(), model["sha256"].as_str().unwrap()), (name, size, sha));
        assert_eq!(crate::model::sources()[1], model["reserve"].as_str().unwrap());
        assert_eq!(crate::model::sources()[0], model["official"][0].as_str().unwrap());
    }

    #[test]
    fn real_ffmpeg_shared_archive_gives_a_complete_payload() {
        // LITTLE_ALEXEY_FFMPEG_ZIP=<path to the pinned FFmpeg-Builds archive>; skipped otherwise.
        let Ok(archive) = std::env::var("LITTLE_ALEXEY_FFMPEG_ZIP") else { return };
        let archive = PathBuf::from(archive);
        let pinned = Kind::Ffmpeg.pinned();
        assert_eq!(fs::metadata(&archive).unwrap().len(), pinned.size);
        assert_eq!(net::sha256(&archive).unwrap(), pinned.sha256);
        let dir = tempfile::tempdir().unwrap();
        let unpacked = dir.path().join("unpacked");
        extract(&archive, &unpacked).unwrap();
        let payload = dir.path().join("payload");
        fs::create_dir(&payload).unwrap();
        collect_payload(Kind::Ffmpeg, &unpacked, &payload).unwrap();
        let mut names: Vec<String> = fs::read_dir(&payload).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        let total: u64 = fs::read_dir(&payload).unwrap().flatten().map(|e| e.metadata().unwrap().len()).sum();
        println!("payload {:.1} MiB: {names:?}", total as f64 / 1_048_576.0);
        for needed in ["ffmpeg.exe", "ffprobe.exe", "LICENSE.txt", "avcodec-63.dll", "avformat-63.dll", "avutil-61.dll", "avfilter-12.dll", "avdevice-63.dll", "swresample-7.dll", "swscale-10.dll"] {
            assert!(names.iter().any(|name| name == needed), "missing {needed}");
        }
        assert!(!names.iter().any(|name| name == "ffplay.exe"));
    }

    #[test]
    fn archives_unpack_safely_and_payload_keeps_needed_files() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("whisper.zip");
        write_zip(&archive, &[
            ("Release/whisper-cli.exe", b"exe"),
            ("Release/whisper.dll", b"dll"),
            ("Release/ggml.dll", b"dll"),
            ("Release/ggml-base.dll", b"dll"),
            ("Release/ggml-cpu-x64.dll", b"dll"),
            ("Release/whisper-server.exe", b"other"),
        ]);
        let unpacked = dir.path().join("unpacked");
        extract(&archive, &unpacked).unwrap();
        let payload = dir.path().join("payload");
        fs::create_dir(&payload).unwrap();
        collect_payload(Kind::Whisper, &unpacked, &payload).unwrap();
        assert!(payload.join("ggml-cpu-x64.dll").is_file());
        assert!(payload.join("whisper-cli.exe").is_file());
        assert!(!payload.join("whisper-server.exe").exists());

        let ffmpeg = dir.path().join("ffmpeg.zip");
        write_zip(&ffmpeg, &[
            ("ffmpeg-n9.1/LICENSE.txt", b"lgpl"),
            ("ffmpeg-n9.1/bin/ffmpeg.exe", b"exe"),
            ("ffmpeg-n9.1/bin/ffprobe.exe", b"exe"),
            ("ffmpeg-n9.1/bin/ffplay.exe", b"exe"),
            ("ffmpeg-n9.1/bin/avcodec-63.dll", b"dll"),
            ("ffmpeg-n9.1/bin/avdevice-63.dll", b"dll"),
            ("ffmpeg-n9.1/include/libavcodec/avcodec.h", b"h"),
            ("ffmpeg-n9.1/lib/avcodec.lib", b"lib"),
        ]);
        let unpacked = dir.path().join("ffmpeg");
        extract(&ffmpeg, &unpacked).unwrap();
        let payload = dir.path().join("ffmpeg-payload");
        fs::create_dir(&payload).unwrap();
        collect_payload(Kind::Ffmpeg, &unpacked, &payload).unwrap();
        assert!(payload.join("ffprobe.exe").is_file() && payload.join("LICENSE.txt").is_file());
        assert!(!payload.join("ffplay.exe").exists());
        assert!(payload.join("avcodec-63.dll").is_file() && payload.join("avdevice-63.dll").is_file(), "shared build needs its DLLs");
        assert!(!payload.join("avcodec.h").exists() && !payload.join("avcodec.lib").exists());

        let evil = dir.path().join("evil.zip");
        write_zip(&evil, &[("../escape.exe", b"x")]);
        assert!(extract(&evil, &dir.path().join("evil")).is_err());
        assert!(!dir.path().join("escape.exe").exists());
    }

    /// Unpacks real release archives: LITTLE_ALEXEY_TEST_ARCHIVES=/path/to/dir with
    /// ffmpeg.zip, deno.zip and whisper.zip downloaded from the official releases.
    #[test]
    fn real_release_archives_unpack() {
        let Some(directory) = std::env::var_os("LITTLE_ALEXEY_TEST_ARCHIVES").map(PathBuf::from) else { return };
        for (kind, file) in [(Kind::Ffmpeg, "ffmpeg.zip"), (Kind::Deno, "deno.zip"), (Kind::Whisper, "whisper.zip")] {
            let work = tempfile::tempdir().unwrap();
            let unpacked = work.path().join("unpacked");
            extract(&directory.join(file), &unpacked).unwrap();
            let payload = work.path().join("payload");
            fs::create_dir(&payload).unwrap();
            collect_payload(kind, &unpacked, &payload).unwrap();
            for name in kind.required() {
                assert!(payload.join(name).is_file(), "{file}: {name}");
            }
            let names: Vec<_> = fs::read_dir(&payload).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
            eprintln!("{file}: {names:?}");
        }
    }

    #[test]
    fn selection_falls_back_to_bundle_and_prunes_old_copies() {
        let data = tempfile::tempdir().unwrap();
        let bundled = tempfile::tempdir().unwrap();
        let components = Components::new(bundled.path().to_owned(), data.path().to_owned());
        fs::create_dir_all(bundled.path().join("deno")).unwrap();
        fs::write(
            bundled.path().join("deno").join(BUNDLE_MANIFEST),
            "\u{FEFF}{\"version\":\"2.9.9\",\"tag\":\"v2.9.9\",\"sha256\":\"efdeb5d780faba02b4af2dddaaae6b360c188f97f0e43774df56e0240b7aeade\"}",
        )
        .unwrap();
        assert_eq!(components.tools().deno, bundled.path().join("deno").join("deno.exe"));
        assert_eq!(components.bundle(Kind::Deno).version, "2.9.9");

        let home = components.home(Kind::Deno);
        for slot in ["asset-old", "asset-previous", "asset-active"] {
            fs::create_dir_all(home.join(slot).join("payload")).unwrap();
            fs::write(home.join(slot).join("payload").join("deno.exe"), b"exe").unwrap();
        }
        let receipt = Receipt {
            slot: "asset-active".into(),
            version: "2.10.0".into(),
            tag: "v2.10.0".into(),
            sha256: "c".repeat(64),
            previous_slot: Some("asset-previous".into()),
            provenance: None,
        };
        components.activate(Kind::Deno, &receipt).unwrap();
        assert_eq!(components.tools().deno, home.join("asset-active").join("payload").join("deno.exe"));
        components.prune(Kind::Deno);
        assert!(!home.join("asset-old").exists());
        assert!(home.join("asset-previous").exists() && home.join("asset-active").exists());

        // A receipt that points outside the store is ignored.
        fs::write(home.join(ACTIVE), r#"{"slot":"../../x","version":"1","tag":"1","sha256":"cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"}"#).unwrap();
        assert_eq!(components.tools().deno, bundled.path().join("deno").join("deno.exe"));
    }

    /// Downloads the real whisper.cpp b5907 archive through the same client and redirect policy.
    /// Size and SHA-256 must match; the Windows program cannot start here, so nothing may be activated.
    /// Run with LITTLE_ALEXEY_TEST_NETWORK=1.
    #[test]
    fn real_download_is_verified_and_not_activated_when_launch_fails() {
        // Writes components.* lines to the shared journal that other tests read.
        let _serial = diagnostics::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        if std::env::var_os("LITTLE_ALEXEY_TEST_NETWORK").is_none() {
            return;
        }
        let data = tempfile::tempdir().unwrap();
        let components = Components::new(data.path().join("bundle"), data.path().to_owned());
        let client = http().unwrap();
        let tag = "b5907";
        let good = || Package {
            tag: tag.into(),
            asset: Asset {
                name: "whisper-bin-x64.zip".into(),
                size: 9_168_428,
                digest: None,
                browser_download_url: download_url(Kind::Whisper, tag, "whisper-bin-x64.zip"),
            },
            hash: "ecca07b277d943e9b9f4712856a144b857271a6b333104e511e1988e80db582b".into(),
            provenance: "github",
        };
        let error = match components.install(Kind::Whisper, &client, good(), None, &|_| {}, &Gate::single()) {
            Err(error) => error,
            Ok(_) => panic!("a Windows build cannot start here"),
        };
        assert!(error.contains("не прошла проверку запуска"), "{error}");
        let mut wrong = good();
        wrong.hash = "0".repeat(64);
        let error = match components.install(Kind::Whisper, &client, wrong, None, &|_| {}, &Gate::single()) {
            Err(error) => error,
            Ok(_) => panic!("wrong hash accepted"),
        };
        assert!(error.contains("SHA-256"), "{error}");
        assert!(components.receipt(Kind::Whisper).is_none());
        let leftovers: Vec<_> = fs::read_dir(components.home(Kind::Whisper)).unwrap().flatten().collect();
        assert!(leftovers.is_empty(), "staging folders must be removed");
    }

    /// Local HTTP server for installation tests. `serve(n)` returns the body for request n and
    /// whether to cut the connection after half of it.
    #[cfg(unix)]
    fn server(serve: impl Fn(usize) -> (Vec<u8>, bool) + Send + 'static) -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        use std::{io::{BufRead, BufReader}, net::TcpListener, sync::{atomic::{AtomicUsize, Ordering}, Arc}};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let count = Arc::new(AtomicUsize::new(0));
        let seen = Arc::clone(&count);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                while reader.read_line(&mut line).is_ok_and(|n| n > 2) { line.clear(); }
                let n = seen.fetch_add(1, Ordering::SeqCst);
                let (body, cut) = serve(n);
                let mut stream = stream;
                let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = stream.write_all(if cut { &body[..body.len() / 2] } else { &body });
            }
        });
        (address, count)
    }

    #[cfg(unix)]
    fn sha_hex(bytes: &[u8]) -> String {
        format!("{:x}", Sha256::digest(bytes))
    }

    #[cfg(unix)]
    #[test]
    fn first_install_uses_the_pinned_hash_retries_and_rejects_bad_files() {
        // Writes components.* lines to the shared journal that other tests read.
        let _serial = diagnostics::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        use std::sync::atomic::Ordering;
        let tool = b"#!/bin/sh\necho 2026.12.12\n".to_vec();
        let hash = sha_hex(&tool);
        let make = |address: &str| {
            let data = tempfile::tempdir().unwrap();
            let mut components = Components::new(data.path().join("bundle"), data.path().to_owned());
            components.downloads = address.to_owned();
            components.reserve = "https://127.0.0.1:9".to_owned();
            components.test_pinned = Some(("yt-dlp.exe".into(), tool.len() as u64, hash.clone()));
            (data, components)
        };
        let executable = |components: &Components| {
            use std::os::unix::fs::PermissionsExt;
            // Downloaded files are not executable on Unix; Windows does not need this.
            for entry in fs::read_dir(components.home(Kind::YtDlp)).unwrap().flatten() {
                let exe = entry.path().join("payload").join("yt-dlp.exe");
                if exe.is_file() { fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap(); }
            }
        };
        let _ = executable;

        // Interrupted twice, then complete: the third attempt is accepted.
        let body = tool.clone();
        let (address, count) = server(move |n| (body.clone(), n < 2));
        let (_data, components) = make(&address);
        let steps = std::sync::Mutex::new(Vec::new());
        let client = http().unwrap();
        let result = components.install_pinned(Kind::YtDlp, &client, &|step| steps.lock().unwrap().push(step.stage), &Gate::single());
        // The fake tool cannot be started from a non-executable file here, so probing fails;
        // what matters is that the download itself was retried and verified.
        let steps = steps.into_inner().unwrap();
        assert_eq!(count.load(Ordering::SeqCst), 3, "{result:?}");
        assert_eq!(steps.iter().filter(|stage| **stage == "retry").count(), 2);
        assert!(steps.contains(&"verify"));

        // Wrong bytes every time: rejected after three attempts, nothing activated, nothing left.
        let (address, count) = server(|_| (b"#!/bin/sh\necho evil\n".to_vec(), false));
        let (_data, components) = make(&address);
        let error = match components.install_pinned(Kind::YtDlp, &client, &|_| {}, &Gate::single()) { Err(e) => e, Ok(_) => panic!("accepted") };
        assert!(error.contains("SHA-256") || error.contains("Размер"), "{error}");
        assert_eq!(count.load(Ordering::SeqCst), 3);
        assert!(components.receipt(Kind::YtDlp).is_none());
        // No slot is left; the folder for interrupted downloads stays and is empty (a wrong file is not kept).
        let left: Vec<_> = fs::read_dir(components.home(Kind::YtDlp)).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left, vec![std::ffi::OsString::from("pending")]);
        assert_eq!(fs::read_dir(components.home(Kind::YtDlp).join("pending")).unwrap().count(), 0);

        // No network: a clear error, no staging left.
        let (_data, components) = make("http://127.0.0.1:9");
        let error = match components.install_pinned(Kind::YtDlp, &client, &|_| {}, &Gate::single()) { Err(e) => e, Ok(_) => panic!("accepted") };
        assert!(error.contains("Не удалось скачать"), "{error}");

        // Official source unreachable: the reserve copy (Yandex Object Storage) is used, same hash.
        let body = tool.clone();
        let (reserve, reserve_count) = server(move |_| (body.clone(), false));
        let (_data, mut components) = make("http://127.0.0.1:9");
        components.reserve = reserve;
        let steps = std::sync::Mutex::new(Vec::new());
        let _ = components.install_pinned(Kind::YtDlp, &client, &|step| steps.lock().unwrap().push(step.stage), &Gate::single());
        assert_eq!(reserve_count.load(Ordering::SeqCst), 1);
        assert!(steps.into_inner().unwrap().contains(&"verify"), "the reserve file passed the SHA-256 check");

        // A damaged archive with a matching hash (e.g. a bad pinned entry) fails at unpacking.
        let junk = b"PK\x03\x04 not really a zip".to_vec();
        let junk_hash = sha_hex(&junk);
        let body = junk.clone();
        let (address, _) = server(move |_| (body.clone(), false));
        let data = tempfile::tempdir().unwrap();
        let mut components = Components::new(data.path().join("bundle"), data.path().to_owned());
        components.downloads = address;
        components.reserve = "https://127.0.0.1:9".to_owned();
        components.test_pinned = Some(("deno-x86_64-pc-windows-msvc.zip".into(), junk.len() as u64, junk_hash));
        let error = match components.install_pinned(Kind::Deno, &client, &|_| {}, &Gate::single()) { Err(e) => e, Ok(_) => panic!("accepted") };
        assert!(error.contains("распаковать"), "{error}");
        assert!(components.receipt(Kind::Deno).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_update_keeps_the_previous_working_copy_active() {
        // Writes components.* lines to the shared journal that other tests read.
        let _serial = diagnostics::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let tool = b"#!/bin/sh\necho 2026.12.12\n".to_vec();
        let data = tempfile::tempdir().unwrap();
        let mut components = Components::new(data.path().join("bundle"), data.path().to_owned());
        // The working copy installed earlier.
        let old = components.home(Kind::YtDlp).join("asset-previous").join("payload");
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("yt-dlp.exe"), b"previous").unwrap();
        let previous = Receipt {
            slot: "asset-previous".into(),
            version: "2026.11.01".into(),
            tag: "2026.11.01".into(),
            sha256: "a".repeat(64),
            previous_slot: None,
            provenance: None,
        };
        components.activate(Kind::YtDlp, &previous).unwrap();
        // The update: wrong bytes from the official source, reserve unreachable.
        let (address, _) = server(|_| (b"#!/bin/sh\necho evil\n".to_vec(), false));
        components.downloads = address;
        components.reserve = "https://127.0.0.1:9".to_owned();
        components.test_pinned = Some(("yt-dlp.exe".into(), tool.len() as u64, sha_hex(&tool)));
        let client = http().unwrap();
        assert!(components.install_pinned(Kind::YtDlp, &client, &|_| {}, &Gate::single()).is_err());
        let active = components.receipt(Kind::YtDlp).expect("the previous receipt stays");
        assert_eq!(active.slot, "asset-previous");
        assert_eq!(fs::read(old.join("yt-dlp.exe")).unwrap(), b"previous");
        let slots: Vec<_> = fs::read_dir(components.home(Kind::YtDlp)).unwrap().flatten()
            .filter(|entry| entry.path().is_dir() && entry.file_name().to_string_lossy().starts_with("asset-")).map(|entry| entry.file_name()).collect();
        assert_eq!(slots, vec![std::ffi::OsString::from("asset-previous")], "no half-installed copy is left");
    }

    #[cfg(unix)]
    #[test]
    fn components_not_yet_installed_are_not_journal_errors() {
        let _serial = diagnostics::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let logs = tempfile::tempdir().unwrap();
        diagnostics::reset_for_tests(logs.path().to_owned());
        let data = tempfile::tempdir().unwrap();
        // The Online installer: no copies of the tools next to the program.
        let mut components = Components::new(data.path().join("tools"), data.path().to_owned());
        unreachable(&mut components);
        let _ = components.check(false, || false, |_| {});
        let problems = diagnostics::recent_problems().join("\n");
        assert!(!problems.contains("bundle_error") && !problems.contains("components.missing"), "{problems}");
        let journal = fs::read_to_string(logs.path().join(diagnostics::FILE_NAME)).unwrap_or_default();
        assert!(journal.contains("components.install") && journal.contains("ещё не установлен"), "{journal}");
    }

    #[cfg(unix)] // used by the stand-in tests, which run on Unix only
    fn unreachable(components: &mut Components) {
        components.api = "https://127.0.0.1:9".into();
        components.downloads = "https://127.0.0.1:9".into();
        components.reserve = "https://127.0.0.1:9".into();
        components.model_sources = crate::model::Sources {
            tree: "https://127.0.0.1:9/tree".into(),
            file: "https://127.0.0.1:9/model".into(),
            reserve: "https://127.0.0.1:9/reserve".into(),
        };
    }

    /// 0.9.0: Whisper and the model are installed with the other components. When they cannot be
    /// installed this is an error of their own (speech recognition), not a block on video downloads.
    #[cfg(unix)]
    #[test]
    fn whisper_and_the_model_are_installed_with_the_others() {
        // Writes components.* lines to the shared journal that other tests read.
        let _serial = diagnostics::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let data = tempfile::tempdir().unwrap();
        let bundled = tempfile::tempdir().unwrap();
        for (dir, exe, out) in [("yt-dlp", "yt-dlp.exe", "2026.12.12"), ("deno", "deno.exe", "deno 2.9.9 (stable)")] {
            fake_tool(&bundled.path().join(dir), exe, out);
        }
        fake_tool(&bundled.path().join("ffmpeg"), "ffmpeg.exe", "ffmpeg version n8.1.3-1018-g945159fc5b-20261130 Copyright");
        fake_tool(&bundled.path().join("ffmpeg"), "ffprobe.exe", "ffprobe version n8.1.3-1018-g945159fc5b-20261130 Copyright");
        let mut components = Components::new(bundled.path().to_owned(), data.path().to_owned());
        unreachable(&mut components);
        let stages = std::sync::Mutex::new(Vec::new());
        let report = components.check(false, || false, |step| stages.lock().unwrap().push((step.name, step.stage)));
        assert!(report.ready, "video downloads stay available");
        assert!(!report.complete, "speech recognition is not");
        let whisper = report.items.iter().find(|item| item.name == "whisper").unwrap();
        assert_eq!(whisper.status, "missing");
        assert!(whisper.message.as_deref().unwrap().contains("Установить не удалось"), "{whisper:?}");
        let model = report.items.iter().find(|item| item.name == "model").unwrap();
        assert_eq!(model.status, "missing");
        let stages = stages.into_inner().unwrap();
        assert!(stages.contains(&("whisper", "error")) && stages.contains(&("model", "error")), "{stages:?}");
        assert!(!stages.iter().any(|(_, stage)| *stage == "optional"));
        assert!(!components.present(Kind::Whisper) && components.present(Kind::YtDlp));
    }

    #[cfg(unix)]
    fn fake_tool(directory: &Path, name: &str, output: &str) {
        use std::os::unix::fs::PermissionsExt;
        fs::create_dir_all(directory).unwrap();
        let path = directory.join(name);
        fs::write(&path, format!("#!/bin/sh\nprintf '%s\\n' '{output}'\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// Startup check offline: a broken update is disabled, the bundled copy is used, a missing
    /// Whisper is reported but does not block video downloads, and a failed update keeps the old version.
    #[cfg(unix)]
    #[test]
    fn offline_check_keeps_working_set_and_reports_missing_whisper() {
        // Writes components.* lines to the shared journal that other tests read.
        let _serial = diagnostics::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let data = tempfile::tempdir().unwrap();
        let bundled = tempfile::tempdir().unwrap();
        fake_tool(&bundled.path().join("yt-dlp"), "yt-dlp.exe", "2026.12.12");
        fake_tool(&bundled.path().join("ffmpeg"), "ffmpeg.exe", "ffmpeg version n8.1.3-1018-g945159fc5b-20261130 Copyright");
        fake_tool(&bundled.path().join("ffmpeg"), "ffprobe.exe", "ffprobe version n8.1.3-1018-g945159fc5b-20261130 Copyright");
        fake_tool(&bundled.path().join("deno"), "deno.exe", "deno 2.9.9 (stable, release, x86_64-pc-windows-msvc)");
        let mut components = Components::new(bundled.path().to_owned(), data.path().to_owned());
        unreachable(&mut components);

        // An activated update whose program no longer starts.
        let home = components.home(Kind::Deno);
        fake_tool(&home.join("asset-broken").join("payload"), "deno.exe", "not deno");
        let receipt = Receipt {
            slot: "asset-broken".into(),
            version: "2.10.0".into(),
            tag: "v2.10.0".into(),
            sha256: "d".repeat(64),
            previous_slot: None,
            provenance: None,
        };
        components.activate(Kind::Deno, &receipt).unwrap();

        let report = components.check(false, || false, |_| {});
        assert!(report.ready, "{report:?}");
        let item = |name: &str| report.items.iter().find(|item| item.name == name).unwrap();
        assert_eq!(item("yt-dlp").version.as_deref(), Some("2026.12.12"));
        assert_eq!(item("ffmpeg").version.as_deref(), Some("n8.1.3-1018-g945159fc5b-20261130"));
        assert_eq!(item("deno").version.as_deref(), Some("2.9.9"));
        assert!(item("deno").message.as_deref().unwrap().contains("отключена"));
        // Whisper could not be installed offline: reported, but video downloads stay available.
        assert_eq!(item("whisper").status, "missing");
        assert!(item("whisper").message.as_deref().unwrap().contains("Установить не удалось"));
        assert_eq!(components.tools().deno, bundled.path().join("deno").join("deno.exe"));
        assert!(home.join("active.broken.json").is_file());

        // A manual update without network keeps every working version.
        let report = components.check(true, || false, |_| {});
        assert!(report.ready);
        for name in ["yt-dlp", "ffmpeg", "deno"] {
            let item = report.items.iter().find(|item| item.name == name).unwrap();
            assert_eq!(item.status, "warning", "{item:?}");
            assert!(item.message.as_deref().unwrap().contains("работает установленная версия"));
        }
        assert_eq!(components.tools().yt_dlp, bundled.path().join("yt-dlp").join("yt-dlp.exe"));

        // Without FFmpeg downloads are not possible.
        fs::remove_file(bundled.path().join("ffmpeg").join("ffprobe.exe")).unwrap();
        let report = components.check(false, || false, |_| {});
        assert!(!report.ready);
        let ffmpeg = report.items.iter().find(|item| item.name == "ffmpeg").unwrap();
        assert_eq!(ffmpeg.status, "missing");
        assert!(ffmpeg.message.as_deref().unwrap().contains("ffprobe.exe"), "{ffmpeg:?}");
    }
}
