//! FFmpeg and FFprobe work after yt-dlp: conversion when the container needs it and a check
//! of what the saved file really contains.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};

use serde::Serialize;
use serde_json::Value;

use crate::{
    formats::{class_label, AudioFormat, Container},
    process::{append_path, args, capture, run},
    Tools,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Conversion {
    pub container: Container,
    pub encode_video: bool,
    pub encode_audio: bool,
    pub class: Option<u32>,
}

/// Bitrate for H.264 with OpenH264, which has no constant-quality mode. Generous for editing.
fn h264_bitrate(class: Option<u32>) -> &'static str {
    match class.unwrap_or(1080) {
        0..=480 => "3M",
        481..=720 => "6M",
        721..=1080 => "12M",
        1081..=1440 => "24M",
        1441..=2160 => "50M",
        _ => "90M",
    }
}

pub(crate) fn conversion_arguments(conversion: Conversion) -> Vec<OsString> {
    let mut arguments = args(["-map", "0:v:0", "-map", "0:a:0?"]);
    if conversion.encode_video {
        match conversion.container {
            Container::Webm => arguments.extend(args([
                "-c:v", "libvpx-vp9", "-crf", "31", "-b:v", "0", "-row-mt", "1", "-deadline", "good", "-cpu-used", "4",
            ])),
            // The LGPL FFmpeg build has no libx264; OpenH264 gives H.264 that editors open.
            _ => arguments.extend(args([
                "-c:v", "libopenh264", "-b:v", h264_bitrate(conversion.class), "-pix_fmt", "yuv420p",
            ])),
        }
    } else {
        arguments.extend(args(["-c:v", "copy"]));
    }
    if conversion.encode_audio {
        match conversion.container {
            Container::Webm => arguments.extend(args(["-c:a", "libopus", "-b:a", "160k"])),
            _ => arguments.extend(args(["-c:a", "aac", "-b:a", "256k"])),
        }
    } else {
        arguments.extend(args(["-c:a", "copy"]));
    }
    if matches!(conversion.container, Container::Mp4 | Container::Mov) {
        arguments.extend(args(["-movflags", "+faststart"]));
    }
    arguments
}

/// Converts `source` into the target container next to it and returns the new file.
pub(crate) fn convert(tools: &Tools, source: &Path, conversion: Conversion, duration: Option<f64>, on_progress: impl Fn(u8)) -> Result<PathBuf, String> {
    let extension = conversion.container.extension().ok_or("Для Original перекодирование не выполняется.")?;
    let target = source.with_extension(format!("converted.{extension}"));
    let mut arguments = args(["-hide_banner", "-nostdin", "-y", "-loglevel", "error", "-progress", "pipe:1", "-nostats"]);
    append_path(&mut arguments, "-i", source);
    arguments.extend(conversion_arguments(conversion));
    arguments.push(target.as_os_str().to_owned());
    run(&tools.ffmpeg, &arguments, ("конвертация", "Не удалось перекодировать видео"), |line| {
        // FFmpeg -progress reports out_time_us; with a known duration that is a real percentage.
        if let (Some(value), Some(total)) = (line.strip_prefix("out_time_us="), duration.filter(|value| *value > 0.0)) {
            if let Ok(micros) = value.trim().parse::<f64>() {
                on_progress(((micros / 1_000_000.0 / total).clamp(0.0, 1.0) * 100.0) as u8);
            }
        }
    })?;
    let _ = std::fs::remove_file(source);
    let final_path = source.with_extension(extension);
    std::fs::rename(&target, &final_path).map_err(|error| error.to_string())?;
    Ok(final_path)
}

#[derive(Debug, Default, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Probe {
    pub has_video: bool,
    pub has_audio: bool,
    pub class: Option<u32>,
    pub fps: Option<f64>,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub audio_bitrate: Option<u64>,
    pub sample_rate: Option<u64>,
    pub container: String,
    pub hdr: bool,
}

fn codec_name(name: &str) -> String {
    match name {
        "h264" => "H.264".into(),
        "hevc" => "HEVC".into(),
        "av1" => "AV1".into(),
        "vp9" => "VP9".into(),
        "vp8" => "VP8".into(),
        "aac" => "AAC".into(),
        "opus" => "Opus".into(),
        "vorbis" => "Vorbis".into(),
        "mp3" => "MP3".into(),
        "flac" => "FLAC".into(),
        name if name.starts_with("pcm_") => "PCM".into(),
        other => other.to_ascii_uppercase(),
    }
}

