#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
};

use little_alexey_engine::{
    cancel,
    components::{Components, Item, Kind, Report, Step},
    diagnostics::{self, Level},
    media_capabilities, monitor, playlist, report, selftest, DownloadRequest, DownloadResult, MediaCapabilities, Progress,
};
use tauri::{ipc::Channel, AppHandle, LogicalSize, Manager, State, WebviewWindow};
use tauri_plugin_clipboard_manager::ClipboardExt;
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_updater::UpdaterExt;

/// Downloads and component checks run independently. A check never replaces files that a
/// running download uses: new versions go to a new folder and become active for the next download.
struct AppState {
    components: Components,
    maintenance: Mutex<()>,
    downloads: Mutex<()>,
    active_downloads: AtomicUsize,
    /// «Проверить приложение» is running: an update of the app waits for it.
    selftest_active: std::sync::atomic::AtomicBool,
    /// Last component report, for the support archive.
    last_report: Mutex<Option<serde_json::Value>>,
    webview2: Option<String>,
    /// %LOCALAPPDATA%\com.rhinozu.littlealexey (components, models, the built-in check's folder).
    data: PathBuf,
}

struct DownloadGuard<'a>(&'a AtomicUsize);

impl Drop for DownloadGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

#[tauri::command]
fn download_folder(app: AppHandle) -> Option<PathBuf> {
    app.path().download_dir().ok().filter(|path| path.is_dir())
}

