//! Platform-specific process and filesystem operations.
//!
//! Centralizes OS-dependent behavior behind a clean boundary so core
//! modules don't scatter `#[cfg]` branches through product logic.

#[cfg(unix)]
pub(crate) mod ssh_agent;

pub(crate) struct HostShutdownMonitor {
    task: Option<tokio::task::JoinHandle<()>>,
}

impl HostShutdownMonitor {
    pub(crate) fn start(
        requested: std::sync::Arc<std::sync::atomic::AtomicBool>,
        intent: HostShutdownIntentCell,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let task = monitor_host_shutdown(requested, intent, wake);
        Self { task }
    }
}

impl Drop for HostShutdownMonitor {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

/// A restart or shutdown the host announced but has not committed to yet.
///
/// Live handoff carries it so a replacement server still recognizes the
/// commit point. The value is captured when the old server builds its handoff
/// manifest; announcements or cancellations that arrive after that and before
/// the replacement starts its monitor reach only the old server. Each handoff
/// phase may take up to 30 seconds, so that window can last tens of seconds.
/// Only macOS reports an intent; the timestamp is in its boot-wide monotonic
/// clock, which is shared by the old and new server processes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct HostShutdownIntent {
    announced_at_ns: u64,
}

/// The pending host shutdown intent shared by the server and its monitor.
// Windows has no live handoff and no announcement to record, so nothing reads it there.
#[cfg_attr(windows, allow(dead_code))]
#[derive(Debug, Clone, Default)]
pub(crate) struct HostShutdownIntentCell(
    std::sync::Arc<std::sync::Mutex<Option<HostShutdownIntent>>>,
);

// Windows has no live handoff and no announcement to record, so nothing reads it there.
#[cfg_attr(windows, allow(dead_code))]
impl HostShutdownIntentCell {
    pub(crate) fn get(&self) -> Option<HostShutdownIntent> {
        *self.lock()
    }

    pub(crate) fn set(&self, intent: Option<HostShutdownIntent>) {
        *self.lock() = intent;
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<HostShutdownIntent>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn monitor_host_shutdown(
    _requested: std::sync::Arc<std::sync::atomic::AtomicBool>,
    _intent: HostShutdownIntentCell,
    _wake: impl Fn() + Send + Sync + 'static,
) -> Option<tokio::task::JoinHandle<()>> {
    None
}

#[cfg(not(windows))]
pub(crate) fn host_shutdown_in_progress() -> bool {
    false
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForegroundProcess {
    pub pid: u32,
    pub name: String,
    pub argv0: Option<String>,
    pub argv: Option<Vec<String>>,
    pub cmdline: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForegroundJob {
    pub process_group_id: u32,
    pub processes: Vec<ForegroundProcess>,
}

/// A request from outside the process to stop the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ServerQuitSignal {
    #[cfg(unix)]
    Interrupt,
    #[cfg(unix)]
    Terminate,
    #[cfg(not(unix))]
    ConsoleControl,
}

impl std::fmt::Display for ServerQuitSignal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            #[cfg(unix)]
            Self::Interrupt => "SIGINT",
            #[cfg(unix)]
            Self::Terminate => "SIGTERM",
            #[cfg(not(unix))]
            Self::ConsoleControl => "console control event",
        })
    }
}

#[cfg(not(unix))]
pub(crate) fn spawn_server_signal_monitor(
    on_quit: impl Fn(ServerQuitSignal) + Send + Sync + 'static,
) {
    if let Err(err) = ctrlc::set_handler(move || on_quit(ServerQuitSignal::ConsoleControl)) {
        tracing::warn!(%err, "failed to install server stop handler");
    }
}

#[cfg(not(unix))]
pub(crate) fn ignore_server_hangup() {}

#[cfg(not(unix))]
pub(crate) fn local_stream_peer_description(_stream: &crate::ipc::LocalStream) -> Option<String> {
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    Hangup,
    Terminate,
    Kill,
}

/// Why a pane runtime ended, before application persistence policy is applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChildExitReason {
    Exited,
    Interrupted,
    /// Imported runtimes have no child wait handle in the replacement server.
    #[cfg(unix)]
    Handoff,
    WaitFailed,
}

impl ChildExitReason {
    pub(crate) fn requires_session_checkpoint(self) -> bool {
        match self {
            Self::Interrupted => true,
            #[cfg(unix)]
            Self::Handoff => true,
            _ => false,
        }
    }
}

#[cfg(unix)]
pub(crate) use unix_common::{
    classify_child_exit, poll_fd_readable, read_fd, shared_ssh_control_path,
};

