//! Anonymous task history and the support archive the user saves by hand.
//! Nothing here sends data: the ZIP is written only to the path the user picked.

use std::{
    collections::VecDeque,
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Instant, SystemTime},
};

use serde::Serialize;
use zip::{write::SimpleFileOptions, CompressionMethod, ZipWriter};

use crate::{diagnostics, monitor, DownloadRequest};

const KEEP_TASKS: usize = 50;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskRecord {
    pub id: u64,
    pub platform: &'static str,
    pub kind: &'static str,
    pub format: String,
    pub quality: Option<String>,
    pub playlist_item: bool,
    pub captions: bool,
    pub recognize: bool,
    pub state: &'static str,
    pub started: String,
    pub duration_ms: Option<u128>,
    pub output_bytes: Option<u64>,
    pub error: Option<String>,
    #[serde(skip)]
    clock: Option<Instant>,
}

static TASKS: Mutex<VecDeque<TaskRecord>> = Mutex::new(VecDeque::new());

/// Site category only; the link itself is never stored.
pub fn platform(url: &str) -> &'static str {
    let host = url::Url::parse(url).ok().and_then(|url| url.host_str().map(str::to_ascii_lowercase)).unwrap_or_default();
    let is = |domain: &str| host == domain || host.ends_with(&format!(".{domain}"));
    if is("youtube.com") || is("youtu.be") {
        "youtube"
    } else if is("instagram.com") {
        "instagram"
    } else if crate::pinterest_host(&host) || is("pin.it") {
        "pinterest"
    } else if is("vkvideo.ru") || is("vk.com") || is("vk.ru") {
        "vk"
    } else {
        "other"
    }
}

pub fn task_started(id: u64, request: &DownloadRequest) {
    let (kind, format, quality) = request.output.describe();
    let record = TaskRecord {
        id,
        platform: platform(&request.url),
        kind,
        format,
        quality,
        playlist_item: request.playlist.is_some(),
        captions: request.captions.is_some(),
        recognize: request.captions.as_ref().is_some_and(|captions| captions.recognize),
        state: "active",
        started: diagnostics::timestamp(SystemTime::now()),
        duration_ms: None,
        output_bytes: None,
        error: None,
        clock: Some(Instant::now()),
    };
    diagnostics::info(
        "task.start",
        format!(
            "{} · {} {}{}{}",
            record.platform,
            record.kind,
            record.format,
            record.quality.as_deref().map(|q| format!(" {q}")).unwrap_or_default(),
            if record.playlist_item { " · плейлист" } else { "" }
        ),
    );
    if let Ok(mut tasks) = TASKS.lock() {
        tasks.retain(|task| task.id != id);
        if tasks.len() == KEEP_TASKS {
            tasks.pop_front();
        }
        tasks.push_back(record);
    }
}

/// A task cancelled by the user. `saved`: the media file had already been saved and stays.
pub fn task_cancelled(id: u64, saved: bool) {
    if let Ok(mut tasks) = TASKS.lock() {
        if let Some(task) = tasks.iter_mut().find(|task| task.id == id) {
            task.duration_ms = task.clock.map(|clock| clock.elapsed().as_millis());
            task.state = if saved { "cancelled_saved" } else { "cancelled" };
        }
    }
}

pub fn task_finished(id: u64, outcome: Result<(Option<u64>, bool), &str>) {
    if let Ok(mut tasks) = TASKS.lock() {
        if let Some(task) = tasks.iter_mut().find(|task| task.id == id) {
            task.duration_ms = task.clock.map(|clock| clock.elapsed().as_millis());
            match outcome {
                Ok((bytes, warning)) => {
                    task.state = if warning { "warning" } else { "done" };
                    task.output_bytes = bytes;
                }
                Err(error) => {
                    task.state = "error";
                    task.error = Some(diagnostics::redact(error).chars().take(300).collect());
                }
            }
        }
    }
}

pub fn tasks() -> Vec<TaskRecord> {
    TASKS.lock().map(|tasks| tasks.iter().cloned().collect()).unwrap_or_default()
}

