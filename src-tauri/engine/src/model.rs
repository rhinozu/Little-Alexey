//! The Whisper model `ggml-base.bin`. Since 0.9.0 it is installed with the other components on the
//! first start and kept current: the official file on Hugging Face (ggerganov/whisper.cpp) is
//! replaced only when Hugging Face reports a different SHA-256 for it (the LFS object id of the
//! file, published with the repository). Without that information the installed copy stays.
//! The Offline installer's copy in `<install>/tools/models` and copies of 0.8.x are accepted when
//! they match the tested size and SHA-256 compiled in here.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::{
    components::{Gate, Item, Step},
    diagnostics,
    net::{self, Download},
};

pub(crate) const KEY: &str = "model";
const MODEL_URL: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.bin";
/// Hugging Face's file list of the repository: path, size and the LFS SHA-256 of every file.
const TREE_URL: &str = "https://huggingface.co/api/models/ggerganov/whisper.cpp/tree/main";
/// The same file in Little Alexey's reserve storage (Yandex Object Storage).
const MODEL_TAG: &str = "ggml-base";
const MODEL_NAME: &str = "ggml-base.bin";
const MODEL_BYTES: u64 = 147_951_465;
const MODEL_SHA256: &str = "60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe";
const RECEIPT: &str = "model.json";

/// What is installed: written after a verified download (the hash is not recomputed at every start).
#[derive(Clone, Debug, Deserialize, Serialize)]
struct Receipt {
    sha256: String,
    size: u64,
    /// huggingface (the official LFS hash) or pinned (the tested hash compiled into the app).
    provenance: String,
}

/// Where the model and its file list come from (tests point these at local or unreachable servers).
#[derive(Clone, Debug)]
pub(crate) struct Sources {
    pub tree: String,
    pub file: String,
    pub reserve: String,
}

impl Default for Sources {
    fn default() -> Self {
        Self {
            tree: TREE_URL.into(),
            file: MODEL_URL.into(),
            reserve: crate::components::reserve_url("whisper-model", MODEL_TAG, MODEL_NAME),
        }
    }
}

/// The file Hugging Face currently serves.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Official {
    sha256: String,
    size: u64,
}

#[derive(Deserialize)]
struct TreeEntry {
    path: String,
    #[serde(default)]
    lfs: Option<Lfs>,
}

#[derive(Deserialize)]
struct Lfs {
    oid: String,
    size: u64,
}

/// Quick look (receipt and size, or the tested size; no hashing, no network).
pub(crate) fn present(directory: &Path) -> bool {
    let file = directory.join(MODEL_NAME);
    let Ok(length) = fs::metadata(&file).map(|meta| meta.len()) else { return false };
    let receipt = fs::read(directory.join(RECEIPT)).ok().and_then(|bytes| serde_json::from_slice::<Receipt>(&bytes).ok());
    receipt.is_some_and(|receipt| receipt.size == length) || length == MODEL_BYTES
}

fn valid_model(path: &Path) -> io::Result<bool> {
    if fs::metadata(path)?.len() != MODEL_BYTES {
        return Ok(false);
    }
    Ok(net::sha256(path)? == MODEL_SHA256)
}

/// Hugging Face answers from its own CDN hosts after a redirect; the reserve copy is on Yandex.
fn allowed(host: &str) -> bool {
    host == "huggingface.co"
        || host.ends_with(".huggingface.co")
        || host == "hf.co"
        || host.ends_with(".hf.co")
        || host == crate::components::RESERVE_HOST
}

#[cfg(test)]
pub(crate) fn sources() -> [String; 2] {
    let defaults = Sources::default();
    [defaults.file, defaults.reserve]
}

/// The trusted size and SHA-256 compiled into the app.
#[cfg(test)]
pub(crate) fn pinned() -> (&'static str, u64, &'static str) {
    (MODEL_NAME, MODEL_BYTES, MODEL_SHA256)
}

