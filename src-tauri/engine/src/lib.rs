pub mod cancel;
pub mod components;
pub mod diagnostics;
pub mod formats;
mod media;
mod model;
mod net;
mod proxy;
pub mod monitor;
pub mod playlist;
mod process;
pub mod report;
pub mod selftest;

use std::{
    cell::Cell,
    ffi::{OsStr, OsString},
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    time::Duration,
};

use formats::{AudioFormat, Container, Limit};
use process::{append_path, args, capture, run, run_quiet};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tempfile::{NamedTempFile, TempDir};
use url::Url;

pub use media::{media_capabilities, MediaCapabilities};

/// TEST build: installs the Whisper model into `model_dir` the way speech recognition does.
#[cfg(feature = "test-build")]
pub fn test_install_model(model_dir: &Path) -> Result<PathBuf, String> {
    model::ensure(model_dir, &model_dir.join("no-bundled-model"), |_| {})
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadRequest {
    pub url: String,
    pub directory: PathBuf,
    pub output: Output,
    pub captions: Option<Captions>,
    /// Set for videos chosen in the playlist dialog.
    #[serde(default)]
    pub playlist: Option<PlaylistTarget>,
    /// One video of a post with several (a Pinterest carousel or Story Pin), 1-based.
    #[serde(default)]
    pub item: Option<u32>,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Output {
    #[serde(rename_all = "camelCase")]
    Video {
        container: Container,
        /// Shorter side limit in pixels; `None` means the best available.
        quality: Option<u32>,
        #[serde(default)]
        limit: Limit,
        #[serde(default)]
        hdr: bool,
    },
    #[serde(rename_all = "camelCase")]
    Audio {
        format: AudioFormat,
        /// kbit/s for lossy formats; `None` means the best VBR setting.
        bitrate: Option<u32>,
    },
}

impl Output {
    /// Kind, format and quality for the anonymous task record.
    pub fn describe(&self) -> (&'static str, String, Option<String>) {
        match self {
            Self::Video { container, quality, .. } => (
                "video",
                format!("{container:?}").to_ascii_lowercase(),
                Some(quality.map_or_else(|| "max".to_owned(), |q| format!("{q}p"))),
            ),
            Self::Audio { format, bitrate } => (
                "audio",
                format!("{format:?}").to_ascii_lowercase(),
                bitrate.map(|b| format!("{b}k")),
            ),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaylistTarget {
    /// Subfolder named after the playlist, created inside the chosen folder.
    pub folder: Option<String>,
    /// Position in the playlist, used as a file-name prefix.
    pub number: Option<u32>,
    #[serde(default = "default_digits")]
    pub digits: u8,
}

fn default_digits() -> u8 {
    2
}

#[derive(Debug, Deserialize)]
pub struct Captions {
    pub language: CaptionLanguage,
    pub recognize: bool,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CaptionLanguage {
    Russian,
    English,
    Original,
}

#[derive(Clone, Copy, Serialize)]
pub struct Progress {
    pub stage: &'static str,
    pub percent: Option<u8>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadResult {
    pub file: PathBuf,
    /// "video" or "audio".
    pub kind: &'static str,
    /// What the saved file actually contains, read with FFprobe, e.g. "1080p · 60 fps · H.264 + AAC · MP4".
    pub quality: Option<String>,
    pub subtitle: Option<PathBuf>,
    pub recognized: bool,
    pub warning: Option<String>,
    /// The task was cancelled after the media file had been saved (while subtitles were fetched or
    /// speech was recognised): the file stays, the subtitle step was stopped.
    pub cancelled: bool,
}

#[derive(Clone)]
pub struct Tools {
    pub yt_dlp: PathBuf,
    pub ffmpeg: PathBuf,
    pub deno: PathBuf,
    pub whisper: PathBuf,
    pub model_dir: PathBuf,
    /// `<install>/tools/models`: the Offline installer's copy of the Whisper model.
    pub bundled_model_dir: PathBuf,
    /// `<install>/ytdlp-plugins`: Little Alexey's own yt-dlp plugins (the Pinterest fallback).
    pub plugins_dir: PathBuf,
}

impl Tools {
    pub fn from_bundle(root: &Path, model_dir: PathBuf) -> Self {
        let executable = |dirname: &str, name: &str| root.join(dirname).join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        Self {
            yt_dlp: executable("yt-dlp", "yt-dlp"),
            ffmpeg: executable("ffmpeg", "ffmpeg"),
            deno: executable("deno", "deno"),
            whisper: executable("whisper", "whisper-cli"),
            model_dir,
            bundled_model_dir: root.join("models"),
            plugins_dir: root.parent().unwrap_or(root).join("ytdlp-plugins"),
        }
    }

    pub fn ffprobe(&self) -> PathBuf {
        self.ffmpeg.with_file_name(format!("ffprobe{}", std::env::consts::EXE_SUFFIX))
    }

    /// Common yt-dlp arguments. Playlist handling is added by each caller.
    fn yt_args(&self) -> Result<Vec<OsString>, String> {
        for (path, name) in [(&self.yt_dlp, "yt-dlp"), (&self.ffmpeg, "FFmpeg"), (&self.deno, "Deno")] {
            if !path.is_file() {
                return Err(format!("В установке Little Alexey отсутствует {name}."));
            }
        }
        let mut arguments = args([
            "--ignore-config",
            "--no-colors",
            "--encoding",
            "utf-8",
            "--socket-timeout",
            "25",
            "--retries",
            "3",
            "--fragment-retries",
            "3",
            "--no-js-runtimes",
        ]);
        append_path(&mut arguments, "--ffmpeg-location", self.ffmpeg.as_os_str());
        let mut runtime = OsString::from("deno:");
        runtime.push(&self.deno);
        append_path(&mut arguments, "--js-runtimes", runtime);
        // Only Little Alexey's own plugins: none from the user's yt-dlp folders.
        arguments.push("--no-plugin-dirs".into());
        if self.plugins_dir.is_dir() {
            append_path(&mut arguments, "--plugin-dirs", self.plugins_dir.as_os_str());
        }
        // The proxy Windows (or a VPN client) set, so yt-dlp goes the same way as the browser.
        if let Some(proxy) = proxy::for_ytdlp()? {
            arguments.extend(args(["--proxy", proxy.url.as_str()]));
        }
        Ok(arguments)
    }
}

pub fn validate_url(value: &str) -> Result<Url, String> {
    let message = || "Вставь ссылку на видео с YouTube, Instagram, Pinterest или VK Видео.".into();
    let url = Url::parse(value.trim()).map_err(|_| message())?;
    let hosts = ["youtube.com", "youtu.be", "instagram.com", "pin.it", "vkvideo.ru", "vk.com", "vk.ru"];
    let host_is_allowed = url.host_str().is_some_and(|host| {
        hosts.iter().any(|allowed| host == *allowed || host.strip_suffix(allowed).is_some_and(|prefix| prefix.ends_with('.')))
            || pinterest_host(host)
    });
    if !matches!(url.scheme(), "https" | "http") || !host_is_allowed || !url.username().is_empty() || url.password().is_some() || url.port().is_some() {
        return Err(message());
    }
    Ok(url)
}

/// Pinterest and its regional sites (ru.pinterest.com, pinterest.de, pinterest.co.uk, …): the
/// domains yt-dlp's Pinterest extractor accepts.
pub const PINTEREST_DOMAINS: [&str; 46] = [
    "com", "fr", "de", "ch", "jp", "cl", "ca", "it", "co.uk", "nz", "ru", "com.au", "at", "pt", "co.kr", "es", "com.mx",
    "dk", "ph", "th", "com.uy", "co", "nl", "info", "kr", "ie", "vn", "com.vn", "ec", "mx", "in", "pe", "co.at", "hu",
    "co.in", "co.nz", "id", "com.ec", "com.py", "tw", "be", "uk", "com.bo", "com.pe", "se", "pl",
];

pub fn pinterest_host(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    PINTEREST_DOMAINS.iter().any(|tld| {
        let domain = format!("pinterest.{tld}");
        host == domain || host.ends_with(&format!(".{domain}"))
    })
}

/// Platform name for the journal. The host itself looks like a URL and would be redacted.
pub fn site_name(url: &Url) -> &'static str {
    let host = url.host_str().unwrap_or_default();
    let is = |domain: &str| host == domain || host.ends_with(&format!(".{domain}"));
    if is("youtube.com") || is("youtu.be") {
        "YouTube"
    } else if is("instagram.com") {
        "Instagram"
    } else if pinterest_host(host) || is("pin.it") {
        "Pinterest"
    } else if is("vkvideo.ru") || is("vk.com") || is("vk.ru") {
        "VK Видео"
    } else {
        "другой"
    }
}

/// Turns disk errors from our code, yt-dlp and FFmpeg into one clear message.
fn friendly(error: String) -> String {
    let lower = error.to_lowercase();
    if lower.contains("no space left") || lower.contains("not enough space") || lower.contains("os error 112") || lower.contains("os error 39") {
        format!("Недостаточно места на диске. {error}")
    } else if lower.contains("access is denied") || lower.contains("os error 5)") || lower.contains("permission denied") {
        format!("Нет доступа к папке сохранения. {error}")
    } else {
        error
    }
}

/// Windows-safe folder name for a playlist: no reserved characters, names or trailing dots.
pub fn safe_folder_name(name: &str) -> Option<String> {
    let mut clean: String = name
        .chars()
        .map(|ch| if ch.is_control() || "<>:\"/\\|?*".contains(ch) { ' ' } else { ch })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    clean = clean.chars().take(80).collect::<String>().trim_end_matches(['.', ' ']).to_owned();
    let stem = clean.split('.').next().unwrap_or_default().to_ascii_uppercase();
    let reserved = ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str())
        || ((stem.starts_with("COM") || stem.starts_with("LPT")) && stem.len() == 4 && stem.as_bytes()[3].is_ascii_digit());
    (!clean.is_empty() && !reserved && clean != "." && clean != "..").then_some(clean)
}

fn destination(request: &DownloadRequest) -> Result<PathBuf, String> {
    if !request.directory.is_absolute() || !request.directory.is_dir() {
        return Err("Выбери существующую папку сохранения.".into());
    }
    let Some(folder) = request.playlist.as_ref().and_then(|playlist| playlist.folder.as_deref()) else {
        return Ok(request.directory.clone());
    };
    let name = safe_folder_name(folder).ok_or("Некорректное название папки плейлиста.")?;
    let path = request.directory.join(name);
    fs::create_dir_all(&path).map_err(|error| friendly(format!("Не удалось создать папку плейлиста. {error}")))?;
    Ok(path)
}

/// Runs `yt-dlp -J` for one video and keeps the JSON for the download and subtitles.
/// `item` picks one video of a post with several. Without it, a Pinterest or VK post with more than
/// one video is not silently reduced to its first one.
fn fetch_info(url: &Url, item: Option<u32>, tools: &Tools, staging: &TempDir) -> Result<(PathBuf, Value), String> {
    let several_possible = item.is_none() && playlist::posts_may_have_several(url);
    let items = match item {
        Some(number) => number.max(1).to_string(),
        // An Instagram carousel comes in one response: all its items cost nothing extra, and photos
        // at the start must not hide the only video.
        None if several_possible && site_name(url) == "Instagram" => "1:20".to_owned(),
        None if several_possible => "1:2".to_owned(),
        None => "1".to_owned(),
    };
    let mut arguments = tools.yt_args()?;
    // Photos of a carousel (Instagram /p/, Pinterest, VK pages with several items) have no formats; for those
    // posts they are skipped below instead of stopping yt-dlp. Ordinary videos never get the flag: there
    // «No video formats found» is a real error (deleted, private, restricted) and yt-dlp must report it.
    let post = playlist::posts_may_have_several(url);
    arguments.extend(args(["--no-playlist", "--playlist-items", items.as_str()]));
    if post {
        arguments.push("--ignore-no-formats-error".into());
    }
    arguments.extend(args(["--skip-download", "-J", "--", url.as_str()]));
    let mut info = None;
    run(&tools.yt_dlp, &arguments, ("получение сведений о видео", "Не удалось получить сведения о видео"), |line| {
        if line.starts_with('{') {
            info = serde_json::from_str::<Value>(line).ok();
        }
    })?;
    let mut info = info.ok_or("Загрузчик не вернул сведения о видео.")?;
    if info["_type"].as_str() == Some("playlist") {
        let entries: Vec<&Value> = info["entries"].as_array().map(|entries| entries.iter().filter(|entry| !entry.is_null()).collect()).unwrap_or_default();
        let videos: Vec<&Value> = entries.iter().copied().filter(|entry| !playlist::is_photo(entry)).collect();
        if several_possible && videos.len() > 1 {
            return Err("По ссылке несколько видео. Вставь ссылку ещё раз — Little Alexey покажет список, чтобы выбрать нужные.".into());
        }
        if videos.is_empty() && !entries.is_empty() {
            return Err(no_video_in_post(url, item).into());
        }
        // One video of the post: a chosen `item` comes alone, otherwise the only video among photos.
        info = videos.first().map(|entry| (*entry).clone()).ok_or("В публикации нет видео.")?;
    } else if playlist::is_photo(&info) {
        // Only a post can answer without formats here (see the flag above): a photo post.
        return Err(if post { no_video_in_post(url, item) } else { "Источник не отдал ни одного видеоформата: видео недоступно, удалено или ограничено площадкой." }.into());
    }
    // A live stream has no end: it is never started as an ordinary download.
    match info["live_status"].as_str() {
        Some("is_live") => return Err("Это идёт прямая трансляция. Little Alexey скачивает записи: дождись окончания трансляции и повтори.".into()),
        Some("is_upcoming") => return Err("Трансляция или премьера ещё не началась. Повтори после её начала и окончания.".into()),
        _ if info["is_live"].as_bool() == Some(true) => return Err("Это идёт прямая трансляция. Little Alexey скачивает записи: дождись окончания трансляции и повтори.".into()),
        _ => {}
    }
    let path = staging.path().join("info.json");
    fs::write(&path, serde_json::to_vec(&info).map_err(|error| error.to_string())?).map_err(|error| friendly(error.to_string()))?;
    Ok((path, info))
}

/// A post (carousel) whose chosen item or all items are photos. The wording about photos is used only for
/// Instagram, where a post really is photos and videos; other sites get a neutral sentence.
fn no_video_in_post(url: &Url, item: Option<u32>) -> &'static str {
    match (site_name(url), item) {
        ("Instagram", Some(_)) => "Этот элемент публикации — фото, а не видео.",
        ("Instagram", None) => "В публикации нет видео: только фотографии.",
        (_, Some(_)) => "В этом элементе публикации нет видео.",
        (_, None) => "В публикации нет видео.",
    }
}

/// The quality note from the plan relies on the source's metadata, which can describe the original
/// upload rather than the file that is served (Pinterest reports the original size for its 720w MP4).
/// The note about quality is therefore rebuilt from what FFprobe found in the saved file.
fn real_quality_notes(mut notes: Vec<String>, max: u32, limit: Limit, planned: Option<u32>, real: Option<u32>) -> Vec<String> {
    let Some(real) = real else { return notes };
    if planned == Some(real) {
        return notes;
    }
    let planned_note = planned.and_then(|class| formats::quality_note(max, limit, class));
    let position = planned_note.as_ref().and_then(|planned| notes.iter().position(|note| note == planned));
    if let Some(position) = position {
        notes.remove(position);
    }
    // A file larger than the limit with Strict already has its own note («не сообщил размеры кадра»).
    let covered = limit == Limit::Strict && real > max;
    if let Some(note) = formats::quality_note(max, limit, real).filter(|_| !covered) {
        notes.insert(position.unwrap_or(0).min(notes.len()), note);
    }
    if let Some(planned) = planned {
        diagnostics::info("download.quality", &format!("по данным источника {planned}p, в файле {real}p; предупреждение построено по файлу"));
    }
    notes
}

struct Plan {
    selector: String,
    weights: Vec<(String, f64)>,
    arguments: Vec<OsString>,
    expected: Vec<&'static str>,
    convert: Option<media::Conversion>,
    notes: Vec<String>,
    kind: &'static str,
    class: Option<u32>,
}

fn plan(info: &Value, output: Output) -> Result<Plan, String> {
    let list = formats::formats(info);
    match output {
        Output::Video { container, quality, limit, hdr } => {
            let plan = formats::plan_video(&list, container, quality, limit, hdr)?;
            let mut arguments = Vec::new();
            let mut expected: Vec<&'static str> = Vec::new();
            let convert = (plan.encode_video || plan.encode_audio).then(|| media::Conversion {
                container,
                encode_video: plan.encode_video,
                encode_audio: plan.encode_audio,
                class: plan.class,
            });
            match (convert.is_some(), container.extension()) {
                // Streams that need re-encoding are first merged into MKV, which accepts everything.
                (true, _) => {
                    arguments.extend(args(["--merge-output-format", "mkv", "--remux-video", "mkv"]));
                    expected.push("mkv");
                }
                (false, Some(extension)) => {
                    arguments.extend(args(["--merge-output-format", extension, "--remux-video", extension]));
                    expected.push(extension);
                }
                (false, None) => expected.extend(["mp4", "webm", "mkv", "mov", "m4v", "3gp", "flv"]),
            }
            Ok(Plan {
                selector: plan.selector(),
                weights: plan.weights(),
                arguments,
                expected,
                convert,
                notes: plan.notes,
                kind: "video",
                class: plan.class,
            })
        }
        Output::Audio { format, bitrate } => {
            let audio = formats::plan_audio(&list)?;
            let mut arguments = args(["-x", "--audio-format", format.ytdlp_name()]);
            let mut notes = Vec::new();
            if format.lossy() {
                let quality = bitrate.map_or_else(|| "0".to_owned(), |rate| format!("{rate}K"));
                arguments.extend(args(["--audio-quality", &quality]));
                let source = formats::audio_codec(audio.acodec.as_deref().unwrap_or_default());
                let same = matches!(
                    (format, source),
                    (AudioFormat::M4a, formats::AudioCodec::Aac) | (AudioFormat::Opus, formats::AudioCodec::Opus) | (AudioFormat::Ogg, formats::AudioCodec::Vorbis) | (AudioFormat::Mp3, formats::AudioCodec::Mp3)
                );
                if same && bitrate.is_some() {
                    notes.push("Звук сохранён без перекодирования: у источника тот же кодек, битрейт не меняется.".into());
                }
            } else if matches!(format, AudioFormat::Wav | AudioFormat::Flac) {
                notes.push(format!("{} без потерь хранит звук источника, качество не повышается.", format.label()));
            }
            Ok(Plan {
                selector: audio.id.clone(),
                weights: vec![(audio.id, 1.0)],
                arguments,
                expected: format.extensions().to_vec(),
                convert: None,
                notes,
                kind: "audio",
                class: None,
            })
        }
    }
}

pub fn download(request: DownloadRequest, tools: &Tools, on_progress: impl Fn(Progress)) -> Result<DownloadResult, String> {
    download_inner(request, tools, on_progress).map_err(friendly)
}

fn download_inner(request: DownloadRequest, tools: &Tools, on_progress: impl Fn(Progress)) -> Result<DownloadResult, String> {
    let url = validate_url(&request.url)?;
    let folder = destination(&request)?;
    diagnostics::log("download.source", format!("site={}; output={:?}", site_name(&url), request.output));

    let logged = Cell::new((None::<&'static str>, 0_u8));
    let report = |stage: &'static str, percent: Option<u8>| {
        // Every stage change and each 25% step, so the journal shows where a download stopped.
        let (last_stage, last_step) = logged.get();
        let step = percent.map_or(0, |value| value / 25);
        if last_stage != Some(stage) || step > last_step {
            diagnostics::log("download.stage", match percent {
                Some(value) => format!("{stage} {value}%"),
                None => stage.to_owned(),
            });
            logged.set((Some(stage), step));
        }
        on_progress(Progress { stage, percent });
    };

    report("connecting", None);
    let staging = tempfile::Builder::new()
        .prefix(".little-alexey-")
        .tempdir_in(&folder)
        .map_err(|e| format!("Не удалось создать временную папку. {e}"))?;
    let (info_path, info) = fetch_info(&url, request.item, tools, &staging)?;
    let plan = plan(&info, request.output)?;
    diagnostics::log("download.plan", format!("formats={}; convert={}; class={:?}", plan.selector, plan.convert.is_some(), plan.class));

    let mut arguments = tools.yt_args()?;
    append_path(&mut arguments, "--load-info-json", &info_path);
    arguments.extend(args([
        "--no-simulate",
        "--newline",
        "--progress",
        "--progress-delta",
        "0.35",
        "--progress-template",
        "download:LA_PROGRESS:%(info.format_id)s %(progress._percent_str)s",
        "--progress-template",
        "postprocess:LA_PP:%(progress.postprocessor)s",
        "--print",
        "after_move:LA_FILE:%(filepath)j",
        "--windows-filenames",
        "--trim-filenames",
        "120",
        "--format",
        &plan.selector,
    ]));
    arguments.extend(plan.arguments.iter().cloned());
    append_path(&mut arguments, "--paths", staging.path());
    arguments.extend(args(["--output", "%(title).100B [%(id)s].%(ext)s"]));

    let mut downloaded = None;
    let mut done: Vec<String> = Vec::new();
    run(&tools.yt_dlp, &arguments, ("скачивание", "Не удалось скачать"), |line| {
        if let Some(rest) = line.strip_prefix("LA_PROGRESS:") {
            let mut parts = rest.split_whitespace();
            let (Some(id), Some(percent)) = (parts.next(), parts.next()) else { return };
            let Some(percent) = percent.strip_suffix('%').and_then(|value| value.parse::<f64>().ok()) else { return };
            let finished: f64 = plan.weights.iter().filter(|(format, _)| done.contains(format) && format != id).map(|(_, share)| share).sum();
            let share = plan.weights.iter().find(|(format, _)| format == id).map_or(1.0, |(_, share)| *share);
            if percent >= 100.0 && !done.iter().any(|format| format == id) {
                done.push(id.to_owned());
            }
            let total = (finished + share * percent.clamp(0.0, 100.0) / 100.0).clamp(0.0, 1.0);
            report("downloading", Some((total * 94.0) as u8));
        } else if let Some(processor) = line.strip_prefix("LA_PP:") {
            report(if processor.contains("ExtractAudio") || processor.contains("Convertor") { "converting" } else { "saving" }, None);
        } else if let Some(path) = line.strip_prefix("LA_FILE:").and_then(|value| serde_json::from_str::<String>(value).ok()) {
            downloaded = Some(PathBuf::from(path));
        }
    })?;
    let mut produced = downloaded
        .filter(|file| file.parent() == Some(staging.path()) && file.is_file())
        .ok_or("Загрузчик не создал файл.")?;
    let extension = produced.extension().and_then(OsStr::to_str).unwrap_or_default().to_ascii_lowercase();
    if !plan.expected.contains(&extension.as_str()) {
        return Err(format!("Загрузчик создал файл .{extension}, ожидался {}.", plan.expected.join(" или .")));
    }

    let mut notes = plan.notes.clone();
    if let Some(conversion) = plan.convert {
        report("converting", Some(0));
        produced = media::convert(tools, &produced, conversion, info["duration"].as_f64(), |percent| report("converting", Some(percent)))?;
    }

    report("saving", None);
    let probe = media::probe(tools, &produced)?;
    if plan.kind == "video" && !probe.has_video {
        return Err("В сохранённом файле нет видеопотока.".into());
    }
    if !probe.has_audio && plan.kind == "audio" {
        return Err("В сохранённом файле нет звука.".into());
    }
    if let (Output::Video { quality: Some(max), limit: Limit::Strict, .. }, Some(class)) = (request.output, probe.class) {
        if class > max {
            notes.push(format!("Источник не сообщил размеры кадра заранее, сохранено {}.", formats::class_label(class)));
        }
    }
    if let Output::Video { quality: Some(max), limit, .. } = request.output {
        notes = real_quality_notes(notes, max, limit, plan.class, probe.class);
    }
    // Last point where a cancel request discards the download: nothing has been saved yet and the
    // staging folder with all partial files is removed on return.
    cancel::check()?;
    let prefix = request.playlist.as_ref().and_then(|playlist| playlist.number.map(|number| format!("{number:0width$} - ", width = playlist.digits.clamp(1, 5) as usize)));
    let file = save_media(&produced, &folder, prefix.as_deref()).map_err(|e| format!("Не удалось сохранить файл. {e}"))?;
    let mut result = DownloadResult {
        file,
        kind: plan.kind,
        quality: Some(probe.summary()),
        subtitle: None,
        recognized: false,
        warning: None,
        cancelled: false,
    };
    let saved = if plan.kind == "audio" { "Аудио сохранено." } else { "Видео сохранено." };

    if let Some(captions) = request.captions {
        let attempt = fetch_captions(tools, &info_path, &info, &staging, captions.language, &report);
        if let Err(error) = &attempt {
            diagnostics::log("captions.error", error);
        }
        let cancelled_note = "Субтитры не созданы: загрузка отменена, файл сохранён.";
        match attempt {
            Err(error) if cancel::is_cancel_error(&error) => {
                result.cancelled = true;
                notes.push(cancelled_note.into());
            }
            Ok(Some((file, language))) => match save_subtitle(&file, &result.file, &language) {
                Ok(file) => result.subtitle = Some(file),
                Err(e) => notes.push(format!("{saved} Не удалось сохранить субтитры. {e}")),
            },
            Ok(None) | Err(_) if captions.recognize => match recognize(&result.file, tools, &staging, &report) {
                Ok(Some(file)) => {
                    result.subtitle = Some(file);
                    result.recognized = true;
                }
                Err(error) if cancel::is_cancel_error(&error) => {
                    result.cancelled = true;
                    notes.push(cancelled_note.into());
                }
                Ok(None) => notes.push(format!("{saved} Whisper не нашёл разборчивой речи.")),
                Err(e) => notes.push(format!("{saved} {e}")),
            },
            Ok(None) => notes.push(format!("{saved} Субтитров на выбранном языке нет.")),
            Err(e) => notes.push(format!("{saved} {e}")),
        }
    }
    if !notes.is_empty() {
        result.warning = Some(notes.join(" "));
    }
    Ok(result)
}

fn save_file(source: &Path, target: &Path) -> io::Result<()> {
    match fs::hard_link(source, target) {
        Ok(()) => return Ok(()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Err(e),
        Err(_) => {}
    }
    let mut temporary = NamedTempFile::new_in(target.parent().expect("output directory"))?;
    io::copy(&mut File::open(source)?, temporary.as_file_mut())?;
    temporary.as_file().sync_all()?;
    temporary.persist_noclobber(target).map_err(|e| e.error)?;
    Ok(())
}

/// Copies the finished file next to existing ones without replacing anything: "Name (2).mp4".
fn save_media(source: &Path, destination: &Path, prefix: Option<&str>) -> io::Result<PathBuf> {
    let stem = source.file_stem().expect("staged filename");
    let extension = source.extension().unwrap_or_default();
    for index in 1..=999 {
        let mut name = OsString::from(prefix.unwrap_or_default());
        name.push(stem);
        if index > 1 {
            name.push(format!(" ({index})"));
        }
        name.push(".");
        name.push(extension);
        let target = destination.join(name);
        match save_file(source, &target) {
            Ok(()) => return Ok(target),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other("Слишком много файлов с одинаковым именем."))
}

fn save_subtitle(source: &Path, media: &Path, language: &str) -> io::Result<PathBuf> {
    let suffix: String = language.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
    for index in 1..=999 {
        let mut extension = suffix.clone();
        if index > 1 {
            extension.push_str(&format!(".{index}"));
        }
        extension.push_str(".srt");
        let target = media.with_extension(extension);
        match save_file(source, &target) {
            Ok(()) => return Ok(target),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other("Слишком много файлов субтитров с одинаковым именем."))
}


fn subtitle_track(info: &Value, requested: CaptionLanguage) -> Option<(&str, bool)> {
    let preferred = match requested {
        CaptionLanguage::Russian => "ru",
        CaptionLanguage::English => "en",
        CaptionLanguage::Original => info["language"]
            .as_str()
            .or_else(|| {
                info["requested_downloads"]
                    .as_array()?
                    .iter()
                    .find_map(|format| format["language"].as_str())
            })
            .or_else(|| {
                info["automatic_captions"]
                    .as_object()?
                    .keys()
                    .find_map(|tag| tag.strip_suffix("-orig"))
            })?,
    };
    let primary = preferred.split(['-', '_']).next()?;
    if primary.is_empty() || primary == "und" {
        return None;
    }
    for (field, generated) in [("subtitles", false), ("automatic_captions", true)] {
        let Some(tracks) = info[field].as_object() else {
            continue;
        };
        let matching = tracks.iter().filter(|(tag, entries)| {
            tag.split(['-', '_'])
                .next()
                .is_some_and(|part| part.eq_ignore_ascii_case(primary))
                && entries.as_array().is_some_and(|items| !items.is_empty())
        });
        if let Some((tag, _)) = matching.min_by_key(|(tag, _)| {
            if tag.ends_with("-orig") {
                0
            } else if tag.eq_ignore_ascii_case(preferred) {
                1
            } else {
                2
            }
        }) {
            return Some((tag, generated));
        }
    }
    None
}

fn fetch_captions(
    tools: &Tools,
    info_path: &Path,
    info: &Value,
    staging: &TempDir,
    language: CaptionLanguage,
    report: &impl Fn(&'static str, Option<u8>),
) -> Result<Option<(PathBuf, String)>, String> {
    report("captions", None);
    let Some((tag, generated)) = subtitle_track(info, language) else {
        diagnostics::log("captions.none", format!("language={language:?}"));
        return Ok(None);
    };
    diagnostics::log("captions.track", format!("{tag}; automatic={generated}"));
    let selector = format!("^{}$", regex::escape(tag));
    let mut arguments = tools.yt_args()?;
    append_path(&mut arguments, "--load-info-json", info_path);
    arguments.extend(args([
        "--skip-download",
        if generated { "--write-auto-subs" } else { "--write-subs" },
        "--sub-langs",
        &selector,
        "--sub-format",
        "srt/vtt/best",
        "--convert-subs",
        "srt",
    ]));
    append_path(&mut arguments, "--paths", staging.path());
    arguments.extend(args(["--output", "captions.%(ext)s"]));
    run(&tools.yt_dlp, &arguments, ("скачивание субтитров", "Не удалось скачать субтитры"), |_| {})?;
    let subtitle = fs::read_dir(staging.path())
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| {
            path.extension() == Some(OsStr::new("srt"))
                && path.file_name().is_some_and(|name| name.to_string_lossy().starts_with("captions."))
                && path.metadata().is_ok_and(|info| info.len() > 0)
        });
    Ok(subtitle.map(|file| (file, tag.to_owned())))
}

fn recognize(media: &Path, tools: &Tools, staging: &TempDir, report: &impl Fn(&'static str, Option<u8>)) -> Result<Option<PathBuf>, String> {
    if !tools.whisper.is_file() {
        return Err("В установке Little Alexey отсутствует Whisper.".into());
    }
    report("audio", None);
    let audio = staging.path().join("speech.wav");
    let mut ffmpeg = args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
    append_path(&mut ffmpeg, "-i", media);
    ffmpeg.extend(args(["-map", "0:a:0", "-vn", "-ac", "1", "-ar", "16000", "-c:a", "pcm_s16le"]));
    ffmpeg.push(audio.as_os_str().to_os_string());
    run(&tools.ffmpeg, &ffmpeg, ("подготовка звука", "Не удалось подготовить звук для Whisper"), |_| {})?;

    let model = model::ensure(&tools.model_dir, &tools.bundled_model_dir, |percent| report("model", percent))?;
    report("recognizing", None);
    let output_prefix = staging.path().join("recognized");
    let mut whisper = args(["--no-gpu", "--language", "auto", "--output-srt", "--no-prints"]);
    append_path(&mut whisper, "--model", &model);
    append_path(&mut whisper, "--file", &audio);
    append_path(&mut whisper, "--output-file", &output_prefix);
    // Quiet: whisper's stderr is written to the journal only on failure, recognised text is never logged.
    run_quiet(&tools.whisper, &whisper, ("распознавание речи", "Не удалось распознать речь"), |_| {})?;
    let srt = output_prefix.with_extension("srt");
    if !srt.metadata().is_ok_and(|info| info.len() > 0) {
        diagnostics::log("speech.empty", "Whisper не нашёл речи");
        return Ok(None);
    }
    diagnostics::log("speech.ready", "SRT распознан");
    save_subtitle(&srt, media, "speech").map(Some).map_err(|e| format!("Не удалось сохранить распознанные субтитры. {e}"))
}

/// Speech recognition of a local media file, as a download does it (for the built-in check).
/// Returns the saved .srt next to the file, or None when Whisper found no speech.
pub fn recognize_file(media: &Path, tools: &Tools) -> Result<Option<PathBuf>, String> {
    let staging = tempfile::Builder::new().prefix(".little-alexey-speech-").tempdir().map_err(|e| e.to_string())?;
    recognize(media, tools, &staging, &|_, _| {})
}

/// Description of an Instagram post, exactly as published. Nothing is downloaded or logged.
pub fn instagram_caption(value: &str, tools: &Tools) -> Result<String, String> {
    let url = validate_url(value)?;
    if site_name(&url) != "Instagram" {
        return Err("Текст можно скопировать только из публикации Instagram.".into());
    }
    let mut arguments = tools.yt_args()?;
    arguments.extend(args(["--skip-download", "--no-playlist", "--flat-playlist", "-J", "--", url.as_str()]));
    let output = capture(&tools.yt_dlp, &arguments, "текст публикации Instagram", Duration::from_secs(90))
        .map_err(|error| format!("Не удалось получить публикацию. {}", short_error(&error)))?;
    let info = output
        .lines()
        .find(|line| line.starts_with('{'))
        .and_then(|line| serde_json::from_str::<Value>(line).ok())
        .ok_or("Instagram не вернул данные публикации.")?;
    caption_from(&info).ok_or_else(|| "У публикации нет текста или он недоступен без входа в Instagram.".into())
}

fn caption_from(info: &Value) -> Option<String> {
    let text = info["description"].as_str().or_else(|| {
        info["entries"].as_array()?.iter().find_map(|entry| entry["description"].as_str())
    })?;
    (!text.trim().is_empty()).then(|| text.to_owned())
}

/// Text for the window. The full error (with yt-dlp or FFmpeg output) goes only to the journal.
/// Known causes get a plain Russian explanation; nothing is guessed when the output says nothing.
pub fn user_error(error: &str) -> String {
    if cancel::is_cancel_error(error) {
        return cancel::CANCELLED.into();
    }
    let lower = error.to_lowercase();
    let any = |words: &[&str]| words.iter().any(|word| lower.contains(word));
    let ok = "Компоненты Little Alexey в порядке.";
    if any(&["no space left", "errno 28", "os error 112", "os error 39", "недостаточно места"]) {
        return "Недостаточно места на диске. Освободи место или выбери другую папку.".into();
    }
    if any(&["нет доступа к папке", "permission denied", "access is denied", "os error 5)"]) {
        return "Нет доступа к папке сохранения. Выбери другую папку.".into();
    }
    // Messages of Little Alexey's Pinterest plugin are already in Russian.
    if any(&["не отдаёт этот пин"]) {
        return "Pinterest не отдаёт этот пин без входа в аккаунт: он скрыт, удалён или доступен только по подписке.".into();
    }
    // A known unsupported Pinterest carousel (0.6.1): a short message in the interface; the technical
    // reason stays in the journal (download.error, post.inspect_warning). Other Pinterest errors keep theirs.
    if any(&["в этом пине нет видео"]) {
        return "Пока не работает".into();
    }
    // The system proxy (yt-dlp's wording), never bypassed.
    if any(&["unable to connect to proxy", "proxyerror", "proxy error", "tunnel connection failed", "socks5 proxy", "socksproxy", "sockshttpsconnection", "error connecting to socks"]) {
        return format!("Системный прокси или VPN не отвечает или отказал в соединении. Запусти VPN-клиент или отключи прокси в настройках Windows: в обход настроенного прокси Little Alexey не подключается. {ok}");
    }
    // VK Video (yt-dlp's vk extractor; VK's own messages come in Russian).
    if any(&["only available for registered users"]) {
        return format!("VK показывает это видео только после входа в аккаунт. {ok}");
    }
    if any(&["temporarily unavailable", "видео временно недоступно"]) {
        return "Видео временно недоступно на площадке. Попробуй позже.".into();
    }
    if any(&["has been deleted", "does not exist", "author has been blocked", "not available in your region", "removed from public access", "access denied to video", "видеозапись недоступна", "видео недоступно", "видеозапись удалена", "видео удалено", "доступ запрещён", "доступ к видео ограничен", "видеозапись была изъята"]) {
        return "Видео удалено, скрыто автором или недоступно (ограничение доступа или региона).".into();
    }
    if any(&["drm protected", "drm-protected", "is drm"]) {
        return "Видео защищено DRM. Такие видео Little Alexey не скачивает.".into();
    }
    // Little Alexey's own sentences about posts pass unchanged.
    for own in ["Этот элемент публикации — фото, а не видео.", "В публикации нет видео: только фотографии.", "В этом элементе публикации нет видео.", "В публикации нет видео.", "Источник не отдал ни одного видеоформата"] {
        if error.contains(own) {
            return error.trim().trim_start_matches("ERROR:").trim().to_owned();
        }
    }
    // Instagram's own text for a post without video.
    if any(&["there is no video in this post"]) {
        return "В публикации нет видео: только фотографии.".into();
    }
    // yt-dlp found the video but no format: deleted, private, restricted or blocked for this connection.
    // Never described as photos (0.7.0 regression found by the Windows LIVE test LIVE-YT-09).
    if any(&["no video formats found"]) {
        return "Источник не отдал ни одного видеоформата: видео недоступно, удалено или ограничено площадкой.".into();
    }
    if any(&["empty media response", "exceeded the rate-limit", "redirected to the login page"]) {
        return format!("Instagram не отдал публикацию без входа в аккаунт: она закрыта, удалена или Instagram временно ограничил анонимные запросы. {ok} Повтори позже.");
    }
    if any(&["this live event will begin", "premieres in", "will begin in a few moments"]) {
        return "Трансляция или премьера ещё не началась. Повтори после её начала и окончания.".into();
    }
    if any(&["requested format is not available"]) {
        return "У источника нет подходящего формата. Выбери другой формат или качество.".into();
    }
    if any(&["winerror 32", "being used by another process", "os error 32"]) {
        return "Файл занят другой программой. Закрой её и повтори.".into();
    }
    if any(&["unsupported url"]) {
        return "По этой ссылке нет видео, которое умеет скачивать Little Alexey: открой само видео или клип и скопируй ссылку на него.".into();
    }
    if any(&["confirm you", "not a bot"]) {
        return format!("YouTube запросил подтверждение, что запрос не от бота. Это ограничение площадки для текущего подключения. {ok} Попробуй позже или с другим подключением.");
    }
    if any(&["video unavailable", "has been removed", "private video", "video is private", "members-only", "members only", "confirm your age", "age-restricted", "age restricted", "not available in your country", "this content isn't available", "this video is not available", "copyright", "has been terminated"]) {
        return "Видео удалено, скрыто автором или недоступно (ограничение по возрасту, региону или подписке).".into();
    }
    if any(&["login required", "requested content is not available", "log in to", "sign in to"]) {
        return format!("Публикация недоступна без входа в аккаунт, удалена или площадка временно ограничила запросы. {ok}");
    }
    if any(&["http error 429", "too many requests"]) {
        return format!("Площадка временно ограничила число запросов. {ok} Повтори позже.");
    }
    if any(&["getaddrinfo failed", "errno 11001", "errno 11004", "name or service not known", "failed to resolve", "nodename nor servname", "temporary failure in name resolution"]) {
        return format!("Не удалось найти сервер площадки (ошибка DNS). {ok} Проверь подключение к интернету.");
    }
    if any(&["network is unreachable", "errno 10051", "errno 10065", "errno 101]", "no route to host"]) {
        return "Нет подключения к интернету.".into();
    }
    if any(&["certificate_verify_failed", "certificate verify failed", "sslerror", "ssl:", "[ssl", "tlsv1"]) {
        return format!("Не удалось установить защищённое соединение с площадкой (TLS, сертификат). {ok}");
    }
    if any(&["timed out", "timeout"]) {
        return format!("Площадка слишком долго не отвечает. {ok} Повтори позже.");
    }
    if any(&["connection reset", "remote end closed", "connectionreseterror", "incompleteread", "errno 10054", "connection aborted", "connection broken"]) {
        return "Соединение с площадкой прервалось. Повтори загрузку.".into();
    }
    if any(&["http error 403", "forbidden"]) {
        return format!("Площадка отказала в доступе (HTTP 403). {ok} Попробуй позже или с другим подключением.");
    }
    if any(&["http error 404"]) {
        return "Видео не найдено: ссылка устарела или публикация удалена.".into();
    }
    if any(&["unable to download webpage", "connection refused", "errno 10061", "http error 5"]) {
        return format!("Площадка недоступна с этого подключения. {ok}");
    }
    let raw = any(&["error:", "warning:", "traceback", "yt-dlp", "ffmpeg", "whisper", "os error", "errno", "код "]);
    if !raw {
        return error.to_owned();
    }
    let prefix = error.split(". ").next().unwrap_or(error).trim_end_matches('.');
    format!("{prefix}. Подробности записаны в журнал.")
}

/// Last meaningful line of yt-dlp's error output.
pub(crate) fn short_error(error: &str) -> String {
    let parts: Vec<&str> = error.split(" | ").flat_map(str::lines).collect();
    parts
        .into_iter()
        .rev()
        .find(|line| line.contains("ERROR"))
        .map(|line| line.trim().trim_start_matches("ERROR:").trim().to_owned())
        .unwrap_or_else(|| error.chars().take(300).collect())
}


#[cfg(test)]
mod tests {

    // ---- 0.6.1 TEST-03: quality note follows the real file (Pinterest reported the original size) ----

    fn probe_class(width: u64, height: u64) -> Option<u32> {
        media::parse_probe(&serde_json::json!({"streams": [{"codec_type": "video", "codec_name": "h264", "width": width, "height": height}]}), std::path::Path::new("a.mp4")).class
    }

    #[test]
    fn quality_note_uses_the_real_file_for_horizontal_video() {
        // real_quality_notes writes to the journal: do not mix into tests that read it.
        let _serial = diagnostics::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        // The case from the log: plan class 1054 (original 1833x1054), file 720x414.
        let notes = vec!["Качество 1080p недоступно, сохранено 1054p.".to_string()];
        let notes = real_quality_notes(notes, 1080, Limit::Strict, Some(1054), probe_class(720, 414));
        assert_eq!(notes, vec!["Качество 1080p недоступно, сохранено 414p.".to_string()]);
    }

    #[test]
    fn quality_note_uses_the_real_file_for_vertical_video() {
        // real_quality_notes writes to the journal: do not mix into tests that read it.
        let _serial = diagnostics::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        // Real pin: embed 1080x1350 (class 1080, no note before), file 720x900.
        let notes = real_quality_notes(Vec::new(), 1080, Limit::Strict, Some(1080), probe_class(720, 900));
        assert_eq!(notes, vec!["Качество 1080p недоступно, сохранено 720p.".to_string()]);
        // A real 1080x1920 file is 1080p: no note.
        assert!(real_quality_notes(Vec::new(), 1080, Limit::Strict, Some(1080), probe_class(1080, 1920)).is_empty());
    }

    #[test]
    fn quality_note_uses_the_real_file_for_square_video() {
        // real_quality_notes writes to the journal: do not mix into tests that read it.
        let _serial = diagnostics::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        // Real pin: embed 2160x2160, file 720x720; the user asked for 4K with «не выше».
        assert!(formats::quality_note(2160, Limit::Prefer, 2160).is_none(), "no note was planned");
        let notes = real_quality_notes(Vec::new(), 2160, Limit::Prefer, Some(2160), probe_class(720, 720));
        assert_eq!(notes, vec!["Качество 2160p недоступно, сохранено 720p.".to_string()]);
        assert!(real_quality_notes(Vec::new(), 720, Limit::Strict, Some(720), probe_class(720, 720)).is_empty());
    }

    #[test]
    fn quality_note_keeps_other_notes_and_their_order() {
        // real_quality_notes writes to the journal: do not mix into tests that read it.
        let _serial = diagnostics::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let notes = vec![
            "Видео сохранено в HDR, как у источника.".to_string(),
            "Качество 1080p недоступно, сохранено 1054p.".to_string(),
            "Для MOV видео перекодируется, это займёт время.".to_string(),
        ];
        let notes = real_quality_notes(notes, 1080, Limit::Prefer, Some(1054), probe_class(720, 414));
        assert_eq!(notes, vec![
            "Видео сохранено в HDR, как у источника.".to_string(),
            "Качество 1080p недоступно, сохранено 414p.".to_string(),
            "Для MOV видео перекодируется, это займёт время.".to_string(),
        ]);
    }

    #[test]
    fn quality_note_is_unchanged_when_metadata_was_right_or_file_is_unknown() {
        // real_quality_notes writes to the journal: do not mix into tests that read it.
        let _serial = diagnostics::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let notes = vec!["Качество 1080p недоступно, сохранено 720p.".to_string()];
        assert_eq!(real_quality_notes(notes.clone(), 1080, Limit::Strict, Some(720), probe_class(1280, 720)), notes);
        assert_eq!(real_quality_notes(notes.clone(), 1080, Limit::Strict, Some(720), None), notes);
    }

    #[test]
    fn quality_note_is_not_doubled_when_strict_file_is_larger() {
        // real_quality_notes writes to the journal: do not mix into tests that read it.
        let _serial = diagnostics::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        // Strict and a larger file already get «Источник не сообщил размеры кадра заранее».
        let notes = vec!["Источник не сообщил размеры кадра заранее, сохранено 1440p.".to_string()];
        assert_eq!(real_quality_notes(notes.clone(), 1080, Limit::Strict, Some(1080), probe_class(2560, 1440)), notes);
    }

    #[test]
    fn served_pinterest_sizes_give_the_right_plan() {
        // After the plugin fix V_720P carries 720x414, so the HLS variant with a real 720p frame is chosen.
        let info = serde_json::json!({"formats": [
            {"format_id": "V_720P", "url": "https://v1.pinimg.com/a_720w.mp4", "ext": "mp4", "width": 720, "height": 414, "vcodec": "h264", "acodec": "aac"},
            {"format_id": "V_HLSV4-1500", "url": "https://v1.pinimg.com/a.m3u8", "ext": "mp4", "width": 1252, "height": 720, "vcodec": "avc1.64001f", "acodec": "mp4a.40.2"}
        ]});
        let list = formats::formats(&info);
        let plan = formats::plan_video(&list, Container::Mp4, Some(1080), Limit::Strict, false).unwrap();
        assert_eq!(plan.video.id, "V_HLSV4-1500");
        assert_eq!(plan.class, Some(720));
        // Vertical and square variants are classified by the short side as well.
        for (width, height, class) in [(720, 900, 720), (720, 720, 720), (720, 414, 414)] {
            let info = serde_json::json!({"formats": [{"format_id": "V_720P", "url": "u", "ext": "mp4", "width": width, "height": height, "vcodec": "h264", "acodec": "aac"}]});
            let plan = formats::plan_video(&formats::formats(&info), Container::Mp4, Some(1080), Limit::Strict, false).unwrap();
            assert_eq!(plan.class, Some(class));
            assert_eq!(probe_class(width, height), Some(class));
        }
    }

    use super::*;
    use serde_json::json;

    #[test]
    fn ytdlp_gets_only_little_alexeys_plugins() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("tools");
        for (folder, name) in [("yt-dlp", "yt-dlp"), ("ffmpeg", "ffmpeg"), ("deno", "deno")] {
            fs::create_dir_all(root.join(folder)).unwrap();
            fs::write(root.join(folder).join(format!("{name}{}", std::env::consts::EXE_SUFFIX)), b"x").unwrap();
        }
        let tools = Tools::from_bundle(&root, dir.path().join("models"));
        let text = |tools: &Tools| tools.yt_args().unwrap().iter().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>();
        let without = text(&tools);
        assert!(without.contains(&"--no-plugin-dirs".to_owned()) && !without.contains(&"--plugin-dirs".to_owned()));
        fs::create_dir_all(dir.path().join("ytdlp-plugins")).unwrap();
        let with = text(&tools);
        let at = with.iter().position(|a| a == "--plugin-dirs").expect("plugin dir passed");
        assert!(with[at + 1].ends_with("ytdlp-plugins"));
        assert!(with.iter().position(|a| a == "--no-plugin-dirs").unwrap() < at, "user plugins are cleared first");
    }

    #[test]
    fn errors_for_the_window_are_plain_and_hide_tool_output() {
        let removed = user_error("Не удалось получить сведения о видео. ERROR: [youtube] abc: Video unavailable. This video has been removed by the uploader");
        assert!(removed.starts_with("Видео удалено"), "{removed}");
        let bot = user_error("Не удалось получить сведения о видео. ERROR: [youtube] abc: Sign in to confirm you’re not a bot.");
        assert!(bot.contains("не от бота") && bot.contains("Компоненты"), "{bot}");
        let dns = user_error("Не удалось получить сведения о видео. ERROR: Unable to download webpage: <urlopen error [Errno 11001] getaddrinfo failed>");
        assert!(dns.contains("DNS"), "{dns}");
        assert!(user_error("x. ERROR: HTTP Error 429: Too Many Requests").contains("ограничила число запросов"));
        // VK Video, as yt-dlp 2026.12.12 reports it.
        assert!(user_error("x. ERROR: [vk] -1_2: This video is only available for registered users. Use --cookies-from-browser or --cookies for the authentication.").starts_with("VK показывает это видео только после входа"));
        assert!(user_error("x. ERROR: [vk] -1_2: Video -1_2 is no longer available, because it has been deleted.").starts_with("Видео удалено"));
        assert!(user_error("x. ERROR: [vk] -1_2: Video -1_2 is temporarily unavailable.").starts_with("Видео временно недоступно"));
        assert!(user_error("x. ERROR: [vk] -1_2: Видеозапись недоступна").starts_with("Видео удалено"));
        assert!(user_error("x. ERROR: Unsupported URL: https://vk.com/id1").starts_with("По этой ссылке нет видео"));
        assert!(user_error("x. ERROR: Unable to download webpage: ('Unable to connect to proxy', ConnectionRefusedError(10061))").starts_with("Системный прокси или VPN не отвечает"));
        assert!(user_error("x. ERROR: [SSL: CERTIFICATE_VERIFY_FAILED] certificate verify failed").contains("TLS"));
        assert!(user_error("x. ERROR: Read timed out.").contains("долго не отвечает"));
        assert!(user_error("x. ERROR: ('Connection aborted.', ConnectionResetError(10054))").contains("прервалось"));
        assert!(user_error("Не удалось сохранить файл. [Errno 28] No space left on device").starts_with("Недостаточно места"));
        let instagram = user_error("Не удалось получить публикацию. ERROR: [Instagram] abc: Requested content is not available, rate-limit reached or login required");
        assert!(instagram.contains("без входа"), "{instagram}");
        let unknown = user_error("Не удалось объединить видео и звук. ffmpeg.exe: Invalid data found when processing input");
        assert_eq!(unknown, "Не удалось объединить видео и звук. Подробности записаны в журнал.");
        assert_eq!(user_error("Выбери существующую папку сохранения."), "Выбери существующую папку сохранения.");
        assert!(user_error("Не удалось получить сведения о видео. ERROR: [Pinterest+little_alexey] 1: Pinterest не отдаёт этот пин без входа в аккаунт (пин скрыт или удалён)").starts_with("Pinterest не отдаёт этот пин"));
        assert_eq!(user_error("x. ERROR: [Pinterest+little_alexey] 1: В этом пине нет видео в открытых данных Pinterest: это изображение или карусель"), "Пока не работает");
        // Only the known carousel case gets the short message; other Pinterest problems keep their own.
        assert_ne!(user_error("Не удалось получить сведения о видео. ERROR: [Pinterest] 1: HTTP Error 404: Not Found"), "Пока не работает");
        assert_ne!(user_error("Не удалось получить сведения о видео. ERROR: [Pinterest+little_alexey] 1: Unable to download webpage: timed out"), "Пока не работает");
    }

    #[test]
    fn only_supported_web_urls_are_accepted() {
        for url in [
            "https://youtu.be/example",
            "https://m.youtube.com/watch?v=example",
            "https://www.instagram.com/reel/example/",
            "https://pin.it/example",
            "https://www.pinterest.com/pin/123/",
            "https://ru.pinterest.com/pin/373939575332263872/",
            "https://www.pinterest.de/pin/123/",
            "https://pinterest.co.uk/pin/123/",
            "https://vkvideo.ru/video-12345_456239017",
            "https://vk.com/video-12345_456239017",
            "https://vk.ru/video-12345_456239017",
            "https://m.vk.com/clip-12345_456239017",
            "https://vk.com/videos-77521?z=video-77521_162222515%2Fclub77521",
        ] {
            assert!(validate_url(url).is_ok(), "{url}");
        }
        for url in [
            "file:///C:/Users/test/example.mp4",
            "https://www.youtube.com.example.org/video",
            "https://notyoutube.com/video",
            "https://example.org@www.youtube.com/video",
            "https://www.youtube.com:8080/video",
            "https://notvk.com/video-1_2",
            "https://pinterest.example.org/pin/1/",
            "https://notpinterest.com/pin/1/",
            "https://vk.com.example.org/video-1_2",
        ] {
            assert!(validate_url(url).is_err(), "{url}");
        }
    }

    #[test]
    fn captions_prefer_manual_track_and_respect_language() {
        let metadata = json!({
            "language": "en-US",
            "subtitles": { "en": [{"ext": "srt"}], "ru-RU": [{"ext": "vtt"}] },
            "automatic_captions": {
                "ru": [{"ext": "vtt"}], "en-orig": [{"ext": "vtt"}], "de": [{"ext": "srt"}]
            }
        });
        assert_eq!(
            subtitle_track(&metadata, CaptionLanguage::Original),
            Some(("en", false))
        );
        assert_eq!(
            subtitle_track(&metadata, CaptionLanguage::Russian),
            Some(("ru-RU", false))
        );
        let metadata = json!({
            "automatic_captions": { "fr": [{"ext": "vtt"}], "en-orig": [{"ext": "vtt"}] }
        });
        assert_eq!(
            subtitle_track(&metadata, CaptionLanguage::Original),
            Some(("en-orig", true))
        );
        assert_eq!(subtitle_track(&metadata, CaptionLanguage::Russian), None);
    }

    #[test]
    fn saving_duplicate_names_keeps_original_video_and_subtitles() {
        let destination = tempfile::tempdir().unwrap();
        let staging = tempfile::tempdir_in(destination.path()).unwrap();
        let video = staging.path().join("Видео.mp4");
        let srt = staging.path().join("track.srt");
        fs::write(&video, b"mp4").unwrap();
        fs::write(&srt, b"srt").unwrap();
        let first = save_media(&video, destination.path(), None).unwrap();
        let second = save_media(&video, destination.path(), None).unwrap();
        assert_eq!(first, destination.path().join("Видео.mp4"));
        assert_eq!(second, destination.path().join("Видео (2).mp4"));
        assert_eq!(
            save_subtitle(&srt, &second, "ru-RU").unwrap(),
            destination.path().join("Видео (2).ru-RU.srt")
        );
        assert_eq!(
            save_subtitle(&srt, &second, "ru-RU").unwrap(),
            destination.path().join("Видео (2).ru-RU.2.srt")
        );
        assert_eq!(fs::read(first).unwrap(), b"mp4");
    }

    #[test]
    fn playlist_files_get_a_number_and_a_safe_folder() {
        let destination = tempfile::tempdir().unwrap();
        let staging = tempfile::tempdir_in(destination.path()).unwrap();
        let audio = staging.path().join("Песня [id].mp3");
        fs::write(&audio, b"mp3").unwrap();
        assert_eq!(save_media(&audio, destination.path(), Some("07 - ")).unwrap(), destination.path().join("07 - Песня [id].mp3"));
        assert_eq!(save_media(&audio, destination.path(), Some("07 - ")).unwrap(), destination.path().join("07 - Песня [id] (2).mp3"));
        assert_eq!(safe_folder_name("Лучшее: 2026 / часть 1?").as_deref(), Some("Лучшее 2026 часть 1"));
        assert_eq!(safe_folder_name("name. . ").as_deref(), Some("name"));
        assert!(safe_folder_name("CON").is_none());
        assert!(safe_folder_name("com1.txt").is_none());
        assert!(safe_folder_name("..").is_none());
        assert!(safe_folder_name("  ").is_none());
        let request = DownloadRequest {
            url: "https://youtu.be/x".into(),
            directory: destination.path().to_owned(),
            output: Output::Audio { format: AudioFormat::Mp3, bitrate: Some(192) },
            captions: None,
            playlist: Some(PlaylistTarget { folder: Some("../../evil".into()), number: Some(1), digits: 2 }),
            item: None,
        };
        let folder = super::destination(&request).unwrap();
        assert_eq!(folder, destination.path().join(".. .. evil"));
        assert!(folder.starts_with(destination.path()));
    }

    #[test]
    fn requests_from_the_window_are_parsed() {
        let video: DownloadRequest = serde_json::from_value(json!({
            "url": "https://youtu.be/x", "directory": "C:/Downloads",
            "output": {"kind": "video", "container": "mov", "quality": 2160, "limit": "prefer"},
            "captions": {"language": "original", "recognize": true}
        })).unwrap();
        assert!(matches!(video.output, Output::Video { container: Container::Mov, quality: Some(2160), limit: Limit::Prefer, hdr: false }));
        let audio: DownloadRequest = serde_json::from_value(json!({
            "url": "https://youtu.be/x", "directory": "C:/Downloads",
            "output": {"kind": "audio", "format": "ogg", "bitrate": null}, "captions": null,
            "playlist": {"folder": "Мой плейлист", "number": 12, "digits": 3}
        })).unwrap();
        assert!(matches!(audio.output, Output::Audio { format: AudioFormat::Ogg, bitrate: None }));
    }

    #[test]
    fn audio_plans_pass_supported_ytdlp_values() {
        let info = json!({"formats": [
            {"format_id": "140", "ext": "m4a", "vcodec": "none", "acodec": "mp4a.40.2", "abr": 129.0},
            {"format_id": "251", "ext": "webm", "vcodec": "none", "acodec": "opus", "abr": 135.0}
        ]});
        let strings = |plan: &Plan| plan.arguments.iter().map(|value| value.to_string_lossy().into_owned()).collect::<Vec<_>>();
        let mp3 = plan(&info, Output::Audio { format: AudioFormat::Mp3, bitrate: Some(192) }).unwrap();
        assert_eq!(strings(&mp3), ["-x", "--audio-format", "mp3", "--audio-quality", "192K"]);
        assert_eq!(mp3.selector, "251");
        let ogg = plan(&info, Output::Audio { format: AudioFormat::Ogg, bitrate: None }).unwrap();
        assert_eq!(strings(&ogg), ["-x", "--audio-format", "vorbis", "--audio-quality", "0"]);
        assert_eq!(ogg.expected, ["ogg"]);
        let flac = plan(&info, Output::Audio { format: AudioFormat::Flac, bitrate: Some(320) }).unwrap();
        assert_eq!(strings(&flac), ["-x", "--audio-format", "flac"], "no bitrate for lossless");
        assert!(flac.notes[0].contains("не повышается"));
        let opus = plan(&info, Output::Audio { format: AudioFormat::Opus, bitrate: Some(128) }).unwrap();
        assert!(opus.notes[0].contains("без перекодирования"));
        let original = plan(&info, Output::Audio { format: AudioFormat::Original, bitrate: None }).unwrap();
        assert_eq!(strings(&original), ["-x", "--audio-format", "best"]);
    }

    #[test]
    fn video_plans_merge_into_the_chosen_container_or_mkv_for_conversion() {
        let info = json!({"duration": 60.0, "formats": [
            {"format_id": "140", "ext": "m4a", "vcodec": "none", "acodec": "mp4a.40.2", "abr": 129.0},
            {"format_id": "315", "ext": "webm", "vcodec": "vp09.00.51.08", "acodec": "none", "width": 3840, "height": 2160, "fps": 60.0}
        ]});
        let video = |container| Output::Video { container, quality: None, limit: Limit::Strict, hdr: false };
        let mp4 = plan(&info, video(Container::Mp4)).unwrap();
        assert!(mp4.convert.is_none());
        assert_eq!(mp4.expected, ["mp4"]);
        let mov = plan(&info, video(Container::Mov)).unwrap();
        assert!(mov.convert.is_some_and(|conversion| conversion.encode_video && !conversion.encode_audio));
        assert_eq!(mov.expected, ["mkv"]);
        let original = plan(&info, video(Container::Original)).unwrap();
        assert!(original.arguments.is_empty());
    }

    #[test]
    fn instagram_caption_is_taken_verbatim_or_refused() {
        let text = "Первая строка 🎬\n\n#хештег #reel";
        assert_eq!(caption_from(&json!({"title": "Video by someone", "description": text})).as_deref(), Some(text));
        assert_eq!(caption_from(&json!({"_type": "playlist", "entries": [{"description": "из карусели"}]})).as_deref(), Some("из карусели"));
        assert!(caption_from(&json!({"title": "Video by someone"})).is_none(), "the title is not a caption");
        assert!(caption_from(&json!({"description": "  \n "})).is_none());
        assert_eq!(short_error("yt-dlp.exe завершился с ошибкой (код 1). WARNING: x | ERROR: [Instagram] abc: Requested content is not available"), "[Instagram] abc: Requested content is not available");
    }

    #[test]
    fn disk_errors_are_explained() {
        assert!(friendly("ERROR: unable to write data: [Errno 28] No space left on device".into()).starts_with("Недостаточно места"));
        assert!(friendly("There is not enough space on the disk. (os error 112)".into()).starts_with("Недостаточно места"));
        assert_eq!(friendly("other".into()), "other");
    }

    #[cfg(unix)]
    /// 0.7.0 FIXTURE: an Instagram carousel [photo, video, photo, video] through the real pipeline with
    /// a stand-in yt-dlp that follows yt-dlp 2026.12.12's rules: `--playlist-items` counts photos,
    /// and a photo without `--ignore-no-formats-error` stops it with «No video formats found!».
    #[cfg(unix)]
    #[test]
    fn instagram_carousel_every_video_once_with_stand_in_programs() {
        use std::os::unix::fs::PermissionsExt;
        let bin = tempfile::tempdir().unwrap();
        let log = bin.path().join("calls.log");
        let write = |name: &str, body: &str| {
            let path = bin.path().join(name);
            fs::write(&path, format!("#!/usr/bin/env python3\nimport sys, json, os\nLOG = {:?}\n{body}", log.to_string_lossy())).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        };
        write("yt-dlp", r#"
a = sys.argv[1:]
open(LOG, "a").write("yt-dlp " + json.dumps(a, ensure_ascii=False) + "\n")
def opt(name):
    return a[a.index(name) + 1] if name in a else None
items = [None, ("1", True), ("2", False), ("3", True), ("4", False)]
if "-J" in a:
    spec = opt("--playlist-items") or "1:"
    lo, _, hi = spec.partition(":")
    lo = int(lo or 1); hi = int(hi) if hi else (lo if ":" not in spec else 99)
    picked = [i for i in range(1, 5) if lo <= i <= hi]
    entries = []
    for i in picked:
        photo = items[i][1]
        if photo and "--ignore-no-formats-error" not in a:
            sys.stderr.write("ERROR: [Instagram] 370000000000000000%d: No video formats found!\n" % i)
            print(json.dumps({"_type": "playlist", "entries": [None]}))
            sys.exit(1)
        e = {"id": "370000000000000000%d" % i, "title": "Video by petertarka", "playlist_index": i,
             "formats": [] if photo else [{"format_id": "dash-%d" % i, "ext": "mp4", "vcodec": "avc1.4d401f", "acodec": "mp4a.40.2", "width": 720, "height": 1280, "url": "https://cdn/x.mp4"}]}
        entries.append(e)
    print(json.dumps({"_type": "playlist", "id": "Dg7o2IxFV72", "title": "Post by petertarka", "webpage_url": opt("--") and a[-1], "entries": entries}))
    sys.exit(0)
info = json.load(open(opt("--load-info-json")))
out = os.path.join(opt("--paths"), "%s [%s].mp4" % (info["title"], info["id"]))
print("LA_PROGRESS:%s 100.0%%" % info["formats"][0]["format_id"])
open(out, "wb").write(info["id"].encode())
print("LA_FILE:" + json.dumps(out, ensure_ascii=False))
"#);
        write("ffprobe", r#"
print(json.dumps({"streams": [{"codec_type": "video", "codec_name": "h264", "width": 720, "height": 1280, "avg_frame_rate": "30/1"}, {"codec_type": "audio", "codec_name": "aac"}]}))
"#);
        write("ffmpeg", "sys.exit(1)\n");
        write("deno", "print('deno 2.9.9')\n");
        let tools = Tools {
            yt_dlp: bin.path().join("yt-dlp"),
            ffmpeg: bin.path().join("ffmpeg"),
            deno: bin.path().join("deno"),
            whisper: bin.path().join("whisper-cli"),
            model_dir: bin.path().join("models"),
            bundled_model_dir: bin.path().join("bundled-models"),
            plugins_dir: bin.path().join("ytdlp-plugins"),
        };
        let link = "https://www.instagram.com/petertarka/p/Dg7o2IxFV72/";
        let post = playlist::inspect_post(link, &tools).unwrap().expect("a carousel is a post");
        assert_eq!((post.count, post.videos), (4, 2));
        let out = tempfile::tempdir().unwrap();
        let request = |item: Option<u32>| DownloadRequest {
            url: link.into(),
            directory: out.path().to_owned(),
            output: Output::Video { container: Container::Mp4, quality: None, limit: Limit::default(), hdr: false },
            captions: None,
            playlist: Some(PlaylistTarget { folder: Some(post.title.clone()), number: item, digits: 2 }),
            item,
        };
        let mut files = Vec::new();
        for entry in post.entries.iter().filter(|entry| entry.available) {
            let result = download(request(Some(entry.index)), &tools, |_| {}).unwrap();
            files.push(result.file);
        }
        assert_eq!(files.len(), 2);
        assert_ne!(files[0], files[1]);
        assert_eq!(fs::read(&files[0]).unwrap(), b"3700000000000000002");
        assert_eq!(fs::read(&files[1]).unwrap(), b"3700000000000000004");
        assert!(files[0].file_name().unwrap().to_string_lossy().starts_with("02 - "), "{files:?}");
        // Retrying one item downloads that item only, and never overwrites the first copy.
        let again = download(request(Some(4)), &tools, |_| {}).unwrap();
        assert_ne!(again.file, files[1]);
        assert_eq!(fs::read(&files[1]).unwrap(), b"3700000000000000004");
        // A photo chosen by position and a whole carousel without a choice are refused clearly.
        let photo = download(request(Some(1)), &tools, |_| {}).unwrap_err();
        assert_eq!(user_error(&photo), "Этот элемент публикации — фото, а не видео.");
        let several = download(request(None), &tools, |_| {}).unwrap_err();
        assert!(several.contains("несколько видео"), "{several}");
        // Each download asked yt-dlp for one item only.
        let calls = fs::read_to_string(&log).unwrap();
        let downloads = calls.lines().filter(|line| line.contains("--load-info-json")).count();
        assert_eq!(downloads, 3);
        assert!(calls.lines().filter(|line| line.contains("\"-J\"")).all(|line| line.contains("--ignore-no-formats-error")));
    }

    /// 0.7.x FIXTURE: cancelling a running download with stand-in programs. The stand-in yt-dlp writes a
    /// partial file into the task's staging folder and keeps downloading; the cancel stops it, removes the
    /// staging folder and nothing else, and the next stage never starts. A cancel while subtitles are
    /// fetched keeps the saved video. A new download after a cancel works normally.
    #[cfg(unix)]
    #[test]
    fn cancel_stops_the_task_removes_only_its_partial_files_and_keeps_saved_ones() {
        use std::os::unix::fs::PermissionsExt;
        let bin = tempfile::tempdir().unwrap();
        let log = bin.path().join("calls.log");
        let mode = bin.path().join("mode");
        let write = |name: &str, body: &str| {
            let path = bin.path().join(name);
            fs::write(&path, format!("#!/usr/bin/env python3\nimport sys, json, os, time\nLOG = {:?}\nMODE = {:?}\n{body}", log.to_string_lossy(), mode.to_string_lossy())).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        };
        write("yt-dlp", r#"
a = sys.argv[1:]
open(LOG, "a").write("yt-dlp " + " ".join(x for x in a if x.startswith("--write") or x in ("-J", "--load-info-json")) + "\n")
def opt(name):
    return a[a.index(name) + 1] if name in a else None
m = open(MODE).read().strip()
if "-J" in a:
    print(json.dumps({"id": "abcdefghijk", "title": "Long video", "duration": 7200, "language": "ru",
        "subtitles": {"ru": [{"ext": "vtt", "url": "https://cdn/s.vtt"}]},
        "formats": [{"format_id": "18", "ext": "mp4", "vcodec": "avc1.42001E", "acodec": "mp4a.40.2", "width": 640, "height": 360, "url": "https://cdn/x.mp4"}]}))
    sys.exit(0)
paths = opt("--paths")
if "--write-subs" in a:
    if m == "slow-captions":
        time.sleep(30)
    open(os.path.join(paths, "captions.ru.srt"), "w").write("1\n00:00:00,000 --> 00:00:01,000\nhi\n")
    sys.exit(0)
info = json.load(open(opt("--load-info-json")))
out = os.path.join(paths, "%s [%s].mp4" % (info["title"], info["id"]))
if m == "slow-download":
    open(out + ".part", "wb").write(b"partial")
    for p in range(1, 300):
        print("LA_PROGRESS:18 %.1f%%" % (p / 3), flush=True)
        time.sleep(0.1)
open(out, "wb").write(b"video")
print("LA_PROGRESS:18 100.0%")
print("LA_FILE:" + json.dumps(out))
"#);
        write("ffprobe", r#"
print(json.dumps({"streams": [{"codec_type": "video", "codec_name": "h264", "width": 640, "height": 360, "avg_frame_rate": "30/1"}, {"codec_type": "audio", "codec_name": "aac"}]}))
"#);
        write("ffmpeg", "open(LOG, 'a').write('ffmpeg\\n')\nsys.exit(1)\n");
        write("deno", "print('deno 2.9.9')\n");
        let tools = Tools {
            yt_dlp: bin.path().join("yt-dlp"),
            ffmpeg: bin.path().join("ffmpeg"),
            deno: bin.path().join("deno"),
            whisper: bin.path().join("whisper-cli"),
            model_dir: bin.path().join("models"),
            bundled_model_dir: bin.path().join("bundled-models"),
            plugins_dir: bin.path().join("ytdlp-plugins"),
        };
        let out = tempfile::tempdir().unwrap();
        // A file the user already had, with the same name the download would get.
        let existing = out.path().join("Long video [abcdefghijk].mp4");
        fs::write(&existing, b"user's own file").unwrap();
        let request = |captions: bool| DownloadRequest {
            url: "https://www.youtube.com/watch?v=abcdefghijk".into(),
            directory: out.path().to_owned(),
            output: Output::Video { container: Container::Mp4, quality: None, limit: Limit::default(), hdr: false },
            captions: captions.then_some(Captions { language: CaptionLanguage::Russian, recognize: true }),
            playlist: None,
            item: None,
        };
        let names = || {
            let mut names: Vec<String> = fs::read_dir(out.path()).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
            names.sort();
            names
        };
        let cancel_when = |task: u64, wanted: &'static str| {
            let fired = std::sync::atomic::AtomicBool::new(false);
            move |progress: Progress| {
                if progress.stage == wanted && !fired.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_millis(150));
                        assert_eq!(cancel::request(task), cancel::Requested::Stopping);
                    });
                }
            }
        };

        // 1. Cancel while downloading: error is the cancel message, partial files are gone.
        fs::write(&mode, "slow-download").unwrap();
        let scope = cancel::begin(501);
        let started = std::time::Instant::now();
        let error = download(request(true), &tools, cancel_when(501, "downloading")).unwrap_err();
        drop(scope);
        assert!(cancel::is_cancel_error(&error), "{error}");
        assert_eq!(user_error(&error), cancel::CANCELLED);
        assert!(started.elapsed() < Duration::from_secs(20), "download was not stopped");
        assert_eq!(names(), vec!["Long video [abcdefghijk].mp4".to_owned()], "only the user's file may stay");
        assert_eq!(fs::read(&existing).unwrap(), b"user's own file");
        let calls = fs::read_to_string(&log).unwrap();
        assert!(!calls.contains("--write-subs") && !calls.contains("ffmpeg"), "a stage ran after cancel: {calls}");

        // 2. Cancel while subtitles are fetched: the saved video stays, no subtitle, no recognition.
        fs::write(&log, "").unwrap();
        fs::write(&mode, "slow-captions").unwrap();
        let scope = cancel::begin(502);
        let result = download(request(true), &tools, cancel_when(502, "captions")).unwrap();
        drop(scope);
        assert!(result.cancelled && result.subtitle.is_none(), "{result:?}");
        assert_eq!(fs::read(&result.file).unwrap(), b"video");
        assert_ne!(result.file, existing);
        assert!(!fs::read_to_string(&log).unwrap().contains("ffmpeg"), "recognition started after cancel");
        assert!(names().iter().all(|name| !name.starts_with(".little-alexey-")), "{:?}", names());

        // 3. The same request again after a cancel downloads normally.
        fs::write(&mode, "fast").unwrap();
        let _scope = cancel::begin(503);
        let again = download(request(false), &tools, |_| {}).unwrap();
        assert!(!again.cancelled);
        assert_eq!(fs::read(&again.file).unwrap(), b"video");
        assert_eq!(fs::read(&existing).unwrap(), b"user's own file");
    }

    /// 0.7.0 FIXTURE (LIVE-YT-09 on Windows): an unavailable ordinary video must keep yt-dlp's real error.
    /// The stand-in answers like yt-dlp 2026.12.12: with --ignore-no-formats-error it returns metadata without
    /// formats and exit code 0, without the flag it fails with «Video unavailable».
    #[cfg(unix)]
    #[test]
    fn unavailable_video_is_not_reported_as_photos() {
        use std::os::unix::fs::PermissionsExt;
        let bin = tempfile::tempdir().unwrap();
        let log = bin.path().join("calls.log");
        let write = |name: &str, body: &str| {
            let path = bin.path().join(name);
            fs::write(&path, format!("#!/usr/bin/env python3\nimport sys, json\nLOG = {:?}\n{body}", log.to_string_lossy())).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        };
        write("yt-dlp", r#"
a = sys.argv[1:]
open(LOG, "a").write(json.dumps(a) + "\n")
if "--ignore-no-formats-error" in a:
    sys.stderr.write("WARNING: [youtube] This video is unavailable\nWARNING: No video formats found!\n")
    print(json.dumps({"id": "aaaaaaaaaaa", "title": "youtube video #aaaaaaaaaaa", "formats": []}))
    sys.exit(0)
sys.stderr.write("ERROR: [youtube] aaaaaaaaaaa: Video unavailable. This video is unavailable\n")
sys.exit(1)
"#);
        for name in ["ffmpeg", "ffprobe"] {
            write(name, "sys.exit(1)\n");
        }
        write("deno", "print('deno 2.9.9')\n");
        let tools = Tools {
            yt_dlp: bin.path().join("yt-dlp"),
            ffmpeg: bin.path().join("ffmpeg"),
            deno: bin.path().join("deno"),
            whisper: bin.path().join("whisper-cli"),
            model_dir: bin.path().join("models"),
            bundled_model_dir: bin.path().join("bundled-models"),
            plugins_dir: bin.path().join("ytdlp-plugins"),
        };
        let out = tempfile::tempdir().unwrap();
        let request = |url: &str| DownloadRequest {
            url: url.into(),
            directory: out.path().to_owned(),
            output: Output::Video { container: Container::Mp4, quality: None, limit: Limit::default(), hdr: false },
            captions: None,
            playlist: None,
            item: None,
        };
        for link in ["https://www.youtube.com/watch?v=aaaaaaaaaaa", "https://vkvideo.ru/video-1_2", "https://www.instagram.com/reel/abc/"] {
            let error = download(request(link), &tools, |_| {}).unwrap_err();
            let shown = user_error(&error);
            assert!(!shown.contains("фото"), "{link}: {shown}");
            assert!(shown.starts_with("Видео удалено"), "{link}: {shown}");
        }
        let calls = fs::read_to_string(&log).unwrap();
        assert!(!calls.contains("--ignore-no-formats-error"), "ordinary videos never get the flag: {calls}");
        assert!(fs::read_dir(out.path()).unwrap().all(|entry| !entry.unwrap().path().is_file()), "no file is left");
    }

    #[test]
    fn photo_wording_is_only_for_instagram_posts() {
        let url = |value: &str| Url::parse(value).unwrap();
        assert_eq!(no_video_in_post(&url("https://www.instagram.com/p/x/"), None), "В публикации нет видео: только фотографии.");
        assert_eq!(no_video_in_post(&url("https://www.instagram.com/p/x/"), Some(2)), "Этот элемент публикации — фото, а не видео.");
        assert_eq!(no_video_in_post(&url("https://vk.com/wall-1_2"), None), "В публикации нет видео.");
        assert_eq!(no_video_in_post(&url("https://ru.pinterest.com/pin/1/"), Some(1)), "В этом элементе публикации нет видео.");
    }

    #[test]
    fn errors_of_0_7_0_are_plain() {
        assert_eq!(user_error("ERROR: [Instagram] Dg7o2IxFV72: Instagram sent an empty media response. Check if this post is accessible"),
            "Instagram не отдал публикацию без входа в аккаунт: она закрыта, удалена или Instagram временно ограничил анонимные запросы. Компоненты Little Alexey в порядке. Повтори позже.");
        assert!(user_error("ERROR: [youtube] x: This video is DRM protected").contains("DRM"));
        assert!(user_error("ERROR: [youtube] x: This live event will begin in 3 hours.").contains("ещё не началась"));
        assert!(user_error("ERROR: [youtube] x: Requested format is not available. Use --list-formats").contains("подходящего формата"));
        assert!(user_error("ERROR: Unable to rename file: [WinError 32] The process cannot access the file because it is being used by another process").contains("занят"));
        assert_eq!(user_error("ERROR: [Instagram] 1: There is no video in this post"), "В публикации нет видео: только фотографии.");
        // Without the post context «No video formats found» is not about photos (LIVE-YT-09).
        assert!(!user_error("ERROR: [youtube] aaaaaaaaaaa: No video formats found!").contains("фото"));
        assert_eq!(user_error("Этот элемент публикации — фото, а не видео."), "Этот элемент публикации — фото, а не видео.");
    }

    /// End to end with stand-in programs: checks the real arguments, progress, conversion,
    /// FFprobe verification and saving. It does not download anything from the internet.
    /// Unix only, like the other stand-in tests: the stand-ins are Python scripts started directly
    /// (shebang + executable bit). Windows starts only real .exe files, so there the same pipeline is
    /// covered by «Проверить приложение» with the real components.
    #[cfg(unix)]
    #[test]
    fn pipeline_with_stand_in_programs() {
        use std::os::unix::fs::PermissionsExt;
        let bin = tempfile::tempdir().unwrap();
        let log = bin.path().join("calls.log");
        let write = |name: &str, body: &str| {
            let path = bin.path().join(name);
            fs::write(&path, format!("#!/usr/bin/env python3\nimport sys, json, os\nLOG = {:?}\n{body}", log.to_string_lossy())).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        };
        write("yt-dlp", r#"
a = sys.argv[1:]
open(LOG, "a").write("yt-dlp " + json.dumps(a, ensure_ascii=False) + "\n")
def opt(name):
    return a[a.index(name) + 1] if name in a else None
if "-J" in a:
    print(json.dumps({"id": "abc", "title": "Клип", "duration": 10.0,
      "subtitles": {"ru": [{"ext": "vtt"}]},
      "formats": [
        {"format_id": "140", "ext": "m4a", "vcodec": "none", "acodec": "mp4a.40.2", "abr": 128.0, "filesize": 100},
        {"format_id": "315", "ext": "webm", "vcodec": "vp09.00.51.08", "acodec": "none", "width": 3840, "height": 2160, "fps": 60.0, "filesize": 900},
        {"format_id": "137", "ext": "mp4", "vcodec": "avc1.640028", "acodec": "none", "width": 1920, "height": 1080, "fps": 30.0, "filesize": 900}
      ]}, ensure_ascii=False))
    sys.exit(0)
paths = opt("--paths")
if "--skip-download" in a:
    open(os.path.join(paths, "captions.ru.srt"), "w").write("1\n00:00:00,000 --> 00:00:01,000\nПривет\n")
    sys.exit(0)
fmt = opt("--format")
for part in fmt.split("+"):
    for p in ("0.0%", "50.0%", "100.0%"):
        print("LA_PROGRESS:%s %s" % (part, p))
if "-x" in a:
    ext = {"vorbis": "ogg", "best": "m4a"}.get(opt("--audio-format"), opt("--audio-format"))
    print("LA_PP:ExtractAudio")
else:
    ext = opt("--merge-output-format") or "webm"
    print("LA_PP:Merger")
out = os.path.join(paths, "Клип [abc]." + ext)
open(out, "wb").write(b"data")
print("LA_FILE:" + json.dumps(out, ensure_ascii=False))
"#);
        write("ffmpeg", r#"
a = sys.argv[1:]
open(LOG, "a").write("ffmpeg " + json.dumps(a, ensure_ascii=False) + "\n")
open(a[-1], "wb").write(b"converted")
print("out_time_us=5000000")
print("out_time_us=10000000")
"#);
        write("ffprobe", r#"
f = sys.argv[-1]
if f.endswith((".mp3", ".ogg", ".m4a")):
    s = [{"codec_type": "audio", "codec_name": "mp3" if f.endswith(".mp3") else "vorbis", "bit_rate": "192000", "sample_rate": "48000"}]
else:
    v = "h264" if f.endswith((".mov", ".mp4")) else "vp9"
    h = 2160 if f.endswith(".mov") else 1080
    s = [{"codec_type": "video", "codec_name": v, "width": h * 16 // 9, "height": h, "avg_frame_rate": "30/1"}, {"codec_type": "audio", "codec_name": "aac"}]
print(json.dumps({"streams": s}))
"#);
        write("deno", "print('deno 2.9.9')\n");
        let tools = Tools {
            yt_dlp: bin.path().join("yt-dlp"),
            ffmpeg: bin.path().join("ffmpeg"),
            deno: bin.path().join("deno"),
            whisper: bin.path().join("whisper-cli"),
            model_dir: bin.path().join("models"),
            bundled_model_dir: bin.path().join("bundled-models"),
            plugins_dir: bin.path().join("ytdlp-plugins"),
        };
        let out = tempfile::tempdir().unwrap();
        let progress = std::cell::RefCell::new(Vec::new());
        let request = |output: Output, captions: Option<Captions>, playlist: Option<PlaylistTarget>| DownloadRequest {
            url: "https://www.youtube.com/watch?v=abcdefghijk".into(),
            directory: out.path().to_owned(),
            output,
            captions,
            playlist,
            item: None,
        };

        // MP4 limited to 1080p: H.264 + AAC merged straight into MP4.
        let result = download(
            request(Output::Video { container: Container::Mp4, quality: Some(1080), limit: Limit::Strict, hdr: false }, Some(Captions { language: CaptionLanguage::Russian, recognize: false }), None),
            &tools,
            |event| progress.borrow_mut().push((event.stage, event.percent)),
        ).unwrap();
        assert_eq!(result.file, out.path().join("Клип [abc].mp4"));
        assert_eq!(result.quality.as_deref(), Some("1080p · 30 fps · H.264 + AAC · MP4"));
        assert_eq!(result.subtitle.as_deref(), Some(out.path().join("Клип [abc].ru.srt").as_path()));
        assert!(result.warning.is_none(), "{:?}", result.warning);
        let percents: Vec<u8> = progress.borrow().iter().filter(|(stage, _)| *stage == "downloading").filter_map(|(_, p)| *p).collect();
        assert!(percents.windows(2).all(|pair| pair[0] <= pair[1]), "one bar for video and audio: {percents:?}");
        assert_eq!(percents.last(), Some(&94));
        let calls = fs::read_to_string(&log).unwrap();
        let download_call = calls.lines().find(|line| line.contains("--load-info-json") && !line.contains("--skip-download")).unwrap();
        assert!(download_call.contains(r#""--format", "137+140""#) && download_call.contains(r#""--merge-output-format", "mp4""#), "{download_call}");
        assert!(!download_call.contains("youtube.com"), "the download reuses the saved metadata");
        assert_eq!(calls.lines().filter(|line| line.contains(r#""-J""#)).count(), 1, "metadata is requested once");

        // MOV in the best quality: 4K VP9 is merged into MKV, then converted to H.264 with progress.
        progress.borrow_mut().clear();
        let result = download(request(Output::Video { container: Container::Mov, quality: None, limit: Limit::Strict, hdr: false }, None, None), &tools, |event| progress.borrow_mut().push((event.stage, event.percent))).unwrap();
        assert_eq!(result.file.extension().unwrap(), "mov");
        assert!(result.warning.as_deref().unwrap().contains("перекодируется"));
        assert!(progress.borrow().contains(&("converting", Some(100))));
        let calls = fs::read_to_string(&log).unwrap();
        assert!(calls.contains(r#""--merge-output-format", "mkv""#) && calls.contains("libopenh264"));
        assert!(fs::read_dir(out.path()).unwrap().flatten().all(|entry| !entry.file_name().to_string_lossy().ends_with(".mkv")), "no intermediate files left");

        // Audio OGG for a playlist item: Vorbis via yt-dlp, numbered file in the playlist folder.
        let result = download(
            request(Output::Audio { format: AudioFormat::Ogg, bitrate: Some(192) }, None, Some(PlaylistTarget { folder: Some("Мой плейлист".into()), number: Some(3), digits: 2 })),
            &tools,
            |_| {},
        ).unwrap();
        assert_eq!(result.file, out.path().join("Мой плейлист").join("03 - Клип [abc].ogg"));
        assert_eq!(result.kind, "audio");
        assert!(fs::read_to_string(&log).unwrap().contains(r#""--audio-format", "vorbis", "--audio-quality", "192K""#));

        // Strict 720p with only 1080p and 4K available: a clear error, nothing saved.
        let before = fs::read_dir(out.path()).unwrap().count();
        let error = download(request(Output::Video { container: Container::Mp4, quality: Some(720), limit: Limit::Strict, hdr: false }, None, None), &tools, |_| {}).unwrap_err();
        assert!(error.contains("Нет формата не выше 720p"), "{error}");
        assert_eq!(fs::read_dir(out.path()).unwrap().count(), before, "staging folder removed");
    }
}