fn rate(value: &str) -> Option<f64> {
    let (top, bottom) = value.split_once('/')?;
    let (top, bottom) = (top.parse::<f64>().ok()?, bottom.parse::<f64>().ok()?);
    (bottom > 0.0 && top > 0.0).then(|| top / bottom)
}

pub(crate) fn parse_probe(json: &Value, path: &Path) -> Probe {
    let mut probe = Probe {
        container: path.extension().map(|ext| ext.to_string_lossy().to_ascii_uppercase()).unwrap_or_default(),
        ..Probe::default()
    };
    for stream in json["streams"].as_array().into_iter().flatten() {
        match stream["codec_type"].as_str() {
            // Cover art in audio files is a video stream marked as attached picture.
            Some("video") if stream["disposition"]["attached_pic"].as_i64() != Some(1) && !probe.has_video => {
                probe.has_video = true;
                let (width, height) = (stream["width"].as_u64(), stream["height"].as_u64());
                probe.class = match (width, height) {
                    (Some(width), Some(height)) => Some(width.min(height) as u32),
                    _ => None,
                };
                probe.fps = stream["avg_frame_rate"].as_str().and_then(rate).or_else(|| stream["r_frame_rate"].as_str().and_then(rate));
                probe.video_codec = stream["codec_name"].as_str().map(codec_name);
                probe.hdr = matches!(stream["color_transfer"].as_str(), Some("smpte2084" | "arib-std-b67"));
            }
            Some("audio") if !probe.has_audio => {
                probe.has_audio = true;
                probe.audio_codec = stream["codec_name"].as_str().map(codec_name);
                probe.audio_bitrate = stream["bit_rate"].as_str().and_then(|value| value.parse().ok());
                probe.sample_rate = stream["sample_rate"].as_str().and_then(|value| value.parse().ok());
            }
            _ => {}
        }
    }
    if probe.audio_bitrate.is_none() && !probe.has_video {
        probe.audio_bitrate = json["format"]["bit_rate"].as_str().and_then(|value| value.parse().ok());
    }
    probe
}

impl Probe {
    /// "1080p · 60 fps · H.264 + AAC · MP4" or "MP3 · 192 кбит/с · 48 кГц".
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if self.has_video {
            if let Some(class) = self.class {
                parts.push(class_label(class));
            }
            if let Some(fps) = self.fps {
                parts.push(format!("{} fps", (fps * 100.0).round() / 100.0));
            }
            if self.hdr {
                parts.push("HDR".into());
            }
            let codecs: Vec<&str> = [self.video_codec.as_deref(), self.audio_codec.as_deref()].into_iter().flatten().collect();
            if !codecs.is_empty() {
                parts.push(codecs.join(" + "));
            }
        } else {
            if let Some(codec) = &self.audio_codec {
                parts.push(codec.clone());
            }
            if let Some(bitrate) = self.audio_bitrate {
                parts.push(format!("{} кбит/с", (bitrate + 500) / 1000));
            }
            if let Some(rate) = self.sample_rate {
                parts.push(format!("{} кГц", (rate as f64 / 1000.0 * 10.0).round() / 10.0).replace('.', ","));
            }
        }
        if !self.container.is_empty() {
            parts.push(self.container.clone());
        }
        parts.join(" · ")
    }
}

pub(crate) fn probe(tools: &Tools, file: &Path) -> Result<Probe, String> {
    let mut arguments = args([
        "-v",
        "error",
        "-show_entries",
        "stream=codec_type,codec_name,width,height,avg_frame_rate,r_frame_rate,bit_rate,sample_rate,color_transfer:stream_disposition=attached_pic:format=format_name,bit_rate,duration",
        "-of",
        "json",
    ]);
    arguments.push(file.as_os_str().to_owned());
    let output = capture(&tools.ffprobe(), &arguments, "проверка файла FFprobe", Duration::from_secs(60))?;
    let start = output.find('{').ok_or("FFprobe не вернул сведения о файле.")?;
    let end = output.rfind('}').ok_or("FFprobe не вернул сведения о файле.")?;
    let json: Value = serde_json::from_str(&output[start..=end]).map_err(|error| error.to_string())?;
    let result = parse_probe(&json, file);
    crate::diagnostics::log("download.probe", result.summary());
    Ok(result)
}