fn valid_hash(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The installed model and what is known about it. A model of 0.8.x (no receipt) is hashed once.
fn installed(model_dir: &Path) -> Option<Receipt> {
    let file = model_dir.join(MODEL_NAME);
    let length = fs::metadata(&file).ok()?.len();
    if let Some(receipt) = fs::read(model_dir.join(RECEIPT)).ok().and_then(|bytes| serde_json::from_slice::<Receipt>(&bytes).ok()) {
        if receipt.size == length && valid_hash(&receipt.sha256) {
            return Some(receipt);
        }
    }
    if valid_model(&file).unwrap_or(false) {
        let receipt = Receipt { sha256: MODEL_SHA256.into(), size: MODEL_BYTES, provenance: "pinned".into() };
        let _ = fs::write(model_dir.join(RECEIPT), serde_json::to_vec_pretty(&receipt).unwrap_or_default());
        return Some(receipt);
    }
    None
}

fn parse_tree(text: &str) -> Option<Official> {
    let entries: Vec<TreeEntry> = serde_json::from_str(text).ok()?;
    let lfs = entries.into_iter().find(|entry| entry.path == MODEL_NAME)?.lfs?;
    (valid_hash(&lfs.oid) && (1..=2_000_000_000).contains(&lfs.size))
        .then(|| Official { sha256: lfs.oid.to_ascii_lowercase(), size: lfs.size })
}

fn official(client: &net::Http, sources: &Sources) -> Result<Official, String> {
    let response = client
        .send(|client| client.get(&sources.tree).header("Accept", "application/json"))
        .map_err(|error| net::classify(&error).user_message())?;
    if !response.status().is_success() {
        return Err(net::status_error(&response).user_message());
    }
    let text = response.text().map_err(|error| error.to_string())?;
    parse_tree(&text).ok_or_else(|| "Hugging Face не сообщил размер и SHA-256 модели.".to_owned())
}

/// Downloads `expected` from Hugging Face (and from the reserve copy only when it is exactly the
/// tested file), verifies it and makes it the installed model.
fn install(model_dir: &Path, client: &net::Http, sources: &Sources, expected: &Official, provenance: &str, progress: &dyn Fn(u64), gate: &Gate) -> Result<Receipt, String> {
    fs::create_dir_all(model_dir).map_err(|e| e.to_string())?;
    let part = model_dir.join(format!("{MODEL_NAME}.part"));
    let sidecar = model_dir.join(format!("{MODEL_NAME}.part.json"));
    let mut list = vec![sources.file.clone()];
    if expected.sha256 == MODEL_SHA256 && expected.size == MODEL_BYTES {
        // The reserve keeps only the tested file: used for exactly that hash.
        list.push(sources.reserve.clone());
    }
    let list = crate::components::test_reserve_only("whisper-model", list);
    diagnostics::log("model.download", format!("ggml-base.bin {} байт", expected.size));
    {
        let _pass = gate.enter();
        net::fetch_resumable(client, &Download {
            component: "whisper-model",
            sources: &list,
            size: expected.size,
            sha256: &expected.sha256,
            destination: &part,
            progress,
            retrying: &|_, _| {},
        }, &sidecar)
        .map_err(|e| {
            let mut text = e.user_message();
            if e.kind.network() {
                text.push_str(" Недокачанный файл сохранён: загрузка продолжится при следующей проверке.");
            }
            text
        })?;
    }
    let target = model_dir.join(MODEL_NAME);
    fs::rename(&part, &target).map_err(|e| format!("Не удалось сохранить модель. {e}"))?;
    let receipt = Receipt { sha256: expected.sha256.clone(), size: expected.size, provenance: provenance.into() };
    fs::write(model_dir.join(RECEIPT), serde_json::to_vec_pretty(&receipt).unwrap_or_default()).map_err(|e| e.to_string())?;
    diagnostics::log("model.ready", format!("Модель Whisper проверена и сохранена (SHA-256: {provenance})"));
    Ok(receipt)
}

fn item(status: &'static str, version: Option<String>, provenance: Option<String>, message: Option<String>) -> Item {
    Item { name: KEY, provenance, version, previous: None, status, message, code: None, network: false }
}

fn short(hash: &str) -> String {
    format!("ggml-base ({})", &hash[..8.min(hash.len())])
}

/// The model's part of «Проверка компонентов». `busy`: a task is running, so an installed model is
/// not replaced now (recognition may be reading it); the newer file is installed by a later check.
pub(crate) fn check(model_dir: &Path, bundled_dir: &Path, sources: &Sources, update: bool, busy: bool, progress: &dyn Fn(Step), gate: &Gate) -> Item {
    let current = installed(model_dir);
    let bundled = valid_model(&bundled_dir.join(MODEL_NAME)).unwrap_or(false);
    if let Some(receipt) = current.as_ref().filter(|_| !update) {
        return item("available", Some(short(&receipt.sha256)), Some(receipt.provenance.clone()), None);
    }
    if current.is_none() && bundled && !update {
        return item("available", Some(short(MODEL_SHA256)), Some("pinned".into()), None);
    }
    let client = match net::client(allowed) {
        Ok(client) => client,
        Err(error) => return match current {
            Some(receipt) => item("warning", Some(short(&receipt.sha256)), Some(receipt.provenance), Some(format!("Обновление не проверено. {error}"))),
            None => item("missing", None, None, Some(error)),
        },
    };
    let report = |received: u64, total: u64| progress(Step { received: Some(received), total: Some(total), ..Step::new(KEY, "download") });
    let pinned = Official { sha256: MODEL_SHA256.into(), size: MODEL_BYTES };
    match (current, official(&client, sources)) {
        (Some(receipt), Ok(latest)) if latest.sha256 == receipt.sha256 => {
            item("current", Some(short(&receipt.sha256)), Some(receipt.provenance), None)
        }
        (Some(receipt), Ok(_)) if busy => item(
            "warning",
            Some(short(&receipt.sha256)),
            Some(receipt.provenance),
            Some("На Hugging Face новая версия модели; она установится, когда не будет активных задач.".into()),
        ),
        (Some(receipt), Ok(latest)) => {
            diagnostics::log("model.update", format!("{} -> {}", receipt.sha256, latest.sha256));
            match install(model_dir, &client, sources, &latest, "huggingface", &|got| report(got, latest.size), gate) {
                Ok(new) => Item { previous: Some(short(&receipt.sha256)), ..item("updated", Some(short(&new.sha256)), Some(new.provenance), None) },
                Err(error) => item("warning", Some(short(&receipt.sha256)), Some(receipt.provenance), Some(format!("Обновление модели не выполнено, работает установленная. {error}"))),
            }
        }
        (Some(receipt), Err(error)) => {
            diagnostics::log("model.update_error", &error);
            item("warning", Some(short(&receipt.sha256)), Some(receipt.provenance), Some(format!("Обновление модели не проверено. {error}")))
        }
        (None, latest) => {
            let first = match &latest {
                Ok(latest) => install(model_dir, &client, sources, latest, "huggingface", &|got| report(got, latest.size), gate),
                Err(error) => Err(error.clone()),
            };
            match first {
                Ok(new) => item("updated", Some(short(&new.sha256)), Some(new.provenance), None),
                Err(error) if latest.as_ref().is_ok_and(|latest| *latest == pinned) => item("missing", None, None, Some(format!("Модель не установлена: {error}"))),
                Err(error) => {
                    diagnostics::log("model.fallback", format!("актуальная модель недоступна ({error}); установка проверенной"));
                    match install(model_dir, &client, sources, &pinned, "pinned", &|got| report(got, MODEL_BYTES), gate) {
                        Ok(new) => item("fallback", Some(short(&new.sha256)), Some(new.provenance),
                            Some(format!("Установлена проверенная модель: сведения об актуальной получить не удалось. {error}"))),
                        Err(second) => item("missing", None, None, Some(format!("Модель не установлена: {second}"))),
                    }
                }
            }
        }
    }
}

/// For the built-in check: the installed model is hashed and compared with what was verified when
/// it was installed.
pub(crate) fn integrity(model_dir: &Path, bundled_dir: &Path) -> crate::selftest::Integrity {
    let (directory, receipt) = match installed(model_dir) {
        Some(receipt) => (model_dir.to_owned(), receipt),
        None if valid_model(&bundled_dir.join(MODEL_NAME)).unwrap_or(false) => {
            return crate::selftest::Integrity { name: KEY, version: Some(short(MODEL_SHA256)), status: "PASS", details: "модель из установки, SHA-256 совпадает с проверенным".into() };
        }
        None => return crate::selftest::Integrity { name: KEY, version: None, status: "FAIL", details: "модель не установлена".into() },
    };
    match net::sha256(&directory.join(MODEL_NAME)) {
        Ok(hash) if hash.eq_ignore_ascii_case(&receipt.sha256) => crate::selftest::Integrity {
            name: KEY,
            version: Some(short(&receipt.sha256)),
            status: "PASS",
            details: format!("SHA-256 файла совпадает с проверенным при установке ({})", receipt.provenance),
        },
        Ok(_) => crate::selftest::Integrity { name: KEY, version: Some(short(&receipt.sha256)), status: "FAIL", details: "SHA-256 файла модели не совпадает: файл повреждён".into() },
        Err(error) => crate::selftest::Integrity { name: KEY, version: None, status: "FAIL", details: error.to_string() },
    }
}

/// The model for a recognition that is about to start. Installed at the first start since 0.9.0;
/// downloads it here only when it is missing (deleted, or the first start could not get it).
pub(crate) fn ensure(model_dir: &Path, bundled_dir: &Path, on_progress: impl Fn(Option<u8>)) -> Result<PathBuf, String> {
    if installed(model_dir).is_some() {
        return Ok(model_dir.join(MODEL_NAME));
    }
    let bundled = bundled_dir.join(MODEL_NAME);
    if valid_model(&bundled).unwrap_or(false) {
        diagnostics::log("model.bundled", "Используется модель Whisper из установки");
        return Ok(bundled);
    }
    on_progress(Some(0));
    let last = std::cell::Cell::new(0_u8);
    let progress = |step: Step| {
        if let (Some(received), Some(total)) = (step.received, step.total) {
            let percent = (received * 100 / total.max(1)).min(100) as u8;
            if percent != last.get() {
                last.set(percent);
                on_progress(Some(percent));
            }
        }
    };
    let gate = Gate::single();
    let result = check(model_dir, bundled_dir, &Sources::default(), false, false, &progress, &gate);
    match installed(model_dir) {
        Some(_) => Ok(model_dir.join(MODEL_NAME)),
        None => Err(format!("Не удалось получить модель Whisper. {}", result.message.unwrap_or_default())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_official_hash_is_read_from_the_hugging_face_file_list() {
        let tree = r#"[{"type":"file","oid":"x","size":1,"path":"README.md"},
            {"type":"file","oid":"d","size":134,"path":"ggml-base.bin","lfs":{"oid":"60ED5BC3DD14EEA856493D334349B405782DDCAF0028D4B5DF4088345FBA2EFE","size":147951465,"pointerSize":134}}]"#;
        assert_eq!(parse_tree(tree), Some(Official { sha256: MODEL_SHA256.into(), size: MODEL_BYTES }));
        assert_eq!(parse_tree(r#"[{"path":"ggml-base.bin"}]"#), None, "no LFS hash: nothing is claimed");
        assert_eq!(parse_tree("not json"), None);
    }

    #[test]
    fn a_receipt_is_trusted_only_for_a_file_of_its_size() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(MODEL_NAME), b"twelve bytes").unwrap();
        let receipt = Receipt { sha256: "b".repeat(64), size: 12, provenance: "huggingface".into() };
        fs::write(dir.path().join(RECEIPT), serde_json::to_vec(&receipt).unwrap()).unwrap();
        assert_eq!(installed(dir.path()).map(|r| r.size), Some(12));
        fs::write(dir.path().join(MODEL_NAME), b"other size!!!").unwrap();
        assert!(installed(dir.path()).is_none(), "a changed file is not taken on the receipt's word");
    }
}
