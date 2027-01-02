//! Instant floating Quick-Ask modal (`Option+Q` / `Alt+Q` / `prefix+/` / sidebar `✦ ask`).
//!
//! Defaults to **Codex Fast** (safe across all workspaces, zero session clutter
//! via `codex exec --ephemeral --ignore-user-config -s read-only`) and lets you press `Tab`
//! to switch to direct **DeepSeek Flash** / **DeepSeek Reasoner** via `DEEPSEEK_API_KEY`.
//! Abliterated / NEAR Lab models are intentionally excluded from Quick-Ask and must always
//! be started explicitly.
use super::render::{display_width, put_text};
use super::*;
use ratatui::style::Color;
use serde::Deserialize;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc, Mutex,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum QuickAskTransport {
    CodexExec {
        model: Option<String>,
        effort: String,
    },
    OpenAiStream {
        endpoint: String,
        model: String,
        env_key: String,
        opencode_provider: Option<String>,
        check_privacy_policy: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct QuickAskProfile {
    pub(super) id: String,
    pub(super) label: String,
    pub(super) safety_badge: String,
    pub(super) color: (u8, u8, u8),
    pub(super) transport: QuickAskTransport,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct QuickAskMessage {
    pub(super) role: &'static str,
    pub(super) content: String,
    pub(super) reasoning: String,
}

pub(super) enum QuickAskStreamEvent {
    Delta(String),
    Reasoning(String),
    Notice(String),
    Done,
    Error(String),
}

pub(super) struct ClientQuickAskOverlay {
    pub(super) profiles: Vec<QuickAskProfile>,
    pub(super) profile_index: usize,
    pub(super) input: TextEditor,
    pub(super) messages: Vec<QuickAskMessage>,
    pub(super) scroll: usize,
    pub(super) follow_bottom: bool,
    pub(super) streaming: bool,
    pub(super) include_pane_context: bool,
    pub(super) tainted_restricted: bool,
    pub(super) pane_context: Option<String>,
    pub(super) pane_cwd: Option<String>,
    pub(super) pane_label: Option<String>,
    pub(super) status: Option<String>,
    pub(super) error: Option<String>,
    pub(super) receiver: Option<mpsc::Receiver<QuickAskStreamEvent>>,
    pub(super) cancel: Option<Arc<AtomicBool>>,
    pub(super) child_pid: Option<Arc<Mutex<Option<u32>>>>,
}

impl std::fmt::Debug for ClientQuickAskOverlay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientQuickAskOverlay")
            .field("profile_index", &self.profile_index)
            .field("messages", &self.messages.len())
            .field("streaming", &self.streaming)
            .field("include_pane_context", &self.include_pane_context)
            .finish()
    }
}

impl Drop for ClientQuickAskOverlay {
    fn drop(&mut self) {
        self.cancel_stream();
    }
}

#[cfg(unix)]
fn terminate_child_pid(pid: u32) {
    let _ = Command::new("/bin/kill")
        .args(["-TERM", &pid.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(not(unix))]
fn terminate_child_pid(_pid: u32) {}

#[derive(Deserialize)]
struct QuickAskConfigFile {
    #[serde(default)]
    default_profile: Option<String>,
    #[serde(default)]
    profiles: Vec<QuickAskProfileConfig>,
}

#[derive(Deserialize)]
struct QuickAskProfileConfig {
    id: String,
    label: String,
    #[serde(default)]
    safety_badge: Option<String>,
    #[serde(default)]
    color: Option<String>,
    #[serde(default)]
    endpoint: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    env_key: Option<String>,
    #[serde(default)]
    opencode_provider: Option<String>,
    #[serde(default)]
    codex_cli: bool,
    #[serde(default)]
    effort: Option<String>,
    #[serde(default, alias = "block_restricted")]
    check_privacy_policy: Option<bool>,
}

pub(super) fn default_profiles() -> Vec<QuickAskProfile> {
    vec![
        QuickAskProfile {
            id: "codex-fast".into(),
            label: "Codex Fast".into(),
            safety_badge: "safe · all repos".into(),
            color: (242, 242, 240),
            transport: QuickAskTransport::CodexExec {
                model: None,
                effort: "low".into(),
            },
        },
        QuickAskProfile {
            id: "deepseek-flash".into(),
            label: "DeepSeek Flash".into(),
            safety_badge: "deepseek key · policy-checked".into(),
            color: (77, 107, 254),
            transport: QuickAskTransport::OpenAiStream {
                endpoint: "https://api.deepseek.com/chat/completions".into(),
                model: "deepseek-flash".into(),
                env_key: "DEEPSEEK_API_KEY".into(),
                opencode_provider: Some("deepseek".into()),
                check_privacy_policy: true,
            },
        },
        QuickAskProfile {
            id: "deepseek-v4-pro".into(),
            label: "DeepSeek V4 Pro".into(),
            safety_badge: "deepseek key · policy-checked".into(),
            color: (106, 134, 255),
            transport: QuickAskTransport::OpenAiStream {
                endpoint: "https://api.deepseek.com/chat/completions".into(),
                model: "deepseek-v4-pro".into(),
                env_key: "DEEPSEEK_API_KEY".into(),
                opencode_provider: Some("deepseek".into()),
                check_privacy_policy: true,
            },
        },
    ]
}

fn load_profiles() -> (Vec<QuickAskProfile>, usize) {
    let mut profiles = default_profiles();
    if cfg!(test) {
        return (profiles, 0);
    }
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return (profiles, 0);
    };
    let raw = std::fs::read_to_string(home.join(".config/nucleon/quick-ask.toml"))
        .or_else(|_| std::fs::read_to_string(home.join(".config/nucleonic/quick-ask.toml")));
    let Ok(raw) = raw else {
        return (profiles, 0);
    };
    let Ok(cfg) = toml::from_str::<QuickAskConfigFile>(&raw) else {
        return (profiles, 0);
    };
    if !cfg.profiles.is_empty() {
        let mut loaded = Vec::new();
        for p in cfg.profiles {
            let color = p
                .color
                .as_deref()
                .and_then(super::usage::parse_hex_rgb)
                .unwrap_or((77, 107, 254));
            let model_name = p.model.unwrap_or_default();
            let check_privacy_policy = p.check_privacy_policy.unwrap_or(
                model_name.to_ascii_lowercase().contains("deepseek")
                    || p.endpoint
                        .as_deref()
                        .is_some_and(|e| e.to_ascii_lowercase().contains("deepseek")),
            );
            let transport = if p.codex_cli {
                QuickAskTransport::CodexExec {
                    model: (!model_name.is_empty()).then_some(model_name),
                    effort: p.effort.unwrap_or_else(|| "low".into()),
                }
            } else {
                QuickAskTransport::OpenAiStream {
                    endpoint: p
                        .endpoint
                        .unwrap_or_else(|| "https://api.deepseek.com/chat/completions".into()),
                    model: if model_name.is_empty() {
                        "deepseek-flash".into()
                    } else {
                        model_name
                    },
                    env_key: p.env_key.unwrap_or_else(|| "DEEPSEEK_API_KEY".into()),
                    opencode_provider: p.opencode_provider,
                    check_privacy_policy,
                }
            };
            let safety_badge = p.safety_badge.unwrap_or_else(|| {
                if check_privacy_policy {
                    "policy-checked".into()
                } else {
                    "safe · all repos".into()
                }
            });
            loaded.push(QuickAskProfile {
                id: p.id,
                label: p.label,
                safety_badge,
                color,
                transport,
            });
        }
        if !loaded.is_empty() {
            profiles = loaded;
        }
    }
    let idx = cfg
        .default_profile
        .as_deref()
        .and_then(|id| profiles.iter().position(|p| p.id.eq_ignore_ascii_case(id)))
        .unwrap_or(0);
    (profiles, idx)
}

#[derive(Deserialize)]
struct PrivacyPolicyFile {
    #[serde(default)]
    restricted_paths: Vec<String>,
    #[serde(default)]
    restricted_substrings: Vec<String>,
}

fn load_restricted_path_patterns() -> Vec<String> {
    let mut patterns = Vec::new();
    for env_key in ["NUCLEON_RESTRICTED_PATHS", "NUCLEONIC_RESTRICTED_PATHS"] {
        if let Ok(raw) = std::env::var(env_key) {
            for item in raw.split(',') {
                let s = item.trim();
                if !s.is_empty() {
                    patterns.push(s.to_owned());
                }
            }
        }
    }
    if cfg!(test) {
        return patterns;
    }
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return patterns;
    };
    let policy_raw = std::fs::read_to_string(home.join(".config/nucleon/policy.json"))
        .or_else(|_| std::fs::read_to_string(home.join(".config/nucleonic/policy.json")));
    if let Ok(raw) = policy_raw {
        if let Ok(cfg) = serde_json::from_str::<PrivacyPolicyFile>(&raw) {
            patterns.extend(cfg.restricted_paths);
            patterns.extend(cfg.restricted_substrings);
        }
    }
    if let Ok(raw) = std::fs::read_to_string(home.join(".claude/models/roster.json")) {
        if let Ok(json) = serde_json::from_str::<serde_json::Value>(&raw) {
            if let Some(rules) = json.get("path_rules").and_then(|v| v.as_array()) {
                for rule in rules {
                    let denies_ext =
                        rule.get("deny")
                            .and_then(|v| v.as_array())
                            .is_some_and(|arr| {
                                arr.iter().any(|item| {
                                    item.as_str().is_some_and(|s| {
                                        let l = s.to_ascii_lowercase();
                                        l.contains("deepseek") || l.contains("near")
                                    })
                                })
                            });
                    if !denies_ext {
                        continue;
                    }
                    for key in ["match", "path", "prefix", "contains", "glob"] {
                        if let Some(val) = rule.get(key).and_then(|v| v.as_str()) {
                            let cleaned = val.trim().trim_matches('*').trim_matches('/');
                            if !cleaned.is_empty() {
                                patterns.push(cleaned.to_owned());
                            }
                        }
                    }
                }
            }
        }
    }
    patterns
}

pub(super) fn path_matches_patterns(path: &str, patterns: &[String]) -> bool {
    let lower = path.to_ascii_lowercase();
    let segments: Vec<&str> = lower.split(['/', '\\']).collect();
    for pat in patterns {
        let p = pat.trim().to_ascii_lowercase();
        if p.is_empty() {
            continue;
        }
        if p.contains('/') || p.contains('\\') {
            let trimmed = p.trim_end_matches(['/', '\\']);
            if lower == trimmed || lower.starts_with(&format!("{trimmed}/")) {
                return true;
            }
        } else if segments.iter().any(|seg| {
            *seg == p || seg.starts_with(&format!("{p}-")) || seg.starts_with(&format!("{p}_"))
        }) {
            return true;
        }
    }
    false
}

/// Fail closed when restricted-path rules are configured and the workspace cwd is unknown.
pub(super) fn is_restricted_or_unknown_cwd(cwd: Option<&str>) -> bool {
    let patterns = load_restricted_path_patterns();
    if patterns.is_empty() {
        return false;
    }
    match cwd.map(str::trim).filter(|s| !s.is_empty()) {
        Some(path) => path_matches_patterns(path, &patterns),
        None => true,
    }
}

impl ClientQuickAskOverlay {
    pub(super) fn new(pane_cwd: Option<String>, pane_label: Option<String>) -> Self {
        let (profiles, profile_index) = load_profiles();
        Self {
            profiles,
            profile_index,
            input: TextEditor::default(),
            messages: Vec::new(),
            scroll: 0,
            follow_bottom: true,
            streaming: false,
            include_pane_context: false,
            tainted_restricted: false,
            pane_context: None,
            pane_cwd,
            pane_label,
            status: None,
            error: None,
            receiver: None,
            cancel: None,
            child_pid: None,
        }
    }

    pub(super) fn active_profile(&self) -> &QuickAskProfile {
        &self.profiles[self.profile_index % self.profiles.len()]
    }

    pub(super) fn cycle_profile(&mut self, delta: isize) {
        if self.profiles.is_empty() {
            return;
        }
        let len = self.profiles.len() as isize;
        self.profile_index = (self.profile_index as isize + delta).rem_euclid(len) as usize;
        self.error = None;
    }

    pub(super) fn cancel_stream(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        if let Some(pid_slot) = self.child_pid.take() {
            if let Ok(mut guard) = pid_slot.lock() {
                if let Some(pid) = guard.take() {
                    terminate_child_pid(pid);
                }
            }
        }
        self.receiver = None;
        self.streaming = false;
    }

    pub(super) fn last_assistant_answer(&self) -> Option<&str> {
        self.messages
            .iter()
            .rev()
            .find(|m| m.role == "assistant" && !m.content.trim().is_empty())
            .map(|m| m.content.as_str())
    }

    pub(super) fn drain_events(&mut self) -> bool {
        let mut changed = false;
        let mut finished = false;
        if let Some(rx) = &self.receiver {
            while let Ok(ev) = rx.try_recv() {
                changed = true;
                match ev {
                    QuickAskStreamEvent::Delta(chunk) => {
                        if let Some(last) = self.messages.last_mut() {
                            if last.role == "assistant" {
                                last.content.push_str(&chunk);
                            }
                        }
                        self.status = None;
                    }
                    QuickAskStreamEvent::Reasoning(chunk) => {
                        if let Some(last) = self.messages.last_mut() {
                            if last.role == "assistant" {
                                last.reasoning.push_str(&chunk);
                            }
                        }
                        self.status = Some("thinking…".into());
                    }
                    QuickAskStreamEvent::Notice(note) => {
                        self.status = Some(note);
                    }
                    QuickAskStreamEvent::Done => {
                        finished = true;
                        self.status = None;
                    }
                    QuickAskStreamEvent::Error(err) => {
                        finished = true;
                        self.status = None;
                        self.error = Some(err);
                    }
                }
            }
        }
        if finished {
            self.streaming = false;
            self.receiver = None;
            self.cancel = None;
            self.child_pid = None;
        }
        changed
    }
}

/// Parse a single OpenAI SSE line (`data: {...}`).
pub(super) fn parse_sse_line(line: &str) -> Option<QuickAskStreamEvent> {
    let trimmed = line.trim();
    let payload = trimmed.strip_prefix("data:")?.trim();
    if payload.is_empty() {
        return None;
    }
    if payload == "[DONE]" {
        return Some(QuickAskStreamEvent::Done);
    }
    let json: serde_json::Value = serde_json::from_str(payload).ok()?;
    if let Some(err_msg) = json
        .get("error")
        .and_then(|e| e.get("message").or(Some(e)))
        .and_then(|v| v.as_str())
    {
        return Some(QuickAskStreamEvent::Error(err_msg.to_owned()));
    }
    let delta = json
        .get("choices")
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("delta"))?;
    if let Some(content) = delta.get("content").and_then(|v| v.as_str()) {
        if !content.is_empty() {
            return Some(QuickAskStreamEvent::Delta(content.to_owned()));
        }
    }
    if let Some(reasoning) = delta.get("reasoning_content").and_then(|v| v.as_str()) {
        if !reasoning.is_empty() {
            return Some(QuickAskStreamEvent::Reasoning(reasoning.to_owned()));
        }
    }
    None
}