/// What the archive will contain, shown in the window before saving.
pub const CONTENTS: [(&str, &str); 8] = [
    ("summary.txt", "версия, окружение, последние ошибки"),
    ("application.log", "снимок текущего журнала"),
    ("previous/*.log", "предыдущие журналы (до 4 файлов по 2 МБ)"),
    ("components.json", "версии и состояние компонентов"),
    ("system_info.json", "Windows, архитектура, WebView2, процессор, память"),
    ("tasks.json", "последние задачи без ссылок и названий"),
    ("performance.json", "нагрузка за последний час"),
    ("crash_report.txt", "только если было аварийное завершение"),
];

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Exported {
    pub path: PathBuf,
    pub files: Vec<String>,
    pub bytes: u64,
}

fn text_entry(zip: &mut ZipWriter<File>, name: &str, text: &str, options: SimpleFileOptions, files: &mut Vec<String>) -> io::Result<()> {
    // Second privacy pass right before the text leaves the journal folder.
    let clean = diagnostics::scrub(text);
    zip.start_file(name, options).map_err(io::Error::other)?;
    zip.write_all(clean.as_bytes())?;
    files.push(name.to_owned());
    Ok(())
}

/// Builds `Little_Alexey_Support_*.zip` at `destination`. Works while downloads run: the current
/// journal is copied under the writer lock and the archive is written to a temporary file first.
pub fn export(destination: &Path, components: &serde_json::Value, system: &serde_json::Value) -> Result<Exported, String> {
    export_with(destination, components, system, &[])
}

/// `export` with additional text files (the built-in check adds its own report).
pub fn export_with(destination: &Path, components: &serde_json::Value, system: &serde_json::Value, extra: &[(&str, String)]) -> Result<Exported, String> {
    let fail = |error: String| {
        diagnostics::error("report.error", &error);
        format!("Не удалось сохранить отчёт. {error}")
    };
    let folder = destination.parent().filter(|folder| folder.is_dir()).ok_or_else(|| fail("папка не найдена".into()))?;
    let mut temp = tempfile::Builder::new().prefix(".little-alexey-report-").suffix(".part").tempfile_in(folder).map_err(|e| fail(e.to_string()))?;
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    let mut files = Vec::new();
    {
        let mut zip = ZipWriter::new(temp.reopen().map_err(|e| fail(e.to_string()))?);
        let status = diagnostics::status();
        let problems = diagnostics::recent_problems();
        let generated = diagnostics::timestamp(SystemTime::now());
        let mut summary = format!(
            "Little Alexey — диагностический отчёт\n\
             Создан: {generated}\nВерсия: {}\nСборка: {}\nСеанс: {}\n\
             Ошибок в сеансе: {}, предупреждений: {}, запись журнала: {}\n\n\
             Окружение:\n{}\n\nКомпоненты:\n{}\n\nПоследние ошибки и предупреждения сеанса:\n",
            env!("CARGO_PKG_VERSION"),
            option_env!("LITTLE_ALEXEY_BUILD").unwrap_or("local"),
            status.session,
            status.errors,
            status.warnings,
            status.state,
            serde_json::to_string_pretty(system).unwrap_or_default(),
            serde_json::to_string_pretty(components).unwrap_or_default(),
        );
        if problems.is_empty() {
            summary.push_str("нет\n");
        }
        for line in &problems {
            summary.push_str(line);
            summary.push('\n');
        }
        summary.push_str("\nВ архив не входят: скачанные видео, аудио, субтитры, модели, ссылки, названия публикаций, cookies и содержимое буфера обмена.\n");
        let write = |zip: &mut ZipWriter<File>, files: &mut Vec<String>| -> io::Result<()> {
            text_entry(zip, "summary.txt", &summary, options, files)?;
            let current = diagnostics::snapshot_current().unwrap_or_default();
            text_entry(zip, "application.log", &String::from_utf8_lossy(&current), options, files)?;
            for path in diagnostics::files().into_iter().skip(1) {
                if let Ok(bytes) = fs::read(&path) {
                    let name = format!("previous/{}", path.file_name().unwrap_or_default().to_string_lossy());
                    text_entry(zip, &name, &String::from_utf8_lossy(&bytes), options, files)?;
                }
            }
            text_entry(zip, "components.json", &serde_json::to_string_pretty(components).unwrap_or_default(), options, files)?;
            text_entry(zip, "system_info.json", &serde_json::to_string_pretty(system).unwrap_or_default(), options, files)?;
            text_entry(zip, "tasks.json", &serde_json::to_string_pretty(&tasks()).unwrap_or_default(), options, files)?;
            text_entry(zip, "performance.json", &serde_json::to_string_pretty(&monitor::samples()).unwrap_or_default(), options, files)?;
            for (name, text) in extra {
                text_entry(zip, name, text, options, files)?;
            }
            if let Some(crash) = diagnostics::directory().map(|dir| dir.join(diagnostics::CRASH_FILE_NAME)).filter(|path| path.is_file()) {
                let text = fs::read_to_string(crash)?;
                text_entry(zip, "crash_report.txt", &text, options, files)?;
            }
            Ok(())
        };
        write(&mut zip, &mut files).map_err(|e| fail(e.to_string()))?;
        zip.finish().map_err(|e| fail(e.to_string()))?.sync_all().map_err(|e| fail(e.to_string()))?;
    }
    temp.as_file_mut().sync_all().map_err(|e| fail(e.to_string()))?;
    temp.persist(destination).map_err(|e| fail(e.error.to_string()))?;
    let bytes = fs::metadata(destination).map(|meta| meta.len()).unwrap_or(0);
    diagnostics::info("report.saved", format!("файлов {}, {} КБ", files.len(), bytes / 1024));
    Ok(Exported { path: destination.to_owned(), files, bytes })
}

