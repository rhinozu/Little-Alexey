//! Chooses streams from yt-dlp metadata (`-J`) for the requested container and quality.
//!
//! The choice is made here, not with `-S res:N`, because sorting alone may pick a stream above
//! the limit when nothing smaller exists. The resolution class of a stream is its shorter side,
//! so a vertical 1080×1920 video is 1080p. Nothing is upscaled.

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Container {
    Mp4,
    Mkv,
    Webm,
    Mov,
    Original,
}

impl Container {
    pub fn extension(self) -> Option<&'static str> {
        match self {
            Self::Mp4 => Some("mp4"),
            Self::Mkv => Some("mkv"),
            Self::Webm => Some("webm"),
            Self::Mov => Some("mov"),
            Self::Original => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Mp4 => "MP4",
            Self::Mkv => "MKV",
            Self::Webm => "WebM",
            Self::Mov => "MOV",
            Self::Original => "Original",
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum AudioFormat {
    Mp3,
    M4a,
    Wav,
    Flac,
    Opus,
    Ogg,
    Original,
}

impl AudioFormat {
    /// Value for yt-dlp `--audio-format` (2026.12.12: best, aac, alac, flac, m4a, mp3, opus, vorbis, wav).
    pub fn ytdlp_name(self) -> &'static str {
        match self {
            Self::Mp3 => "mp3",
            Self::M4a => "m4a",
            Self::Wav => "wav",
            Self::Flac => "flac",
            Self::Opus => "opus",
            Self::Ogg => "vorbis",
            Self::Original => "best",
        }
    }

    /// Extensions yt-dlp writes for this choice.
    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            Self::Mp3 => &["mp3"],
            Self::M4a => &["m4a"],
            Self::Wav => &["wav"],
            Self::Flac => &["flac"],
            Self::Opus => &["opus"],
            Self::Ogg => &["ogg"],
            Self::Original => &["m4a", "opus", "ogg", "mp3", "aac", "flac", "wav", "mka", "webm"],
        }
    }

    pub fn lossy(self) -> bool {
        matches!(self, Self::Mp3 | Self::M4a | Self::Opus | Self::Ogg)
    }

    /// FFmpeg encoder needed for conversion.
    pub fn encoder(self) -> Option<&'static str> {
        match self {
            Self::Mp3 => Some("libmp3lame"),
            Self::M4a => Some("aac"),
            Self::Wav => Some("pcm_s16le"),
            Self::Flac => Some("flac"),
            Self::Opus => Some("libopus"),
            Self::Ogg => Some("libvorbis"),
            Self::Original => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Mp3 => "MP3",
            Self::M4a => "M4A",
            Self::Wav => "WAV",
            Self::Flac => "FLAC",
            Self::Opus => "Opus",
            Self::Ogg => "OGG",
            Self::Original => "Original Audio",
        }
    }
}