/// Parse one JSONL event line from `codex exec --json`.
pub(super) fn parse_codex_jsonl_line(line: &str) -> Option<QuickAskStreamEvent> {
    let trimmed = line.trim();
    if !trimmed.starts_with('{') {
        return None;
    }
    let json: serde_json::Value = serde_json::from_str(trimmed).ok()?;
    let ev_type = json.get("type").and_then(|v| v.as_str())?;
    match ev_type {
        "item.completed" => {
            let item = json.get("item")?;
            let item_type = item.get("type").and_then(|v| v.as_str())?;
            if item_type == "agent_message" {
                let text = item.get("text").and_then(|v| v.as_str())?;
                if !text.is_empty() {
                    return Some(QuickAskStreamEvent::Delta(text.to_owned()));
                }
            } else if item_type == "error"
                && item.get("severity").and_then(|v| v.as_str()) != Some("warning")
            {
                if let Some(msg) = item.get("message").and_then(|v| v.as_str()) {
                    return Some(QuickAskStreamEvent::Error(msg.to_owned()));
                }
            }
            None
        }
        "turn.completed" => Some(QuickAskStreamEvent::Done),
        "turn.failed" | "error" => {
            let msg = json
                .get("error")
                .and_then(|e| e.get("message").or(Some(e)))
                .or_else(|| json.get("message"))
                .and_then(|v| v.as_str())
                .unwrap_or("Codex request failed");
            Some(QuickAskStreamEvent::Error(msg.to_owned()))
        }
        _ => None,
    }
}

