use std::{
    collections::VecDeque,
    ffi::{OsStr, OsString},
    io::{BufRead, BufReader, Read},
    path::Path,
    process::{Child, Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

use crate::{cancel, diagnostics};

const MAX_STDERR_LINES: usize = 20;

pub(crate) fn command(executable: &Path) -> Command {
    let mut command = Command::new(executable);
    command.stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    command
}

fn tool_name(executable: &Path) -> String {
    executable
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

fn describe(status: &ExitStatus) -> String {
    match status.code() {
        Some(code) => format!("код {code}"),
        None => "завершён без кода".into(),
    }
}

/// Runs a long external program. Stdout lines go to `on_stdout`.
/// With `log_stderr`, every stderr line is written to the journal (URLs and secrets are redacted).
fn execute<F>(
    executable: &Path,
    arguments: &[OsString],
    (label, failure): Step,
    log_stderr: bool,
    mut on_stdout: F,
) -> Result<(), String>
where
    F: FnMut(&str),
{
    let tool = tool_name(executable);
    // A cancelled task starts nothing more: the next stage of the download never runs.
    let token = cancel::current();
    if token.as_ref().is_some_and(|token| token.is_cancelled()) {
        diagnostics::log("process.skipped", format!("{tool}: {label}: задача отменена"));
        return Err(cancel::CANCELLED.into());
    }
    diagnostics::log("process.start", format!("{tool}: {label}"));
    let started = Instant::now();
    let mut child = command(executable)
        .args(arguments)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| {
            diagnostics::log("process.error", format!("{tool}: {label}: {error}"));
            format!("{failure}: {error}")
        })?;
    let pid = child.id();
    if let Some(token) = &token {
        if !token.attach(pid) {
            cancel::kill_tree(pid);
        }
    }
    let stderr = child.stderr.take().expect("piped stderr");
    let stderr_tool = tool.clone();
    let task = diagnostics::task();
    let stderr_reader = thread::spawn(move || {
        diagnostics::set_task(task);
        let mut tail = VecDeque::with_capacity(8);
        let mut logged = 0_usize;
        let mut skipped = 0_usize;
        for line in BufReader::new(stderr).split(b'\n').map_while(Result::ok) {
            let message = String::from_utf8_lossy(&line);
            let message = message.trim_end();
            if message.is_empty() {
                continue;
            }
            // Warnings of the tool are useful; its full output is not. At most 20 lines per run.
            if log_stderr {
                if logged < MAX_STDERR_LINES {
                    diagnostics::log("process.stderr", format!("{stderr_tool}: {message}"));
                    logged += 1;
                } else {
                    skipped += 1;
                }
            }
            if tail.len() == 8 {
                tail.pop_front();
            }
            tail.push_back(message.chars().take(400).collect::<String>());
        }
        if skipped > 0 {
            diagnostics::log("process.stderr", format!("{stderr_tool}: ещё {skipped} строк не записано"));
        }
        tail.into_iter().collect::<Vec<_>>().join("\n")
    });

    let stdout = child.stdout.take().expect("piped stdout");
    for line in BufReader::new(stdout).split(b'\n').map_while(Result::ok) {
        let message = String::from_utf8_lossy(&line);
        on_stdout(message.trim_end());
    }
    let status = child.wait().map_err(|error| format!("{failure}: {error}"));
    let details = stderr_reader.join().unwrap_or_default();
    if let Some(token) = &token {
        token.detach(pid);
        if token.is_cancelled() {
            // Stopped on request (or finished just as the request came): either way the task is
            // cancelled and its result is not used.
            diagnostics::log("process.cancelled", format!("{tool}: {label}; {} мс", started.elapsed().as_millis()));
            return Err(cancel::CANCELLED.into());
        }
    }
    let status = status?;
    diagnostics::log(
        "process.exit",
        format!(
            "{tool}: {label}: {}; {} мс",
            describe(&status),
            started.elapsed().as_millis()
        ),
    );
    if status.success() {
        Ok(())
    } else {
        if !log_stderr && !details.is_empty() {
            diagnostics::log("process.stderr_tail", format!("{tool}: {details}"));
        }
        Err(format!("{failure}. {}", details.trim()))
    }
}

/// What a program run does, for the journal, and the message shown when it fails.
pub(crate) type Step<'a> = (&'a str, &'a str);

pub(crate) fn run<F>(
    executable: &Path,
    arguments: &[OsString],
    step: Step,
    on_stdout: F,
) -> Result<(), String>
where
    F: FnMut(&str),
{
    execute(executable, arguments, step, true, on_stdout)
}

/// Same as `run`, but stderr is only written to the journal (tail) when the program fails.
pub(crate) fn run_quiet<F>(
    executable: &Path,
    arguments: &[OsString],
    step: Step,
    on_stdout: F,
) -> Result<(), String>
where
    F: FnMut(&str),
{
    execute(executable, arguments, step, false, on_stdout)
}

fn read_limited(mut source: impl Read + Send + 'static) -> thread::JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut kept = Vec::new();
        let mut buffer = [0_u8; 8192];
        while let Ok(size) = source.read(&mut buffer) {
            if size == 0 {
                break;
            }
            if kept.len() < 256 * 1024 {
                kept.extend_from_slice(&buffer[..size]);
            }
        }
        kept
    })
}