#[cfg(not(any(unix, windows)))]
pub(crate) fn classify_child_exit(_status: &portable_pty::ExitStatus) -> ChildExitReason {
    ChildExitReason::Exited
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn launch_executable() -> std::io::Result<std::path::PathBuf> {
    std::env::current_exe()
}

pub(crate) fn detached_custom_command_process(command: &str) -> std::process::Command {
    let mut process = detached_custom_command_process_platform(command);
    configure_background_command(&mut process);
    process
}

pub(crate) fn pane_custom_command_pty_builder(command: &str) -> portable_pty::CommandBuilder {
    pane_custom_command_pty_builder_platform(command)
}

pub(crate) fn apply_pane_runtime_marker(command: &mut portable_pty::CommandBuilder) {
    apply_pane_runtime_marker_platform(command);
}

pub(crate) fn prepare_paste_text_for_pty(text: String) -> String {
    prepare_paste_text_for_pty_platform(text)
}

pub(crate) fn plugin_runtime_path(path: &std::path::Path) -> std::path::PathBuf {
    plugin_runtime_path_platform(path)
}

pub(crate) fn normalize_cwd_for_launch(path: &std::path::Path) -> std::path::PathBuf {
    normalize_cwd_for_launch_platform(path)
}

#[cfg(not(windows))]
fn normalize_cwd_for_launch_platform(path: &std::path::Path) -> std::path::PathBuf {
    path.to_path_buf()
}

#[cfg(not(windows))]
fn plugin_runtime_path_platform(path: &std::path::Path) -> std::path::PathBuf {
    path.to_path_buf()
}

#[cfg(not(windows))]
fn prepare_paste_text_for_pty_platform(text: String) -> String {
    text
}

#[cfg(not(windows))]
pub(crate) fn terminal_title_for_presentation(title: &str) -> &str {
    title
}

#[cfg(not(windows))]
fn apply_pane_runtime_marker_platform(_command: &mut portable_pty::CommandBuilder) {}

pub(crate) fn configure_background_command(command: &mut std::process::Command) {
    configure_background_command_platform(command);
}

#[cfg(not(windows))]
fn configure_background_command_platform(_command: &mut std::process::Command) {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PlatformCapabilities {
    pub(crate) live_handoff: bool,
    pub(crate) direct_terminal_attach: bool,
    pub(crate) preserve_legacy_doubled_escape_input: bool,
}

pub(crate) const fn capabilities() -> PlatformCapabilities {
    PlatformCapabilities {
        live_handoff: cfg!(unix),
        direct_terminal_attach: cfg!(unix),
        preserve_legacy_doubled_escape_input: cfg!(target_os = "macos"),
    }
}

/// The byte the host terminal sends for Backspace according to the tty's erase
/// setting (e.g. `^H` for MobaXterm and PuTTY-style terminals), when known.
pub(crate) fn terminal_erase_byte() -> Option<u8> {
    #[cfg(unix)]
    return unix_common::terminal_erase_byte();
    #[cfg(not(unix))]
    None
}

pub(crate) fn terminal_grid_size() -> std::io::Result<(u16, u16)> {
    #[cfg(unix)]
    let (cols, rows) = unix_common::read_terminal_grid_size()?;
    #[cfg(windows)]
    let (cols, rows) = windows::read_terminal_grid_size()?;
    #[cfg(not(any(unix, windows)))]
    let (cols, rows) = fallback::read_terminal_grid_size()?;

    if cols == 0 || rows == 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "terminal reported a zero-sized grid",
        ));
    }
    Ok((cols, rows))
}