fn resolve_api_key(env_key: &str, opencode_provider: Option<&str>) -> Option<String> {
    if !env_key.is_empty() {
        if let Ok(val) = std::env::var(env_key) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    if let Some(provider) = opencode_provider {
        if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
            let auth_path = home.join(".local/share/opencode/auth.json");
            if let Ok(raw) = std::fs::read_to_string(auth_path) {
                if let Ok(json) = serde_json::from_str::<serde_json::Value>(&raw) {
                    if let Some(key) = json
                        .get(provider)
                        .and_then(|entry| entry.get("key").or_else(|| entry.get("apiKey")))
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        return Some(key.to_owned());
                    }
                }
            }
        }
    }
    None
}

fn build_chat_messages(
    history: &[QuickAskMessage],
    pane_cwd: Option<&str>,
    pane_context: Option<&str>,
) -> Vec<serde_json::Value> {
    let mut system = String::from(
        "You are Quick Ask inside Nucleon, a terminal workspace for coding agents. \
         Give crisp, direct, accurate answers optimized for terminal reading. \
         Skip filler and lead with the concrete command, snippet, or explanation.",
    );
    if let Some(cwd) = pane_cwd {
        system.push_str(&format!("\nCurrent working directory: {cwd}"));
    }
    if let Some(ctx) = pane_context {
        let trimmed = ctx.trim();
        if !trimmed.is_empty() {
            system.push_str("\n\nActive terminal pane excerpt:\n```\n");
            system.push_str(trimmed);
            system.push_str("\n```");
        }
    }
    let mut out = vec![serde_json::json!({ "role": "system", "content": system })];
    for msg in history {
        if !msg.content.trim().is_empty() {
            out.push(serde_json::json!({ "role": msg.role, "content": msg.content }));
        }
    }
    out
}

fn format_codex_prompt(
    history: &[QuickAskMessage],
    pane_cwd: Option<&str>,
    pane_context: Option<&str>,
) -> String {
    let mut out = String::from(
        "Answer concisely and directly for a terminal user (no shell commands or file edits needed; \
         just answer the question clearly with exact commands or snippets).\n",
    );
    if let Some(cwd) = pane_cwd {
        out.push_str(&format!("Current directory: {cwd}\n"));
    }
    if let Some(ctx) = pane_context {
        let trimmed = ctx.trim();
        if !trimmed.is_empty() {
            out.push_str("\nActive terminal pane context:\n```\n");
            out.push_str(trimmed);
            out.push_str("\n```\n");
        }
    }
    out.push('\n');
    for msg in history {
        if !msg.content.trim().is_empty() {
            let speaker = if msg.role == "user" {
                "User"
            } else {
                "Assistant"
            };
            out.push_str(&format!("{speaker}: {}\n\n", msg.content.trim()));
        }
    }
    out
}