pub const VIDEO_CLASSES: [u32; 9] = [4320, 2160, 1440, 1080, 720, 480, 360, 240, 144];
pub const AUDIO_BITRATES: [u32; 6] = [320, 256, 192, 128, 96, 64];

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Limit {
    /// Best stream not above the selected class (default).
    #[default]
    Strict,
    /// Closest class: below if possible, otherwise the smallest one above.
    Prefer,
    /// Only the selected class.
    Exact,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Format {
    pub id: String,
    pub ext: String,
    pub vcodec: Option<String>,
    pub acodec: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps: Option<f64>,
    pub tbr: Option<f64>,
    pub abr: Option<f64>,
    pub hdr: bool,
    pub size: Option<u64>,
    pub language_preference: i64,
}

fn codec(value: &Value) -> Option<String> {
    value.as_str().filter(|codec| !codec.is_empty() && *codec != "none").map(str::to_ascii_lowercase)
}

impl Format {
    fn parse(value: &Value) -> Option<Self> {
        let id = value["format_id"].as_str()?.to_owned();
        let ext = value["ext"].as_str().unwrap_or_default().to_ascii_lowercase();
        let protocol = value["protocol"].as_str().unwrap_or_default();
        let note = value["format_note"].as_str().unwrap_or_default().to_ascii_lowercase();
        if ext == "mhtml" || protocol == "mhtml" || note.contains("storyboard") || value["has_drm"].as_bool() == Some(true) {
            return None;
        }
        let vcodec = codec(&value["vcodec"]);
        let acodec = codec(&value["acodec"]);
        let explicit_none = |field: &str| value[field].as_str() == Some("none");
        if explicit_none("vcodec") && explicit_none("acodec") {
            return None;
        }
        let dimension = |field: &str| value[field].as_u64().filter(|value| *value > 0).map(|value| value as u32);
        let dynamic_range = value["dynamic_range"].as_str().unwrap_or("SDR");
        Some(Self {
            id,
            ext,
            // Unknown codecs on a format with a picture still count as video.
            vcodec: vcodec.or_else(|| (!explicit_none("vcodec") && (dimension("height").is_some() || dimension("width").is_some())).then(|| "unknown".into())),
            // A missing acodec means "unknown", not "silent": combined HLS files often omit it.
            acodec: acodec.or_else(|| (!explicit_none("acodec")).then(|| "unknown".into())),
            width: dimension("width"),
            height: dimension("height"),
            fps: value["fps"].as_f64(),
            tbr: value["tbr"].as_f64(),
            abr: value["abr"].as_f64(),
            hdr: !dynamic_range.eq_ignore_ascii_case("SDR"),
            size: value["filesize"].as_u64().or_else(|| value["filesize_approx"].as_u64()),
            language_preference: value["language_preference"].as_i64().unwrap_or(-1),
        })
    }

    pub fn has_video(&self) -> bool {
        self.vcodec.is_some()
    }

    pub fn has_audio(&self) -> bool {
        self.acodec.is_some()
    }

    /// Shorter side of the frame: 1920×1080 and 1080×1920 are both 1080.
    pub fn class(&self) -> Option<u32> {
        match (self.width, self.height) {
            (Some(width), Some(height)) => Some(width.min(height)),
            (None, Some(side)) | (Some(side), None) => Some(side),
            (None, None) => None,
        }
    }
}

pub fn formats(info: &Value) -> Vec<Format> {
    let mut list: Vec<Format> = info["formats"].as_array().map(|items| items.iter().filter_map(Format::parse).collect()).unwrap_or_default();
    if list.is_empty() {
        // Some extractors return a single file without a format list.
        if let Some(single) = Format::parse(info) {
            list.push(single);
        }
    }
    list
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoCodec {
    H264,
    Hevc,
    Av1,
    Vp9,
    Vp8,
    Other,
    Unknown,
}

pub fn video_codec(name: &str) -> VideoCodec {
    let name = name.to_ascii_lowercase();
    if name.is_empty() || name == "unknown" {
        VideoCodec::Unknown
    } else if name.starts_with("avc") || name.starts_with("h264") {
        VideoCodec::H264
    } else if name.starts_with("hev") || name.starts_with("hvc") || name.starts_with("h265") {
        VideoCodec::Hevc
    } else if name.starts_with("av01") || name == "av1" {
        VideoCodec::Av1
    } else if name.starts_with("vp09") || name.starts_with("vp9") {
        VideoCodec::Vp9
    } else if name.starts_with("vp8") {
        VideoCodec::Vp8
    } else {
        VideoCodec::Other
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioCodec {
    Aac,
    Opus,
    Vorbis,
    Mp3,
    Flac,
    Ac3,
    Other,
    Unknown,
}

pub fn audio_codec(name: &str) -> AudioCodec {
    let name = name.to_ascii_lowercase();
    if name.is_empty() || name == "unknown" {
        AudioCodec::Unknown
    } else if name.starts_with("mp4a.40.34") || name.starts_with("mp3") {
        AudioCodec::Mp3
    } else if name.starts_with("mp4a") || name.starts_with("aac") {
        AudioCodec::Aac
    } else if name.starts_with("opus") {
        AudioCodec::Opus
    } else if name.starts_with("vorbis") {
        AudioCodec::Vorbis
    } else if name.starts_with("flac") {
        AudioCodec::Flac
    } else if name.starts_with("ac-3") || name.starts_with("ac3") || name.starts_with("ec-3") || name.starts_with("eac3") {
        AudioCodec::Ac3
    } else {
        AudioCodec::Other
    }
}

/// Codec rank for a container: `None` means it needs conversion, lower is preferred.
fn video_rank(container: Container, codec: VideoCodec) -> Option<u8> {
    use VideoCodec::*;
    if codec == Unknown {
        // Checked with FFprobe after the download.
        return Some(8);
    }
    match container {
        Container::Mp4 => match codec {
            H264 => Some(0),
            Hevc => Some(1),
            Av1 => Some(2),
            Vp9 => Some(3),
            _ => None,
        },
        // Editing programs open H.264/HEVC in MOV; VP9 and AV1 there are not reliable.
        Container::Mov => match codec {
            H264 => Some(0),
            Hevc => Some(1),
            _ => None,
        },
        Container::Webm => match codec {
            Vp9 => Some(0),
            Av1 => Some(1),
            Vp8 => Some(2),
            _ => None,
        },
        Container::Mkv | Container::Original => Some(0),
    }
}

fn audio_rank(container: Container, codec: AudioCodec) -> Option<u8> {
    use AudioCodec::*;
    if codec == Unknown {
        return Some(8);
    }
    match container {
        Container::Mp4 => match codec {
            Aac => Some(0),
            Mp3 => Some(1),
            Opus => Some(2),
            Ac3 => Some(3),
            _ => None,
        },
        Container::Mov => match codec {
            Aac => Some(0),
            _ => None,
        },
        Container::Webm => match codec {
            Opus => Some(0),
            Vorbis => Some(1),
            _ => None,
        },
        Container::Mkv | Container::Original => Some(0),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct VideoPlan {
    pub video: Format,
    pub audio: Option<Format>,
    pub class: Option<u32>,
    /// Video stream must be re-encoded for the container.
    pub encode_video: bool,
    /// Audio stream must be re-encoded for the container.
    pub encode_audio: bool,
    pub notes: Vec<String>,
}

impl VideoPlan {
    pub fn selector(&self) -> String {
        match &self.audio {
            Some(audio) => format!("{}+{}", self.video.id, audio.id),
            None => self.video.id.clone(),
        }
    }

    /// Share of downloaded bytes per format, for one progress bar over two downloads.
    pub fn weights(&self) -> Vec<(String, f64)> {
        let Some(audio) = &self.audio else { return vec![(self.video.id.clone(), 1.0)] };
        let (video_size, audio_size) = match (self.video.size, audio.size) {
            (Some(video), Some(audio)) if video + audio > 0 => (video as f64, audio as f64),
            _ => (0.85, 0.15),
        };
        let total = video_size + audio_size;
        vec![(self.video.id.clone(), video_size / total), (audio.id.clone(), audio_size / total)]
    }
}

pub fn class_label(class: u32) -> String {
    match class {
        4320.. => format!("{class}p (8K)"),
        2160..=4319 => format!("{class}p (4K)"),
        _ => format!("{class}p"),
    }
}

fn describe_classes(classes: &[u32]) -> String {
    let mut classes = classes.to_vec();
    classes.sort_unstable_by(|a, b| b.cmp(a));
    classes.dedup();
    classes.iter().map(|class| format!("{class}p")).collect::<Vec<_>>().join(", ")
}

/// The note shown when the saved quality differs from the requested one. Before the download it is
/// built from the source's metadata; after the download it is rebuilt from the real file (FFprobe).
pub fn quality_note(target: u32, limit: Limit, class: u32) -> Option<String> {
    if class < target && limit != Limit::Exact {
        Some(format!("Качество {target}p недоступно, сохранено {}.", class_label(class)))
    } else if class > target {
        Some(format!("Качество {target}p недоступно, сохранено ближайшее: {}.", class_label(class)))
    } else {
        None
    }
}

/// Picks the video stream (and a separate audio stream when needed).
pub fn plan_video(list: &[Format], container: Container, max: Option<u32>, limit: Limit, allow_hdr: bool) -> Result<VideoPlan, String> {
    let videos: Vec<&Format> = list.iter().filter(|format| format.has_video()).collect();
    if videos.is_empty() {
        return Err("У источника нет видеопотока. Выбери аудиоформат.".into());
    }
    let known: Vec<u32> = videos.iter().filter_map(|format| format.class()).collect();
    let candidates: Vec<&Format> = if known.is_empty() {
        // Without dimensions nothing can be checked; take everything and verify the file afterwards.
        videos.clone()
    } else if let Some(target) = max {
        let below: Vec<u32> = known.iter().copied().filter(|class| *class <= target).collect();
        let chosen = match limit {
            Limit::Strict => below.iter().copied().max().ok_or_else(|| {
                format!("Нет формата не выше {target}p. Доступно: {}. Выбери другое качество.", describe_classes(&known))
            })?,
            Limit::Prefer => below
                .iter()
                .copied()
                .max()
                .or_else(|| known.iter().copied().filter(|class| *class > target).min())
                .expect("known is not empty"),
            Limit::Exact => {
                if !known.contains(&target) {
                    return Err(format!("Разрешения {target}p у источника нет. Доступно: {}.", describe_classes(&known)));
                }
                target
            }
        };
        videos.iter().copied().filter(|format| format.class() == Some(chosen)).collect()
    } else {
        let best = known.iter().copied().max().expect("known is not empty");
        videos.iter().copied().filter(|format| format.class() == Some(best)).collect()
    };

    let score = |format: &&Format| {
        let codec = video_codec(format.vcodec.as_deref().unwrap_or_default());
        let rank = video_rank(container, codec);
        (
            rank.is_some(),
            std::cmp::Reverse(rank.unwrap_or(u8::MAX)),
            if allow_hdr { format.hdr } else { !format.hdr },
            (format.fps.unwrap_or_default() * 1000.0) as i64,
            format.has_audio() && container == Container::Original,
            (format.tbr.unwrap_or_default() * 1000.0) as i64,
        )
    };
    let video = candidates.iter().copied().max_by_key(score).expect("candidates are not empty").clone();
    let mut notes = Vec::new();
    let encode_video = video_rank(container, video_codec(video.vcodec.as_deref().unwrap_or_default())).is_none();
    if video.hdr && matches!(container, Container::Mov) {
        notes.push("Источник в HDR. Для MOV видео будет перекодировано в SDR-совместимый H.264, цвета могут отличаться.".into());
    } else if video.hdr {
        notes.push("Видео сохранено в HDR, как у источника.".into());
    }

    let (audio, encode_audio) = if video.has_audio() {
        let codec = audio_codec(video.acodec.as_deref().unwrap_or_default());
        (None, audio_rank(container, codec).is_none())
    } else {
        let audio = list
            .iter()
            .filter(|format| format.has_audio() && !format.has_video())
            .max_by_key(|format| {
                let rank = audio_rank(container, audio_codec(format.acodec.as_deref().unwrap_or_default()));
                (
                    format.language_preference,
                    rank.is_some(),
                    std::cmp::Reverse(rank.unwrap_or(u8::MAX)),
                    (format.abr.or(format.tbr).unwrap_or_default() * 1000.0) as i64,
                )
            })
            .cloned();
        let encode = audio
            .as_ref()
            .is_some_and(|audio| audio_rank(container, audio_codec(audio.acodec.as_deref().unwrap_or_default())).is_none());
        if audio.is_none() {
            notes.push("У источника нет отдельной звуковой дорожки, видео сохранено без звука.".into());
        }
        (audio, encode)
    };

    let class = video.class();
    if let (Some(target), Some(class)) = (max, class) {
        notes.extend(quality_note(target, limit, class));
    }
    if encode_video {
        notes.push(format!(
            "Для {} видео перекодируется, это займёт время.",
            container.label()
        ));
    }
    Ok(VideoPlan { video, audio, class, encode_video, encode_audio, notes })
}

/// Best audio stream for extraction: separate audio first, otherwise a combined file.
pub fn plan_audio(list: &[Format]) -> Result<Format, String> {
    list.iter()
        .filter(|format| format.has_audio())
        .max_by_key(|format| {
            (
                !format.has_video(),
                format.language_preference,
                (format.abr.or(format.tbr).unwrap_or_default() * 1000.0) as i64,
            )
        })
        .cloned()
        .ok_or_else(|| "У источника нет звуковой дорожки.".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Formats shaped like yt-dlp output for a YouTube video (ids and codecs as YouTube serves them).
    fn youtube_landscape() -> Value {
        json!({ "formats": [
            {"format_id": "sb0", "ext": "mhtml", "protocol": "mhtml", "vcodec": "none", "acodec": "none", "format_note": "storyboard"},
            {"format_id": "139", "ext": "m4a", "vcodec": "none", "acodec": "mp4a.40.5", "abr": 48.8, "language_preference": -1},
            {"format_id": "140", "ext": "m4a", "vcodec": "none", "acodec": "mp4a.40.2", "abr": 129.5, "filesize": 3_000_000, "language_preference": -1},
            {"format_id": "251", "ext": "webm", "vcodec": "none", "acodec": "opus", "abr": 135.1, "language_preference": -1},
            {"format_id": "18", "ext": "mp4", "vcodec": "avc1.42001E", "acodec": "mp4a.40.2", "width": 640, "height": 360, "fps": 30.0, "tbr": 600.0},
            {"format_id": "136", "ext": "mp4", "vcodec": "avc1.4d401f", "acodec": "none", "width": 1280, "height": 720, "fps": 30.0, "tbr": 1500.0},
            {"format_id": "247", "ext": "webm", "vcodec": "vp9", "acodec": "none", "width": 1280, "height": 720, "fps": 30.0, "tbr": 1300.0},
            {"format_id": "137", "ext": "mp4", "vcodec": "avc1.640028", "acodec": "none", "width": 1920, "height": 1080, "fps": 30.0, "tbr": 4400.0, "filesize": 27_000_000},
            {"format_id": "299", "ext": "mp4", "vcodec": "avc1.64002a", "acodec": "none", "width": 1920, "height": 1080, "fps": 60.0, "tbr": 6000.0},
            {"format_id": "303", "ext": "webm", "vcodec": "vp09.00.41.08", "acodec": "none", "width": 1920, "height": 1080, "fps": 60.0, "tbr": 4000.0},
            {"format_id": "308", "ext": "webm", "vcodec": "vp09.00.50.08", "acodec": "none", "width": 2560, "height": 1440, "fps": 60.0, "tbr": 9000.0},
            {"format_id": "315", "ext": "webm", "vcodec": "vp09.00.51.08", "acodec": "none", "width": 3840, "height": 2160, "fps": 60.0, "tbr": 20000.0},
            {"format_id": "401", "ext": "mp4", "vcodec": "av01.0.13M.08", "acodec": "none", "width": 3840, "height": 2160, "fps": 60.0, "tbr": 18000.0},
            {"format_id": "701", "ext": "mp4", "vcodec": "av01.0.13M.10.0.110.09.16.09.0", "acodec": "none", "width": 3840, "height": 2160, "fps": 60.0, "tbr": 25000.0, "dynamic_range": "HDR10"}
        ]})
    }

    #[test]
    fn strict_limit_never_goes_above_and_prefers_h264_60fps_for_mp4() {
        let list = formats(&youtube_landscape());
        assert!(list.iter().all(|format| format.id != "sb0"));
        let plan = plan_video(&list, Container::Mp4, Some(1080), Limit::Strict, false).unwrap();
        assert_eq!(plan.selector(), "299+140");
        assert!(!plan.encode_video && !plan.encode_audio);
        let plan = plan_video(&list, Container::Mp4, Some(1440), Limit::Strict, false).unwrap();
        assert_eq!(plan.selector(), "308+140", "1440p exists only as VP9, which MP4 accepts");
        let plan = plan_video(&list, Container::Mp4, Some(4320), Limit::Strict, false).unwrap();
        assert_eq!(plan.class, Some(2160));
        assert_eq!(plan.video.id, "401", "AV1 before VP9 in MP4, SDR before HDR");
        assert!(plan.notes.iter().any(|note| note.contains("4320p недоступно")));
        let plan = plan_video(&list, Container::Mp4, Some(480), Limit::Strict, false).unwrap();
        assert_eq!(plan.selector(), "18", "360p combined file, no separate audio needed");
    }

    #[test]
    fn strict_limit_reports_when_nothing_fits() {
        let list = formats(&json!({"formats": [
            {"format_id": "hd", "ext": "mp4", "vcodec": "avc1", "acodec": "mp4a.40.2", "width": 1920, "height": 1080}
        ]}));
        let error = plan_video(&list, Container::Mp4, Some(720), Limit::Strict, false).unwrap_err();
        assert!(error.contains("720p") && error.contains("1080p"), "{error}");
        let plan = plan_video(&list, Container::Mp4, Some(720), Limit::Prefer, false).unwrap();
        assert_eq!(plan.class, Some(1080));
        assert!(plan.notes[0].contains("ближайшее"));
        assert!(plan_video(&list, Container::Mp4, Some(720), Limit::Exact, false).is_err());
    }

    #[test]
    fn vertical_video_uses_the_shorter_side() {
        let list = formats(&json!({"formats": [
            {"format_id": "a", "ext": "m4a", "vcodec": "none", "acodec": "mp4a.40.2", "abr": 128.0},
            {"format_id": "v1080", "ext": "mp4", "vcodec": "avc1.640028", "acodec": "none", "width": 1080, "height": 1920, "fps": 30.0},
            {"format_id": "v720", "ext": "mp4", "vcodec": "avc1.4d401f", "acodec": "none", "width": 720, "height": 1280, "fps": 30.0}
        ]}));
        let plan = plan_video(&list, Container::Mp4, Some(1080), Limit::Strict, false).unwrap();
        assert_eq!(plan.selector(), "v1080+a");
        assert_eq!(plan.class, Some(1080));
        let plan = plan_video(&list, Container::Mp4, Some(720), Limit::Strict, false).unwrap();
        assert_eq!(plan.video.id, "v720");
    }

    #[test]
    fn containers_pick_compatible_codecs_or_request_conversion() {
        let list = formats(&youtube_landscape());
        let webm = plan_video(&list, Container::Webm, Some(1080), Limit::Strict, false).unwrap();
        assert_eq!(webm.selector(), "303+251");
        assert!(!webm.encode_video && !webm.encode_audio);
        let mov = plan_video(&list, Container::Mov, Some(1080), Limit::Strict, false).unwrap();
        assert_eq!(mov.selector(), "299+140");
        assert!(!mov.encode_video);
        let mov4k = plan_video(&list, Container::Mov, None, Limit::Strict, false).unwrap();
        assert!(mov4k.encode_video, "no H.264 in 4K, MOV for editing needs conversion");
        assert!(mov4k.notes.iter().any(|note| note.contains("перекодируется")));
        let original = plan_video(&list, Container::Original, None, Limit::Strict, false).unwrap();
        assert_eq!(original.class, Some(2160));
        assert!(!original.encode_video);
        let hdr = plan_video(&list, Container::Mkv, None, Limit::Strict, true).unwrap();
        assert_eq!(hdr.video.id, "701");
    }

    #[test]
    fn combined_only_sources_and_audio_selection() {
        // Shaped like Pinterest/Instagram: combined MP4 files, sometimes without codec names.
        let list = formats(&json!({"formats": [
            {"format_id": "hls-540", "ext": "mp4", "width": 540, "height": 960, "tbr": 900.0},
            {"format_id": "hls-1080", "ext": "mp4", "width": 1080, "height": 1920, "tbr": 2500.0}
        ]}));
        let plan = plan_video(&list, Container::Mp4, Some(1080), Limit::Strict, false).unwrap();
        assert_eq!(plan.video.id, "hls-1080");
        assert!(plan.audio.is_none(), "combined file keeps its own sound");
        assert!(!plan.encode_video && !plan.encode_audio, "unknown codecs are checked by FFprobe later");
        let audio = plan_audio(&formats(&youtube_landscape())).unwrap();
        assert_eq!(audio.id, "251");
        let dubbed = formats(&json!({"formats": [
            {"format_id": "140-dub", "ext": "m4a", "vcodec": "none", "acodec": "mp4a.40.2", "abr": 129.0, "language_preference": -1},
            {"format_id": "140-orig", "ext": "m4a", "vcodec": "none", "acodec": "mp4a.40.2", "abr": 128.0, "language_preference": 10},
            {"format_id": "137", "ext": "mp4", "vcodec": "avc1", "acodec": "none", "width": 1920, "height": 1080}
        ]}));
        assert_eq!(plan_audio(&dubbed).unwrap().id, "140-orig");
        assert_eq!(plan_video(&dubbed, Container::Mp4, Some(1080), Limit::Strict, false).unwrap().selector(), "137+140-orig");
    }

    #[test]
    fn single_file_without_format_list_and_progress_weights() {
        let list = formats(&json!({"format_id": "0", "ext": "mp4", "url": "x", "width": 720, "height": 1280}));
        assert_eq!(list.len(), 1);
        let plan = plan_video(&formats(&youtube_landscape()), Container::Mp4, Some(1080), Limit::Strict, false).unwrap();
        let weights = plan.weights();
        assert_eq!(weights.len(), 2);
        assert!((weights.iter().map(|(_, share)| share).sum::<f64>() - 1.0).abs() < 1e-9);
        let audio_only = formats(&json!({"formats": [{"format_id": "a", "ext": "m4a", "vcodec": "none", "acodec": "mp4a.40.2"}]}));
        assert!(plan_video(&audio_only, Container::Mp4, None, Limit::Strict, false).is_err());
        assert_eq!(AudioFormat::Ogg.ytdlp_name(), "vorbis");
        assert_eq!(AudioFormat::Ogg.extensions(), &["ogg"]);
    }
}