#[cfg(not(windows))]
pub fn launch_server_daemon_command(command: &mut std::process::Command) -> std::io::Result<u32> {
    command.spawn().map(|child| child.id())
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn prepare_server_process(_handoff_import: bool) -> std::io::Result<bool> {
    Ok(false)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn detach_server_daemon_command(command: &mut std::process::Command) {
    use std::os::unix::process::CommandExt;

    #[cfg(target_os = "macos")]
    macos::configure_server_daemon_context(command);

    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn current_process_is_detached_server_daemon() -> bool {
    unsafe { libc::getsid(0) == libc::getpid() }
}

/// Raised by the SIGWINCH handler, consumed by the host resize watcher.
#[cfg(unix)]
static TERMINAL_RESIZE_SIGNALLED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

#[cfg(unix)]
extern "C" fn record_terminal_resize_signal(_signal: libc::c_int) {
    TERMINAL_RESIZE_SIGNALLED.store(true, std::sync::atomic::Ordering::Release);
}

/// Records SIGWINCH events that size polling can miss.
#[cfg(unix)]
pub(crate) fn watch_terminal_resize_signal() {
    let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
    action.sa_sigaction =
        record_terminal_resize_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
    // Keep blocking stdin and socket reads from failing with EINTR.
    action.sa_flags = libc::SA_RESTART;
    unsafe {
        libc::sigemptyset(&mut action.sa_mask);
        libc::sigaction(libc::SIGWINCH, &action, std::ptr::null_mut());
    }
}

#[cfg(not(unix))]
pub(crate) fn watch_terminal_resize_signal() {}

/// Returns whether a terminal size change was signalled since the last call.
#[cfg(unix)]
pub(crate) fn take_terminal_resize_signal() -> bool {
    TERMINAL_RESIZE_SIGNALLED.swap(false, std::sync::atomic::Ordering::AcqRel)
}

/// Windows relies on size polling.
#[cfg(not(unix))]
pub(crate) fn take_terminal_resize_signal() -> bool {
    false
}

#[cfg(unix)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardCommand {
    pub program: &'static str,
    pub args: &'static [&'static str],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardImage {
    pub bytes: Vec<u8>,
    pub extension: &'static str,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum LimitedRead {
    Empty,
    Complete(Vec<u8>),
    Oversized,
}

pub(crate) fn read_limited_reader(
    mut reader: impl std::io::Read,
    max_bytes: usize,
) -> std::io::Result<LimitedRead> {
    let mut bytes = Vec::new();
    let mut buffer = [0_u8; 8192];

    while bytes.len() < max_bytes {
        let remaining = max_bytes - bytes.len();
        let read_len = remaining.min(buffer.len());
        let bytes_read = match reader.read(&mut buffer[..read_len]) {
            Ok(bytes_read) => bytes_read,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        };
        if bytes_read == 0 {
            return if bytes.is_empty() {
                Ok(LimitedRead::Empty)
            } else {
                Ok(LimitedRead::Complete(bytes))
            };
        }
        bytes.extend_from_slice(&buffer[..bytes_read]);
    }

    let mut sentinel = [0_u8; 1];
    loop {
        return match reader.read(&mut sentinel) {
            Ok(0) if bytes.is_empty() => Ok(LimitedRead::Empty),
            Ok(0) => Ok(LimitedRead::Complete(bytes)),
            Ok(_) => Ok(LimitedRead::Oversized),
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => Err(err),
        };
    }
}

#[derive(Debug, Clone)]
pub(crate) struct RemoteSshConfigPaths {
    pub(crate) user_config: Option<std::path::PathBuf>,
    pub(crate) system_config: Option<std::path::PathBuf>,
    pub(crate) multiplexing: bool,
}

pub(crate) const REMOTE_BRIDGE_IDLE_TIMEOUT_SUPPORTED: bool =
    cfg!(any(target_os = "linux", target_os = "macos"));

#[cfg(unix)]
mod remote_bridge;
#[cfg(all(test, unix))]
mod remote_bridge_tests;
#[cfg(unix)]
mod unix_common;
/// Other Unix platforms keep their existing input admission policy.
/// Their _PC_MAX_CANON values need not describe the actual queue capacity.
#[cfg(all(unix, not(target_os = "macos")))]
#[derive(Clone, Default)]
pub(crate) struct PtyInputGuard;

#[cfg(all(unix, not(target_os = "macos")))]
impl PtyInputGuard {
    pub(crate) fn new(_master: &std::sync::Arc<std::fs::File>) -> Self {
        Self
    }

    pub(crate) fn validate(&self, _bytes: &[u8]) -> std::io::Result<()> {
        Ok(())
    }
}
#[cfg(unix)]
pub(crate) mod unix_image_files;
#[cfg(unix)]
pub(crate) use unix_common::{
    RemoteBridgeWake, begin_cli_output, end_cli_output, forward_remote_bridge_stdio,
    ignore_server_hangup, local_stream_peer_description, spawn_server_signal_monitor,
};

mod client_state;
pub(crate) use client_state::{create_private_state_file, replace_file, sync_parent_directory};

#[cfg(not(unix))]
pub(crate) fn begin_cli_output() {}

#[cfg(not(unix))]
pub(crate) fn end_cli_output() {}

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::*;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::*;

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
pub use windows::*;

#[cfg(not(windows))]
pub(crate) use process_cwd as pane_process_cwd;

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
mod fallback;
#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
pub use fallback::*;

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn available_pane_shell_from_job(child_pid: u32, job: ForegroundJob) -> Option<String> {
    if job.process_group_id != child_pid
        || job.processes.iter().any(|process| process.pid != child_pid)
    {
        return None;
    }
    job.processes
        .into_iter()
        .find(|process| process.pid == child_pid)
        .map(|process| process.name)
        .filter(|name| is_pane_shell_process_name(name))
}

fn normalized_process_name(name: &str) -> String {
    name.rsplit(['/', '\\'])
        .next()
        .unwrap_or(name)
        .trim_start_matches('-')
        .trim_end_matches(".exe")
        .to_ascii_lowercase()
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn is_powershell_process_name(name: &str) -> bool {
    matches!(
        normalized_process_name(name).as_str(),
        "pwsh" | "powershell"
    )
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn interactive_unix_shell_command(
    argv: &[String],
    shell_name: &str,
    quote_posix_arg: fn(&str) -> String,
) -> Option<String> {
    let quote = if is_powershell_process_name(shell_name) {
        quote_powershell_arg
    } else {
        quote_posix_arg
    };
    let mut parts = argv.iter();
    let mut command = quote(parts.next()?);
    for part in parts {
        command.push(' ');
        command.push_str(&quote(part));
    }
    Some(command)
}

pub(crate) fn quote_powershell_arg(value: &str) -> String {
    if !value.is_empty()
        && !value.starts_with('-')
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(byte, b'_' | b'-' | b'.' | b'/' | b':' | b'+' | b'=')
        })
    {
        return value.to_string();
    }
    format!("'{}'", value.replace('\'', "''"))
}

pub(crate) fn quote_windows_command_line_arg(value: &str) -> String {
    if !value.is_empty()
        && !value
            .chars()
            .any(|ch| matches!(ch, ' ' | '\t' | '\n' | '\x0b' | '"'))
    {
        return value.to_string();
    }

    let mut quoted = String::from("\"");
    let mut backslashes = 0;
    for ch in value.chars() {
        if ch == '\\' {
            backslashes += 1;
            continue;
        }
        if ch == '"' {
            quoted.push_str(&"\\".repeat(backslashes * 2 + 1));
        } else {
            quoted.push_str(&"\\".repeat(backslashes));
        }
        backslashes = 0;
        quoted.push(ch);
    }
    quoted.push_str(&"\\".repeat(backslashes * 2));
    quoted.push('"');
    quoted
}

pub(crate) fn is_pane_shell_process_name(name: &str) -> bool {
    let normalized = normalized_process_name(name);
    matches!(
        normalized.as_str(),
        "sh" | "bash"
            | "dash"
            | "zsh"
            | "fish"
            | "ksh"
            | "mksh"
            | "csh"
            | "tcsh"
            | "elvish"
            | "xonsh"
            | "nu"
            | "pwsh"
            | "powershell"
            | "cmd"
    )
}

/// Returns `true` when `argv` belongs to a detached Nucleon/Herdr background
/// server or watcher daemon (`herdr server`, `nucleon-titles`, `--watch-bosses`,
/// `--handoff-import`) that must never be torn down when a single pane closes.
#[cfg(any(target_os = "linux", target_os = "macos", test))]
pub(crate) fn argv_is_protected_nucleon_daemon(argv: &[String]) -> bool {
    if argv.is_empty() {
        return false;
    }
    let cmd = normalized_process_name(&argv[0]);
    if matches!(cmd.as_str(), "herdr" | "nucleon" | "nucleonic")
        && argv
            .get(1)
            .is_some_and(|arg| arg == "server" || arg == "--handoff-import")
    {
        return true;
    }
    if argv.iter().any(|arg| {
        let base = normalized_process_name(arg);
        matches!(
            base.as_str(),
            "nucleon-titles" | "herdr-titles" | "nucleonic-titles"
        ) || arg == "--watch-bosses"
    }) {
        return true;
    }
    false
}

/// Collect every process belonging to a pane's POSIX session PLUS every live
/// recursive `ppid` descendant of `child_pid` or any session member, pruning
/// any protected daemon process (and its subtree).
///
/// Agents frequently spawn tool subshells, test runners, or MCP servers in a
/// fresh PTY / `setsid()` session. Matching `getsid()` alone misses those
/// children and leaves orphans running after the pane closes; walking `ppid`
/// descendants catches them while never touching PID 1, `self_pid`, or
/// protected Nucleon servers/watchers.
#[cfg(any(target_os = "linux", target_os = "macos", test))]
pub(crate) fn collect_session_and_descendant_pids_excluding(
    child_pid: u32,
    session_pids: &[u32],
    ppid_pairs: &[(u32, u32)],
    self_pid: u32,
    mut is_protected: impl FnMut(u32) -> bool,
) -> Vec<u32> {
    use std::collections::{HashMap, HashSet, VecDeque};

    if child_pid == 0 {
        return Vec::new();
    }

    let mut children_by_parent: HashMap<u32, Vec<u32>> = HashMap::new();
    for &(pid, ppid) in ppid_pairs {
        if pid > 1 && pid != self_pid && ppid > 0 && pid != ppid {
            children_by_parent.entry(ppid).or_default().push(pid);
        }
    }

    let mut visited: HashSet<u32> = HashSet::new();
    let mut skipped: HashSet<u32> = HashSet::new();
    let mut queue: VecDeque<u32> = VecDeque::new();
    let mut try_enqueue = |pid: u32,
                           visited: &mut HashSet<u32>,
                           skipped: &mut HashSet<u32>,
                           queue: &mut VecDeque<u32>| {
        if pid <= 1 || pid == self_pid || visited.contains(&pid) || skipped.contains(&pid) {
            return;
        }
        if pid != child_pid && is_protected(pid) {
            skipped.insert(pid);
            return;
        }
        visited.insert(pid);
        queue.push_back(pid);
    };

    try_enqueue(child_pid, &mut visited, &mut skipped, &mut queue);
    for &pid in session_pids {
        try_enqueue(pid, &mut visited, &mut skipped, &mut queue);
    }

    while let Some(parent) = queue.pop_front() {
        if let Some(children) = children_by_parent.get(&parent) {
            for &child in children {
                try_enqueue(child, &mut visited, &mut skipped, &mut queue);
            }
        }
    }

    // Only keep `child_pid` if it actually appeared in `session_pids` or `ppid_pairs`
    // (or if `session_pids` and `ppid_pairs` were both empty, let caller decide).
    let live_known: HashSet<u32> = session_pids
        .iter()
        .copied()
        .chain(ppid_pairs.iter().map(|&(pid, _)| pid))
        .collect();
    if !live_known.is_empty() && !live_known.contains(&child_pid) {
        visited.remove(&child_pid);
    }

    let mut out: Vec<u32> = visited.into_iter().collect();
    out.sort_unstable();
    out
}

#[cfg(any(target_os = "linux", target_os = "macos", test))]
pub(crate) fn collect_session_and_descendant_pids(
    child_pid: u32,
    session_pids: &[u32],
    ppid_pairs: &[(u32, u32)],
    self_pid: u32,
) -> Vec<u32> {
    collect_session_and_descendant_pids_excluding(child_pid, session_pids, ppid_pairs, self_pid, |_| {
        false
    })
}

/// Returns `true` when `argv` represents a live test runner invocation (such as
/// `cargo test`, `cargo nextest`, `pytest`, `vitest`, `jest`, `pnpm ... test`,
/// `node --test`, `go test`, `xcodebuild test`, etc.), unwrapping common
/// launchers (`env`, `timeout`, `npx`, `uv run`, `mise exec`, `compute run --`).
///
/// Explicitly rejects shells, editors, search tools, git, and agent binaries so
/// incidental arguments containing the word "test" never false-trigger.
pub(crate) fn argv_is_test_runner(argv: &[String]) -> bool {
    let slices: Vec<&str> = argv.iter().map(String::as_str).collect();
    tokens_are_test_runner(&slices, 0)
}

fn tokens_are_test_runner(tokens: &[&str], depth: u8) -> bool {
    if depth >= 6 || tokens.is_empty() {
        return false;
    }

    // Skip leading shell-style VAR=VALUE assignments.
    let mut i = 0;
    while i < tokens.len() && is_env_assignment(tokens[i]) {
        i += 1;
    }
    let rest = &tokens[i..];
    let Some((first, args)) = rest.split_first() else {
        return false;
    };
    let bin = normalized_process_name(first);

    // Never classify agent CLIs, shells, search tools, VCS, or editors as test runners.
    if matches!(
        bin.as_str(),
        "sh" | "bash"
            | "dash"
            | "zsh"
            | "fish"
            | "ksh"
            | "mksh"
            | "csh"
            | "tcsh"
            | "pwsh"
            | "powershell"
            | "cmd"
            | "claude"
            | "codex"
            | "agy"
            | "antigravity"
            | "opencode"
            | "cursor"
            | "herdr"
            | "nucleon"
            | "nucleon-mcp"
            | "nucleon-titles"
            | "git"
            | "rg"
            | "grep"
            | "egrep"
            | "fgrep"
            | "ag"
            | "fd"
            | "find"
            | "vim"
            | "nvim"
            | "vi"
            | "nano"
            | "emacs"
            | "less"
            | "cat"
            | "head"
            | "tail"
            | "sed"
            | "awk"
            | "ls"
            | "tailscale"
            | "ssh"
            | "scp"
            | "rsync"
            | "curl"
            | "wget"
            | "sleep"
            | "tail-f"
    ) {
        return false;
    }

    // Transparent wrappers: peel off wrapper flags and recurse on the wrapped command.
    match bin.as_str() {
        "env" => {
            let mut idx = 0;
            while idx < args.len() {
                let tok = args[idx];
                if tok == "--" {
                    idx += 1;
                    break;
                }
                if matches!(tok, "-u" | "--unset" | "-C" | "--chdir") {
                    idx = (idx + 2).min(args.len());
                    continue;
                }
                if tok.starts_with('-') || is_env_assignment(tok) {
                    idx += 1;
                    continue;
                }
                break;
            }
            return tokens_are_test_runner(&args[idx..], depth + 1);
        }
        "timeout" | "gtimeout" => {
            let mut idx = 0;
            while idx < args.len() && args[idx].starts_with('-') {
                let takes_val = matches!(args[idx], "-k" | "-s" | "--kill-after" | "--signal");
                idx += if takes_val { 2 } else { 1 };
            }
            // Skip the duration positional argument.
            if idx < args.len() {
                idx += 1;
            }
            return tokens_are_test_runner(&args[idx..], depth + 1);
        }
        "nice" | "nohup" | "time" | "caffeinate" | "ionice" => {
            let mut idx = 0;
            while idx < args.len() && args[idx].starts_with('-') {
                let takes_val = matches!(args[idx], "-n" | "-t" | "-w" | "-c");
                idx += if takes_val { 2 } else { 1 };
            }
            return tokens_are_test_runner(&args[idx..], depth + 1);
        }
        "npx" | "pnpx" | "bunx" => {
            let mut idx = 0;
            while idx < args.len() && args[idx].starts_with('-') {
                let takes_val = matches!(args[idx], "-p" | "--package" | "-c" | "--call");
                idx += if takes_val { 2 } else { 1 };
            }
            return tokens_are_test_runner(&args[idx..], depth + 1);
        }
        "compute" => {
            if let Some(pos) = args.iter().position(|&t| t == "--") {
                return tokens_are_test_runner(&args[pos + 1..], depth + 1);
            }
            if let Some(pos) = args.iter().position(|&t| t == "--sh") {
                if let Some(&cmd) = args.get(pos + 1) {
                    return single_command_line_is_test_runner(cmd, depth + 1);
                }
            }
            return false;
        }
        "mise" => {
            if let Some(pos) = args.iter().position(|&t| t == "--") {
                return tokens_are_test_runner(&args[pos + 1..], depth + 1);
            }
            return false;
        }
        "uv" => {
            if args.first().copied() == Some("run") {
                let mut idx = 1;
                while idx < args.len() && args[idx].starts_with('-') {
                    let takes_val = matches!(
                        args[idx],
                        "--with" | "-w" | "--python" | "-p" | "--directory" | "--project"
                    );
                    idx += if takes_val { 2 } else { 1 };
                }
                return tokens_are_test_runner(&args[idx..], depth + 1);
            }
            return false;
        }
        "poetry" | "pipenv" | "bundle" => {
            if matches!(args.first().copied(), Some("run" | "exec")) {
                return tokens_are_test_runner(&args[1..], depth + 1);
            }
            return false;
        }
        _ => {}
    }

    // Dedicated test runner binaries.
    if matches!(
        bin.as_str(),
        "pytest"
            | "py.test"
            | "vitest"
            | "jest"
            | "mocha"
            | "ava"
            | "rspec"
            | "phpunit"
            | "ctest"
            | "cargo-nextest"
            | "nextest"
            | "tox"
            | "nox"
            | "bats"
            | "gotestsum"
            | "tparse"
    ) {
        return true;
    }

    // Subcommand-driven toolchains & package managers.
    match bin.as_str() {
        "playwright" => args.iter().any(|&a| a == "test"),
        "cypress" => args.iter().any(|&a| matches!(a, "run" | "open")),
        "cargo" => first_subcommand(args, &["-C", "--manifest-path", "--config", "--target-dir"])
            .is_some_and(|sub| matches!(sub, "test" | "nextest")),
        "go" | "swift" | "dotnet" | "mix" | "deno" => {
            first_subcommand(args, &["-C", "--package-path", "--configuration"]) == Some("test")
        }
        "zig" => {
            let sub = first_subcommand(args, &[]);
            sub == Some("test") || (sub == Some("build") && args.iter().any(|&a| a == "test"))
        }
        "xcodebuild" => args
            .iter()
            .any(|&a| matches!(a, "test" | "test-without-building" | "build-for-testing")),
        "just" => first_subcommand(args, &["-f", "--justfile", "-d", "--working-directory"])
            .is_some_and(|sub| sub == "test" || sub.starts_with("test-") || sub.ends_with("-test")),
        "make" | "gmake" => args.iter().any(|&a| a == "test" || a == "check"),
        "mvn" | "mvnw" | "gradle" | "gradlew" => args.iter().any(|&a| {
            a == "test" || a == "testClasses" || a == "integrationTest" || a.ends_with(":test")
        }),
        "pnpm" | "npm" | "yarn" | "bun" | "turbo" => js_package_manager_is_test(args),
        "node" | "nodejs" | "tsx" => {
            if args.iter().any(|&a| a == "--test") {
                return true;
            }
            args.iter()
                .find(|a| !a.starts_with('-'))
                .is_some_and(|script| {
                    let name = normalized_process_name(script);
                    matches!(
                        name.as_str(),
                        "vitest" | "jest" | "mocha" | "ava" | "playwright" | "cypress"
                    ) || script.contains("/node_modules/vitest/")
                        || script.contains("/node_modules/jest/")
                        || script.contains("/node_modules/mocha/")
                        || script.contains("/node_modules/@playwright/")
                })
        }
        name if name == "python" || name == "python3" || name.starts_with("python3.") => {
            if let Some(pos) = args.iter().position(|&a| a == "-m") {
                if let Some(&module) = args.get(pos + 1) {
                    return matches!(module, "pytest" | "unittest" | "nose" | "nose2" | "doctest");
                }
            }
            args.iter()
                .find(|a| !a.starts_with('-'))
                .is_some_and(|script| {
                    matches!(
                        normalized_process_name(script).as_str(),
                        "pytest" | "py.test" | "tox" | "nox"
                    )
                })
        }
        _ => false,
    }
}

fn is_env_assignment(token: &str) -> bool {
    let Some((key, _)) = token.split_once('=') else {
        return false;
    };
    !key.is_empty() && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn first_subcommand<'a>(args: &[&'a str], flags_with_value: &[&str]) -> Option<&'a str> {
    let mut i = 0;
    while i < args.len() {
        let tok = args[i];
        if tok == "--" {
            return None;
        }
        if flags_with_value.contains(&tok) {
            i += 2;
            continue;
        }
        if tok.starts_with('-') || tok.starts_with('+') {
            i += 1;
            continue;
        }
        return Some(tok);
    }
    None
}