/// What the installed FFmpeg can produce. The window hides formats it cannot make.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaCapabilities {
    pub audio_formats: Vec<AudioFormat>,
    pub h264_encoder: bool,
    pub vp9_encoder: bool,
}

static CAPABILITIES: Mutex<Option<(PathBuf, MediaCapabilities)>> = Mutex::new(None);

pub(crate) fn parse_encoders(output: &str) -> Vec<String> {
    output
        .lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let flags = parts.next()?;
            let name = parts.next()?;
            (flags.len() == 6 && flags.chars().next().is_some_and(|ch| matches!(ch, 'V' | 'A' | 'S'))).then(|| name.to_owned())
        })
        .collect()
}

pub fn media_capabilities(tools: &Tools) -> Result<MediaCapabilities, String> {
    let mut cache = CAPABILITIES.lock().unwrap_or_else(|error| error.into_inner());
    if let Some((path, capabilities)) = cache.as_ref() {
        if *path == tools.ffmpeg {
            return Ok(capabilities.clone());
        }
    }
    let output = capture(&tools.ffmpeg, &args(["-hide_banner", "-encoders"]), "список кодеров FFmpeg", Duration::from_secs(30))?;
    let encoders = parse_encoders(&output);
    let has = |name: &str| encoders.iter().any(|encoder| encoder == name);
    let all = [AudioFormat::Mp3, AudioFormat::M4a, AudioFormat::Wav, AudioFormat::Flac, AudioFormat::Opus, AudioFormat::Ogg, AudioFormat::Original];
    let capabilities = MediaCapabilities {
        audio_formats: all.into_iter().filter(|format| format.encoder().is_none_or(has)).collect(),
        h264_encoder: has("libopenh264"),
        vp9_encoder: has("libvpx-vp9"),
    };
    crate::diagnostics::log("media.capabilities", format!("{capabilities:?}"));
    *cache = Some((tools.ffmpeg.clone(), capabilities.clone()));
    Ok(capabilities)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn probe_summary_reports_real_streams() {
        let video = parse_probe(&json!({"streams": [
            {"codec_type": "video", "codec_name": "h264", "width": 1080, "height": 1920, "avg_frame_rate": "60000/1001"},
            {"codec_type": "audio", "codec_name": "aac", "bit_rate": "128000", "sample_rate": "44100"}
        ]}), Path::new("clip.mp4"));
        assert_eq!(video.summary(), "1080p · 59.94 fps · H.264 + AAC · MP4");
        let audio = parse_probe(&json!({"streams": [
            {"codec_type": "video", "codec_name": "mjpeg", "width": 600, "height": 600, "disposition": {"attached_pic": 1}},
            {"codec_type": "audio", "codec_name": "mp3", "bit_rate": "192000", "sample_rate": "48000"}
        ]}), Path::new("song.mp3"));
        assert!(!audio.has_video, "cover art is not a video");
        assert_eq!(audio.summary(), "MP3 · 192 кбит/с · 48 кГц · MP3");
        let hdr = parse_probe(&json!({"streams": [{"codec_type": "video", "codec_name": "vp9", "width": 3840, "height": 2160, "avg_frame_rate": "60/1", "color_transfer": "smpte2084"}]}), Path::new("a.mkv"));
        assert_eq!(hdr.summary(), "2160p (4K) · 60 fps · HDR · VP9 · MKV");
    }

    #[test]
    fn conversions_use_encoders_present_in_the_lgpl_build() {
        let text = |conversion| conversion_arguments(conversion).iter().map(|value| value.to_string_lossy().into_owned()).collect::<Vec<_>>().join(" ");
        let mov = text(Conversion { container: Container::Mov, encode_video: true, encode_audio: true, class: Some(2160) });
        assert!(mov.contains("-c:v libopenh264 -b:v 50M") && mov.contains("-c:a aac") && mov.contains("+faststart"), "{mov}");
        let webm = text(Conversion { container: Container::Webm, encode_video: false, encode_audio: true, class: None });
        assert!(webm.contains("-c:v copy") && webm.contains("-c:a libopus"), "{webm}");
        let encoders = parse_encoders(" V....D libopenh264          OpenH264 H.264 / AVC\n A....D libmp3lame           libmp3lame MP3\n ------\n Encoders:\n");
        assert_eq!(encoders, ["libopenh264", "libmp3lame"]);
    }
}
