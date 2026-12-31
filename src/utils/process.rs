use crate::utils::paths;
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

pub struct Running {
    pub label: String,
    pub pid: u32,
}

/// Path of this program, also after an update replaced its file.
pub fn current_exe() -> Result<PathBuf> {
    let exe = std::env::current_exe().context("Cannot locate the v2rayr binary")?;
    // Linux marks the path of a replaced file
    Ok(
        match exe.to_str().and_then(|p| p.strip_suffix(" (deleted)")) {
            Some(path) => PathBuf::from(path),
            None => exe,
        },
    )
}

/// PID files hold `label:pid:process name`; the name guards against PID reuse.
pub fn write_pid_file(path: &Path, label: &str, pid: u32, binary: &Path) -> Result<()> {
    let name = binary
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    paths::write_atomic(path, format!("{}:{}:{}", label, pid, name).as_bytes())
}

fn parse_pid_file(content: &str) -> Option<(String, u32, String)> {
    let mut parts = content.trim().splitn(3, ':');
    let first = parts.next()?;
    let Some(pid) = parts.next() else {
        return Some(("xray".into(), first.parse().ok()?, "xray".into()));
    };
    let default_name = if first == "singbox" {
        "sing-box"
    } else {
        first
    };
    let name = parts.next().unwrap_or(default_name);
    Some((first.to_string(), pid.parse().ok()?, name.to_string()))
}

/// Returns the process a PID file refers to, removing the file if that process is gone.
pub fn running(pid_file: &Path) -> Option<Running> {
    let content = std::fs::read_to_string(pid_file).ok()?;
    if let Some((label, pid, expected)) = parse_pid_file(&content) {
        // Anything but an exact match is left to the slower check
        #[cfg(any(target_os = "macos", windows))]
        if kernel_name_of(pid).as_ref() == Some(&expected) {
            return Some(Running { label, pid });
        }
        if name_of(pid).is_some_and(|actual| same_name(&actual, &expected)) {
            return Some(Running { label, pid });
        }
    }
    let _ = std::fs::remove_file(pid_file);
    None
}

fn same_name(actual: &str, expected: &str) -> bool {
    let actual = actual.trim_end_matches(".exe");
    let expected = expected.trim_end_matches(".exe");
    // Linux truncates process names to 15 bytes
    actual.eq_ignore_ascii_case(expected)
        || (actual.len() == 15 && expected.as_bytes().starts_with(actual.as_bytes()))
}

/// Name of a live process; `None` if it does not exist or is a zombie.
#[cfg(target_os = "linux")]
fn name_of(pid: u32) -> Option<String> {
    let status = std::fs::read_to_string(format!("/proc/{}/status", pid)).ok()?;
    let field = |key: &str| {
        status
            .lines()
            .find_map(|l| l.strip_prefix(key))
            .map(|v| v.trim().to_string())
    };
    if field("State:")?.starts_with('Z') {
        return None;
    }
    field("Name:")
}

/// The name macOS keeps for a live process. Costs one system call, `ps` a whole process.
#[cfg(target_os = "macos")]
fn kernel_name_of(pid: u32) -> Option<String> {
    #[repr(C)]
    struct ShortInfo {
        ids: [u32; 4],
        name: [u8; 16],
        rest: [u32; 8],
    }
    const PROC_PIDT_SHORTBSDINFO: i32 = 13;
    let size = std::mem::size_of::<ShortInfo>() as i32;
    let mut info = ShortInfo {
        ids: [0; 4],
        name: [0; 16],
        rest: [0; 8],
    };
    let pointer = std::ptr::from_mut(&mut info).cast();
    let pid = i32::try_from(pid).ok()?;
    // SAFETY: the kernel writes at most `size` bytes, and any bytes are a valid ShortInfo
    if unsafe { libc::proc_pidinfo(pid, PROC_PIDT_SHORTBSDINFO, 0, pointer, size) } != size {
        return None;
    }
    let name = info.name.split(|byte| *byte == 0).next()?;
    Some(String::from_utf8_lossy(name).into_owned())
}