fn run_codex_exec_worker(
    model: Option<String>,
    effort: String,
    prompt: String,
    tx: mpsc::Sender<QuickAskStreamEvent>,
    cancel: Arc<AtomicBool>,
    child_pid: Arc<Mutex<Option<u32>>>,
) {
    let _ = tx.send(QuickAskStreamEvent::Notice(
        "thinking via Codex Fast…".into(),
    ));
    let mut cmd = Command::new("codex");
    cmd.args([
        "exec",
        "--ignore-user-config",
        "--ephemeral",
        "--skip-git-repo-check",
        "--no-read-memories",
        "--no-subagents",
        "--effort",
        &effort,
        "--verbosity",
        "low",
        "--reasoning-summary",
        "none",
        "-s",
        "read-only",
        "-C",
        "/tmp",
        "--json",
    ]);
    if let Some(m) = model.as_deref().filter(|s| !s.is_empty()) {
        cmd.args(["-m", m]);
    }
    // Redirect stderr to null so the child can never block on a full stderr pipe buffer.
    cmd.arg("-")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            let _ = tx.send(QuickAskStreamEvent::Error(format!(
                "could not launch codex: {err} (press Tab to switch to DeepSeek Flash)"
            )));
            return;
        }
    };
    if let Ok(mut slot) = child_pid.lock() {
        *slot = Some(child.id());
    }
    if cancel.load(Ordering::Relaxed) {
        let _ = child.kill();
        let _ = child.wait();
        if let Ok(mut slot) = child_pid.lock() {
            *slot = None;
        }
        return;
    }
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(prompt.as_bytes());
    }
    let mut saw_done = false;
    if let Some(stdout) = child.stdout.take() {
        let reader = BufReader::new(stdout);
        for line in reader.lines() {
            if cancel.load(Ordering::Relaxed) {
                let _ = child.kill();
                break;
            }
            let Ok(line) = line else {
                break;
            };
            if let Some(ev) = parse_codex_jsonl_line(&line) {
                if matches!(ev, QuickAskStreamEvent::Done) {
                    saw_done = true;
                }
                if tx.send(ev).is_err() {
                    let _ = child.kill();
                    break;
                }
            }
        }
    }
    let status = child.wait().ok();
    if let Ok(mut slot) = child_pid.lock() {
        *slot = None;
    }
    if cancel.load(Ordering::Relaxed) {
        return;
    }
    if !saw_done {
        if status.is_some_and(|s| !s.success()) {
            let _ = tx.send(QuickAskStreamEvent::Error(
                "Codex Fast exited with an error (check `codex` login or press Tab for DeepSeek)"
                    .into(),
            ));
        } else {
            let _ = tx.send(QuickAskStreamEvent::Done);
        }
    }
}

fn run_openai_stream_worker(
    endpoint: String,
    model: String,
    api_key: String,
    messages: Vec<serde_json::Value>,
    tx: mpsc::Sender<QuickAskStreamEvent>,
    cancel: Arc<AtomicBool>,
    child_pid: Arc<Mutex<Option<u32>>>,
) {
    let body = serde_json::json!({
        "model": model,
        "messages": messages,
        "stream": true,
        "max_tokens": 2048,
    });
    let Ok(body_bytes) = serde_json::to_vec(&body) else {
        let _ = tx.send(QuickAskStreamEvent::Error(
            "failed to encode request payload".into(),
        ));
        return;
    };

    let tmp_path = std::env::temp_dir().join(format!(
        "nucleon-quick-ask-{}-{}.json",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ));
    if let Err(err) = write_private_temp_file(&tmp_path, &body_bytes) {
        let _ = tx.send(QuickAskStreamEvent::Error(format!(
            "failed to prepare request: {err}"
        )));
        return;
    }

    let mut cmd = Command::new("curl");
    cmd.args([
        "-sSN",
        "--fail-with-body",
        "--connect-timeout",
        "10",
        "--max-time",
        "90",
        "-X",
        "POST",
        "-H",
        "Content-Type: application/json",
        "-H",
        "Accept: text/event-stream",
        "-K",
        "-",
        "--data-binary",
    ])
    .arg(format!("@{}", tmp_path.display()))
    .arg(&endpoint)
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::null());

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            let _ = std::fs::remove_file(&tmp_path);
            let _ = tx.send(QuickAskStreamEvent::Error(format!(
                "could not launch curl: {err}"
            )));
            return;
        }
    };
    if let Ok(mut slot) = child_pid.lock() {
        *slot = Some(child.id());
    }
    if cancel.load(Ordering::Relaxed) {
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_file(&tmp_path);
        if let Ok(mut slot) = child_pid.lock() {
            *slot = None;
        }
        return;
    }

    if let Some(mut stdin) = child.stdin.take() {
        let sanitized_key = api_key.replace(['\r', '\n', '"'], "");
        let _ = writeln!(stdin, "header = \"Authorization: Bearer {sanitized_key}\"");
    }

    let mut saw_done = false;
    let mut raw_error = String::new();
    if let Some(stdout) = child.stdout.take() {
        let reader = BufReader::new(stdout);
        for line in reader.lines() {
            if cancel.load(Ordering::Relaxed) {
                let _ = child.kill();
                break;
            }
            let Ok(line) = line else {
                break;
            };
            if let Some(ev) = parse_sse_line(&line) {
                if matches!(ev, QuickAskStreamEvent::Done) {
                    saw_done = true;
                    let _ = tx.send(ev);
                    break;
                }
                if tx.send(ev).is_err() {
                    let _ = child.kill();
                    break;
                }
            } else if !line.trim().is_empty() && !line.starts_with(':') && raw_error.len() < 400 {
                if !raw_error.is_empty() {
                    raw_error.push(' ');
                }
                raw_error.push_str(line.trim());
            }
        }
    }

    let status = child.wait().ok();
    let _ = std::fs::remove_file(&tmp_path);
    if let Ok(mut slot) = child_pid.lock() {
        *slot = None;
    }

    if cancel.load(Ordering::Relaxed) {
        return;
    }
    if !saw_done {
        if status.is_some_and(|s| !s.success()) {
            let msg = if !raw_error.is_empty() {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw_error) {
                    v.get("error")
                        .and_then(|e| e.get("message").or(Some(e)))
                        .and_then(|m| m.as_str())
                        .unwrap_or(&raw_error)
                        .to_owned()
                } else {
                    raw_error
                }
            } else {
                "request failed (check DEEPSEEK_API_KEY or press Tab for Codex Fast)".into()
            };
            let _ = tx.send(QuickAskStreamEvent::Error(msg));
        } else {
            let _ = tx.send(QuickAskStreamEvent::Done);
        }
    }
}

#[cfg(unix)]
fn write_private_temp_file(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(bytes)
}

#[cfg(not(unix))]
fn write_private_temp_file(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    std::fs::write(path, bytes)
}

impl ClientShellState {
    pub(crate) fn tick_quick_ask(&mut self) -> bool {
        let Some(ClientShellOverlay::QuickAsk(qa)) = self.overlay.as_mut() else {
            return false;
        };
        qa.drain_events()
    }

    pub(super) fn quick_ask_is_streaming(&self) -> bool {
        matches!(
            self.overlay,
            Some(ClientShellOverlay::QuickAsk(ClientQuickAskOverlay {
                streaming: true,
                ..
            }))
        )
    }

