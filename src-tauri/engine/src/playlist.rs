//! YouTube playlists: a quick list from `--flat-playlist`, without analysing formats of every video.
//! Videos are chosen by id and original position, so later changes in the playlist cannot
//! swap one video for another.
//!
//! Posts with several videos (a Pinterest carousel or Story Pin, a VK page with videos) use the
//! same list: each chosen video becomes its own download.

use std::time::Duration;

use serde::Serialize;
use serde_json::Value;
use url::Url;

use crate::{
    diagnostics,
    process::{args, capture},
    site_name, validate_url, Tools,
};

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    /// 1-based position in the playlist.
    pub index: u32,
    pub id: String,
    pub url: Option<String>,
    pub title: Option<String>,
    pub duration: Option<f64>,
    pub available: bool,
    /// The same video appeared earlier in the list.
    pub duplicate_of: Option<u32>,
    /// A photo (or another item without video) of a post: shown, never queued.
    #[serde(default)]
    pub photo: bool,
}

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Playlist {
    pub id: Option<String>,
    pub title: String,
    pub count: usize,
    /// Only when every available entry has a known duration.
    pub total_duration: Option<f64>,
    pub entries: Vec<Entry>,
    /// Entries that can be downloaded (videos that are available and not repeated).
    #[serde(default)]
    pub videos: usize,
    /// The item the link points at (Instagram `img_index`), when it is a video: preselected alone.
    #[serde(default)]
    pub preferred: Option<u32>,
    /// The list was cut at `LIST_LIMIT` entries.
    #[serde(default)]
    pub truncated: bool,
}

/// At most this many entries of a playlist or channel are listed (`--playlist-items 1:N`), so a
/// channel with thousands of videos never turns into thousands of requests or queued downloads.
pub const LIST_LIMIT: u32 = 500;

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum LinkKind {
    Video,
    Playlist,
    VideoInPlaylist,
}

/// Classifies a YouTube link without network access.
pub fn classify(url: &Url) -> LinkKind {
    if site_name(url) != "YouTube" {
        return LinkKind::Video;
    }
    let list = url.query_pairs().find(|(key, value)| key == "list" && !value.is_empty()).is_some();
    let video = url.query_pairs().any(|(key, value)| key == "v" && !value.is_empty())
        || url.host_str() == Some("youtu.be") && url.path().len() > 1
        || url.path().starts_with("/shorts/")
        || url.path().starts_with("/live/");
    match (list, video) {
        (true, true) => LinkKind::VideoInPlaylist,
        (true, false) => LinkKind::Playlist,
        (false, false) if youtube_channel(url) => LinkKind::Playlist,
        _ => LinkKind::Video,
    }
}

/// A channel or one of its tabs (`/@name`, `/@name/videos`, `/channel/UC…/shorts`, `/c/…`, `/user/…`).
/// yt-dlp lists them like a playlist; 0.6.1 silently downloaded only the first video.
pub fn youtube_channel(url: &Url) -> bool {
    let mut parts = url.path().trim_start_matches('/').split('/');
    let first = parts.next().unwrap_or_default();
    let named = first.starts_with('@') && first.len() > 1;
    let legacy = matches!(first, "channel" | "c" | "user") && parts.next().is_some_and(|name| !name.is_empty());
    named || legacy
}