fn js_package_manager_is_test(args: &[&str]) -> bool {
    let mut i = 0;
    while i < args.len() {
        let tok = args[i];
        if tok == "--" {
            break;
        }
        if matches!(
            tok,
            "--filter"
                | "-F"
                | "-C"
                | "--dir"
                | "--prefix"
                | "--workspace"
                | "-w"
                | "--cwd"
                | "--config"
        ) {
            i += 2;
            continue;
        }
        if tok.starts_with('-') {
            i += 1;
            continue;
        }
        if matches!(tok, "run" | "exec") {
            i += 1;
            continue;
        }
        let lower = tok.to_ascii_lowercase();
        if lower == "test"
            || lower.starts_with("test:")
            || lower.starts_with("test-")
            || lower.ends_with(":test")
            || matches!(
                lower.as_str(),
                "vitest" | "jest" | "mocha" | "ava" | "playwright" | "e2e"
            )
        {
            return true;
        }
        return false;
    }
    false
}

fn single_command_line_is_test_runner(cmdline: &str, depth: u8) -> bool {
    // Only inspect single commands (not chained multi-step shell scripts where an
    // earlier lint/build step might still be running).
    if cmdline.contains("&&")
        || cmdline.contains("||")
        || cmdline.contains(';')
        || cmdline.contains('\n')
    {
        return false;
    }
    let words: Vec<&str> = cmdline.split_whitespace().collect();
    tokens_are_test_runner(&words, depth)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn process_agent_hint(_pid: u32) -> Option<crate::detect::Agent> {
    None
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn parse_agent_env_hint(environ: &[u8]) -> Option<crate::detect::Agent> {
    for record in environ.split(|&byte| byte == 0) {
        let Some(value) = record.strip_prefix(b"HERDR_AGENT=") else {
            continue;
        };
        return crate::detect::parse_agent_label(std::str::from_utf8(value).ok()?);
    }
    None
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
#[derive(Debug)]
pub(crate) struct InputSourceRestore;

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub(crate) fn switch_to_ascii_input_source() -> Option<InputSourceRestore> {
    None
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub(crate) fn pump_input_source_runloop() {}

/// Switches the host keyboard input source while prefix mode is active.
///
/// `App` drives this through a trait so the prefix-mode transitions can be
/// tested with a fake, without touching the real macOS APIs or leaking a
/// platform-specific restore type into `App`.
pub(crate) trait PrefixInputSource {
    /// Switch to an ASCII-capable input source for prefix commands. No-op if
    /// the current source is already ASCII-capable, the platform is
    /// unsupported, or the switch fails. Calling it again before `restore`
    /// keeps the source saved by the first call.
    fn switch_to_ascii(&mut self);

    /// Restore whatever `switch_to_ascii` saved. No-op if nothing was switched.
    fn restore(&mut self);
}

/// Production [`PrefixInputSource`] backed by the per-platform API.
#[derive(Default)]
pub(crate) struct RealPrefixInputSource {
    restore: Option<InputSourceRestore>,
}

impl PrefixInputSource for RealPrefixInputSource {
    fn switch_to_ascii(&mut self) {
        if self.restore.is_none() {
            // Drain pending input-source-change notifications so the read below is fresh (see
            // `pump_input_source_runloop`); a no-op on non-macOS.
            pump_input_source_runloop();
            self.restore = switch_to_ascii_input_source();
        }
    }

    fn restore(&mut self) {
        let _ = self.restore.take();
    }
}

#[cfg(all(test, any(unix, windows)))]
#[test]
fn child_exit_classification_only_checkpoints_interruptions() {
    for code in [0, 1, 130, 255, 0xC0000005] {
        let reason = classify_child_exit(&portable_pty::ExitStatus::with_exit_code(code));
        assert_eq!(reason, ChildExitReason::Exited, "exit code {code:#x}");
        assert!(!reason.requires_session_checkpoint());
    }
    #[cfg(windows)]
    let status = portable_pty::ExitStatus::with_exit_code(0xC000013A);
    #[cfg(not(windows))]
    let status = portable_pty::ExitStatus::with_signal("Terminated: 15");
    assert_eq!(classify_child_exit(&status), ChildExitReason::Interrupted);
    assert!(classify_child_exit(&status).requires_session_checkpoint());
    #[cfg(unix)]
    assert!(ChildExitReason::Handoff.requires_session_checkpoint());
    assert!(!ChildExitReason::WaitFailed.requires_session_checkpoint());
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn live_pane_process_group_rejects_processes_outside_the_pane_session() {
        use std::os::unix::process::CommandExt;

        let mut detached = std::process::Command::new("sleep");
        detached.arg("30");
        // SAFETY: setsid is async-signal-safe and touches only the child.
        unsafe {
            detached.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        let mut detached = detached.spawn().expect("spawn detached");
        let token = process_start_token(detached.id()).expect("start token");
        let mut gone = std::process::Command::new("true").spawn().expect("spawn");
        let gone_pid = gone.id();
        gone.wait().expect("reap");

        assert_eq!(
            live_pane_process_group(std::process::id(), detached.id(), token),
            None,
            "a live process in another terminal session"
        );
        assert_eq!(
            live_pane_process_group(gone_pid, detached.id(), token),
            None,
            "a pane shell that is gone"
        );
        let _ = detached.kill();
        let _ = detached.wait();
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn live_pane_process_group_follows_the_agent_process_not_its_job() {
        use std::os::unix::process::CommandExt;

        let shell_pid = std::process::id();
        let mut wrapper = std::process::Command::new("sleep")
            .arg("30")
            .process_group(0)
            .spawn()
            .expect("spawn wrapper");
        let job = wrapper.id();
        let mut agent = std::process::Command::new("sleep")
            .arg("30")
            .process_group(job as i32)
            .spawn()
            .expect("spawn agent");
        let agent_pid = agent.id();
        let token = process_start_token(agent_pid).expect("agent start token");
        let wrapper_token = process_start_token(job).expect("wrapper start token");

        assert_eq!(
            live_pane_process_group(shell_pid, agent_pid, token),
            Some(job)
        );
        assert_eq!(
            live_pane_process_group(shell_pid, agent_pid, token + 1),
            None,
            "a reused pid has a different start token"
        );
        unsafe {
            libc::kill(agent_pid as libc::pid_t, libc::SIGSTOP);
        }
        assert_eq!(
            live_pane_process_group(shell_pid, agent_pid, token),
            Some(job)
        );

        unsafe {
            libc::kill(agent_pid as libc::pid_t, libc::SIGKILL);
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while live_pane_process_group(shell_pid, agent_pid, token).is_some()
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(
            live_pane_process_group(shell_pid, agent_pid, token),
            None,
            "an unreaped agent must not count as alive while its wrapper lives"
        );
        assert_eq!(
            live_pane_process_group(shell_pid, job, wrapper_token),
            Some(job)
        );
        agent.wait().expect("reap agent");
        assert_eq!(live_pane_process_group(shell_pid, agent_pid, token), None);
        let _ = wrapper.kill();
        let _ = wrapper.wait();
    }

    #[test]
    fn terminal_resize_signal_is_recorded_once_per_delivery() {
        watch_terminal_resize_signal();
        assert!(!take_terminal_resize_signal());

        unsafe {
            libc::raise(libc::SIGWINCH);
        }

        assert!(take_terminal_resize_signal());
        assert!(!take_terminal_resize_signal());
    }

    #[test]
    fn pane_shell_process_names_reject_exec_replacement_programs() {
        for shell in ["bash", "-zsh", "/bin/fish", "pwsh", "powershell.exe"] {
            assert!(is_pane_shell_process_name(shell), "{shell}");
        }
        for program in ["vim", "nvim", "cargo", "test-runner", "opencode"] {
            assert!(!is_pane_shell_process_name(program), "{program}");
        }
    }

    #[test]
    fn detached_custom_command_preserves_unix_login_shell_flag() {
        let cmd = detached_custom_command_process("echo hello");
        assert_eq!(cmd.get_program(), std::ffi::OsStr::new("/bin/sh"));
        assert_eq!(
            cmd.get_args().collect::<Vec<_>>(),
            [
                std::ffi::OsStr::new("-lc"),
                std::ffi::OsStr::new("echo hello")
            ]
        );
    }

    #[test]
    fn pane_custom_command_builder_preserves_unix_shell_flag() {
        let expected: Vec<std::ffi::OsString> =
            vec!["/bin/sh".into(), "-c".into(), "echo hello".into()];
        assert_eq!(
            pane_custom_command_pty_builder("echo hello").get_argv(),
            &expected
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn parse_agent_env_hint_accepts_known_agents() {
        assert_eq!(
            parse_agent_env_hint(b"PATH=/bin\0HERDR_AGENT=claude\0TERM=xterm\0"),
            Some(crate::detect::Agent::Claude)
        );
        assert_eq!(
            parse_agent_env_hint(b"HERDR_AGENT=codex"),
            Some(crate::detect::Agent::Codex)
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn parse_agent_env_hint_ignores_missing_or_unknown_agents() {
        assert_eq!(parse_agent_env_hint(b"PATH=/bin\0TERM=xterm\0"), None);
        assert_eq!(parse_agent_env_hint(b"HERDR_AGENT=not-an-agent\0"), None);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn interactive_shell_command_quotes_for_posix_and_powershell() {
        let argv = vec![
            "pi".into(),
            String::new(),
            "two words".into(),
            "a'b".into(),
            "$HOME".into(),
            "semi;colon".into(),
            "@options".into(),
        ];
        assert_eq!(
            interactive_shell_command(&argv, "bash").as_deref(),
            Some("pi '' 'two words' 'a'\\''b' '$HOME' 'semi;colon' @options")
        );
        assert_eq!(
            interactive_shell_command(&argv, "pwsh").as_deref(),
            Some("pi '' 'two words' 'a''b' '$HOME' 'semi;colon' '@options'")
        );
    }

    #[test]
    fn read_limited_reader_returns_complete_data_under_limit() {
        let input = std::io::Cursor::new(b"image".to_vec());
        assert_eq!(
            read_limited_reader(input, 16).expect("limited read"),
            LimitedRead::Complete(b"image".to_vec())
        );
    }

    #[test]
    fn read_limited_reader_returns_empty_for_empty_input() {
        let input = std::io::Cursor::new(Vec::<u8>::new());
        assert_eq!(
            read_limited_reader(input, 16).expect("limited read"),
            LimitedRead::Empty
        );
    }

    #[test]
    fn read_limited_reader_accepts_data_exactly_at_limit() {
        let input = std::io::Cursor::new(b"four".to_vec());
        assert_eq!(
            read_limited_reader(input, 4).expect("limited read"),
            LimitedRead::Complete(b"four".to_vec())
        );
    }

    #[test]
    fn read_limited_reader_rejects_data_over_limit() {
        let input = std::io::Cursor::new(b"oversized".to_vec());
        assert_eq!(
            read_limited_reader(input, 4).expect("limited read"),
            LimitedRead::Oversized
        );
    }

    #[test]
    fn read_limited_reader_retries_interrupted_reads() {
        struct InterruptedOnce {
            interrupted: bool,
            inner: std::io::Cursor<Vec<u8>>,
        }

        impl std::io::Read for InterruptedOnce {
            fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                if !self.interrupted {
                    self.interrupted = true;
                    return Err(std::io::ErrorKind::Interrupted.into());
                }
                self.inner.read(buffer)
            }
        }

        let input = InterruptedOnce {
            interrupted: false,
            inner: std::io::Cursor::new(b"image".to_vec()),
        };
        assert_eq!(
            read_limited_reader(input, 16).expect("limited read"),
            LimitedRead::Complete(b"image".to_vec())
        );
    }

    #[test]
    fn collect_session_and_descendant_pids_catches_setsid_children_and_skips_server() {
        // Shell 100 -> agent 101 (same session) -> setsid tool shell 200 -> vitest 201
        // Unrelated daemon 300 (ppid 1) and server 50 must never be included.
        let session_pids = [100, 101];
        let ppid_pairs = [
            (50, 1),
            (100, 50),
            (101, 100),
            (200, 101),
            (201, 200),
            (300, 1),
            (301, 300),
        ];
        assert_eq!(
            collect_session_and_descendant_pids(100, &session_pids, &ppid_pairs, 50),
            vec![100, 101, 200, 201]
        );
        // Even if the shell leader 100 already exited, still collect its live orphans.
        let after_shell_exit = [(101, 100), (200, 101), (300, 1)];
        assert_eq!(
            collect_session_and_descendant_pids(100, &[], &after_shell_exit, 50),
            vec![101, 200]
        );
    }

    #[test]
    fn protected_nucleon_daemons_and_subtrees_are_excluded_from_pane_teardown() {
        let to_vec = |items: &[&str]| items.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert!(argv_is_protected_nucleon_daemon(&to_vec(&[
            "/usr/local/bin/herdr",
            "server"
        ])));
        assert!(argv_is_protected_nucleon_daemon(&to_vec(&[
            "python3",
            "/Users/dev/.local/bin/nucleon-titles",
            "--watch-bosses"
        ])));
        assert!(!argv_is_protected_nucleon_daemon(&to_vec(&[
            "cargo", "test"
        ])));

        // Pane shell 100 -> mcp 110 -> detached watcher 120 -> child 121
        // Pane shell 100 -> nested server 130 -> pane 131
        // Pane shell 100 -> test runner 140
        let pids = collect_session_and_descendant_pids_excluding(
            100,
            &[100, 110, 140],
            &[(100, 50), (110, 100), (120, 110), (121, 120), (130, 100), (131, 130), (140, 100)],
            50,
            |pid| pid == 120 || pid == 130,
        );
        assert_eq!(pids, vec![100, 110, 140]);
    }

    #[test]
    fn argv_is_test_runner_matches_real_runners_and_rejects_noise() {
        let to_vec = |items: &[&str]| items.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        for positive in [
            &["cargo", "test", "--lib"][..],
            &["cargo", "+nightly", "nextest", "run"][..],
            &["pytest", "tests/test_api.py"][..],
            &["python3", "-m", "pytest", "-q"][..],
            &["python3.14", "-m", "unittest"][..],
            &["pnpm", "--filter", "@acme/api", "test"][..],
            &["npm", "run", "test:unit"][..],
            &["node", "--test", "scripts/unit.test.mjs"][..],
            &[
                "/opt/homebrew/bin/node",
                "/repo/node_modules/.bin/vitest",
                "run",
            ][..],
            &[
                "compute",
                "run",
                "--",
                "pnpm",
                "--filter",
                "@acme/web",
                "test",
            ][..],
            &[
                "compute",
                "run",
                "--",
                "node",
                "--test",
                "scripts/foo.test.mjs",
            ][..],
            &["go", "test", "./..."][..],
            &["xcodebuild", "-scheme", "App", "test"][..],
            &["just", "test"][..],
            &["env", "RUST_LOG=debug", "cargo", "test"][..],
            &["uv", "run", "pytest"][..],
        ] {
            assert!(
                argv_is_test_runner(&to_vec(positive)),
                "expected test runner: {positive:?}"
            );
        }

        for negative in [
            &["-zsh"][..],
            &["claude", "--resume", "abc"][..],
            &["agy"][..],
            &["git", "commit", "-m", "add cargo test"][..],
            &["rg", "cargo test", "src/"][..],
            &["pnpm", "--filter", "@acme/api", "lint"][..],
            &["pnpm", "--filter", "@acme/api", "typecheck"][..],
            &["node", "scripts/check-sizes.mjs"][..],
            &["compute", "run", "--", "pnpm", "docs:check"][..],
            &["vim", "foo.test.ts"][..],
        ] {
            assert!(
                !argv_is_test_runner(&to_vec(negative)),
                "expected non-test command: {negative:?}"
            );
        }
    }
}

#[cfg(not(unix))]
pub(crate) fn shared_ssh_control_path(
    _namespace: &std::path::Path,
    _target: &str,
) -> std::io::Result<std::path::PathBuf> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "interactive SSH recovery requires Unix OpenSSH multiplexing",
    ))
}