    pub(super) fn open_quick_ask_overlay(&mut self) {
        let (cwd, label) = if self.focused_pane_hidden_by_desk() {
            (None, None)
        } else {
            self.snapshot
                .as_deref()
                .and_then(|snapshot| {
                    let pane_id = snapshot.focused_pane_id.as_deref()?;
                    let pane = snapshot.panes.iter().find(|p| p.pane_id == pane_id)?;
                    let ws_label = snapshot
                        .workspaces
                        .iter()
                        .find(|w| w.workspace_id == pane.workspace_id)
                        .map(|w| w.label.clone());
                    let effective_cwd = pane
                        .foreground_cwd
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .or_else(|| pane.cwd.as_deref().map(str::trim).filter(|s| !s.is_empty()))
                        .map(str::to_owned);
                    Some((
                        effective_cwd,
                        pane.label
                            .clone()
                            .or(ws_label)
                            .or_else(|| Some(pane.pane_id.clone())),
                    ))
                })
                .unwrap_or((None, None))
        };
        self.overlay = Some(ClientShellOverlay::QuickAsk(ClientQuickAskOverlay::new(
            cwd, label,
        )));
    }

    pub(super) fn toggle_quick_ask_pane_context(&mut self, outcome: &mut ClientShellInput) {
        if self.focused_pane_hidden_by_desk() {
            if let Some(ClientShellOverlay::QuickAsk(qa)) = self.overlay.as_mut() {
                qa.include_pane_context = false;
                qa.error = None;
                qa.status = Some("no active pane in this desk".into());
            }
            outcome.repaint = true;
            return;
        }
        let (want_fetch, pane_id) = {
            let Some(ClientShellOverlay::QuickAsk(qa)) = self.overlay.as_mut() else {
                return;
            };
            qa.include_pane_context = !qa.include_pane_context;
            qa.error = None;
            let need = qa.include_pane_context && qa.pane_context.is_none();
            if need {
                qa.status = Some("loading pane context…".into());
            }
            (need, self.focused_pane_id())
        };
        if want_fetch {
            if let Some(pane_id) = pane_id {
                self.push_endpoint_method_with_kind(
                    crate::api::schema::Method::PaneRead(crate::api::schema::PaneReadParams {
                        pane_id,
                        source: crate::api::schema::ReadSource::Visible,
                        lines: Some(50),
                        format: crate::api::schema::ReadFormat::Text,
                        strip_ansi: true,
                        intent: Default::default(),
                    }),
                    PendingEndpointKind::QuickAskPaneContext,
                    outcome,
                );
            }
        }
        outcome.repaint = true;
    }

    pub(super) fn complete_quick_ask_pane_context(
        &mut self,
        result: Result<crate::api::schema::ResponseResult, ClientShellEndpointError>,
    ) -> bool {
        let Some(ClientShellOverlay::QuickAsk(qa)) = self.overlay.as_mut() else {
            return false;
        };
        match result {
            Ok(crate::api::schema::ResponseResult::PaneRead { read }) => {
                qa.pane_context = Some(read.text);
                qa.status = Some("pane context attached".into());
                true
            }
            _ => {
                qa.status = Some("could not read pane context".into());
                true
            }
        }
    }

    pub(super) fn submit_quick_ask(&mut self, outcome: &mut ClientShellInput) {
        let Some(ClientShellOverlay::QuickAsk(qa)) = self.overlay.as_mut() else {
            return;
        };
        let question = qa.input.trim().to_owned();
        if question.is_empty() || qa.streaming {
            return;
        }
        let profile = qa.active_profile().clone();
        let checks_policy = match &profile.transport {
            QuickAskTransport::CodexExec { .. } => false,
            QuickAskTransport::OpenAiStream {
                check_privacy_policy,
                ..
            } => *check_privacy_policy,
        };
        let context_is_restricted =
            qa.include_pane_context && is_restricted_or_unknown_cwd(qa.pane_cwd.as_deref());
        if checks_policy && (qa.tainted_restricted || context_is_restricted) {
            qa.error = Some(if qa.tainted_restricted {
                "History includes restricted-workspace context: press Tab for Codex Fast or Ctrl+L to clear"
                    .into()
            } else {
                "Restricted/unknown workspace policy: press Tab for Codex Fast or turn off +pane (Ctrl+P)"
                    .into()
            });
            outcome.repaint = true;
            return;
        }
        if context_is_restricted {
            qa.tainted_restricted = true;
        }

        qa.input.clear();
        qa.error = None;
        qa.follow_bottom = true;
        qa.messages.push(QuickAskMessage {
            role: "user",
            content: question,
            reasoning: String::new(),
        });
        let history_for_api = qa.messages.clone();
        qa.messages.push(QuickAskMessage {
            role: "assistant",
            content: String::new(),
            reasoning: String::new(),
        });
        qa.streaming = true;
        qa.status = Some("connecting…".into());

        if cfg!(test) {
            outcome.repaint = true;
            return;
        }

        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let child_pid = Arc::new(Mutex::new(None));
        qa.receiver = Some(rx);
        qa.cancel = Some(Arc::clone(&cancel));
        qa.child_pid = Some(Arc::clone(&child_pid));

        let pane_cwd = qa
            .include_pane_context
            .then(|| qa.pane_cwd.clone())
            .flatten();
        let pane_ctx = qa
            .include_pane_context
            .then(|| qa.pane_context.clone())
            .flatten();

        let _ = std::thread::Builder::new()
            .name("nucleon-quick-ask".into())
            .spawn(move || match profile.transport {
                QuickAskTransport::CodexExec { model, effort } => {
                    let prompt = format_codex_prompt(
                        &history_for_api,
                        pane_cwd.as_deref(),
                        pane_ctx.as_deref(),
                    );
                    run_codex_exec_worker(model, effort, prompt, tx, cancel, child_pid);
                }
                QuickAskTransport::OpenAiStream {
                    endpoint,
                    model,
                    env_key,
                    opencode_provider,
                    ..
                } => {
                    if let Some(api_key) = resolve_api_key(&env_key, opencode_provider.as_deref()) {
                        let msgs = build_chat_messages(
                            &history_for_api,
                            pane_cwd.as_deref(),
                            pane_ctx.as_deref(),
                        );
                        run_openai_stream_worker(
                            endpoint, model, api_key, msgs, tx, cancel, child_pid,
                        );
                    } else {
                        let _ = tx.send(QuickAskStreamEvent::Error(format!(
                            "No {env_key} found — export {env_key} or press Tab for Codex Fast"
                        )));
                    }
                }
            });
        outcome.repaint = true;
    }

