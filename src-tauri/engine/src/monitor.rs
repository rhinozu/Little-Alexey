//! Minimal resource figures for the diagnostic journal: CPU and memory of Little Alexey's own
//! process tree (the app, its WebView2 processes and the download tools it started), sampled
//! about every 30 s, and free disk space before downloads. Other programs are never recorded:
//! the process list is only used to find this app's descendants.

use std::{
    collections::VecDeque,
    path::Path,
    sync::{Mutex, OnceLock},
    time::{Instant, SystemTime},
};

use serde::Serialize;

use crate::diagnostics;

pub const INTERVAL_SECS: u64 = 30;
const KEEP_SAMPLES: usize = 120; // one hour

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sample {
    pub time: String,
    /// Percent of all logical CPUs, averaged over the interval.
    pub cpu_percent: f64,
    pub working_set_mb: f64,
    pub private_mb: f64,
    pub processes: usize,
    pub tool_processes: usize,
    pub tool_cpu_percent: f64,
    pub active_tasks: usize,
}

static SAMPLES: Mutex<VecDeque<Sample>> = Mutex::new(VecDeque::new());

pub fn samples() -> Vec<Sample> {
    SAMPLES.lock().map(|samples| samples.iter().cloned().collect()).unwrap_or_default()
}

#[cfg_attr(not(windows), allow(dead_code))]
const TOOLS: [&str; 5] = ["yt-dlp.exe", "ffmpeg.exe", "ffprobe.exe", "deno.exe", "whisper-cli.exe"];

#[derive(Default)]
struct Totals {
    cpu_100ns: u64,
    tool_cpu_100ns: u64,
    working_set: u64,
    private: u64,
    processes: usize,
    tool_processes: usize,
}

#[cfg(windows)]
fn totals() -> Option<Totals> {
    use std::collections::HashMap;
    use windows_sys::Win32::{
        Foundation::{CloseHandle, FILETIME, INVALID_HANDLE_VALUE},
        System::{
            Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS},
            ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
            Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
        },
    };
    let me = std::process::id();
    // pid -> (parent, executable name)
    let mut table: HashMap<u32, (u32, String)> = HashMap::new();
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snapshot, &mut entry) != 0;
        while ok {
            let len = entry.szExeFile.iter().position(|&ch| ch == 0).unwrap_or(entry.szExeFile.len());
            table.insert(entry.th32ProcessID, (entry.th32ParentProcessID, String::from_utf16_lossy(&entry.szExeFile[..len])));
            ok = Process32NextW(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
    }
    // Descendants of this process (WebView2 and download tools); names of others are discarded.
    let mut tree = vec![me];
    let mut index = 0;
    while index < tree.len() {
        let parent = tree[index];
        for (&pid, (ppid, _)) in &table {
            if *ppid == parent && pid != parent && !tree.contains(&pid) {
                tree.push(pid);
            }
        }
        index += 1;
    }
    let mut totals = Totals::default();
    let ticks = |time: FILETIME| (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
    for pid in tree {
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                continue;
            }
            let (mut created, mut exited, mut kernel, mut user) = (std::mem::zeroed(), std::mem::zeroed(), std::mem::zeroed(), std::mem::zeroed());
            let cpu = if GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user) != 0 { ticks(kernel) + ticks(user) } else { 0 };
            let mut memory: PROCESS_MEMORY_COUNTERS_EX = std::mem::zeroed();
            memory.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
            if GetProcessMemoryInfo(handle, (&mut memory as *mut PROCESS_MEMORY_COUNTERS_EX).cast(), memory.cb) != 0 {
                totals.working_set += memory.WorkingSetSize as u64;
                totals.private += memory.PrivateUsage as u64;
            }
            CloseHandle(handle);
            totals.cpu_100ns += cpu;
            totals.processes += 1;
            let name = table.get(&pid).map(|(_, name)| name.to_ascii_lowercase()).unwrap_or_default();
            if TOOLS.contains(&name.as_str()) {
                totals.tool_processes += 1;
                totals.tool_cpu_100ns += cpu;
            }
        }
    }
    Some(totals)
}

#[cfg(not(windows))]
fn totals() -> Option<Totals> {
    None
}

/// Memory, processes and CPU of Little Alexey with all its child processes right now: two readings
/// `interval` apart (for the built-in check; the background sampler keeps running as before).
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub cpu_percent: f64,
    pub working_set_mb: f64,
    pub private_mb: f64,
    pub processes: usize,
    pub tool_processes: usize,
}

pub fn snapshot(interval: std::time::Duration) -> Option<Snapshot> {
    let first = totals()?;
    let started = std::time::Instant::now();
    std::thread::sleep(interval);
    let second = totals()?;
    let elapsed_100ns = started.elapsed().as_nanos() as f64 / 100.0;
    let cpus = std::thread::available_parallelism().map_or(1, |n| n.get()) as f64;
    let cpu = second.cpu_100ns.saturating_sub(first.cpu_100ns) as f64 / (elapsed_100ns * cpus) * 100.0;
    let mb = |bytes: u64| (bytes as f64 / 1_048_576.0 * 10.0).round() / 10.0;
    Some(Snapshot {
        cpu_percent: (cpu * 100.0).round() / 100.0,
        working_set_mb: mb(second.working_set),
        private_mb: mb(second.private),
        processes: second.processes,
        tool_processes: second.tool_processes,
    })
}