fn wait_with_timeout(child: &mut Child, timeout: Duration) -> std::io::Result<Option<ExitStatus>> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(None);
        }
        thread::sleep(Duration::from_millis(40));
    }
}

/// Runs a short check (`--version`, `--help`) and returns stdout and stderr together.
/// The output itself is not written to the journal, only the start, exit code and a failure tail.
pub(crate) fn capture(
    executable: &Path,
    arguments: &[OsString],
    label: &str,
    timeout: Duration,
) -> Result<String, String> {
    let tool = tool_name(executable);
    let token = cancel::current();
    if token.as_ref().is_some_and(|token| token.is_cancelled()) {
        return Err(cancel::CANCELLED.into());
    }
    diagnostics::log("process.start", format!("{tool}: {label}"));
    let started = Instant::now();
    let mut child = command(executable)
        .args(arguments)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| {
            diagnostics::log("process.error", format!("{tool}: {label}: {error}"));
            format!("Не удалось запустить {tool}: {error}")
        })?;
    let pid = child.id();
    if let Some(token) = &token {
        if !token.attach(pid) {
            cancel::kill_tree(pid);
        }
    }
    let stdout = read_limited(child.stdout.take().expect("piped stdout"));
    let stderr = read_limited(child.stderr.take().expect("piped stderr"));
    let status = wait_with_timeout(&mut child, timeout)
        .map_err(|error| format!("{tool}: {error}"));
    if let Some(token) = &token {
        token.detach(pid);
        if token.is_cancelled() {
            diagnostics::log("process.cancelled", format!("{tool}: {label}"));
            return Err(cancel::CANCELLED.into());
        }
    }
    let status = status?;
    let mut output = String::from_utf8_lossy(&stdout.join().unwrap_or_default()).into_owned();
    output.push('\n');
    output.push_str(&String::from_utf8_lossy(&stderr.join().unwrap_or_default()));
    let elapsed = started.elapsed().as_millis();
    let Some(status) = status else {
        diagnostics::log("process.timeout", format!("{tool}: {label}; {elapsed} мс"));
        return Err(format!("{tool} не ответил за {} с.", timeout.as_secs()));
    };
    diagnostics::log(
        "process.exit",
        format!("{tool}: {label}: {}; {elapsed} мс", describe(&status)),
    );
    if status.success() {
        Ok(output)
    } else {
        let tail: Vec<&str> = output
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect();
        let tail = tail[tail.len().saturating_sub(4)..].join(" | ");
        diagnostics::log("process.stderr_tail", format!("{tool}: {tail}"));
        Err(format!("{tool} завершился с ошибкой ({}). {tail}", describe(&status)))
    }
}

pub(crate) fn args<const N: usize>(values: [&str; N]) -> Vec<OsString> {
    values.map(OsString::from).into()
}

pub(crate) fn append_path(arguments: &mut Vec<OsString>, option: &str, path: impl AsRef<OsStr>) {
    arguments.extend([OsString::from(option), path.as_ref().to_os_string()]);
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn cancel_stops_only_the_running_process_of_its_task_and_blocks_the_next_one() {
        let shell = Path::new("/bin/sh");
        let scope = cancel::begin(77_001);
        let started = Instant::now();
        let canceller = thread::spawn(|| {
            thread::sleep(Duration::from_millis(300));
            cancel::request(77_001)
        });
        let error = run(shell, &args(["-c", "echo started; exec sleep 20"]), ("test", "failed"), |_| {}).unwrap_err();
        assert_eq!(canceller.join().unwrap(), cancel::Requested::Stopping);
        assert!(cancel::is_cancel_error(&error), "{error}");
        assert!(started.elapsed() < Duration::from_secs(10), "process was not stopped");
        // The next stage is not started at all.
        let marker = std::env::temp_dir().join(format!("la-cancel-{}", std::process::id()));
        let _ = std::fs::remove_file(&marker);
        let command = format!("touch '{}'", marker.display());
        let error = run(shell, &args(["-c", &command]), ("test", "failed"), |_| {}).unwrap_err();
        assert!(cancel::is_cancel_error(&error));
        assert!(!marker.exists(), "a stage ran after cancel");
        drop(scope);
        // Without a scope (another task, a component check) programs run normally.
        assert!(run(shell, &args(["-c", "true"]), ("test", "failed"), |_| {}).is_ok());
    }

    #[test]
    fn capture_reports_output_exit_code_and_timeout() {
        let shell = Path::new("/bin/sh");
        let output = capture(shell, &args(["-c", "echo out; echo err >&2"]), "test", Duration::from_secs(5)).unwrap();
        assert!(output.contains("out") && output.contains("err"));
        let error = capture(shell, &args(["-c", "echo broken >&2; exit 3"]), "test", Duration::from_secs(5)).unwrap_err();
        assert!(error.contains("код 3") && error.contains("broken"), "{error}");
        let error = capture(shell, &args(["-c", "sleep 5"]), "test", Duration::from_millis(200)).unwrap_err();
        assert!(error.contains("не ответил"), "{error}");
    }
}