/// Default name: Little_Alexey_Support_YYYY-MM-DD_HH-mm-ss.zip (local time is not known here
/// without extra crates, so the window passes its own local time string).
pub fn default_name(local: &str) -> String {
    let safe: String = local.chars().filter(|ch| ch.is_ascii_digit() || *ch == '-' || *ch == '_').take(19).collect();
    format!("Little_Alexey_Support_{safe}.zip")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn archive_contains_only_scrubbed_text_and_no_fake_crash_report() {
        let _serial = diagnostics::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let logs = dir.path().join("logs");
        fs::create_dir_all(&logs).unwrap();
        diagnostics::reset_for_tests(logs.clone());
        diagnostics::error("download.error", r"C:\Users\rhino\Videos https://youtube.com/watch?v=abc token=xyz");
        let request: DownloadRequest = serde_json::from_value(serde_json::json!({
            "url": "https://www.youtube.com/watch?v=private", "directory": "C:\\Users\\rhino\\Videos",
            "output": {"kind": "video", "container": "mp4", "quality": 1080, "limit": "strict", "hdr": false},
            "captions": {"language": "russian", "recognize": true}
        }))
        .unwrap();
        task_started(41, &request);
        task_finished(41, Err(r"Нет места на диске C:\Users\rhino\Videos\Секретное видео.mp4"));
        let target = dir.path().join(default_name("2026-12-15_10-00-00"));
        let exported = export(&target, &serde_json::json!({"yt-dlp": "2026.12.12"}), &serde_json::json!({"os": "test"})).unwrap();
        assert!(target.is_file() && exported.files.contains(&"tasks.json".to_owned()));
        assert!(!exported.files.contains(&"crash_report.txt".to_owned()));
        let mut zip = zip::ZipArchive::new(File::open(&target).unwrap()).unwrap();
        for index in 0..zip.len() {
            let mut entry = zip.by_index(index).unwrap();
            let mut text = String::new();
            entry.read_to_string(&mut text).unwrap();
            assert!(!diagnostics::looks_sensitive(&text), "{}: {text}", entry.name());
            assert!(!text.contains("rhino") && !text.contains("youtube.com/watch") && !text.contains("xyz"), "{}", entry.name());
        }
        let tasks: String = { let mut s = String::new(); zip.by_name("tasks.json").unwrap().read_to_string(&mut s).unwrap(); s };
        assert!(tasks.contains("\"platform\": \"youtube\"") && tasks.contains("\"recognize\": true"));
        assert!(fs::read_dir(dir.path()).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().ends_with(".part")));
    }

    #[test]
    fn export_while_the_journal_is_being_written() {
        let _serial = diagnostics::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let logs = dir.path().join("logs");
        fs::create_dir_all(&logs).unwrap();
        diagnostics::reset_for_tests(logs);
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let writer = {
            let stop = std::sync::Arc::clone(&stop);
            std::thread::spawn(move || {
                let mut n = 0_u64;
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    diagnostics::info("test.concurrent", format!("{n} строка без обрыва"));
                    n += 1;
                }
                n
            })
        };
        std::thread::sleep(std::time::Duration::from_millis(50));
        let mut archives = 0;
        for k in 0..5 {
            let target = dir.path().join(format!("r{k}.zip"));
            export(&target, &serde_json::json!({}), &serde_json::json!({})).unwrap();
            let mut zip = zip::ZipArchive::new(File::open(&target).unwrap()).unwrap();
            let mut text = String::new();
            zip.by_name("application.log").unwrap().read_to_string(&mut text).unwrap();
            // Every copied line is complete: the copy is taken under the writer lock.
            assert!(text.lines().all(|line| line.ends_with("строка без обрыва") || !line.contains("test.concurrent")), "{}", text.lines().last().unwrap_or(""));
            archives += 1;
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let lines = writer.join().unwrap();
        assert!(lines > 100 && archives == 5);
    }

    #[test]
    fn platforms_are_categories_only() {
        assert_eq!(platform("https://youtu.be/x"), "youtube");
        assert_eq!(platform("https://www.instagram.com/reel/x"), "instagram");
        assert_eq!(platform("https://pin.it/x"), "pinterest");
        assert_eq!(platform("https://ru.pinterest.com/pin/1/"), "pinterest");
        assert_eq!(platform("https://www.pinterest.de/pin/1/"), "pinterest");
        assert_eq!(platform("https://vkvideo.ru/video-1_2"), "vk");
        assert_eq!(platform("https://m.vk.com/clip-1_2"), "vk");
        assert_eq!(platform("https://evil.example/youtube.com"), "other");
    }
}