/// Free bytes on the volume that holds `path` (or its nearest existing parent).
#[cfg(windows)]
pub fn free_space(path: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let existing = path.ancestors().find(|candidate| candidate.exists())?;
    let wide: Vec<u16> = existing.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let mut free = 0_u64;
    let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
    (ok != 0).then_some(free)
}

#[cfg(not(windows))]
pub fn free_space(_path: &Path) -> Option<u64> {
    None
}

/// Logs free space and warns when the volume is almost full. Returns the free bytes if known.
pub fn check_space(path: &Path, reason: &str) -> Option<u64> {
    let free = free_space(path);
    match free {
        Some(bytes) if bytes < 1024 * 1024 * 1024 => diagnostics::warn(
            "disk.low_space",
            format!("{reason}: свободно {:.0} МБ", bytes as f64 / 1_048_576.0),
        ),
        Some(bytes) => diagnostics::info("disk.space", format!("{reason}: свободно {:.1} ГБ", bytes as f64 / 1_073_741_824.0)),
        None => diagnostics::info("disk.space", format!("{reason}: размер свободного места неизвестен")),
    }
    free
}

static STARTED: OnceLock<()> = OnceLock::new();

/// Starts the sampler thread once. `active_tasks` reports running downloads.
pub fn start(active_tasks: impl Fn() -> usize + Send + 'static) {
    if STARTED.set(()).is_err() {
        return;
    }
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1) as f64;
    let spawned = std::thread::Builder::new().name("monitor".into()).spawn(move || {
        let mut previous: Option<(Instant, u64, u64)> = None;
        loop {
            if let Some(totals) = totals() {
                let now = Instant::now();
                if let Some((then, cpu, tool_cpu)) = previous {
                    let wall = now.duration_since(then).as_secs_f64().max(0.001) * 1e7 * cores;
                    let sample = Sample {
                        time: diagnostics::timestamp(SystemTime::now()),
                        cpu_percent: round1(totals.cpu_100ns.saturating_sub(cpu) as f64 / wall * 100.0),
                        tool_cpu_percent: round1(totals.tool_cpu_100ns.saturating_sub(tool_cpu) as f64 / wall * 100.0),
                        working_set_mb: round1(totals.working_set as f64 / 1_048_576.0),
                        private_mb: round1(totals.private as f64 / 1_048_576.0),
                        processes: totals.processes,
                        tool_processes: totals.tool_processes,
                        active_tasks: active_tasks(),
                    };
                    diagnostics::info(
                        "perf.sample",
                        format!(
                            "CPU {:.1} % (инструменты {:.1} %), память {:.0} МБ, процессов {}, задач {}",
                            sample.cpu_percent, sample.tool_cpu_percent, sample.working_set_mb, sample.processes, sample.active_tasks
                        ),
                    );
                    if let Ok(mut samples) = SAMPLES.lock() {
                        if samples.len() == KEEP_SAMPLES {
                            samples.pop_front();
                        }
                        samples.push_back(sample);
                    }
                }
                previous = Some((now, totals.cpu_100ns, totals.tool_cpu_100ns));
            }
            std::thread::sleep(std::time::Duration::from_secs(INTERVAL_SECS));
        }
    });
    if let Err(error) = spawned {
        diagnostics::warn("perf.error", format!("наблюдение за нагрузкой не запущено: {error}"));
    }
}

fn round1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

/// Windows version (major.minor.build) without starting programs.
#[cfg(windows)]
pub fn windows_version() -> Option<String> {
    use windows_sys::Wdk::System::SystemServices::RtlGetVersion;
    use windows_sys::Win32::System::SystemInformation::OSVERSIONINFOW;
    let mut info: OSVERSIONINFOW = unsafe { std::mem::zeroed() };
    info.dwOSVersionInfoSize = std::mem::size_of::<OSVERSIONINFOW>() as u32;
    let status = unsafe { RtlGetVersion(&mut info) };
    (status == 0).then(|| {
        let name = if info.dwBuildNumber >= 22000 { "Windows 11" } else { "Windows 10" };
        format!("{name} {}.{}.{}", info.dwMajorVersion, info.dwMinorVersion, info.dwBuildNumber)
    })
}

#[cfg(not(windows))]
pub fn windows_version() -> Option<String> {
    None
}

#[cfg(windows)]
fn total_memory_mb() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    (unsafe { GlobalMemoryStatusEx(&mut status) } != 0).then_some(status.ullTotalPhys / 1_048_576)
}

#[cfg(not(windows))]
fn total_memory_mb() -> Option<u64> {
    None
}

/// Minimal technical facts for the support archive: no user, computer or network names.
pub fn system_info(webview2: Option<String>) -> serde_json::Value {
    serde_json::json!({
        "app": env!("CARGO_PKG_VERSION"),
        "build": option_env!("LITTLE_ALEXEY_BUILD").unwrap_or("local"),
        "os": windows_version().unwrap_or_else(|| std::env::consts::OS.to_owned()),
        "arch": std::env::consts::ARCH,
        "webview2": webview2,
        "logicalCpus": std::thread::available_parallelism().map(|n| n.get()).ok(),
        "memoryMb": total_memory_mb(),
        "session": diagnostics::session(),
    })
}