#[cfg(all(unix, not(target_os = "linux")))]
fn name_of(pid: u32) -> Option<String> {
    let out = Command::new("ps")
        .args(["-p", &pid.to_string(), "-o", "stat=,comm="])
        .output()
        .ok()?;
    let line = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let (state, path) = line.split_once(char::is_whitespace)?;
    if state.starts_with('Z') {
        return None;
    }
    Some(path.trim().rsplit('/').next()?.to_string())
}

/// File name of a live process, without starting `tasklist`. `None` if it may not be looked at.
#[cfg(windows)]
fn kernel_name_of(pid: u32) -> Option<String> {
    use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    let (mut path, mut length, mut exit_code) = ([0u16; 1024], 1024, 0);
    // SAFETY: the handle is checked and closed once, `length` is the size of `path`
    let is_alive = unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let is_alive = GetExitCodeProcess(process, &mut exit_code) != 0
            && exit_code == STILL_ACTIVE as u32
            && QueryFullProcessImageNameW(
                process,
                PROCESS_NAME_WIN32,
                path.as_mut_ptr(),
                &mut length,
            ) != 0;
        CloseHandle(process);
        is_alive
    };
    let path = String::from_utf16_lossy(&path[..length as usize]);
    let name = path.rsplit('\\').next()?;
    is_alive.then(|| name.to_string())
}

#[cfg(windows)]
fn name_of(pid: u32) -> Option<String> {
    let out = Command::new("tasklist")
        .args(["/FI", &format!("PID eq {}", pid), "/FO", "CSV", "/NH"])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    // "xray.exe","1234",... or an INFO line when nothing matches
    let name = text.trim().strip_prefix('"')?.split('"').next()?;
    Some(name.to_string())
}

/// Ctrl+C, or on Unix also a closed terminal or `kill`.
pub async fn stop_requested() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        if let (Ok(mut hangup), Ok(mut terminate)) = (
            signal(SignalKind::hangup()),
            signal(SignalKind::terminate()),
        ) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = hangup.recv() => {}
                _ = terminate.recv() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

/// Runs work that has its own processes, such as test cores. They are detached, so they
/// have to be ended here when this program is stopped.
pub async fn stoppable<T>(work: impl std::future::Future<Output = T>) -> T {
    tokio::select! {
        // First, so that the signal is watched before any core runs
        biased;
        _ = stop_requested() => std::process::exit(130),
        result = work => result,
    }
}

/// Runs work that would leave half of something behind if Ctrl+C ended it. Returns whether
/// somebody wanted that meanwhile. What follows needs `stoppable`, because from here on the
/// signals no longer end this program.
pub async fn undisturbed<T>(work: impl FnOnce() -> T) -> (T, bool) {
    let mut stop = std::pin::pin!(stop_requested());
    // Signals are watched from the first look on
    let _ = tokio::time::timeout(Duration::ZERO, &mut stop).await;
    let result = work();
    let is_stopped = tokio::time::timeout(Duration::ZERO, &mut stop).await;
    (result, is_stopped.is_ok())
}