    pub(super) fn route_quick_ask_key(
        &mut self,
        key: &crate::input::TerminalKey,
        outcome: &mut ClientShellInput,
    ) -> bool {
        use crossterm::event::KeyModifiers;
        if !matches!(self.overlay, Some(ClientShellOverlay::QuickAsk(_))) {
            return false;
        }
        if key.code == KeyCode::Esc {
            if let Some(ClientShellOverlay::QuickAsk(mut qa)) = self.overlay.take() {
                qa.cancel_stream();
            }
            outcome.repaint = true;
            return true;
        }
        if key.code == KeyCode::Enter && !key.modifiers.contains(KeyModifiers::SHIFT) {
            self.submit_quick_ask(outcome);
            return true;
        }
        if key.code == KeyCode::Tab
            || (key.modifiers.contains(KeyModifiers::ALT)
                && matches!(key.code, KeyCode::Char('m' | 'M')))
        {
            if let Some(ClientShellOverlay::QuickAsk(qa)) = self.overlay.as_mut() {
                qa.cycle_profile(1);
            }
            outcome.repaint = true;
            return true;
        }
        if key.code == KeyCode::BackTab {
            if let Some(ClientShellOverlay::QuickAsk(qa)) = self.overlay.as_mut() {
                qa.cycle_profile(-1);
            }
            outcome.repaint = true;
            return true;
        }
        if key.modifiers == KeyModifiers::CONTROL {
            match key.code {
                KeyCode::Char('p' | 'P') => {
                    self.toggle_quick_ask_pane_context(outcome);
                    return true;
                }
                KeyCode::Char('y' | 'Y') => {
                    if let Some(ClientShellOverlay::QuickAsk(qa)) = self.overlay.as_mut() {
                        if let Some(answer) = qa.last_assistant_answer().map(str::to_owned) {
                            qa.status = Some("copied answer to clipboard".into());
                            outcome
                                .actions
                                .push(ClientShellAction::ClipboardWrite(answer.into_bytes()));
                        }
                    }
                    outcome.repaint = true;
                    return true;
                }
                KeyCode::Char('l' | 'L') => {
                    if let Some(ClientShellOverlay::QuickAsk(qa)) = self.overlay.as_mut() {
                        qa.cancel_stream();
                        qa.messages.clear();
                        qa.tainted_restricted = false;
                        qa.scroll = 0;
                        qa.follow_bottom = true;
                        qa.status = None;
                        qa.error = None;
                    }
                    outcome.repaint = true;
                    return true;
                }
                KeyCode::Char('c' | 'C') => {
                    if let Some(ClientShellOverlay::QuickAsk(qa)) = self.overlay.as_mut() {
                        if qa.streaming {
                            qa.cancel_stream();
                            qa.status = Some("stopped".into());
                        } else {
                            qa.input.clear();
                        }
                    }
                    outcome.repaint = true;
                    return true;
                }
                _ => {}
            }
        }
        if matches!(
            key.code,
            KeyCode::Up | KeyCode::Down | KeyCode::PageUp | KeyCode::PageDown
        ) {
            if let Some(ClientShellOverlay::QuickAsk(qa)) = self.overlay.as_mut() {
                match key.code {
                    KeyCode::Up => {
                        qa.follow_bottom = false;
                        qa.scroll = qa.scroll.saturating_sub(2);
                    }
                    KeyCode::Down => {
                        qa.scroll = qa.scroll.saturating_add(2);
                    }
                    KeyCode::PageUp => {
                        qa.follow_bottom = false;
                        qa.scroll = qa.scroll.saturating_sub(10);
                    }
                    KeyCode::PageDown => {
                        qa.scroll = qa.scroll.saturating_add(10);
                    }
                    _ => {}
                }
            }
            outcome.repaint = true;
            return true;
        }
        if let Some(ClientShellOverlay::QuickAsk(qa)) = self.overlay.as_mut() {
            if qa.input.handle_key(key).is_some() {
                outcome.repaint = true;
            }
        }
        true
    }
}

fn wrap_lines(text: &str, width: usize) -> Vec<String> {
    let width = width.max(8);
    let mut out = Vec::new();
    for raw_line in text.split('\n') {
        if raw_line.is_empty() {
            out.push(String::new());
            continue;
        }
        let mut current = String::new();
        let mut current_w = 0usize;
        for word in raw_line.split_inclusive(' ') {
            let word_w = unicode_width::UnicodeWidthStr::width(word);
            if current_w > 0 && current_w + word_w > width {
                out.push(current.trim_end().to_owned());
                current.clear();
                current_w = 0;
            }
            if word_w > width {
                for ch in word.chars() {
                    let cw = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(1);
                    if current_w + cw > width && !current.is_empty() {
                        out.push(std::mem::take(&mut current));
                        current_w = 0;
                    }
                    current.push(ch);
                    current_w += cw;
                }
            } else {
                current.push_str(word);
                current_w += word_w;
            }
        }
        if !current.is_empty() {
            out.push(current.trim_end().to_owned());
        }
    }
    out
}

