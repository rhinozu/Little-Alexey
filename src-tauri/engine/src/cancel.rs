//! Cancelling one download by its task id (0.7.x).
//!
//! The window calls `request(task)`; the download thread of that task holds a `Scope` from
//! `begin(task)`. Every program the task starts through `process` registers its process id with
//! the task's token, and a request stops exactly those processes and their children
//! (`taskkill /T /F /PID` on Windows). Nothing is stopped by program name, so other tasks,
//! component checks and other copies of yt-dlp, FFmpeg or Whisper are not touched.
//!
//! After a request no new program of the task is started, so the next stage never runs.
//! The task's temporary files live in its own staging folder, which is removed when the download
//! function returns; files that were already saved are never touched here.

use std::{
    cell::RefCell,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};

use crate::diagnostics;

/// The message of a cancelled download. The window compares against it, so it must not change.
pub const CANCELLED: &str = "Загрузка отменена.";

#[derive(Default)]
pub(crate) struct Token {
    cancelled: AtomicBool,
    /// Processes of the task that are running now.
    processes: Mutex<Vec<u32>>,
}

impl Token {
    pub(crate) fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    /// Registers a started process. Returns false when the task was cancelled meanwhile: the
    /// caller stops the process at once.
    pub(crate) fn attach(&self, pid: u32) -> bool {
        let mut processes = self.processes.lock().unwrap_or_else(|error| error.into_inner());
        if self.is_cancelled() {
            return false;
        }
        processes.push(pid);
        true
    }

    /// Called after the process has exited and been waited for (while its handle is still open,
    /// so on Windows the id cannot belong to another process yet).
    pub(crate) fn detach(&self, pid: u32) {
        let mut processes = self.processes.lock().unwrap_or_else(|error| error.into_inner());
        processes.retain(|item| *item != pid);
    }
}

static TOKENS: Mutex<Vec<(u64, Arc<Token>)>> = Mutex::new(Vec::new());

thread_local! {
    static CURRENT: RefCell<Option<Arc<Token>>> = const { RefCell::new(None) };
}

/// The token of the download running on this thread, if any.
pub(crate) fn current() -> Option<Arc<Token>> {
    CURRENT.with(|current| current.borrow().clone())
}

/// True when the download on this thread was cancelled.
pub fn is_cancelled() -> bool {
    current().is_some_and(|token| token.is_cancelled())
}

/// `Err(CANCELLED)` when the download on this thread was cancelled.
pub(crate) fn check() -> Result<(), String> {
    if is_cancelled() {
        Err(CANCELLED.into())
    } else {
        Ok(())
    }
}

/// True for the error of a cancelled download (also after `friendly`/`user_error`).
pub fn is_cancel_error(error: &str) -> bool {
    error.starts_with(CANCELLED)
}

/// Registration of one download; dropping it removes the token.
pub struct Scope {
    task: u64,
}

/// Starts the cancellable scope of a download on the current thread.
pub fn begin(task: u64) -> Scope {
    let token = Arc::new(Token::default());
    if let Ok(mut tokens) = TOKENS.lock() {
        tokens.retain(|(id, _)| *id != task);
        tokens.push((task, Arc::clone(&token)));
    }
    CURRENT.with(|current| *current.borrow_mut() = Some(token));
    Scope { task }
}

impl Drop for Scope {
    fn drop(&mut self) {
        CURRENT.with(|current| *current.borrow_mut() = None);
        if let Ok(mut tokens) = TOKENS.lock() {
            tokens.retain(|(id, _)| *id != self.task);
        }
    }
}

/// What a cancel request found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Requested {
    /// The task is running; its processes are being stopped.
    Stopping,
    /// A request for this task was already made.
    Already,
    /// No such task is running (already finished, or never started here).
    NotRunning,
}

/// Cancels the running download `task`: marks it and stops its process trees.
pub fn request(task: u64) -> Requested {
    let token = TOKENS
        .lock()
        .ok()
        .and_then(|tokens| tokens.iter().find(|(id, _)| *id == task).map(|(_, token)| Arc::clone(token)));
    let Some(token) = token else {
        return Requested::NotRunning;
    };
    // The lock is held while processes are stopped, so a process that has just exited is not
    // detached (and its id reused) in between.
    let processes = token.processes.lock().unwrap_or_else(|error| error.into_inner());
    if token.cancelled.swap(true, Ordering::SeqCst) {
        return Requested::Already;
    }
    diagnostics::write(
        diagnostics::Level::Info,
        Some("download"),
        Some(task),
        "download.cancel_requested",
        &format!("процессов задачи: {}", processes.len()),
    );
    for pid in processes.iter() {
        kill_tree(*pid);
    }
    Requested::Stopping
}

/// Stops a process and all processes it started.
pub(crate) fn kill_tree(pid: u32) {
    #[cfg(windows)]
    let result = {
        let system = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
        let taskkill = std::path::Path::new(&system).join("System32").join("taskkill.exe");
        crate::process::command(&taskkill)
            .args(["/T", "/F", "/PID", &pid.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
    };
    #[cfg(not(windows))]
    let result = std::process::Command::new("kill")
        .args(["-KILL", &pid.to_string()])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    match result {
        Ok(status) => diagnostics::log("process.cancel", format!("pid {pid}: {}", if status.success() { "остановлен" } else { "уже завершился" })),
        Err(error) => diagnostics::log("process.cancel_error", format!("pid {pid}: {error}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_marks_only_its_own_task_and_ends_with_the_scope() {
        let scope = begin(9_001);
        assert!(!is_cancelled());
        assert_eq!(request(9_002), Requested::NotRunning);
        assert!(!is_cancelled());
        assert_eq!(request(9_001), Requested::Stopping);
        assert!(is_cancelled());
        assert!(check().is_err_and(|error| is_cancel_error(&error)));
        assert_eq!(request(9_001), Requested::Already);
        drop(scope);
        assert!(!is_cancelled());
        // A late request after the task finished changes nothing.
        assert_eq!(request(9_001), Requested::NotRunning);
    }

    #[test]
    fn attach_after_cancel_is_refused() {
        let token = Token::default();
        assert!(token.attach(1));
        token.cancelled.store(true, Ordering::SeqCst);
        assert!(!token.attach(2));
        token.detach(1);
        assert!(token.processes.lock().unwrap().is_empty());
    }
}