#[tauri::command]
async fn pick_folder(app: AppHandle, current: Option<PathBuf>) -> Result<Option<PathBuf>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut picker = app.dialog().file().set_title("Папка сохранения");
        if let Some(path) = current.filter(|path| path.is_dir()) {
            picker = picker.set_directory(path);
        }
        picker
            .blocking_pick_folder()
            .map(|path| path.into_path().map_err(|error| error.to_string()))
            .transpose()
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn check_components(
    state: State<'_, Arc<AppState>>,
    update: bool,
    progress: Channel<Step>,
) -> Result<Report, String> {
    let state = Arc::clone(&state);
    tauri::async_runtime::spawn_blocking(move || {
        let _maintenance = state
            .maintenance
            .try_lock()
            .map_err(|_| "Проверка компонентов уже выполняется.".to_owned())?;
        let report = state.components.check(
            update,
            || state.active_downloads.load(Ordering::SeqCst) > 0,
            |step| {
                let _ = progress.send(step);
            },
        );
        if let Ok(value) = serde_json::to_value(&report) {
            *state.last_report.lock().unwrap_or_else(|e| e.into_inner()) = Some(value);
        }
        Ok(report)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ComponentPresence {
    name: &'static str,
    present: bool,
    essential: bool,
    download_bytes: u64,
}

/// Quick look for the setup window: which components exist at all (no network, no programs started).
#[tauri::command]
fn component_presence(state: State<'_, Arc<AppState>>) -> Vec<ComponentPresence> {
    let mut list: Vec<ComponentPresence> = Kind::ALL
        .iter()
        .map(|&kind| ComponentPresence {
            name: kind.key(),
            present: state.components.present(kind),
            essential: kind.essential(),
            download_bytes: kind.download_size(),
        })
        .collect();
    // 0.9.0: the Whisper model is installed with the programs.
    list.push(ComponentPresence {
        name: "model",
        present: state.components.model_present(),
        essential: false,
        download_bytes: little_alexey_engine::components::MODEL_DOWNLOAD_BYTES,
    });
    list
}

/// Installs Whisper (or another component) right now when it is missing (repair before a recognition).
#[tauri::command]
async fn ensure_component(state: State<'_, Arc<AppState>>, name: String, progress: Channel<Step>) -> Result<Item, String> {
    let kind = Kind::ALL.into_iter().find(|kind| kind.key() == name).ok_or("Неизвестный компонент.")?;
    let state = Arc::clone(&state);
    tauri::async_runtime::spawn_blocking(move || {
        let _maintenance = state
            .maintenance
            .lock()
            .map_err(|_| "Проверка компонентов недоступна.".to_owned())?;
        Ok(state.components.ensure(kind, |step| {
            let _ = progress.send(step);
        }))
    })
    .await
    .map_err(|error| error.to_string())?
}

#[cfg(windows)]
fn explorer(arguments: &[std::ffi::OsString]) -> Result<(), String> {
    let root = std::env::var_os("SystemRoot").ok_or("Не найдена папка Windows.")?;
    std::process::Command::new(PathBuf::from(root).join("explorer.exe"))
        .args(arguments)
        .spawn()
        .map(|_| ())
        .map_err(|error| error.to_string())
}

#[tauri::command]
fn open_log_folder() -> Result<(), String> {
    let directory = diagnostics::directory().ok_or("Журнал недоступен.")?;
    #[cfg(windows)]
    return explorer(&[directory.into_os_string()]);
    #[cfg(not(windows))]
    {
        let _ = directory;
        Err("Доступно в Windows.".into())
    }
}

/// Opens Explorer with the saved report selected.
#[tauri::command]
fn reveal_file(path: PathBuf) -> Result<(), String> {
    if !path.is_file() {
        return Err("Файл не найден.".into());
    }
    #[cfg(windows)]
    {
        let mut select = std::ffi::OsString::from("/select,");
        select.push(path.as_os_str());
        return explorer(&[select]);
    }
    #[cfg(not(windows))]
    Err("Доступно в Windows.".into())
}

#[tauri::command]
fn diagnostics_status() -> diagnostics::Status {
    diagnostics::status()
}

#[tauri::command]
fn read_log(levels: Vec<String>, skip: usize, limit: usize) -> diagnostics::Page {
    let levels: Vec<Level> = levels.iter().filter_map(|level| Level::parse(level)).collect();
    diagnostics::read_page(&levels, skip, limit)
}

/// Window events: one entry point for the frontend, with a level, subsystem and task id.
#[tauri::command]
fn log_event(level: String, subsystem: String, event: String, message: String, task: Option<u64>) {
    let level = Level::parse(&level).unwrap_or(Level::Info);
    let subsystem = format!("ui-{}", subsystem.chars().filter(char::is_ascii_alphanumeric).take(10).collect::<String>());
    let event: String = format!("ui.{}", event.chars().filter(|ch| ch.is_ascii_alphanumeric() || *ch == '_' || *ch == '.').take(40).collect::<String>());
    diagnostics::write(level, Some(&subsystem), task, &event, &message.chars().take(2000).collect::<String>());
}

#[derive(serde::Serialize)]
struct ReportContents {
    name: &'static str,
    description: &'static str,
}

#[tauri::command]
fn report_contents() -> Vec<ReportContents> {
    report::CONTENTS.iter().map(|&(name, description)| ReportContents { name, description }).collect()
}

/// System dialog for the archive. `local` is the window's local time, YYYY-MM-DD_HH-mm-ss.
#[tauri::command]
async fn pick_report_path(app: AppHandle, local: String) -> Result<Option<PathBuf>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut dialog = app
            .dialog()
            .file()
            .set_title("Сохранить диагностический отчёт")
            .set_file_name(report::default_name(&local))
            .add_filter("ZIP", &["zip"]);
        if let Ok(folder) = app.path().document_dir() {
            dialog = dialog.set_directory(folder);
        }
        dialog.blocking_save_file().map(|path| path.into_path().map_err(|error| error.to_string())).transpose()
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn export_report(state: State<'_, Arc<AppState>>, path: PathBuf) -> Result<report::Exported, String> {
    let state = Arc::clone(&state);
    tauri::async_runtime::spawn_blocking(move || {
        let path = if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("zip")) { path } else { path.with_extension("zip") };
        let components = state.last_report.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_else(|| {
            serde_json::json!(Kind::ALL.iter().map(|kind| (kind.key(), state.components.present(*kind))).collect::<std::collections::BTreeMap<_, _>>())
        });
        let system = monitor::system_info(state.webview2.clone());
        report::export(&path, &components, &system)
    })
    .await
    .map_err(|error| error.to_string())?
}

// ---------- Built-in check («Проверить приложение», 0.9.0) ----------
// The window runs the scenarios with the ordinary commands; these give it a private folder, facts
// about the files in it, component integrity, a resource snapshot and the final archive. None of
// them runs a program or reads a path outside the check's folder.

#[tauri::command]
fn selftest_begin(state: State<'_, Arc<AppState>>) -> Result<PathBuf, String> {
    if state.active_downloads.load(Ordering::SeqCst) > 0 {
        return Err("Сейчас идёт загрузка. Проверка начнётся, когда очередь освободится.".into());
    }
    let folder = selftest::begin(&state.data)?;
    state.selftest_active.store(true, Ordering::SeqCst);
    Ok(folder)
}

#[tauri::command]
fn selftest_files(directory: PathBuf) -> Result<Vec<(String, u64)>, String> {
    selftest::files(&directory)
}

#[tauri::command]
async fn selftest_probe(state: State<'_, Arc<AppState>>, file: PathBuf) -> Result<selftest::FileFacts, String> {
    let state = Arc::clone(&state);
    tauri::async_runtime::spawn_blocking(move || selftest::probe(&state.components.tools(), &file))
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn selftest_recognize(state: State<'_, Arc<AppState>>, file: PathBuf) -> Result<Option<PathBuf>, String> {
    let state = Arc::clone(&state);
    tauri::async_runtime::spawn_blocking(move || {
        state.active_downloads.fetch_add(1, Ordering::SeqCst);
        let _guard = DownloadGuard(&state.active_downloads);
        selftest::recognize(&state.components.tools(), &file)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
fn selftest_read(file: PathBuf) -> Result<String, String> {
    selftest::read_text(&file)
}

#[tauri::command]
async fn selftest_integrity(state: State<'_, Arc<AppState>>) -> Result<Vec<selftest::Integrity>, String> {
    let state = Arc::clone(&state);
    tauri::async_runtime::spawn_blocking(move || selftest::integrity(&state.components))
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
async fn selftest_snapshot() -> Result<Option<monitor::Snapshot>, String> {
    tauri::async_runtime::spawn_blocking(|| monitor::snapshot(std::time::Duration::from_secs(2)))
        .await
        .map_err(|error| error.to_string())
}

/// Writes the support archive with the check's report into `<data>\selftest\` and removes the
/// check's temporary folder.
#[tauri::command]
async fn selftest_finish(state: State<'_, Arc<AppState>>, local: String, text: String, json: String) -> Result<report::Exported, String> {
    let state = Arc::clone(&state);
    state.selftest_active.store(false, Ordering::SeqCst);
    tauri::async_runtime::spawn_blocking(move || {
        selftest::finish();
        let folder = state.data.join("selftest");
        std::fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
        let name = report::default_name(&local).replace("Little_Alexey_Support_", "Little_Alexey_SelfTest_");
        let components = state.last_report.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or(serde_json::Value::Null);
        let system = monitor::system_info(state.webview2.clone());
        report::export_with(&folder.join(name), &components, &system, &[("selftest_report.txt", text), ("selftest_results.json", json)])
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
fn selftest_abort(state: State<'_, Arc<AppState>>) {
    state.selftest_active.store(false, Ordering::SeqCst);
    selftest::finish();
}

#[tauri::command]
fn open_log() -> Result<(), String> {
    let path = diagnostics::path().ok_or("Журнал недоступен.")?;
    #[cfg(windows)]
    {
        let root = std::env::var_os("SystemRoot").ok_or("Не найдена папка Windows.")?;
        std::process::Command::new(PathBuf::from(root).join("System32/notepad.exe"))
            .arg(path).spawn().map_err(|error| error.to_string())?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Err("Открытие журнала доступно в Windows.".into())
    }
}

#[tauri::command]
fn log_ui_error(message: String) {
    diagnostics::write(Level::Error, Some("ui"), None, "ui.error", &message);
}

#[tauri::command]
async fn download_video(
    state: State<'_, Arc<AppState>>,
    request: DownloadRequest,
    task: Option<u64>,
    progress: Channel<Progress>,
) -> Result<SavedDownload, String> {
    let state = Arc::clone(&state);
    tauri::async_runtime::spawn_blocking(move || {
        diagnostics::set_task(task);
        let id = task.unwrap_or(0);
        // Registered before waiting for the lock, so a task can be cancelled while it waits too.
        let _cancel = cancel::begin(id);
        report::task_started(id, &request);
        monitor::check_space(&request.directory, "перед скачиванием");
        // The queue in the window sends one video at a time; this keeps the order if it ever does not.
        let _download = state.downloads.lock().unwrap_or_else(|error| error.into_inner());
        state.active_downloads.fetch_add(1, Ordering::SeqCst);
        let _guard = DownloadGuard(&state.active_downloads);
        diagnostics::log(
            "download.start",
            format!("output={:?}; captions={:?}; playlist={}", request.output, request.captions, request.playlist.is_some()),
        );
        let directory = request.directory.clone();
        let tools = state.components.tools();
        diagnostics::log(
            "download.tools",
            format!(
                "yt-dlp={}; ffmpeg={}; deno={}",
                tools.yt_dlp.display(),
                tools.ffmpeg.display(),
                tools.deno.display()
            ),
        );
        let result = little_alexey_engine::download(request, &tools, |event| {
            let _ = progress.send(event);
        })
        .and_then(confirm_saved);
        match &result {
            Err(error) if cancel::is_cancel_error(error) => {
                // A cancel is the user's choice, not a download error.
                diagnostics::info("download.cancelled", "задача отменена; временные файлы задачи удалены, сохранённые файлы не тронуты");
                report::task_cancelled(id, false);
            }
            Ok(output) if output.result.cancelled => {
                diagnostics::info("download.cancelled", "задача отменена после сохранения файла: файл оставлен, субтитры не созданы");
                report::task_cancelled(id, true);
            }
            Ok(output) => {
                // The file name is a video title: only its type and size go to the journal.
                let bytes = std::fs::metadata(&output.result.file).map(|meta| meta.len()).ok();
                diagnostics::info(
                    "download.saved",
                    format!(
                        "файл .{}, {:.1} МБ; {}; subtitles={}; recognized={}",
                        output.result.file.extension().unwrap_or_default().to_string_lossy(),
                        bytes.unwrap_or(0) as f64 / 1_048_576.0,
                        output.result.quality.as_deref().unwrap_or("-"),
                        output.result.subtitle.is_some(),
                        output.result.recognized
                    ),
                );
                if let Some(warning) = output.result.warning.as_deref() {
                    diagnostics::log("download.warning", warning);
                }
                report::task_finished(id, Ok((bytes, output.result.warning.is_some())));
            }
            Err(error) => {
                diagnostics::log("download.error", error);
                let lower = error.to_lowercase();
                if lower.contains("space") || lower.contains("места") || lower.contains("os error 112") || lower.contains("os error 39") {
                    monitor::check_space(&directory, "после ошибки записи");
                }
                report::task_finished(id, Err(error));
            }
        }
        diagnostics::set_task(None);
        // The window gets a plain explanation; the tool output is already in the journal.
        result.map_err(|error| little_alexey_engine::user_error(&error))
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Cancels a running download of the queue (the window removes waiting ones itself).
#[tauri::command]
fn cancel_download(task: u64) -> cancel::Requested {
    let answer = cancel::request(task);
    if answer == cancel::Requested::NotRunning {
        diagnostics::write(Level::Info, Some("download"), Some(task), "download.cancel_late", "задача уже завершена или не запущена: ничего не изменено");
    }
    answer
}

/// A finished download as the window sees it. `saved` is set only after the final file has been
/// checked on disk here, so the window can tie the completion sound to a real save.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct SavedDownload {
    #[serde(flatten)]
    result: DownloadResult,
    saved: bool,
}

fn confirm_saved(result: DownloadResult) -> Result<SavedDownload, String> {
    match std::fs::metadata(&result.file) {
        Ok(info) if info.is_file() && info.len() > 0 => Ok(SavedDownload { result, saved: true }),
        _ => Err(format!("Файл не найден после сохранения: {}", result.file.display())),
    }
}

/// Reads a YouTube playlist (titles and durations only). Runs beside downloads.
#[tauri::command]
async fn inspect_playlist(state: State<'_, Arc<AppState>>, url: String) -> Result<playlist::Playlist, String> {
    let tools = state.components.tools();
    tauri::async_runtime::spawn_blocking(move || {
        let result = playlist::inspect(&url, &tools);
        if let Err(error) = &result {
            diagnostics::log("playlist.error", error);
        }
        result.map_err(|error| little_alexey_engine::user_error(&error))
    })
    .await
    .map_err(|error| error.to_string())?
}

/// The videos of a Pinterest pin or VK page when there are several; `None` for one video.
#[tauri::command]
async fn inspect_post(state: State<'_, Arc<AppState>>, url: String) -> Result<Option<playlist::Playlist>, String> {
    let tools = state.components.tools();
    tauri::async_runtime::spawn_blocking(move || {
        let result = playlist::inspect_post(&url, &tools);
        if let Err(error) = &result {
            playlist::log_inspect_failure(error);
        }
        result.map_err(|error| little_alexey_engine::user_error(&error))
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Copies the Instagram post text to the clipboard. The clipboard is untouched on failure,
/// and the text itself is never written to the journal.
#[tauri::command]
async fn copy_instagram_caption(app: AppHandle, state: State<'_, Arc<AppState>>, url: String) -> Result<usize, String> {
    let tools = state.components.tools();
    let text = tauri::async_runtime::spawn_blocking(move || little_alexey_engine::instagram_caption(&url, &tools))
        .await
        .map_err(|error| error.to_string())?
        .inspect_err(|error| diagnostics::log("instagram.caption_error", error))
        .map_err(|error| little_alexey_engine::user_error(&error))?;
    app.clipboard().write_text(text.clone()).map_err(|error| format!("Не удалось записать в буфер обмена. {error}"))?;
    let characters = text.chars().count();
    diagnostics::log("instagram.caption", format!("скопировано символов: {characters}"));
    Ok(characters)
}

#[tauri::command]
async fn get_media_capabilities(state: State<'_, Arc<AppState>>) -> Result<MediaCapabilities, String> {
    let tools = state.components.tools();
    tauri::async_runtime::spawn_blocking(move || media_capabilities(&tools)).await.map_err(|error| error.to_string())?
}

fn fit_window(window: &WebviewWindow) -> tauri::Result<()> {
    if let Some(monitor) = window.current_monitor()?.or(window.primary_monitor()?) {
        let available = monitor
            .work_area()
            .size
            .to_logical::<f64>(monitor.scale_factor());
        // 0.7.0: the window draws its own 30 px title bar, so the client area is 30 px taller than in
        // 0.6.1 for the same content. There is no maximum size any more: «Развернуть» fills the screen.
        let width = (available.width - 24.0).max(320.0);
        let height = (available.height - 24.0).max(320.0);
        window.set_min_size(Some(LogicalSize::new(width.min(960.0), height.min(650.0))))?;
        window.set_max_size(None::<LogicalSize<f64>>)?;
        window.set_size(LogicalSize::new(width.min(1080.0), height.min(730.0)))?;
    }
    window.center()
}

fn initialize_log(directory: PathBuf) {
    if let Err(error) = diagnostics::initialize(directory) {
        eprintln!("Не удалось открыть журнал приложения: {error}");
    }
    std::panic::set_hook(Box::new(|info| {
        let backtrace = std::backtrace::Backtrace::force_capture();
        diagnostics::record_panic(&info.to_string(), &backtrace.to_string());
    }));
}

#[cfg(windows)]
fn installer_check() -> Result<(), String> {
    let data = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .ok_or("Не найдена папка LocalAppData.")?
        .join(APP_ID);
    initialize_log(data.join("logs"));
    diagnostics::log("installer.start", env!("CARGO_PKG_VERSION"));
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let bundle = exe.parent().ok_or("Не найдена папка установки.")?.join("tools");
    let report = Components::new(bundle, data).check(false, || false, |_| {});
    for item in &report.items {
        diagnostics::log(
            "installer.component",
            format!(
                "{} {} {}{}",
                item.name,
                item.status,
                item.version.as_deref().unwrap_or("-"),
                item.message.as_deref().map(|message| format!(": {message}")).unwrap_or_default()
            ),
        );
    }
    // Video downloads need yt-dlp, FFmpeg and Deno; Whisper problems are reported by recognition.
    diagnostics::log("installer.finish", format!("ready={}", report.ready));
    report
        .ready
        .then_some(())
        .ok_or_else(|| "Часть компонентов пока недоступна.".into())
}

/// The TEST build lives next to the working one: its own identifier, data, logs and components.
#[cfg(not(feature = "test-build"))]
const APP_ID: &str = "com.rhinozu.littlealexey";
#[cfg(feature = "test-build")]
const APP_ID: &str = "com.rhinozu.littlealexey.test";

/// Components folder. In the TEST build LITTLE_ALEXEY_TEST_COMPONENTS_DIR points a run at a fresh
/// folder, so components installed earlier cannot make a scenario pass by themselves.
fn components_data(data: PathBuf) -> PathBuf {
    #[cfg(feature = "test-build")]
    {
        let switches: Vec<String> = ["LITTLE_ALEXEY_TEST_COMPONENTS_DIR", "LITTLE_ALEXEY_TEST_RESERVE_ONLY", "LITTLE_ALEXEY_TEST_FAIL_OFFICIAL"]
            .iter()
            .filter_map(|name| std::env::var(name).ok().map(|value| format!("{name}={value}")))
            .collect();
        diagnostics::warn("test.build", format!("ТЕСТОВАЯ СБОРКА; переключатели: {}", if switches.is_empty() { "нет".into() } else { switches.join("; ") }));
        if let Some(dir) = std::env::var_os("LITTLE_ALEXEY_TEST_COMPONENTS_DIR").filter(|dir| !dir.is_empty()) {
            return PathBuf::from(dir);
        }
    }
    data
}

/// TEST build only: `--test-components <folder> [--update]` installs every component and the Whisper model
/// into an empty folder without the window, as the first start does, and prints one line per item.
/// Scenario switches (LITTLE_ALEXEY_TEST_RESERVE_ONLY, LITTLE_ALEXEY_TEST_FAIL_OFFICIAL) apply.
#[cfg(all(windows, feature = "test-build"))]
fn test_components(folder: PathBuf, update: bool) -> i32 {
    let _ = std::fs::create_dir_all(&folder);
    let bundle = folder.join("no-bundled-tools");
    diagnostics::warn("test.components", format!("сценарий: папка {}; проверка обновлений: {update}", folder.display()));
    let components = Components::new(bundle, folder.clone());
    if update {
        // «Проверить компоненты» over an existing set: nothing is downloaded when it is current.
        let report = components.check(true, || false, |_| {});
        for item in &report.items {
            println!(
                "component={}; status={}; version={}; code={}; message={}",
                item.name,
                item.status,
                item.version.as_deref().unwrap_or("-"),
                item.code.unwrap_or("-"),
                item.message.as_deref().unwrap_or("-").replace(['\r', '\n'], " ")
            );
        }
        return report.items.iter().filter(|item| item.version.is_none()).count() as i32;
    }
    let report = components.check(false, || false, |_| {});
    let whisper = components.ensure(little_alexey_engine::components::Kind::Whisper, |_| {});
    let mut failed = 0;
    for item in report.items.iter().filter(|item| item.name != "whisper").chain(std::iter::once(&whisper)) {
        if item.version.is_none() {
            failed += 1;
        }
        println!(
            "component={}; status={}; version={}; code={}; message={}",
            item.name,
            item.status,
            item.version.as_deref().unwrap_or("-"),
            item.code.unwrap_or("-"),
            item.message.as_deref().unwrap_or("-").replace(['\r', '\n'], " ")
        );
    }
    match little_alexey_engine::test_install_model(&folder.join("models")) {
        Ok(path) => println!("component=whisper-model; status=ready; version=ggml-base; code=-; message={}", path.display()),
        Err(error) => {
            failed += 1;
            println!("component=whisper-model; status=missing; version=-; code=-; message={}", error.replace(['\r', '\n'], " "));
        }
    }
    diagnostics::warn("test.components", format!("сценарий завершён; не готово: {failed}"));
    failed
}

// ---------- Updates of the app itself (0.9.0) ----------
// The Tauri updater: a signed latest.json and installer from a releases-only location named in
// the build's configuration (plugins.updater: endpoints and the public key). The signature is
// checked with that public key before anything is installed; the private key never enters the
// app or the repository. A build without that configuration says so instead of pretending.

#[derive(Default)]
struct AppUpdates {
    pending: tauri::async_runtime::Mutex<Option<tauri_plugin_updater::Update>>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct UpdateInfo {
    configured: bool,
    available: bool,
    current: String,
    version: Option<String>,
    notes: Option<String>,
    date: Option<String>,
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct UpdateProgress {
    downloaded: u64,
    total: Option<u64>,
}

/// True when the build carries an update source and a public key.
fn updater_configured(config: &tauri::Config) -> bool {
    config.plugins.0.get("updater").is_some_and(|updater| {
        let key = updater.get("pubkey").and_then(|value| value.as_str()).unwrap_or("").trim();
        let endpoints = updater.get("endpoints").and_then(|value| value.as_array()).map_or(0, |list| list.len());
        !key.is_empty() && endpoints > 0
    })
}

fn update_error(error: impl std::fmt::Display) -> String {
    let text = error.to_string();
    if text.contains("signature") || text.contains("Signature") {
        format!("Подпись обновления не прошла проверку, установка отменена. {text}")
    } else {
        format!("Не удалось проверить обновление: {text}")
    }
}

#[tauri::command]
async fn app_update_check(app: AppHandle, updates: State<'_, AppUpdates>) -> Result<UpdateInfo, String> {
    let current = app.package_info().version.to_string();
    if !updater_configured(app.config()) {
        return Ok(UpdateInfo { configured: false, available: false, current, version: None, notes: None, date: None });
    }
    let updater = app
        .updater_builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(update_error)?;
    let found = updater.check().await.map_err(update_error)?;
    let info = match &found {
        Some(update) => {
            diagnostics::info("update.available", format!("{} → {}", update.current_version, update.version));
            UpdateInfo {
                configured: true,
                available: true,
                current,
                version: Some(update.version.clone()),
                notes: update.body.clone(),
                date: update.date.map(|date| date.date().to_string()),
            }
        }
        None => UpdateInfo { configured: true, available: false, current, version: None, notes: None, date: None },
    };
    *updates.pending.lock().await = found;
    Ok(info)
}

/// Downloads the installer, checks its signature and starts it; the installer closes the app,
/// updates it in place (settings and components in %LOCALAPPDATA% stay) and starts it again.
#[tauri::command]
async fn app_update_install(
    state: State<'_, Arc<AppState>>,
    updates: State<'_, AppUpdates>,
    progress: Channel<UpdateProgress>,
) -> Result<(), String> {
    if state.active_downloads.load(Ordering::SeqCst) > 0 {
        return Err("Сейчас идут загрузки. Обновление можно установить после их окончания.".into());
    }
    if state.selftest_active.load(Ordering::SeqCst) {
        return Err("Идёт проверка приложения. Обновление можно установить после её окончания.".into());
    }
    let mut pending = updates.pending.lock().await;
    let Some(update) = pending.as_ref() else {
        return Err("Сначала проверьте обновления.".into());
    };
    let mut downloaded = 0u64;
    let bytes = update
        .download(
            |chunk, total| {
                downloaded += chunk as u64;
                let _ = progress.send(UpdateProgress { downloaded, total });
            },
            || {},
        )
        .await
        .map_err(|error| {
            diagnostics::warn("update.failed", error.to_string());
            update_error(error)
        })?;
    if state.active_downloads.load(Ordering::SeqCst) > 0 || state.selftest_active.load(Ordering::SeqCst) {
        return Err("Пока скачивалось обновление, началась загрузка или проверка приложения. Установите обновление после её окончания.".into());
    }
    diagnostics::info("update.install", format!("{} → {}", update.current_version, update.version));
    diagnostics::flush();
    update.install(bytes).map_err(|error| {
        diagnostics::warn("update.failed", error.to_string());
        update_error(error)
    })?;
    *pending = None;
    Ok(())
}

fn main() {
    #[cfg(all(windows, feature = "test-build"))]
    {
        let mut arguments = std::env::args_os().skip(1);
        if arguments.next().is_some_and(|argument| argument == "--test-components") {
            let Some(folder) = arguments.next() else {
                eprintln!("Укажите папку: --test-components <папка>");
                std::process::exit(2);
            };
            if let Some(data) = std::env::var_os("LOCALAPPDATA") {
                initialize_log(PathBuf::from(data).join(APP_ID).join("logs"));
            }
            let update = arguments.next().is_some_and(|argument| argument == "--update");
            std::process::exit(test_components(PathBuf::from(folder), update));
        }
    }

    #[cfg(windows)]
    if let Some(data) = std::env::var_os("LOCALAPPDATA") {
        initialize_log(PathBuf::from(data).join(APP_ID).join("logs"));
    }

    #[cfg(windows)]
    if std::env::args_os().nth(1).is_some_and(|argument| argument == "--ensure-components") {
        match installer_check() {
            Ok(()) => return,
            Err(error) => {
                diagnostics::log("installer.error", &error);
                eprintln!("{error}");
                std::process::exit(1);
            }
        }
    }

    let context = tauri::generate_context!();
    let mut builder = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .manage(AppUpdates::default());
    // Without a configured source the updater plugin is not loaded at all (it requires one).
    // Its own JavaScript commands stay unreachable: the window's capability does not grant them.
    if updater_configured(context.config()) {
        builder = builder.plugin(tauri_plugin_updater::Builder::new().build());
    }
    let result = builder
        .setup(|app| {
            let data = app.path().app_local_data_dir()?;
            // The standard Tauri log folder: %LOCALAPPDATA%\com.rhinozu.littlealexey\logs.
            initialize_log(app.path().app_log_dir().unwrap_or_else(|_| data.join("logs")));
            diagnostics::set_debug(std::env::var_os("LITTLE_ALEXEY_DEBUG").is_some());
            let webview2 = tauri::webview_version().ok();
            diagnostics::info(
                "app.start",
                format!(
                    "Little Alexey {} (сборка {}); {}; {}; WebView2 {}",
                    env!("CARGO_PKG_VERSION"),
                    option_env!("LITTLE_ALEXEY_BUILD").unwrap_or("local"),
                    monitor::windows_version().unwrap_or_else(|| std::env::consts::OS.into()),
                    std::env::consts::ARCH,
                    webview2.as_deref().unwrap_or("неизвестна")
                ),
            );
            let bundled = app.path().resource_dir()?.join("tools");
            diagnostics::log("app.paths", format!("tools={}", bundled.display()));
            let data = components_data(data);
            let state = Arc::new(AppState {
                components: Components::new(bundled, data.clone()),
                data,
                maintenance: Mutex::new(()),
                downloads: Mutex::new(()),
                active_downloads: AtomicUsize::new(0),
                selftest_active: std::sync::atomic::AtomicBool::new(false),
                last_report: Mutex::new(None),
                webview2,
            });
            let watched = Arc::clone(&state);
            monitor::start(move || watched.active_downloads.load(Ordering::SeqCst));
            app.manage(state);
            if let Some(window) = app.get_webview_window("main") {
                if let Err(error) = fit_window(&window) {
                    diagnostics::log("window.error", error.to_string());
                }
                window.show()?;
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            cancel_download,
            download_folder,
            pick_folder,
            check_components,
            component_presence,
            ensure_component,
            open_log,
            open_log_folder,
            reveal_file,
            diagnostics_status,
            read_log,
            log_event,
            report_contents,
            pick_report_path,
            export_report,
            log_ui_error,
            download_video,
            inspect_playlist,
            inspect_post,
            copy_instagram_caption,
            get_media_capabilities,
            selftest_begin,
            selftest_files,
            selftest_probe,
            selftest_read,
            selftest_recognize,
            selftest_integrity,
            selftest_snapshot,
            selftest_finish,
            selftest_abort,
            app_update_check,
            app_update_install
        ])
        .build(context);
    match result {
        Ok(app) => app.run(|_, event| {
            if matches!(event, tauri::RunEvent::Exit) {
                diagnostics::info("app.exit", "Сеанс завершён");
                diagnostics::flush();
            }
        }),
        Err(error) => {
            diagnostics::log("app.error", error.to_string());
            panic!("Не удалось запустить Little Alexey: {error}");
        }
    }
}