pub(super) fn render_quick_ask_overlay(
    b: &mut Buffer,
    qa: &ClientQuickAskOverlay,
    p: &Palette,
) -> Option<super::render::OverlayRender> {
    let screen = b.area;
    let w = screen
        .width
        .saturating_sub(6)
        .clamp(48, 92)
        .min(screen.width);
    let h = screen
        .height
        .saturating_sub(4)
        .clamp(14, 28)
        .min(screen.height);
    if w < 24 || h < 10 {
        return None;
    }
    let area = Rect::new(
        screen.x + (screen.width - w) / 2,
        screen.y + (screen.height - h) / 2,
        w,
        h,
    );
    let bg = Style::default()
        .bg(p.panel_bg)
        .remove_modifier(Modifier::DIM);
    let profile = qa.active_profile();
    let brand = Color::Rgb(profile.color.0, profile.color.1, profile.color.2);
    let border = Style::default()
        .fg(brand)
        .bg(p.panel_bg)
        .remove_modifier(Modifier::DIM);

    for y in area.y..area.bottom() {
        for x in area.x..area.right() {
            b[(x, y)].set_symbol(" ").set_style(bg);
        }
    }
    for x in area.x..area.right() {
        b[(x, area.y)]
            .set_symbol(if x == area.x {
                "┌"
            } else if x + 1 == area.right() {
                "┐"
            } else {
                "─"
            })
            .set_style(border);
        let by = area.bottom() - 1;
        b[(x, by)]
            .set_symbol(if x == area.x {
                "└"
            } else if x + 1 == area.right() {
                "┘"
            } else {
                "─"
            })
            .set_style(border);
    }
    for y in area.y + 1..area.bottom() - 1 {
        b[(area.x, y)].set_symbol("│").set_style(border);
        b[(area.right() - 1, y)].set_symbol("│").set_style(border);
    }
    let inner = Rect::new(area.x + 1, area.y + 1, area.width - 2, area.height - 2);

    // Header row: ✦ Quick Ask · [Model Pill] safety · [+pane] [×]
    let title = " ✦ Quick Ask ";
    put_text(
        b,
        inner.x,
        inner.y,
        inner.width,
        title,
        bg.fg(p.text).add_modifier(Modifier::BOLD),
    );
    let pill = format!(" {} ", profile.label);
    let pill_w = display_width(&pill);
    let pill_x = inner.x + display_width(title) + 1;
    let model_pill_rect = Rect::new(pill_x, inner.y, pill_w.min(inner.width), 1);
    put_text(
        b,
        model_pill_rect.x,
        model_pill_rect.y,
        model_pill_rect.width,
        &pill,
        Style::default()
            .fg(Color::Rgb(10, 10, 12))
            .bg(brand)
            .add_modifier(Modifier::BOLD),
    );

    let close_rect = Rect::new(inner.right().saturating_sub(3), inner.y, 3, 1);
    put_text(
        b,
        close_rect.x,
        close_rect.y,
        close_rect.width,
        " × ",
        Style::default().fg(p.overlay0).bg(p.panel_bg),
    );

    let ctx_label = if qa.include_pane_context {
        " +pane on "
    } else {
        " +pane off "
    };
    let ctx_w = display_width(ctx_label);
    let ctx_rect = Rect::new(close_rect.x.saturating_sub(ctx_w + 1), inner.y, ctx_w, 1);
    let ctx_style = if qa.include_pane_context {
        Style::default()
            .fg(p.green)
            .bg(p.surface0)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(p.overlay0).bg(p.surface0)
    };
    put_text(
        b,
        ctx_rect.x,
        ctx_rect.y,
        ctx_rect.width,
        ctx_label,
        ctx_style,
    );

    let badge_x = model_pill_rect.right().saturating_add(1);
    let badge_max = ctx_rect.x.saturating_sub(badge_x + 1);
    if badge_max >= 6 && !profile.safety_badge.is_empty() {
        put_text(
            b,
            badge_x,
            inner.y,
            badge_max,
            &profile.safety_badge,
            bg.fg(p.overlay0),
        );
    }

    put_text(
        b,
        inner.x,
        inner.y + 1,
        inner.width,
        &"─".repeat(inner.width as usize),
        bg.fg(p.surface1),
    );

    let footer_y = inner.bottom() - 1;
    let input_y = footer_y.saturating_sub(1);
    let input_sep_y = input_y.saturating_sub(1);
    let body = Rect::new(
        inner.x + 1,
        inner.y + 2,
        inner.width.saturating_sub(2),
        input_sep_y.saturating_sub(inner.y + 2),
    );

    let mut rendered_lines: Vec<(String, Style)> = Vec::new();
    if qa.messages.is_empty() {
        rendered_lines.push((
            "Ask a quick question — commands, flags, syntax, errors, or concepts.".into(),
            bg.fg(p.subtext0),
        ));
        rendered_lines.push((
            "Default: Codex Fast (safe on all workspaces) · press Tab for DeepSeek Flash.".into(),
            bg.fg(p.overlay0),
        ));
        if let Some(label) = qa.pane_label.as_deref() {
            rendered_lines.push((
                format!("Press Ctrl+P to attach active pane context ({label})."),
                bg.fg(p.surface1),
            ));
        }
    } else {
        for msg in &qa.messages {
            if msg.role == "user" {
                for (idx, line) in wrap_lines(&msg.content, body.width.saturating_sub(3) as usize)
                    .into_iter()
                    .enumerate()
                {
                    let prefix = if idx == 0 { "› " } else { "  " };
                    rendered_lines.push((
                        format!("{prefix}{line}"),
                        bg.fg(p.text).add_modifier(Modifier::BOLD),
                    ));
                }
                rendered_lines.push((String::new(), bg));
            } else {
                let mut in_code = false;
                if msg.content.is_empty() && !msg.reasoning.is_empty() {
                    let preview: String = msg
                        .reasoning
                        .chars()
                        .rev()
                        .take(body.width.saturating_sub(4) as usize)
                        .collect::<String>()
                        .chars()
                        .rev()
                        .collect();
                    rendered_lines.push((format!("… {preview}"), bg.fg(p.overlay0)));
                }
                for raw in wrap_lines(&msg.content, body.width as usize) {
                    if raw.trim_start().starts_with("```") {
                        in_code = !in_code;
                        rendered_lines.push((raw, bg.fg(p.surface1)));
                    } else if in_code {
                        rendered_lines.push((raw, bg.fg(p.teal)));
                    } else {
                        rendered_lines.push((raw, bg.fg(p.subtext0)));
                    }
                }
                rendered_lines.push((String::new(), bg));
            }
        }
    }
    if let Some(err) = qa.error.as_deref() {
        for line in wrap_lines(err, body.width as usize) {
            rendered_lines.push((line, bg.fg(p.red)));
        }
    } else if let Some(status) = qa.status.as_deref() {
        rendered_lines.push((format!("◌ {status}"), bg.fg(brand)));
    }

    let max_scroll = rendered_lines.len().saturating_sub(body.height as usize);
    let scroll = if qa.follow_bottom {
        max_scroll
    } else {
        qa.scroll.min(max_scroll)
    };
    for (idx, (line, st)) in rendered_lines
        .iter()
        .skip(scroll)
        .take(body.height as usize)
        .enumerate()
    {
        put_text(b, body.x, body.y + idx as u16, body.width, line, *st);
    }

    put_text(
        b,
        inner.x,
        input_sep_y,
        inner.width,
        &"─".repeat(inner.width as usize),
        bg.fg(p.surface1),
    );
    let prompt_style = bg.fg(brand).add_modifier(Modifier::BOLD);
    put_text(b, inner.x + 1, input_y, 2, "› ", prompt_style);
    let input_rect = Rect::new(inner.x + 3, input_y, inner.width.saturating_sub(4), 1);
    let input_style = Style::default().fg(p.text).bg(p.surface0);
    b.set_style(input_rect, input_style);
    let cursor = if qa.input.is_empty() {
        put_text(
            b,
            input_rect.x + 1,
            input_rect.y,
            input_rect.width.saturating_sub(2),
            if qa.streaming {
                "thinking… (ctrl+c stop)"
            } else {
                "ask a quick question…"
            },
            Style::default().fg(p.overlay0).bg(p.surface0),
        );
        Some(crate::protocol::CursorState {
            x: input_rect.x + 1,
            y: input_rect.y,
            visible: true,
            shape: Default::default(),
        })
    } else {
        text_editor::render(
            b,
            Rect::new(
                input_rect.x + 1,
                input_rect.y,
                input_rect.width.saturating_sub(2),
                1,
            ),
            &qa.input,
            input_style,
        )
    };

    let hints =
        " ↵ send · tab Codex/DeepSeek · ctrl+p pane ctx · ctrl+y copy · ctrl+l clear · esc close";
    put_text(b, inner.x, footer_y, inner.width, hints, bg.fg(p.overlay0));

    Some(super::render::OverlayRender {
        area,
        primary: model_pill_rect,
        clear: ctx_rect,
        cancel: close_rect,
        cursor,
        ..Default::default()
    })
}