/// Stops the process a PID file refers to. Returns false if it was not running.
pub fn stop(pid_file: &Path) -> Result<bool> {
    let Some(process) = running(pid_file) else {
        return Ok(false);
    };
    terminate(process.pid, false)?;
    for _ in 0..60 {
        if running(pid_file).is_none() {
            return Ok(true);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    terminate(process.pid, true)?;
    std::thread::sleep(Duration::from_millis(200));
    if running(pid_file).is_some() {
        anyhow::bail!("Process {} could not be stopped", process.pid);
    }
    Ok(true)
}

#[cfg(unix)]
fn terminate(pid: u32, force: bool) -> Result<()> {
    let signal = if force { libc::SIGKILL } else { libc::SIGTERM };
    let pid = libc::pid_t::try_from(pid).context("Invalid PID")?;
    // SAFETY: kill() has no memory-safety requirements
    if unsafe { libc::kill(pid, signal) } == 0 {
        return Ok(());
    }
    let error = std::io::Error::last_os_error();
    match error.raw_os_error() {
        Some(libc::ESRCH) => Ok(()),
        Some(libc::EPERM) => run(Command::new("sudo").args([
            "-n",
            "kill",
            if force { "-KILL" } else { "-TERM" },
            &pid.to_string(),
        ]))
        .map(|_| ()),
        _ => Err(error).context("Failed to stop the core"),
    }
}

/// Console programs without a window ignore a polite taskkill, so it is always forced.
#[cfg(windows)]
fn terminate(pid: u32, _force: bool) -> Result<()> {
    Command::new("taskkill")
        .args(["/F", "/T", "/PID", &pid.to_string()])
        .output()
        .context("Failed to run taskkill")?;
    Ok(())
}

/// Keeps the child alive when the terminal closes or Ctrl+C is pressed.
pub fn detach(command: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
        keep_own_output_private();
    }
}

/// Windows children inherit every inheritable handle, also our own output. A background process
/// would keep that pipe open, and whoever reads the output of `v2rayr connect` would never see
/// its end.
#[cfg(windows)]
fn keep_own_output_private() {
    use std::os::windows::io::{AsRawHandle, RawHandle};
    const HANDLE_FLAG_INHERIT: u32 = 1;
    #[link(name = "kernel32")]
    extern "system" {
        fn SetHandleInformation(handle: RawHandle, mask: u32, flags: u32) -> i32;
    }
    for handle in [
        std::io::stdin().as_raw_handle(),
        std::io::stdout().as_raw_handle(),
        std::io::stderr().as_raw_handle(),
    ] {
        // SAFETY: plain call on our own standard handles; it fails harmlessly on a missing one
        unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) };
    }
}

/// Runs a command to completion and turns a non-zero exit into an error.
pub fn run(command: &mut Command) -> Result<String> {
    let program = command.get_program().to_string_lossy().into_owned();
    let output = command
        .output()
        .with_context(|| format!("Failed to run {}", program))?;
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let reason = if stderr.is_empty() { stdout } else { stderr };
        anyhow::bail!("{} failed: {}", program, reason);
    }
    Ok(stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_old_and_new_pid_files() {
        assert_eq!(
            parse_pid_file("123"),
            Some(("xray".into(), 123, "xray".into()))
        );
        assert_eq!(
            parse_pid_file("singbox:9\n"),
            Some(("singbox".into(), 9, "sing-box".into()))
        );
        assert_eq!(
            parse_pid_file("xray:7:xray-custom"),
            Some(("xray".into(), 7, "xray-custom".into()))
        );
        assert_eq!(parse_pid_file("garbage"), None);
    }

    #[test]
    fn a_reused_pid_is_not_mistaken_for_the_core() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("x.pid");
        write_pid_file(&file, "xray", std::process::id(), Path::new("/bin/xray")).unwrap();
        assert!(running(&file).is_none());
        assert!(!file.exists());

        let me = std::env::current_exe().unwrap();
        write_pid_file(&file, "xray", std::process::id(), &me).unwrap();
        assert_eq!(running(&file).unwrap().pid, std::process::id());
    }

    #[test]
    #[cfg(windows)]
    fn the_kernel_knows_names_of_live_processes_only() {
        let mut child = Command::new("ping")
            .args(["-n", "9", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let name = kernel_name_of(child.id()).unwrap();
        assert!(name.eq_ignore_ascii_case("ping.exe"), "{}", name);
        child.kill().unwrap();
        child.wait().unwrap();
        // `child` still holds the handle, so the ended process can be looked at
        assert_eq!(kernel_name_of(child.id()), None);
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn the_kernel_knows_names_of_live_processes_only() {
        let mut child = Command::new("/bin/sleep").arg("9").spawn().unwrap();
        assert_eq!(kernel_name_of(child.id()).as_deref(), Some("sleep"));
        child.kill().unwrap();
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(kernel_name_of(child.id()), None, "a zombie");
        child.wait().unwrap();
    }
}
