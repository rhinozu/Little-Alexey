//! The built-in check («Проверить приложение», 0.9.0). The window runs the scenarios with the
//! ordinary download commands; this module only gives it a private working folder, FFprobe facts
//! about files inside that folder, component integrity and the final report. Nothing here runs a
//! program or touches a path the window names freely: every file must lie inside the folder that
//! `begin` created, and the folder itself is removed at the end.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};

use serde::Serialize;

use crate::{components::Components, diagnostics, Tools};

static FOLDER: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Creates `<data>/selftest/run-<time>` for this check (removing what an interrupted check left).
pub fn begin(data: &Path) -> Result<PathBuf, String> {
    let root = data.join("selftest");
    if let Ok(entries) = fs::read_dir(&root) {
        for entry in entries.flatten() {
            if entry.file_name().to_string_lossy().starts_with("run-") {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let folder = root.join(format!("run-{stamp}"));
    fs::create_dir_all(&folder).map_err(|error| format!("Не удалось создать папку проверки. {error}"))?;
    *FOLDER.lock().unwrap_or_else(|e| e.into_inner()) = Some(folder.clone());
    diagnostics::info("selftest.begin", "встроенная проверка начата");
    Ok(folder)
}

fn inside(path: &Path) -> Result<PathBuf, String> {
    let folder = FOLDER.lock().unwrap_or_else(|e| e.into_inner()).clone().ok_or("Проверка не начата.")?;
    let folder = fs::canonicalize(&folder).map_err(|e| e.to_string())?;
    let file = fs::canonicalize(path).map_err(|_| "Файл не найден.".to_owned())?;
    file.starts_with(&folder).then_some(file).ok_or_else(|| "Файл вне папки проверки.".to_owned())
}

/// The test files of a scenario folder (names, sizes) — only inside the check's folder.
pub fn files(directory: &Path) -> Result<Vec<(String, u64)>, String> {
    let directory = inside(directory)?;
    let mut list = Vec::new();
    for entry in fs::read_dir(&directory).map_err(|e| e.to_string())?.flatten() {
        if let Ok(meta) = entry.metadata() {
            if meta.is_file() {
                list.push((entry.file_name().to_string_lossy().into_owned(), meta.len()));
            }
        }
    }
    list.sort();
    Ok(list)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileFacts {
    pub bytes: u64,
    pub probe: crate::media::Probe,
    pub summary: String,
}

/// FFprobe facts about a file the check downloaded.
pub fn probe(tools: &Tools, path: &Path) -> Result<FileFacts, String> {
    let file = inside(path)?;
    let bytes = fs::metadata(&file).map(|meta| meta.len()).unwrap_or(0);
    let probe = crate::media::probe(tools, &file)?;
    let summary = probe.summary();
    Ok(FileFacts { bytes, probe, summary })
}

/// Whisper on a file the check downloaded; returns the subtitle file it saved.
pub fn recognize(tools: &Tools, path: &Path) -> Result<Option<PathBuf>, String> {
    let file = inside(path)?;
    crate::recognize_file(&file, tools)
}

/// Text of a subtitle file the check created (to see that recognition produced words).
pub fn read_text(path: &Path) -> Result<String, String> {
    let file = inside(path)?;
    let text = fs::read_to_string(&file).map_err(|e| e.to_string())?;
    Ok(text.chars().take(4000).collect())
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Integrity {
    pub name: &'static str,
    pub version: Option<String>,
    /// PASS, FAIL
    pub status: &'static str,
    pub details: String,
}

/// Starts every component (version, required files) and compares hashes where the installed file
/// is the downloaded one (yt-dlp.exe; the model).
pub fn integrity(components: &Components) -> Vec<Integrity> {
    components.integrity()
}

/// Removes the check's folder.
pub fn finish() {
    if let Some(folder) = FOLDER.lock().unwrap_or_else(|e| e.into_inner()).take() {
        let _ = fs::remove_dir_all(&folder);
    }
    diagnostics::info("selftest.finish", "встроенная проверка завершена; временные файлы удалены");
}