// The picker and Quick Ask tests set the same process-wide policy variable.
#[cfg(test)]
pub(super) static POLICY_TEST_LOCK: Mutex<()> = Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_profiles_start_with_codex_fast_and_exclude_abliterated() {
        let profiles = default_profiles();
        assert_eq!(profiles[0].id, "codex-fast");
        assert!(profiles.iter().any(|p| p.id == "deepseek-flash"));
        assert!(
            profiles.iter().all(|p| {
                let id = p.id.to_ascii_lowercase();
                let label = p.label.to_ascii_lowercase();
                !id.contains("near") && !label.contains("near") && !label.contains("abliterated")
            }),
            "abliterated / NEAR models must never appear in Quick Ask"
        );
    }

    #[test]
    fn parses_codex_jsonl_events() {
        let msg = r#"{"type":"item.completed","item":{"id":"item_0","type":"agent_message","text":"use rg -n"}}"#;
        assert!(matches!(
            parse_codex_jsonl_line(msg),
            Some(QuickAskStreamEvent::Delta(s)) if s == "use rg -n"
        ));
        assert!(matches!(
            parse_codex_jsonl_line(r#"{"type":"turn.completed"}"#),
            Some(QuickAskStreamEvent::Done)
        ));
        let warn = r#"{"type":"item.completed","item":{"id":"i","type":"error","message":"big","severity":"warning"}}"#;
        assert!(parse_codex_jsonl_line(warn).is_none());
    }

    #[test]
    fn parses_openai_sse_deltas_reasoning_and_done() {
        let content = r#"data: {"choices":[{"delta":{"content":"hello "}}]}"#;
        assert!(matches!(
            parse_sse_line(content),
            Some(QuickAskStreamEvent::Delta(s)) if s == "hello "
        ));

        let reasoning = r#"data: {"choices":[{"delta":{"reasoning_content":"checking"}}]}"#;
        assert!(matches!(
            parse_sse_line(reasoning),
            Some(QuickAskStreamEvent::Reasoning(s)) if s == "checking"
        ));

        assert!(matches!(
            parse_sse_line("data: [DONE]"),
            Some(QuickAskStreamEvent::Done)
        ));
        assert!(parse_sse_line(": keep-alive").is_none());
    }

    #[test]
    fn matches_restricted_workspace_patterns_accurately() {
        let patterns = vec!["private-client".into(), "/srv/restricted".into()];
        assert!(path_matches_patterns("/dev/private-client", &patterns));
        assert!(path_matches_patterns(
            "/dev/private-client-docs/api",
            &patterns
        ));
        assert!(path_matches_patterns("/srv/restricted/app", &patterns));
        assert!(!path_matches_patterns("/dev/nucleon", &patterns));
    }

    #[test]
    fn codex_fast_allows_restricted_while_deepseek_blocks_context() {
        let _lock = POLICY_TEST_LOCK.lock().unwrap();
        let _guard = EnvVarGuard::set("NUCLEON_RESTRICTED_PATHS", "acme-corp");
        let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
        // Index 0 = Codex Fast (safe everywhere)
        let mut qa = ClientQuickAskOverlay::new(
            Some("/dev/acme-corp/packages/api".into()),
            Some("acme-corp".into()),
        );
        qa.include_pane_context = true;
        qa.input = TextEditor::new("explain this error", false);
        state.overlay = Some(ClientShellOverlay::QuickAsk(qa));
        let mut outcome = ClientShellInput::default();
        state.submit_quick_ask(&mut outcome);
        let Some(ClientShellOverlay::QuickAsk(qa)) = state.overlay.as_mut() else {
            panic!("expected quick ask overlay");
        };
        assert!(qa.error.is_none(), "Codex Fast should work everywhere");
        assert!(
            qa.tainted_restricted,
            "conversation must be marked tainted after attaching restricted context"
        );

        // Turning +pane off and switching Tab to DeepSeek must STILL be blocked until Ctrl+L!
        qa.streaming = false;
        qa.include_pane_context = false;
        qa.profile_index = 1;
        qa.input = TextEditor::new("follow up question", false);
        state.submit_quick_ask(&mut outcome);
        let Some(ClientShellOverlay::QuickAsk(qa)) = state.overlay.as_mut() else {
            panic!("expected quick ask overlay");
        };
        assert!(!qa.streaming);
        assert!(qa
            .error
            .as_deref()
            .is_some_and(|e| e.contains("History includes restricted")));

        // Ctrl+L clears history and taint so DeepSeek works again with +pane off.
        state.route_quick_ask_key(
            &crate::input::TerminalKey::new(
                KeyCode::Char('l'),
                crossterm::event::KeyModifiers::CONTROL,
            ),
            &mut outcome,
        );
        let Some(ClientShellOverlay::QuickAsk(qa)) = state.overlay.as_mut() else {
            panic!("expected quick ask overlay");
        };
        assert!(!qa.tainted_restricted);
        qa.input = TextEditor::new("generic git command", false);
        state.submit_quick_ask(&mut outcome);
        let Some(ClientShellOverlay::QuickAsk(qa)) = state.overlay.as_ref() else {
            panic!("expected quick ask overlay");
        };
        assert!(qa.error.is_none());
    }

    #[test]
    fn unknown_cwd_fails_closed_for_deepseek_when_policy_is_active() {
        let _lock = POLICY_TEST_LOCK.lock().unwrap();
        let _guard = EnvVarGuard::set("NUCLEON_RESTRICTED_PATHS", "acme-corp");
        let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
        let mut qa = ClientQuickAskOverlay::new(None, Some("unknown".into()));
        qa.include_pane_context = true;
        qa.profile_index = 1; // DeepSeek Flash
        qa.input = TextEditor::new("explain this", false);
        state.overlay = Some(ClientShellOverlay::QuickAsk(qa));
        let mut outcome = ClientShellInput::default();
        state.submit_quick_ask(&mut outcome);
        let Some(ClientShellOverlay::QuickAsk(qa)) = state.overlay.as_ref() else {
            panic!("expected quick ask overlay");
        };
        assert!(!qa.streaming);
        assert!(qa
            .error
            .as_deref()
            .is_some_and(|e| e.contains("Restricted/unknown")));
    }

    struct EnvVarGuard {
        key: &'static str,
        prev: Option<std::ffi::OsString>,
    }

    impl EnvVarGuard {
        fn set(key: &'static str, val: &str) -> Self {
            let prev = std::env::var_os(key);
            std::env::set_var(key, val);
            Self { key, prev }
        }
    }

    impl Drop for EnvVarGuard {
        fn drop(&mut self) {
            if let Some(prev) = self.prev.take() {
                std::env::set_var(self.key, prev);
            } else {
                std::env::remove_var(self.key);
            }
        }
    }
}