#[cfg(test)]
mod example {
    use super::*;

    /// Writes an example archive from a synthetic session: `LITTLE_ALEXEY_EXAMPLE=dir cargo test example -- --ignored`.
    #[test]
    #[ignore]
    fn example_archive() {
        let _serial = diagnostics::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let out = PathBuf::from(std::env::var("LITTLE_ALEXEY_EXAMPLE").expect("LITTLE_ALEXEY_EXAMPLE"));
        let logs = tempfile::tempdir().unwrap();
        diagnostics::reset_for_tests(logs.path().to_owned());
        diagnostics::info("app.start", "Little Alexey 0.6.0 (сборка local); Windows 11 10.0.26100; x86_64; WebView2 143.0.3650.80");
        diagnostics::info("components.present", "yt-dlp 2026.12.12");
        diagnostics::info("components.present", "whisper b5907");
        let request: DownloadRequest = serde_json::from_value(serde_json::json!({
            "url": "https://www.youtube.com/watch?v=dQw4w9WgXcQ&si=SECRET", "directory": "C:\\Users\\rhino\\Downloads",
            "output": {"kind": "video", "container": "mp4", "quality": 1080, "limit": "strict", "hdr": false}, "captions": null
        })).unwrap();
        diagnostics::set_task(Some(1));
        task_started(1, &request);
        diagnostics::log("process.start", r"yt-dlp.exe: получение сведений (C:\Users\rhino\AppData\Local\com.rhinozu.littlealexey\components\yt-dlp)");
        diagnostics::log("process.stderr", "yt-dlp.exe: WARNING: [youtube] https://www.youtube.com/watch?v=dQw4w9WgXcQ: cookie=abc123 nsig extraction slow");
        diagnostics::info("download.saved", "файл .mp4, 48.2 МБ; 1080p · 30 fps · H.264 + AAC · MP4; subtitles=false; recognized=false");
        task_finished(1, Ok((Some(50_540_000), false)));
        diagnostics::set_task(Some(2));
        task_started(2, &request);
        diagnostics::log("download.error", r"Не удалось сохранить файл. Нет места на диске C:\Users\rhino\Downloads (os error 112)");
        task_finished(2, Err(r"Не удалось сохранить файл. Нет места на диске C:\Users\rhino\Downloads (os error 112)"));
        diagnostics::set_task(None);
        let target = out.join(default_name("2026-12-15_10-30-00"));
        let exported = export(
            &target,
            &serde_json::json!({"ready": true, "items": [{"name": "yt-dlp", "version": "2026.12.12", "status": "available"}, {"name": "whisper", "version": null, "status": "optional"}]}),
            &crate::monitor::system_info(Some("143.0.3650.80".into())),
        )
        .unwrap();
        println!("{} {:?}", exported.path.display(), exported.files);
    }
}