fn valid_video_id(id: &str) -> bool {
    id.len() == 11 && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

pub fn parse(info: &Value) -> Result<Playlist, String> {
    if info["_type"].as_str() != Some("playlist") {
        return Err("По ссылке нет плейлиста.".into());
    }
    let mut entries: Vec<Entry> = Vec::new();
    for (position, entry) in info["entries"].as_array().into_iter().flatten().enumerate() {
        let index = position as u32 + 1;
        let id = entry["id"].as_str().unwrap_or_default().to_owned();
        let title = entry["title"].as_str().map(str::to_owned);
        let placeholder = title.as_deref().is_some_and(|title| {
            let lower = title.to_ascii_lowercase();
            lower.starts_with('[') && (lower.contains("private") || lower.contains("deleted") || lower.contains("unavailable"))
        });
        let restricted = matches!(entry["availability"].as_str(), Some("private" | "needs_auth" | "subscriber_only" | "premium_only"))
            || matches!(entry["live_status"].as_str(), Some("is_live" | "is_upcoming"));
        let available = valid_video_id(&id) && !placeholder && !restricted && !entry.is_null();
        let duplicate_of = entries.iter().find(|earlier| earlier.available && earlier.id == id).map(|earlier| earlier.index);
        entries.push(Entry {
            index,
            url: available.then(|| format!("https://www.youtube.com/watch?v={id}")),
            id,
            title: title.filter(|_| !placeholder),
            duration: entry["duration"].as_f64().filter(|value| *value > 0.0),
            available,
            duplicate_of,
            photo: false,
        });
    }
    let usable: Vec<&Entry> = entries.iter().filter(|entry| entry.available && entry.duplicate_of.is_none()).collect();
    let videos = usable.len();
    let total_duration = (!usable.is_empty() && usable.iter().all(|entry| entry.duration.is_some()))
        .then(|| usable.iter().filter_map(|entry| entry.duration).sum());
    Ok(Playlist {
        id: info["id"].as_str().map(str::to_owned),
        title: info["title"].as_str().filter(|title| !title.trim().is_empty()).unwrap_or("Плейлист").to_owned(),
        count: entries.len(),
        total_duration,
        entries,
        videos,
        preferred: None,
        truncated: false,
    })
}

/// Pinterest pins (a carousel or Story Pin may hold several videos) and VK pages that are not a
/// single video or clip (a wall post, a channel or a playlist).
/// Instagram posts (`/p/…`, `/user/p/…`, `/tv/…`) can be carousels of photos and videos; a Reel is
/// always one video.
pub fn posts_may_have_several(url: &Url) -> bool {
    match site_name(url) {
        "Pinterest" => true,
        "VK Видео" => !vk_single_video(url),
        "Instagram" => instagram_post(url),
        _ => false,
    }
}

fn instagram_post(url: &Url) -> bool {
    let parts: Vec<&str> = url.path().split('/').filter(|part| !part.is_empty()).collect();
    match parts.as_slice() {
        [kind, id, ..] | [_, kind, id, ..] if matches!(*kind, "p" | "tv") && !id.is_empty() => true,
        _ => false,
    }
}

/// The carousel item a shared Instagram link points at (`?img_index=3`), 1-based.
fn instagram_index(url: &Url) -> Option<u32> {
    if site_name(url) != "Instagram" {
        return None;
    }
    url.query_pairs().find(|(key, _)| key == "img_index").and_then(|(_, value)| value.parse::<u32>().ok()).filter(|index| *index >= 1)
}

/// An entry that yt-dlp resolved completely but that has no media formats: a photo of a carousel.
/// A lazy entry (only `url`, no `formats` key) is not a photo: it is resolved when downloaded.
pub fn is_photo(entry: &Value) -> bool {
    entry["formats"].as_array().is_some_and(Vec::is_empty) && entry["url"].as_str().map_or(true, |link| !looks_like_media(link))
}

fn looks_like_media(link: &str) -> bool {
    let path = link.split(['?', '#']).next().unwrap_or_default().to_ascii_lowercase();
    [".mp4", ".m3u8", ".mpd", ".webm", ".mov"].iter().any(|ext| path.ends_with(ext))
}

/// `video-1_2`, `clip-1_2`, `video_ext.php?oid=…&id=…`, or any page opened on one video (`z=video-1_2`).
fn vk_single_video(url: &Url) -> bool {
    let single = |text: &str| {
        let text = text.trim_start_matches('/');
        ["video", "clip"].iter().any(|kind| {
            text.strip_prefix(kind).is_some_and(|rest| {
                let rest = rest.strip_prefix('-').unwrap_or(rest);
                let mut parts = rest.splitn(2, '_');
                let owner = parts.next().unwrap_or_default();
                let id: String = parts.next().unwrap_or_default().chars().take_while(char::is_ascii_digit).collect();
                !owner.is_empty() && owner.bytes().all(|b| b.is_ascii_digit()) && !id.is_empty()
            })
        })
    };
    single(url.path())
        || url.path().starts_with("/video_ext.php")
        || url.query_pairs().any(|(key, value)| key == "z" && single(&value))
}

/// The videos of a post, when there are several. `None`: one video, download it as usual.
pub fn inspect_post(value: &str, tools: &Tools) -> Result<Option<Playlist>, String> {
    let url = validate_url(value)?;
    if !posts_may_have_several(&url) {
        return Ok(None);
    }
    let mut arguments = tools.yt_args()?;
    // Photos of a carousel have no formats: without the flag yt-dlp stops on the first one.
    let limit = format!("1:{LIST_LIMIT}");
    arguments.extend(args(["--yes-playlist", "--flat-playlist", "--ignore-no-formats-error", "--playlist-items", limit.as_str(), "--skip-download", "-J", "--", url.as_str()]));
    let output = capture(&tools.yt_dlp, &arguments, "состав публикации", Duration::from_secs(180))
        .map_err(|error| format!("Не удалось получить сведения о видео. {}", crate::short_error(&error)))?;
    let info: Value = output
        .lines()
        .find(|line| line.starts_with('{'))
        .and_then(|line| serde_json::from_str(line).ok())
        .ok_or("Загрузчик не вернул сведения о видео.")?;
    let mut post = parse_post(&info);
    if let Some(post) = post.as_mut() {
        post.preferred = instagram_index(&url).filter(|index| post.entries.iter().any(|entry| entry.index == *index && entry.available));
    }
    diagnostics::log(
        "post.inspect",
        match &post {
            Some(post) => format!("site={}; items={}; videos={}; photos={}", site_name(&url), post.count, post.videos, post.entries.iter().filter(|entry| entry.photo).count()),
            None => format!("site={}; items=1", site_name(&url)),
        },
    );
    Ok(post)
}

/// A failed preliminary check of a post. It is a warning, not an error: the interface then queues the
/// download as usual, and that task reports the problem once (ERROR `download.error`, with «Повторить»).
/// The technical details stay here, in the diagnostic journal.
pub fn log_inspect_failure(error: &str) {
    diagnostics::warn("post.inspect_warning", format!("{error} (предварительная проверка публикации; ошибку один раз покажет задача в очереди)"));
}

/// A post as a list. Entries with their own page get its link; videos that only exist inside this
/// post (a Pinterest carousel) get none and are downloaded by position from the post link.
pub fn parse_post(info: &Value) -> Option<Playlist> {
    if info["_type"].as_str() != Some("playlist") {
        return None;
    }
    let raw = info["entries"].as_array()?;
    // One entry that is a video: an ordinary download. A single photo is still reported as a post,
    // so the window can say that there is no video instead of failing in the queue.
    if raw.len() < 2 && !raw.first().is_some_and(is_photo) {
        return None;
    }
    let entries: Vec<Entry> = raw
        .iter()
        .enumerate()
        .map(|(position, entry)| {
            let page = entry["url"].as_str().or(entry["webpage_url"].as_str()).filter(|link| {
                validate_url(link).is_ok() && Some(*link) != info["webpage_url"].as_str() && !entry["formats"].is_array()
            });
            let photo = !entry.is_null() && is_photo(entry);
            Entry {
                // The original position: yt-dlp's --playlist-items counts photos too.
                index: entry["playlist_index"].as_u64().map_or(position as u32 + 1, |index| index as u32),
                id: entry["id"].as_str().unwrap_or_default().to_owned(),
                url: page.map(str::to_owned),
                title: if photo { Some("Фото".to_owned()) } else { entry["title"].as_str().map(str::to_owned) },
                duration: entry["duration"].as_f64().filter(|value| *value > 0.0),
                available: !entry.is_null() && !photo,
                duplicate_of: None,
                photo,
            }
        })
        .collect();
    let mut entries = entries;
    for position in 0..entries.len() {
        let (earlier, rest) = entries.split_at_mut(position);
        let entry = &mut rest[0];
        if entry.available && !entry.id.is_empty() {
            entry.duplicate_of = earlier.iter().find(|other| other.available && other.id == entry.id).map(|other| other.index);
        }
    }
    let usable: Vec<&Entry> = entries.iter().filter(|entry| entry.available && entry.duplicate_of.is_none()).collect();
    let videos = usable.len();
    let total_duration = (!usable.is_empty() && usable.iter().all(|entry| entry.duration.is_some())).then(|| usable.iter().filter_map(|entry| entry.duration).sum());
    Some(Playlist {
        id: info["id"].as_str().map(str::to_owned),
        title: info["title"].as_str().filter(|title| !title.trim().is_empty()).unwrap_or("Видео публикации").to_owned(),
        count: entries.len(),
        total_duration,
        entries,
        videos,
        preferred: None,
        truncated: false,
    })
}

pub fn inspect(value: &str, tools: &Tools) -> Result<Playlist, String> {
    let url = validate_url(value)?;
    if classify(&url) == LinkKind::Video {
        return Err("В ссылке нет плейлиста YouTube.".into());
    }
    let mut arguments = tools.yt_args()?;
    let limit = format!("1:{LIST_LIMIT}");
    arguments.extend(args(["--yes-playlist", "--flat-playlist", "--playlist-items", limit.as_str(), "--skip-download", "-J", "--", url.as_str()]));
    let output = capture(&tools.yt_dlp, &arguments, "список плейлиста", Duration::from_secs(180))
        .map_err(|error| format!("Не удалось получить плейлист. {}", crate::short_error(&error)))?;
    let info: Value = output
        .lines()
        .find(|line| line.starts_with('{'))
        .and_then(|line| serde_json::from_str(line).ok())
        .ok_or("yt-dlp не вернул список плейлиста.")?;
    let mut playlist = parse(&info)?;
    playlist.truncated = playlist.count >= LIST_LIMIT as usize;
    diagnostics::log(
        "playlist.inspect",
        format!(
            "entries={}; unavailable={}; duplicates={}",
            playlist.count,
            playlist.entries.iter().filter(|entry| !entry.available).count(),
            playlist.entries.iter().filter(|entry| entry.duplicate_of.is_some()).count()
        ),
    );
    Ok(playlist)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_post_check_is_one_warning_with_details_not_a_second_error() {
        let _serial = diagnostics::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        diagnostics::reset_for_tests(dir.path().to_owned());
        log_inspect_failure("Не удалось получить сведения о видео. [Pinterest+little_alexey] 373939575332263872: В этом пине нет видео");
        diagnostics::flush();
        let text = std::fs::read_to_string(dir.path().join(diagnostics::FILE_NAME)).unwrap();
        let line = text.lines().find(|line| line.contains("post.inspect_warning")).expect("logged");
        assert!(line.contains(" WARN "), "{line}");
        assert!(line.contains("373939575332263872: В этом пине нет видео"), "technical details are kept: {line}");
        assert!(!text.lines().any(|line| line.contains(" ERROR ")), "{text}");
    }
    use serde_json::json;

    #[test]
    fn links_are_classified_without_network() {
        let kind = |value: &str| classify(&Url::parse(value).unwrap());
        assert_eq!(kind("https://www.youtube.com/watch?v=dQw4w9WgXcQ"), LinkKind::Video);
        assert_eq!(kind("https://www.youtube.com/playlist?list=PL123"), LinkKind::Playlist);
        assert_eq!(kind("https://www.youtube.com/watch?v=dQw4w9WgXcQ&list=PL123&index=4"), LinkKind::VideoInPlaylist);
        assert_eq!(kind("https://youtu.be/dQw4w9WgXcQ?list=PL123"), LinkKind::VideoInPlaylist);
        assert_eq!(kind("https://www.youtube.com/watch?v=dQw4w9WgXcQ&list="), LinkKind::Video);
        assert_eq!(kind("https://www.instagram.com/reel/abc/?list=x"), LinkKind::Video);
    }

    #[test]
    fn only_posts_that_can_hold_several_videos_are_inspected() {
        let several = |value: &str| posts_may_have_several(&Url::parse(value).unwrap());
        assert!(several("https://ru.pinterest.com/pin/373939575332263872/"));
        assert!(several("https://www.pinterest.de/pin/1/"));
        assert!(several("https://vk.com/wall-1_2"));
        assert!(several("https://vkvideo.ru/@mobidevices"));
        assert!(several("https://vk.com/video/playlist/-1_2"));
        assert!(!several("https://vkvideo.ru/video-18403220_456239696"));
        assert!(!several("https://vk.com/video205387401_165548505"));
        assert!(!several("https://m.vk.com/clip-74006511_456247211"));
        assert!(!several("https://vk.com/clips-74006511?z=clip-74006511_456247211"));
        assert!(!several("https://vk.com/videos-77521?z=video-77521_162222515%2Fclub77521"));
        assert!(!several("https://vk.com/video_ext.php?oid=-77521&id=162222515&hash=x"));
        assert!(!several("https://www.youtube.com/watch?v=dQw4w9WgXcQ"));
        // 0.7.0: an Instagram post can be a carousel (0.6.1 took its first item only); a Reel cannot.
        assert!(several("https://www.instagram.com/p/abc/"));
        assert!(several("https://www.instagram.com/petertarka/p/Dg7o2IxFV72/"));
        assert!(several("https://www.instagram.com/p/abc/?img_index=2"));
        assert!(several("https://www.instagram.com/tv/abc/"));
        assert!(!several("https://www.instagram.com/reel/abc/"));
        assert!(!several("https://www.instagram.com/reels/abc/"));
        assert!(!several("https://www.instagram.com/petertarka/"));
    }

    #[test]
    fn youtube_channels_and_tabs_are_lists_not_one_video() {
        let kind = |value: &str| classify(&Url::parse(value).unwrap());
        for link in ["https://www.youtube.com/@mkbhd", "https://www.youtube.com/@mkbhd/videos", "https://www.youtube.com/@mkbhd/shorts",
            "https://www.youtube.com/@mkbhd/streams", "https://www.youtube.com/channel/UCBJycsmduvYEL83R_U4JriQ", "https://m.youtube.com/c/name/videos",
            "https://www.youtube.com/user/name", "https://music.youtube.com/playlist?list=OLAK5uy_x"] {
            assert_eq!(kind(link), LinkKind::Playlist, "{link}");
        }
        for link in ["https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=42s", "https://youtu.be/dQw4w9WgXcQ?si=abc&t=10", "https://www.youtube.com/shorts/dQw4w9WgXcQ",
            "https://www.youtube.com/embed/dQw4w9WgXcQ", "https://music.youtube.com/watch?v=dQw4w9WgXcQ", "https://www.youtube.com/live/dQw4w9WgXcQ"] {
            assert_eq!(kind(link), LinkKind::Video, "{link}");
        }
    }

    #[test]
    fn live_and_upcoming_entries_of_a_channel_are_not_selectable() {
        let info = json!({"_type": "playlist", "title": "Live", "entries": [
            {"id": "aaaaaaaaaaa", "title": "Запись", "live_status": "was_live", "duration": 60.0},
            {"id": "bbbbbbbbbbb", "title": "Сейчас в эфире", "live_status": "is_live"},
            {"id": "ccccccccccc", "title": "Скоро", "live_status": "is_upcoming"}]});
        let list = parse(&info).unwrap();
        assert_eq!(list.entries.iter().map(|entry| entry.available).collect::<Vec<_>>(), [true, false, false]);
        assert_eq!(list.videos, 1);
    }

    /// The shape of yt-dlp 2026.12.12's Instagram extractor for a mixed carousel (`_extract_product`):
    /// every `carousel_media` item becomes an entry with the post's metadata; photos have no formats.
    fn instagram_carousel() -> Value {
        json!({
            "_type": "playlist", "id": "Dg7o2IxFV72", "title": "Post by petertarka", "channel": "petertarka",
            "webpage_url": "https://www.instagram.com/petertarka/p/Dg7o2IxFV72/",
            "entries": [
                {"id": "3700000000000000001", "title": "Video by petertarka", "formats": [], "playlist_index": 1},
                {"id": "3700000000000000002", "title": "Video by petertarka", "duration": 11.5, "playlist_index": 2,
                 "formats": [{"format_id": "dash-1", "url": "https://scontent.cdninstagram.com/a.mp4", "vcodec": "avc1", "width": 720, "height": 1280}]},
                {"id": "3700000000000000003", "title": "Video by petertarka", "formats": [], "playlist_index": 3},
                {"id": "3700000000000000004", "title": "Video by petertarka", "duration": 7.0, "playlist_index": 4,
                 "formats": [{"format_id": "dash-2", "url": "https://scontent.cdninstagram.com/b.mp4", "vcodec": "avc1", "width": 1080, "height": 1080}]}
            ]
        })
    }

    #[test]
    fn an_instagram_carousel_lists_every_video_and_skips_photos_keeping_positions() {
        let post = parse_post(&instagram_carousel()).unwrap();
        assert_eq!(post.count, 4);
        assert_eq!(post.videos, 2);
        let videos: Vec<u32> = post.entries.iter().filter(|entry| entry.available).map(|entry| entry.index).collect();
        assert_eq!(videos, [2, 4], "original positions survive the photo filter");
        assert!(post.entries.iter().filter(|entry| entry.photo).all(|entry| !entry.available && entry.title.as_deref() == Some("Фото")));
        assert!(post.entries.iter().all(|entry| entry.url.is_none()), "items are downloaded by position from the post link");
        assert_eq!(post.total_duration, Some(18.5));
        // A post with one photo only is still a post, so the window can say «нет видео».
        let photo = json!({"_type": "playlist", "entries": [{"id": "1", "formats": []}]});
        assert_eq!(parse_post(&photo).unwrap().videos, 0);
    }

    #[test]
    fn instagram_img_index_points_at_one_item() {
        assert_eq!(instagram_index(&Url::parse("https://www.instagram.com/p/x/?img_index=4").unwrap()), Some(4));
        assert_eq!(instagram_index(&Url::parse("https://www.instagram.com/p/x/?img_index=0").unwrap()), None);
        assert_eq!(instagram_index(&Url::parse("https://www.instagram.com/p/x/").unwrap()), None);
        assert_eq!(instagram_index(&Url::parse("https://ru.pinterest.com/pin/1/?img_index=2").unwrap()), None);
    }

    #[test]
    fn lazy_entries_are_not_mistaken_for_photos() {
        assert!(!is_photo(&json!({"_type": "url", "url": "https://vk.com/video-1_2"})));
        assert!(!is_photo(&json!({"id": "1", "formats": [{"url": "https://x/a.mp4"}]})));
        assert!(is_photo(&json!({"id": "1", "formats": []})));
        assert!(!is_photo(&json!({"id": "1", "formats": [], "url": "https://v.pinimg.com/a.mp4"})));
    }

    #[test]
    fn repeated_items_of_a_post_are_marked_once() {
        let mut info = instagram_carousel();
        info["entries"][3]["id"] = json!("3700000000000000002");
        let post = parse_post(&info).unwrap();
        assert_eq!(post.entries[3].duplicate_of, Some(2));
        assert_eq!(post.videos, 1);
    }

    #[test]
    fn a_pinterest_carousel_becomes_a_list_of_separate_videos() {
        // Shaped like Little Alexey's Pinterest plugin output for a carousel with two videos.
        let info = json!({
            "_type": "playlist", "id": "373939575332263872", "title": "Пин",
            "webpage_url": "https://ru.pinterest.com/pin/373939575332263872/",
            "entries": [
                {"id": "373939575332263872-1", "title": "Пин — видео 1 из 2", "duration": 12.0,
                 "webpage_url": "https://www.pinterest.com/pin/373939575332263872/", "formats": [{"url": "https://v1.pinimg.com/a.mp4"}]},
                {"id": "373939575332263872-2", "title": "Пин — видео 2 из 2", "duration": 8.0,
                 "webpage_url": "https://www.pinterest.com/pin/373939575332263872/", "formats": [{"url": "https://v1.pinimg.com/b.mp4"}]}
            ]
        });
        let post = parse_post(&info).unwrap();
        assert_eq!(post.count, 2);
        assert!(post.entries.iter().all(|entry| entry.url.is_none() && entry.available), "downloaded by position");
        assert_eq!(post.entries[1].index, 2);
        assert_eq!(post.total_duration, Some(20.0));
        assert!(parse_post(&json!({"_type": "playlist", "entries": [{"id": "1"}]})).is_none(), "one video: no list");
        assert!(parse_post(&json!({"id": "x", "formats": []})).is_none());
    }

    #[test]
    fn a_vk_page_with_videos_lists_their_own_links() {
        let info = json!({
            "_type": "playlist", "id": "-17892518_all", "title": "Видео сообщества",
            "entries": [
                {"_type": "url", "id": "-17892518_456239001", "url": "https://vk.com/video-17892518_456239001", "title": "Первое", "duration": 61},
                {"_type": "url", "id": "-17892518_456239002", "url": "https://vk.com/video-17892518_456239002", "title": "Второе"}
            ]
        });
        let post = parse_post(&info).unwrap();
        assert_eq!(post.entries[0].url.as_deref(), Some("https://vk.com/video-17892518_456239001"));
        assert_eq!(post.total_duration, None);
    }

    #[test]
    fn flat_entries_keep_positions_and_mark_problems() {
        // Shaped like `yt-dlp --flat-playlist -J` for a YouTube playlist.
        let info = json!({
            "_type": "playlist", "id": "PL123", "title": "Мой плейлист",
            "entries": [
                {"_type": "url", "id": "aaaaaaaaaaa", "title": "Первое", "duration": 61.0},
                {"_type": "url", "id": "bbbbbbbbbbb", "title": "[Private video]", "duration": null},
                {"_type": "url", "id": "ccccccccccc", "title": "Третье", "duration": 30.5},
                {"_type": "url", "id": "aaaaaaaaaaa", "title": "Первое", "duration": 61.0},
                {"_type": "url", "id": "ddddddddddd", "title": "Для подписчиков", "availability": "subscriber_only"},
                {"_type": "url", "id": "bad/id", "title": "Странное"}
            ]
        });
        let playlist = parse(&info).unwrap();
        assert_eq!(playlist.count, 6);
        assert_eq!(playlist.title, "Мой плейлист");
        let entry = |index: usize| &playlist.entries[index];
        assert!(entry(0).available && entry(0).url.as_deref() == Some("https://www.youtube.com/watch?v=aaaaaaaaaaa"));
        assert!(!entry(1).available && entry(1).title.is_none(), "placeholder title is not shown as a name");
        assert_eq!(entry(3).duplicate_of, Some(1));
        assert!(!entry(4).available);
        assert!(!entry(5).available && entry(5).url.is_none());
        assert_eq!(playlist.total_duration, Some(91.5), "duplicates and unavailable videos are not counted");
        let partial = parse(&json!({"_type": "playlist", "entries": [{"id": "aaaaaaaaaaa"}, {"id": "ccccccccccc", "duration": 5.0}]})).unwrap();
        assert_eq!(partial.total_duration, None, "unknown when some durations are missing");
        assert_eq!(partial.title, "Плейлист");
        assert!(parse(&json!({"_type": "video", "id": "x"})).is_err());
    }
}
