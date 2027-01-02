//! Client-side private Boss Mode ledger cache, mutations, and zero-alloc
//! top-edge pane role tag renderer.
//!
//! Authority invariant:
//! - Roles (`boss`, `worker`, `steered`) and goals (`open`, `done`, `needs_user`,
//!   `paused`) live in `~/.local/state/nucleon/orch/ledger.json` (mode `0600`),
//!   verified against live panes/agents in the active `ClientShellSnapshot`.
//! - Pane metadata tokens are display-only and are NEVER used as authority.
//! - DeepSeek and NEAR panes can never hold the `boss` role.
//! - `render_pane_role_tags` is strictly pure (`&self`), does zero disk I/O and
//!   zero `to_ratatui_buffer()` conversion, and early-exits in one branch when
//!   no pane has a role badge.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};
use serde::{Deserialize, Serialize};
use unicode_width::UnicodeWidthChar;

use crate::api::schema::AgentStatus;
use crate::app::state::Palette;
use crate::protocol::{
    color_to_u32, modifier_to_u16, ClientShellAgent, ClientShellSnapshot, FrameData,
};

use super::state::ClientShellState;

const LEDGER_POLL_INTERVAL: Duration = Duration::from_millis(400);
const DEFAULT_MAX_CONTINUATIONS: u32 = 40;
const DEFAULT_MAX_NO_PROGRESS: u32 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PaneRoleKind {
    Boss,
    Worker,
    Steered,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PaneRoleState {
    Normal,
    NeedsUser,
    Blocked,
    Paused,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PaneRoleBadge {
    pub(super) kind: PaneRoleKind,
    pub(super) state: PaneRoleState,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct BossEntry {
    pane_id: String,
    #[serde(default)]
    set_by: String,
    #[serde(default)]
    steered_panes: Vec<String>,
    #[serde(default)]
    updated_at: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct OwnedWorkerEntry {
    parent: String,
    #[serde(default)]
    orch_id: String,
    #[serde(default)]
    created_at: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct GoalEntry {
    #[serde(default)]
    goal: String,
    #[serde(default)]
    state: String,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    set_by: String,
    #[serde(default)]
    created_at: i64,
    #[serde(default)]
    updated_at: i64,
    #[serde(default)]
    continuations: u32,
    #[serde(default)]
    no_progress_streak: u32,
    #[serde(default = "default_max_continuations")]
    max_continuations: u32,
    #[serde(default = "default_max_no_progress")]
    max_no_progress: u32,
    #[serde(default)]
    last_progress_hash: String,
    #[serde(default)]
    last_transcript_offset: u64,
    #[serde(default)]
    last_workspace_hash: String,
    #[serde(default)]
    notified_boss_state: String,
}

fn default_max_continuations() -> u32 {
    DEFAULT_MAX_CONTINUATIONS
}

fn default_max_no_progress() -> u32 {
    DEFAULT_MAX_NO_PROGRESS
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct LedgerFile {
    #[serde(default = "default_version")]
    version: u32,
    #[serde(default)]
    boss_by_tab: BTreeMap<String, BossEntry>,
    #[serde(default)]
    owned_workers: BTreeMap<String, OwnedWorkerEntry>,
    #[serde(default)]
    goals: BTreeMap<String, GoalEntry>,
}

fn default_version() -> u32 {
    1
}

impl Default for LedgerFile {
    fn default() -> Self {
        Self {
            version: 1,
            boss_by_tab: BTreeMap::new(),
            owned_workers: BTreeMap::new(),
            goals: BTreeMap::new(),
        }
    }
}

impl LedgerFile {
    fn is_empty(&self) -> bool {
        self.boss_by_tab.is_empty() && self.owned_workers.is_empty() && self.goals.is_empty()
    }
}

#[derive(Deserialize)]
struct ApprovalLogRow {
    #[serde(default)]
    ts: i64,
    #[serde(default)]
    boss: String,
    #[serde(default)]
    pane: String,
    #[serde(default)]
    choice: String,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    prompt: String,
}

#[derive(Debug, Default)]
pub(super) struct BossLedgerCache {
    dir_override: Option<PathBuf>,
    last_stat_check: Option<Instant>,
    last_stamp: Option<(SystemTime, u64)>,
    raw: LedgerFile,
    badges: HashMap<String, PaneRoleBadge>,
    live_boss_by_tab: HashMap<String, String>,
    open_goals: HashSet<String>,
    active_goals: HashSet<String>,
}

impl BossLedgerCache {
    pub(super) fn new() -> Self {
        Self::default()
    }

    #[cfg(test)]
    pub(super) fn with_dir(dir: PathBuf) -> Self {
        Self {
            dir_override: Some(dir),
            ..Self::default()
        }
    }

    pub(super) fn state_dir(&self) -> PathBuf {
        if let Some(dir) = &self.dir_override {
            return dir.clone();
        }
        for key in ["NUCLEON_ORCH_DIR", "NUCLEONIC_ORCH_DIR"] {
            if let Some(val) = std::env::var_os(key).filter(|v| !v.is_empty()) {
                return PathBuf::from(val);
            }
        }
        if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
            return PathBuf::from(home).join(".local/state/nucleon/orch");
        }
        std::env::temp_dir().join("nucleon-orch")
    }

    fn ledger_path(&self) -> PathBuf {
        self.state_dir().join("ledger.json")
    }

    fn lock_path(&self) -> PathBuf {
        self.state_dir().join("ledger.lock")
    }

    fn approvals_path(&self) -> PathBuf {
        self.state_dir().join("approvals.jsonl")
    }

    pub(super) fn is_empty(&self) -> bool {
        self.badges.is_empty()
    }

    pub(super) fn badge_for(&self, pane_id: &str) -> Option<PaneRoleBadge> {
        self.badges.get(pane_id).copied()
    }

    pub(super) fn live_boss_for_tab(&self, tab_id: &str) -> Option<&str> {
        self.live_boss_by_tab.get(tab_id).map(String::as_str)
    }

    pub(super) fn has_open_goal(&self, pane_id: &str) -> bool {
        self.open_goals.contains(pane_id)
    }

    pub(super) fn has_active_goal(&self, pane_id: &str) -> bool {
        self.active_goals.contains(pane_id)
    }

    /// Lightweight periodic poll (throttled `stat` mtime check). Returns true when
    /// badges changed so the shell knows to repaint.
    pub(super) fn tick(&mut self, now: Instant, snapshot: Option<&ClientShellSnapshot>) -> bool {
        if self
            .last_stat_check
            .is_some_and(|prev| now.saturating_duration_since(prev) < LEDGER_POLL_INTERVAL)
        {
            return false;
        }
        self.last_stat_check = Some(now);
        let Some(snapshot) = snapshot else {
            return false;
        };
        if !self.reload_if_file_changed() {
            return false;
        }
        self.reconcile(snapshot)
    }

    /// Refresh from disk if modified and reconcile against a new snapshot.
    pub(super) fn sync_with_snapshot(&mut self, snapshot: &ClientShellSnapshot) -> bool {
        let _ = self.reload_if_file_changed();
        self.reconcile(snapshot)
    }

    fn reload_if_file_changed(&mut self) -> bool {
        let path = self.ledger_path();
        let stamp = fs::metadata(&path)
            .ok()
            .and_then(|meta| Some((meta.modified().ok()?, meta.len())));
        if stamp == self.last_stamp {
            return false;
        }
        self.last_stamp = stamp;
        self.raw = if stamp.is_some() {
            read_ledger_locked(&self.lock_path(), &path).unwrap_or_default()
        } else {
            LedgerFile::default()
        };
        true
    }

    fn reconcile(&mut self, snapshot: &ClientShellSnapshot) -> bool {
        let prev_badges = self.badges.clone();
        let prev_boss = self.live_boss_by_tab.clone();
        let prev_open = self.open_goals.clone();
        let prev_active = self.active_goals.clone();

        self.badges.clear();
        self.live_boss_by_tab.clear();
        self.open_goals.clear();
        self.active_goals.clear();

        if self.raw.is_empty() {
            return prev_badges != self.badges
                || prev_boss != self.live_boss_by_tab
                || prev_open != self.open_goals
                || prev_active != self.active_goals;
        }

        let mut pane_tabs: HashMap<&str, &str> = HashMap::new();
        for pane in &snapshot.panes {
            pane_tabs.insert(pane.pane_id.as_str(), pane.tab_id.as_str());
        }
        let mut agents_by_pane: HashMap<&str, &ClientShellAgent> = HashMap::new();
        for agent in &snapshot.agents {
            agents_by_pane.insert(agent.pane_id.as_str(), agent);
            pane_tabs
                .entry(agent.pane_id.as_str())
                .or_insert(agent.tab_id.as_str());
        }

        for (pane_id, goal) in &self.raw.goals {
            if !pane_tabs.contains_key(pane_id.as_str()) {
                continue;
            }
            match goal.state.as_str() {
                "open" => {
                    self.open_goals.insert(pane_id.clone());
                    self.active_goals.insert(pane_id.clone());
                }
                "needs_user" => {
                    self.active_goals.insert(pane_id.clone());
                }
                _ => {}
            }
        }

        let role_state_for = |pane_id: &str| -> PaneRoleState {
            if let Some(goal) = self.raw.goals.get(pane_id) {
                match goal.state.as_str() {
                    "needs_user" => return PaneRoleState::NeedsUser,
                    "paused" => return PaneRoleState::Paused,
                    _ => {}
                }
            }
            if agents_by_pane
                .get(pane_id)
                .is_some_and(|a| a.agent_status == AgentStatus::Blocked)
            {
                return PaneRoleState::Blocked;
            }
            PaneRoleState::Normal
        };

        // 1. Live bosses & steered siblings per tab (verified against live panes & provider check).
        for (tab_id, entry) in &self.raw.boss_by_tab {
            let boss_id = entry.pane_id.as_str();
            if pane_tabs.get(boss_id) != Some(&tab_id.as_str()) {
                continue;
            }
            if agents_by_pane
                .get(boss_id)
                .is_some_and(|agent| is_restricted_agent(agent))
            {
                continue;
            }
            self.live_boss_by_tab
                .insert(tab_id.clone(), boss_id.to_owned());
            self.badges.insert(
                boss_id.to_owned(),
                PaneRoleBadge {
                    kind: PaneRoleKind::Boss,
                    state: role_state_for(boss_id),
                },
            );
            for steered_id in &entry.steered_panes {
                if steered_id != boss_id && pane_tabs.contains_key(steered_id.as_str()) {
                    self.badges.insert(
                        steered_id.clone(),
                        PaneRoleBadge {
                            kind: PaneRoleKind::Steered,
                            state: role_state_for(steered_id),
                        },
                    );
                }
            }
        }

        // 2. Owned workers (live panes recorded in ledger).
        for worker_id in self.raw.owned_workers.keys() {
            if !pane_tabs.contains_key(worker_id.as_str()) {
                continue;
            }
            if self
                .badges
                .get(worker_id)
                .is_some_and(|b| b.kind == PaneRoleKind::Boss)
            {
                continue;
            }
            self.badges.insert(
                worker_id.clone(),
                PaneRoleBadge {
                    kind: PaneRoleKind::Worker,
                    state: role_state_for(worker_id),
                },
            );
        }

        prev_badges != self.badges
            || prev_boss != self.live_boss_by_tab
            || prev_open != self.open_goals
            || prev_active != self.active_goals
    }

    /// Sidebar user menu: set or move the single tab boss (returns previous boss pane_id if moved).
    pub(super) fn set_boss_by_user(
        &mut self,
        tab_id: &str,
        pane_id: &str,
        snapshot: Option<&ClientShellSnapshot>,
    ) -> Option<String> {
        let now = unix_now();
        let mut previous_boss = None;
        // The tab's other agents are now directed by this pane, so they show as steered.
        let steered_panes: Vec<String> = snapshot
            .map(|snapshot| {
                snapshot
                    .agents
                    .iter()
                    .filter(|agent| {
                        agent.tab_id == tab_id && agent.pane_id != pane_id && agent.agent.is_some()
                    })
                    .map(|agent| agent.pane_id.clone())
                    .collect()
            })
            .unwrap_or_default();
        let _ = self.mutate_ledger(|ledger| {
            if let Some(existing) = ledger.boss_by_tab.get(tab_id) {
                if existing.pane_id != pane_id && !existing.pane_id.is_empty() {
                    previous_boss = Some(existing.pane_id.clone());
                }
            }
            ledger.boss_by_tab.insert(
                tab_id.to_owned(),
                BossEntry {
                    pane_id: pane_id.to_owned(),
                    set_by: "menu".to_owned(),
                    steered_panes,
                    updated_at: now,
                },
            );
            true
        });
        if let Some(snap) = snapshot {
            self.reconcile(snap);
        }
        ensure_boss_watcher_running();
        previous_boss
    }

    /// True when the user gave the role themselves, so the orchestrator acts for them.
    /// A role an agent claimed through its own tool does not carry that.
    pub(super) fn acts_for_user(&self, pane_id: &str) -> bool {
        self.raw.boss_by_tab.values().any(|entry| {
            entry.pane_id == pane_id
                && matches!(
                    entry.set_by.as_str(),
                    "menu" | "split_steer" | "split_worker"
                )
        })
    }

    /// Sidebar user menu: clear boss role on `pane_id`.
    pub(super) fn clear_boss(
        &mut self,
        tab_id: &str,
        pane_id: &str,
        snapshot: Option<&ClientShellSnapshot>,
    ) {
        let _ = self.mutate_ledger(|ledger| {
            let remove = ledger
                .boss_by_tab
                .get(tab_id)
                .is_some_and(|entry| entry.pane_id == pane_id);
            if remove {
                ledger.boss_by_tab.remove(tab_id);
            }
            remove
        });
        if let Some(snap) = snapshot {
            self.reconcile(snap);
        }
        ensure_boss_watcher_running();
    }

    /// Split picker in "steer" mode: new pane becomes boss and origin pane becomes steered,
    /// unless another live pane in the tab is already boss (only the sidebar menu moves a live boss).
    pub(super) fn set_boss_from_split_steer(
        &mut self,
        tab_id: &str,
        boss_pane_id: &str,
        steered_pane_id: &str,
        live_tab_panes: &HashSet<String>,
        snapshot: Option<&ClientShellSnapshot>,
    ) -> Result<(), String> {
        let now = unix_now();
        let mut conflict: Option<String> = None;
        let _ = self.mutate_ledger(|ledger| {
            if let Some(existing) = ledger.boss_by_tab.get(tab_id) {
                if existing.pane_id != boss_pane_id && live_tab_panes.contains(&existing.pane_id) {
                    conflict = Some(existing.pane_id.clone());
                    return false;
                }
            }
            let mut steered = Vec::new();
            if steered_pane_id != boss_pane_id {
                steered.push(steered_pane_id.to_owned());
            }
            ledger.boss_by_tab.insert(
                tab_id.to_owned(),
                BossEntry {
                    pane_id: boss_pane_id.to_owned(),
                    set_by: "split_steer".to_owned(),
                    steered_panes: steered,
                    updated_at: now,
                },
            );
            true
        });
        if let Some(existing) = conflict {
            return Err(format!(
                "pane '{existing}' is already boss in this tab (use sidebar menu to move boss)"
            ));
        }
        if let Some(snap) = snapshot {
            self.reconcile(snap);
        }
        ensure_boss_watcher_running();
        Ok(())
    }

    /// Split picker in "worker" mode: record owned worker and set origin as boss if tab has no live boss.
    pub(super) fn record_worker_from_split_picker(
        &mut self,
        tab_id: &str,
        origin_pane_id: &str,
        worker_pane_id: &str,
        origin_can_be_boss: bool,
        live_tab_panes: &HashSet<String>,
        snapshot: Option<&ClientShellSnapshot>,
    ) {
        let now = unix_now();
        let _ = self.mutate_ledger(|ledger| {
            ledger.owned_workers.insert(
                worker_pane_id.to_owned(),
                OwnedWorkerEntry {
                    parent: origin_pane_id.to_owned(),
                    orch_id: origin_pane_id.to_owned(),
                    created_at: now,
                },
            );
            if origin_can_be_boss && !tab_id.is_empty() {
                let has_other_live_boss = ledger.boss_by_tab.get(tab_id).is_some_and(|existing| {
                    existing.pane_id != origin_pane_id && live_tab_panes.contains(&existing.pane_id)
                });
                if !has_other_live_boss {
                    let steered = ledger
                        .boss_by_tab
                        .get(tab_id)
                        .filter(|e| e.pane_id == origin_pane_id)
                        .map(|e| e.steered_panes.clone())
                        .unwrap_or_default();
                    ledger.boss_by_tab.insert(
                        tab_id.to_owned(),
                        BossEntry {
                            pane_id: origin_pane_id.to_owned(),
                            set_by: "split_worker".to_owned(),
                            steered_panes: steered,
                            updated_at: now,
                        },
                    );
                }
            }
            true
        });
        if let Some(snap) = snapshot {
            self.reconcile(snap);
        }
        ensure_boss_watcher_running();
    }

    /// Pause an active goal (triggered by Esc/Ctrl+C in pane or sidebar "Stop goal").
    /// Returns true if a goal was paused.
    pub(super) fn pause_goal(
        &mut self,
        pane_id: &str,
        reason: &str,
        snapshot: Option<&ClientShellSnapshot>,
    ) -> bool {
        let now = unix_now();
        let mut paused = false;
        let _ = self.mutate_ledger(|ledger| {
            if let Some(goal) = ledger.goals.get_mut(pane_id) {
                if goal.state == "open" || goal.state == "needs_user" {
                    goal.state = "paused".to_owned();
                    goal.reason = reason.chars().take(200).collect();
                    goal.updated_at = now;
                    paused = true;
                    return true;
                }
            }
            false
        });
        if paused {
            self.open_goals.remove(pane_id);
            self.active_goals.remove(pane_id);
            if let Some(snap) = snapshot {
                self.reconcile(snap);
            } else if let Some(badge) = self.badges.get_mut(pane_id) {
                badge.state = PaneRoleState::Paused;
            }
        }
        paused
    }

    /// Read the last `limit` approval log entries relevant to `pane_id` or its tab.
    /// Called ONLY when opening the sidebar context menu (never during render).
    pub(super) fn recent_approval_lines(
        &self,
        pane_id: &str,
        tab_panes: &HashSet<String>,
        limit: usize,
    ) -> Vec<String> {
        let path = self.approvals_path();
        let Ok(content) = fs::read_to_string(&path) else {
            return Vec::new();
        };
        let mut matched: Vec<String> = Vec::new();
        for line in content.lines().rev() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(row) = serde_json::from_str::<ApprovalLogRow>(trimmed) else {
                continue;
            };
            let relevant = row.boss == pane_id
                || row.pane == pane_id
                || tab_panes.contains(&row.boss)
                || tab_panes.contains(&row.pane);
            if !relevant {
                continue;
            }
            let glyph = match row.choice.as_str() {
                "approve_once" => "✓",
                "deny" => "✗",
                "answer" => "↩",
                "escalated_to_user" | "refused_reserved" => "!",
                _ => "·",
            };
            let label = match row.choice.as_str() {
                "approve_once" => "once",
                "deny" => "deny",
                "answer" => "ans",
                "escalated_to_user" => "user",
                "refused_reserved" => "held",
                other => other,
            };
            let detail_src = if !row.reason.is_empty() {
                row.reason.as_str()
            } else {
                row.prompt.as_str()
            };
            let detail: String = detail_src.chars().take(24).collect();
            let hhmm = format_utc_hhmm(row.ts);
            matched.push(format!("{hhmm} {} {glyph}{label} {detail}", row.pane));
            if matched.len() >= limit {
                break;
            }
        }
        matched.reverse();
        matched
    }

    fn mutate_ledger<F>(&mut self, f: F) -> std::io::Result<()>
    where
        F: FnOnce(&mut LedgerFile) -> bool,
    {
        let dir = self.state_dir();
        ensure_private_dir(&dir)?;
        let lock_path = self.lock_path();
        let ledger_path = self.ledger_path();
        let _guard = LockGuard::acquire_exclusive(&lock_path)?;
        let mut ledger = read_ledger_file(&ledger_path).unwrap_or_default();
        if f(&mut ledger) {
            write_ledger_atomic(&ledger_path, &ledger)?;
            self.raw = ledger;
            self.last_stamp = fs::metadata(&ledger_path)
                .ok()
                .and_then(|meta| Some((meta.modified().ok()?, meta.len())));
        }
        Ok(())
    }
}

/// Server-side / agent-record check matching `nucleon-mcp`: DeepSeek & NEAR can never be boss.
pub(super) fn is_restricted_agent(agent: &ClientShellAgent) -> bool {
    let kind = agent
        .agent
        .as_deref()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let token = |name: &str| {
        super::triage::token_value(&agent.tokens, name)
            .map(|v| v.trim().to_ascii_lowercase())
            .unwrap_or_default()
    };
    let brand = token("agent_brand");
    let model = token("model");
    let sandbox = token("sandbox_mode");
    if !sandbox.is_empty()
        || matches!(kind.as_str(), "deepseek" | "near")
        || matches!(brand.as_str(), "deepseek" | "near" | "near-vm" | "near-mac")
        || model.contains("deepseek")
        || model.contains("near")
    {
        return true;
    }
    kind == "opencode"
        && !matches!(
            brand.as_str(),
            "openai" | "codex" | "claude" | "agy" | "gemini"
        )
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Start the detached sub-second `--watch-bosses` helper whenever the user sets an
/// orchestrator from the Nucleon UI so idle bosses wake immediately on worker prompts.
#[cfg(not(test))]
fn ensure_boss_watcher_running() {
    let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) else {
        return;
    };
    let script = PathBuf::from(home).join(".local/bin/nucleon-titles");
    if !script.is_file() {
        return;
    }
    let mut cmd = std::process::Command::new(&script);
    cmd.arg("--watch-bosses")
        .arg("--daemonize")
        .env_remove("HERDR_BIN_PATH")
        .env_remove("NUCLEON_BIN")
        .env_remove("NUCLEONIC_BIN")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: `setsid` is async-signal-safe and detaches the watcher into its own session.
        unsafe {
            cmd.pre_exec(|| {
                let _ = libc::setsid();
                Ok(())
            });
        }
    }
    if let Ok(mut child) = cmd.spawn() {
        let _ = std::thread::Builder::new()
            .name("nucleon-boss-watch-reaper".to_owned())
            .spawn(move || {
                let _ = child.wait();
            });
    }
}

#[cfg(test)]
fn ensure_boss_watcher_running() {}

fn format_utc_hhmm(ts: i64) -> String {
    let secs = ts.rem_euclid(86_400);
    let hours = secs / 3_600;
    let mins = (secs % 3_600) / 60;
    format!("{hours:02}:{mins:02}")
}

fn ensure_private_dir(path: &Path) -> std::io::Result<()> {
    fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

fn read_ledger_file(path: &Path) -> Option<LedgerFile> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str::<LedgerFile>(&text).ok()
}

fn read_ledger_locked(lock_path: &Path, path: &Path) -> Option<LedgerFile> {
    let _guard = LockGuard::acquire_shared(lock_path).ok()?;
    read_ledger_file(path)
}

fn write_ledger_atomic(path: &Path, ledger: &LedgerFile) -> std::io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| std::io::Error::other("ledger path has no parent"))?;
    ensure_private_dir(parent)?;
    let tmp = parent.join(format!(".ledger.{}.tmp", std::process::id()));
    let json = serde_json::to_string_pretty(ledger).map_err(std::io::Error::other)?;
    let mut opts = OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let write_res = (|| -> std::io::Result<()> {
        let mut file = opts.open(&tmp)?;
        file.write_all(json.as_bytes())?;
        file.write_all(b"\n")?;
        file.flush()?;
        fs::rename(&tmp, path)
    })();
    if write_res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    write_res
}

struct LockGuard {
    #[cfg(unix)]
    file: fs::File,
}

impl LockGuard {
    #[cfg(unix)]
    fn acquire(path: &Path, op: libc::c_int) -> std::io::Result<Self> {
        use std::os::unix::fs::OpenOptionsExt;
        use std::os::unix::io::AsRawFd;
        if let Some(parent) = path.parent() {
            ensure_private_dir(parent)?;
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .mode(0o600)
            .open(path)?;
        // SAFETY: `file.as_raw_fd()` is an open valid file descriptor for `flock`.
        let rc = unsafe { libc::flock(file.as_raw_fd(), op) };
        if rc != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Self { file })
    }

    #[cfg(unix)]
    fn acquire_shared(path: &Path) -> std::io::Result<Self> {
        Self::acquire(path, libc::LOCK_SH)
    }

    #[cfg(unix)]
    fn acquire_exclusive(path: &Path) -> std::io::Result<Self> {
        Self::acquire(path, libc::LOCK_EX)
    }

    #[cfg(not(unix))]
    fn acquire_shared(_path: &Path) -> std::io::Result<Self> {
        Ok(Self {})
    }

    #[cfg(not(unix))]
    fn acquire_exclusive(_path: &Path) -> std::io::Result<Self> {
        Ok(Self {})
    }
}

#[cfg(unix)]
impl Drop for LockGuard {
    fn drop(&mut self) {
        use std::os::unix::io::AsRawFd;
        // SAFETY: `self.file` is valid until drop completes.
        let _ = unsafe { libc::flock(self.file.as_raw_fd(), libc::LOCK_UN) };
    }
}

// ---------------------------------------------------------------------------
// Pure client-side top-edge role tag renderer (zero alloc on non-role panes)
// ---------------------------------------------------------------------------

impl ClientShellState {
    pub(crate) fn tick_boss_ledger(&mut self, now: Instant) -> bool {
        let snapshot = self.snapshot.as_deref();
        self.boss_ledger.tick(now, snapshot)
    }

    /// True when any live pane in this session has a role to show and lacks an
    /// outer border row for it. Keeping this steady across tabs avoids sending a
    /// 1-row `SIGWINCH` resize to every live pane whenever switching into or out
    /// of an orchestrator split tab.
    pub(super) fn role_bar_needed(&self, snapshot: &ClientShellSnapshot) -> bool {
        if self.boss_ledger.is_empty() {
            return false;
        }
        let mut pane_counts: HashMap<&str, usize> = HashMap::new();
        for pane in &snapshot.panes {
            *pane_counts.entry(pane.tab_id.as_str()).or_default() += 1;
        }
        snapshot.panes.iter().any(|pane| {
            if self.boss_ledger.badge_for(&pane.pane_id).is_none() {
                return false;
            }
            let pane_count = pane_counts.get(pane.tab_id.as_str()).copied().unwrap_or(1);
            !(self.config.pane_outer_borders
                && self.config.pane_borders.shows_borders(pane_count > 1))
        })
    }

    /// Update the role row. Returns true when the server needs the new pane size.
    pub(crate) fn tick_role_bar(&mut self) -> bool {
        self.role_bar = self
            .snapshot
            .as_deref()
            .is_some_and(|snapshot| self.role_bar_needed(snapshot));
        let changed = self.role_bar != self.role_bar_synced;
        self.role_bar_synced = self.role_bar;
        changed
    }

    /// Write each top pane's role tag in the reserved row, lined up with that pane's text.
    pub(super) fn render_role_bar(&self, frame: &mut FrameData, bar: Rect) {
        if bar.is_empty() || bar.y >= frame.height {
            return;
        }
        if !self
            .hits
            .panes
            .iter()
            .any(|hit| !hit.popup && self.boss_ledger.badge_for(&hit.pane_id).is_some())
        {
            return;
        }
        let palette = &self.config.palette;
        let row_offset = usize::from(bar.y) * usize::from(frame.width);
        for hit in &self.hits.panes {
            if hit.popup || hit.rect.y != bar.bottom() || hit.inner_rect.y > hit.rect.y {
                continue;
            }
            // Carry the divider between side-by-side panes up through the row.
            if hit.inner_rect.x > hit.rect.x {
                let from = row_offset + usize::from(frame.width) + usize::from(hit.rect.x);
                if let Some(divider) = frame.cells.get(from).cloned() {
                    frame.cells[row_offset + usize::from(hit.rect.x)] = divider;
                }
            }
            let Some(badge) = self.boss_ledger.badge_for(&hit.pane_id) else {
                continue;
            };
            let (role, compact, role_fg, role_mod) = badge_role_parts(badge.kind, palette);
            let state = badge_state_parts(badge.state, palette);
            let Some((lead, state, _)) =
                pick_tag_layout(role, compact, state, hit.inner_rect.width)
            else {
                continue;
            };
            let mut x = hit.inner_rect.x.saturating_add(1);
            write_border_span(
                frame,
                row_offset,
                &mut x,
                lead,
                color_to_u32(role_fg),
                modifier_to_u16(role_mod),
            );
            if let Some((text, fg, modifier)) = state {
                let dot = color_to_u32(palette.overlay0);
                write_border_span(frame, row_offset, &mut x, " · ", dot, 0);
                write_border_span(
                    frame,
                    row_offset,
                    &mut x,
                    text,
                    color_to_u32(fg),
                    modifier_to_u16(modifier),
                );
            }
        }
    }

    /// Pure post-blit role tag renderer: writes `◎ orchestrator`, `└ worker`, `⇄ steered`
    /// (plus short state like `· needs you`) right-aligned on each pane's top
    /// border row (`hit.rect.y`) strictly above `hit.inner_rect.y`, leaving any
    /// left-aligned pane title and top-right corner intact.
    pub(super) fn render_pane_role_tags(
        &self,
        frame: &mut FrameData,
        occlusion: &mut crate::kitty_graphics::surface::Occlusion,
    ) {
        if self.boss_ledger.is_empty() || frame.width == 0 || frame.height == 0 {
            return;
        }
        let palette = &self.config.palette;
        for hit in &self.hits.panes {
            // Only draw on an actual top border row strictly above pane text.
            if hit.inner_rect.y <= hit.rect.y || hit.rect.width < 5 {
                continue;
            }
            let Some(badge) = self.boss_ledger.badge_for(&hit.pane_id) else {
                continue;
            };
            let row = hit.rect.y;
            if row >= frame.height {
                continue;
            }
            let left_limit = hit.rect.x.saturating_add(1);
            let right_edge = hit
                .rect
                .right()
                .saturating_sub(2)
                .min(frame.width.saturating_sub(1));
            if right_edge <= left_limit {
                continue;
            }
            let row_offset = usize::from(row) * usize::from(frame.width);

            // Scan leftward over contiguous horizontal border cells (`─`) to find
            // exact unused border width without ever touching a left-aligned title.
            let mut free_cols: u16 = 0;
            let mut col = right_edge;
            let mut hit_title = false;
            loop {
                let Some(cell) = frame.cells.get(row_offset + usize::from(col)) else {
                    break;
                };
                if cell.symbol.as_str() == "─" {
                    free_cols = free_cols.saturating_add(1);
                } else {
                    hit_title = true;
                    break;
                }
                if col == left_limit {
                    break;
                }
                col = col.saturating_sub(1);
            }
            // Keep at least a 1-cell border gap after any left-aligned title.
            let usable = if hit_title {
                free_cols.saturating_sub(1)
            } else {
                free_cols
            };
            if usable < 3 {
                continue;
            }

            let (role_text, compact_text, role_fg, role_mod) =
                badge_role_parts(badge.kind, palette);
            let state_parts = badge_state_parts(badge.state, palette);

            // Progressive narrow-pane fit:
            // 1. " <role> · <state> "
            // 2. " <glyph> · <state> " (keeps urgent state like `needs you` visible on narrow splits)
            // 3. " <role> "
            // 4. " <glyph> "
            let chosen = pick_tag_layout(role_text, compact_text, state_parts, usable);
            let Some((lead_text, sep_and_state, total_width)) = chosen else {
                continue;
            };

            let start_x = right_edge.saturating_add(1).saturating_sub(total_width);
            let role_fg_u32 = color_to_u32(role_fg);
            let role_mod_u16 = modifier_to_u16(role_mod);
            let mut cursor_x = start_x;

            write_border_span(frame, row_offset, &mut cursor_x, " ", role_fg_u32, 0);
            write_border_span(
                frame,
                row_offset,
                &mut cursor_x,
                lead_text,
                role_fg_u32,
                role_mod_u16,
            );
            if let Some((state_text, state_fg, state_mod)) = sep_and_state {
                let sep_fg = color_to_u32(palette.overlay0);
                write_border_span(frame, row_offset, &mut cursor_x, " · ", sep_fg, 0);
                write_border_span(
                    frame,
                    row_offset,
                    &mut cursor_x,
                    state_text,
                    color_to_u32(state_fg),
                    modifier_to_u16(state_mod),
                );
            }
            write_border_span(frame, row_offset, &mut cursor_x, " ", role_fg_u32, 0);

            occlusion.cover(Rect::new(start_x, row, total_width, 1));
        }
    }
}

fn badge_role_parts(
    kind: PaneRoleKind,
    palette: &Palette,
) -> (&'static str, &'static str, Color, Modifier) {
    match kind {
        PaneRoleKind::Boss => ("◎ orchestrator", "◎", palette.accent, Modifier::BOLD),
        PaneRoleKind::Worker => ("└ worker", "└", palette.subtext0, Modifier::empty()),
        PaneRoleKind::Steered => ("⇄ steered", "⇄", palette.blue, Modifier::empty()),
    }
}

fn badge_state_parts(
    state: PaneRoleState,
    palette: &Palette,
) -> Option<(&'static str, Color, Modifier)> {
    match state {
        PaneRoleState::Normal => None,
        PaneRoleState::NeedsUser => Some(("needs you", palette.red, Modifier::BOLD)),
        PaneRoleState::Blocked => Some(("blocked", palette.yellow, Modifier::BOLD)),
        PaneRoleState::Paused => Some(("paused", palette.subtext0, Modifier::empty())),
    }
}

fn str_display_width(s: &str) -> u16 {
    s.chars().map(|c| c.width().unwrap_or(0) as u16).sum()
}

type ChosenTag<'a> = (&'a str, Option<(&'a str, Color, Modifier)>, u16);

fn pick_tag_layout<'a>(
    role_text: &'a str,
    compact_text: &'a str,
    state: Option<(&'a str, Color, Modifier)>,
    usable: u16,
) -> Option<ChosenTag<'a>> {
    let role_w = str_display_width(role_text);
    let compact_w = str_display_width(compact_text);
    if let Some((st_text, st_fg, st_mod)) = state {
        let st_w = str_display_width(st_text);
        let full_w = 2u16
            .saturating_add(role_w)
            .saturating_add(3)
            .saturating_add(st_w);
        if full_w <= usable {
            return Some((role_text, Some((st_text, st_fg, st_mod)), full_w));
        }
        let compact_state_w = 2u16
            .saturating_add(compact_w)
            .saturating_add(3)
            .saturating_add(st_w);
        if compact_state_w <= usable {
            return Some((
                compact_text,
                Some((st_text, st_fg, st_mod)),
                compact_state_w,
            ));
        }
    }
    let base_w = 2u16.saturating_add(role_w);
    if base_w <= usable {
        return Some((role_text, None, base_w));
    }
    let glyph_only_w = 2u16.saturating_add(compact_w);
    if glyph_only_w <= usable {
        return Some((compact_text, None, glyph_only_w));
    }
    None
}

fn write_border_span(
    frame: &mut FrameData,
    row_offset: usize,
    cursor_x: &mut u16,
    text: &str,
    fg: u32,
    modifier: u16,
) {
    for ch in text.chars() {
        let w = ch.width().unwrap_or(0) as u16;
        if w == 0 {
            continue;
        }
        let col = *cursor_x;
        if col >= frame.width {
            break;
        }
        if let Some(cell) = frame.cells.get_mut(row_offset + usize::from(col)) {
            cell.symbol.clear();
            cell.symbol.push(ch);
            cell.fg = fg;
            cell.modifier = modifier;
            cell.skip = false;
        }
        *cursor_x = col.saturating_add(w);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::shell::state::{ClientShellConfig, ClientShellInput, PaneHit};
    use crate::protocol::{CellData, ClientShellPane, ClientShellTab, ClientShellWorkspace};

    fn empty_cell() -> CellData {
        CellData {
            symbol: " ".into(),
            fg: 0,
            bg: 0,
            modifier: 0,
            skip: false,
            hyperlink: None,
        }
    }

    fn make_border_frame(
        width: u16,
        height: u16,
        rect: Rect,
        left_title: Option<&str>,
    ) -> FrameData {
        let mut cells = vec![empty_cell(); usize::from(width) * usize::from(height)];
        let top_row = usize::from(rect.y) * usize::from(width);
        cells[top_row + usize::from(rect.x)].symbol = "┌".into();
        for x in (rect.x + 1)..rect.right().saturating_sub(1) {
            cells[top_row + usize::from(x)].symbol = "─".into();
        }
        cells[top_row + usize::from(rect.right().saturating_sub(1))].symbol = "┐".into();
        if let Some(title) = left_title {
            let mut cx = rect.x + 1;
            for ch in title.chars() {
                if cx >= rect.right().saturating_sub(1) {
                    break;
                }
                cells[top_row + usize::from(cx)].symbol = ch.to_string();
                cx += 1;
            }
        }
        FrameData {
            width,
            height,
            cells,
            cursor: None,
            hyperlinks: Vec::new(),
            graphics: Vec::new(),
        }
    }

    fn row_string(frame: &FrameData, row: u16) -> String {
        let start = usize::from(row) * usize::from(frame.width);
        frame.cells[start..start + usize::from(frame.width)]
            .iter()
            .map(|c| {
                if c.symbol.is_empty() {
                    " "
                } else {
                    c.symbol.as_str()
                }
            })
            .collect()
    }

    fn test_snapshot(panes: &[(&str, &str, &str, AgentStatus)]) -> ClientShellSnapshot {
        let mut shell_panes = Vec::new();
        let mut agents = Vec::new();
        for (i, (pid, tab_id, agent, status)) in panes.iter().enumerate() {
            shell_panes.push(ClientShellPane {
                pane_id: (*pid).to_owned(),
                tab_id: (*tab_id).to_owned(),
                workspace_id: "w1".to_owned(),
                label: None,
                cwd: Some("/tmp".to_owned()),
                foreground_cwd: Some("/tmp".to_owned()),
                focused: i == 0,
                right_click_passthrough: false,
            });
            agents.push(ClientShellAgent {
                pane_id: (*pid).to_owned(),
                tab_id: (*tab_id).to_owned(),
                workspace_id: "w1".to_owned(),
                name: None,
                display_agent: None,
                agent: Some((*agent).to_owned()),
                title: None,
                terminal_title: None,
                terminal_title_stripped: None,
                agent_status: *status,
                state_change_seq: 1,
                state_labels: Vec::new(),
                tokens: Vec::new(),
                focused: i == 0,
            });
        }
        ClientShellSnapshot {
            boot_id: "test-boot".to_owned(),
            revision: 1,
            config_diagnostic: None,
            product_announcement: None,
            update_available: None,
            update_install_command: String::new(),
            server_keybindings_toml: None,
            latest_release_notes_available: false,
            integration_updates_available: false,
            worktree_directory: String::new(),
            release_notes: None,
            focused_workspace_id: Some("w1".to_owned()),
            focused_tab_id: Some("t1".to_owned()),
            focused_pane_id: panes.first().map(|(pid, ..)| (*pid).to_owned()),
            tab_bar_right: Vec::new(),
            tab_bar_right_separator: String::new(),
            agent_view_label: None,
            agent_order: Vec::new(),
            workspaces: vec![ClientShellWorkspace {
                workspace_id: "w1".to_owned(),
                active_tab_id: "t1".to_owned(),
                new_workspace_cwd: "/tmp".to_owned(),
                number: 1,
                label: "ws".to_owned(),
                custom_label: false,
                branch: None,
                git_ahead_behind: None,
                tokens: Vec::new(),
                worktree: None,
                focused: true,
                agent_status: AgentStatus::Idle,
            }],
            tabs: vec![ClientShellTab {
                tab_id: "t1".to_owned(),
                workspace_id: "w1".to_owned(),
                number: 1,
                label: "tab".to_owned(),
                custom_label: false,
                zoomed: false,
                focused: true,
                agent_status: AgentStatus::Idle,
            }],
            panes: shell_panes,
            agents,
            commands: Vec::new(),
        }
    }

    fn make_hit(pane_id: &str, rect: Rect, inner_rect: Rect) -> PaneHit {
        PaneHit {
            pane_id: pane_id.to_owned(),
            rect,
            inner_rect,
            scrollbar_rect: None,
            scroll: None,
            popup: false,
            mouse_reporting: false,
            sgr_pixel_mouse: false,
            pixel_width: 0,
            pixel_height: 0,
        }
    }

    #[test]
    fn role_tags_render_cleanly_on_top_border_and_fit_narrow_panes() {
        let dir = std::env::temp_dir().join(format!("nucleon-boss-tag-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut shell = ClientShellState::new(ClientShellConfig::from_config(
            &crate::config::Config::default(),
        ));
        shell.boss_ledger = BossLedgerCache::with_dir(dir.clone());

        let snap = test_snapshot(&[
            ("w1:p1", "t1", "claude", AgentStatus::Idle),
            ("w1:p2", "t1", "codex", AgentStatus::Blocked),
            ("w1:p3", "t1", "agy", AgentStatus::Idle),
        ]);
        let live: HashSet<String> = ["w1:p1", "w1:p2", "w1:p3"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        shell
            .boss_ledger
            .set_boss_from_split_steer("t1", "w1:p1", "w1:p3", &live, Some(&snap))
            .unwrap();
        shell.boss_ledger.record_worker_from_split_picker(
            "t1",
            "w1:p1",
            "w1:p2",
            true,
            &live,
            Some(&snap),
        );
        let _ = shell.boss_ledger.mutate_ledger(|lg| {
            lg.goals.insert(
                "w1:p2".to_owned(),
                GoalEntry {
                    goal: "publish".to_owned(),
                    state: "needs_user".to_owned(),
                    ..Default::default()
                },
            );
            true
        });
        shell.boss_ledger.reconcile(&snap);

        let rect1 = Rect::new(0, 0, 42, 10);
        let rect2 = Rect::new(42, 0, 42, 10);
        let rect3 = Rect::new(84, 0, 14, 10);
        let mut frame = FrameData {
            width: 98,
            height: 10,
            cells: vec![empty_cell(); 980],
            cursor: None,
            hyperlinks: Vec::new(),
            graphics: Vec::new(),
        };
        for (r, title) in [
            (rect1, Some(" claude ")),
            (rect2, Some(" codex ")),
            (rect3, Some(" agy ")),
        ] {
            let sub = make_border_frame(98, 10, r, title);
            for x in r.x..r.right() {
                frame.cells[usize::from(x)] = sub.cells[usize::from(x)].clone();
            }
        }
        shell.hits.panes = vec![
            make_hit("w1:p1", rect1, Rect::new(1, 1, 40, 8)),
            make_hit("w1:p2", rect2, Rect::new(43, 1, 40, 8)),
            make_hit("w1:p3", rect3, Rect::new(85, 1, 12, 8)),
        ];

        let mut occ = crate::kitty_graphics::surface::Occlusion::default();
        shell.render_pane_role_tags(&mut frame, &mut occ);
        let top = row_string(&frame, 0);
        assert!(top.contains(" claude "), "title overwritten: {top}");
        assert!(top.contains(" ◎ orchestrator "), "boss tag missing: {top}");
        assert!(top.contains(" codex "), "worker title overwritten: {top}");
        assert!(
            top.contains(" └ worker · needs you "),
            "worker needs-you tag missing: {top}"
        );
        assert!(top.contains(" agy "), "narrow title overwritten: {top}");
        assert!(top.contains(" ⇄ "), "narrow compact tag missing: {top}");

        // Borderless pane (inner_rect.y == rect.y): MUST NEVER overwrite pane text row 0!
        let mut borderless = make_border_frame(40, 5, Rect::new(0, 0, 40, 5), Some("PROMPT> "));
        shell.hits.panes = vec![make_hit(
            "w1:p1",
            Rect::new(0, 0, 40, 5),
            Rect::new(0, 0, 40, 5),
        )];
        shell.render_pane_role_tags(&mut borderless, &mut occ);
        assert!(
            !row_string(&borderless, 0).contains("◎ orchestrator"),
            "must never draw over borderless pane row 0"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn borderless_panes_get_a_role_row_only_while_the_tab_has_roles() {
        let dir = std::env::temp_dir().join(format!("nucleon-role-row-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut config = crate::config::Config::default();
        config.ui.pane_outer_borders = false;
        config.ui.hide_tab_bar_when_single_tab = true;
        let mut shell = ClientShellState::new(ClientShellConfig::from_config(&config));
        shell.boss_ledger = BossLedgerCache::with_dir(dir.clone());
        let snap = test_snapshot(&[
            ("w1:p1", "t1", "claude", AgentStatus::Idle),
            ("w1:p2", "t1", "agy", AgentStatus::Idle),
        ]);
        shell.snapshot = Some(Box::new(snap.clone()));
        let full = shell.surface_size(120, 30).rows;
        assert!(!shell.tick_role_bar());

        let live: HashSet<String> = ["w1:p1", "w1:p2"].into_iter().map(str::to_owned).collect();
        shell
            .boss_ledger
            .set_boss_from_split_steer("t1", "w1:p1", "w1:p2", &live, Some(&snap))
            .unwrap();
        assert!(shell.tick_role_bar(), "a new role must resize the panes");
        assert!(
            !shell.tick_role_bar(),
            "an unchanged row must not resize again"
        );
        assert_eq!(shell.surface_size(120, 30).rows, full - 1);

        // Switching to a sibling tab without roles keeps the 1-row role bar steady
        // so moving across split/orchestrator tabs never fires SIGWINCH on every pane.
        let mut other_tab = snap.clone();
        other_tab.focused_tab_id = Some("t2".into());
        let mut sibling_pane = other_tab.panes[0].clone();
        sibling_pane.pane_id = "w1:p3".into();
        sibling_pane.tab_id = "t2".into();
        other_tab.panes.push(sibling_pane);
        shell.snapshot = Some(Box::new(other_tab));
        assert!(
            !shell.tick_role_bar(),
            "switching to another tab must not toggle surface height and trigger SIGWINCH"
        );
        assert_eq!(shell.surface_size(120, 30).rows, full - 1);
        shell.snapshot = Some(Box::new(snap.clone()));

        let mut frame = make_border_frame(84, 6, Rect::new(0, 5, 84, 1), None);
        frame.cells[84 + 42].symbol = "│".into();
        shell.hits.panes = vec![
            make_hit("w1:p1", Rect::new(0, 1, 42, 5), Rect::new(0, 1, 42, 5)),
            make_hit("w1:p2", Rect::new(42, 1, 42, 5), Rect::new(43, 1, 41, 5)),
        ];
        shell.render_role_bar(&mut frame, Rect::new(0, 0, 84, 1));
        let row = row_string(&frame, 0);
        assert!(row.starts_with(" ◎ orchestrator "), "{row}");
        assert!(row.contains("│ ⇄ steered"), "{row}");
        assert!(!row_string(&frame, 1).contains("orchestrator"));

        // Outer borders already have a row for the tag.
        shell.config.pane_outer_borders = true;
        assert!(shell.tick_role_bar());
        assert_eq!(shell.surface_size(120, 30).rows, full);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pane_menu_makes_swaps_and_clears_the_orchestrator() {
        use super::super::state::{ClientContextMenuAction as Action, PaneOrchestratorMenu};
        let dir = std::env::temp_dir().join(format!("nucleon-role-menu-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut shell = ClientShellState::new(ClientShellConfig::from_config(
            &crate::config::Config::default(),
        ));
        shell.boss_ledger = BossLedgerCache::with_dir(dir.clone());
        shell.snapshot = Some(Box::new(test_snapshot(&[
            ("w1:p1", "t1", "claude", AgentStatus::Idle),
            ("w1:p2", "t1", "agy", AgentStatus::Idle),
            ("w1:p3", "t1", "deepseek", AgentStatus::Idle),
        ])));
        let pick = |shell: &mut ClientShellState, pane: &str, label: &str, action: Action| {
            shell.open_pane_context_menu(pane.to_owned(), 1, 1);
            let Some(super::super::state::ClientShellOverlay::ContextMenu(menu)) = &shell.overlay
            else {
                panic!("pane menu did not open");
            };
            let roles = menu
                .items()
                .iter()
                .position(|item| item.action == Action::Orchestration)
                .expect("role controls");
            shell.activate_context_menu_item(roles, &mut Default::default());
            let Some(super::super::state::ClientShellOverlay::ContextMenu(menu)) = &shell.overlay
            else {
                panic!("orchestration menu did not open");
            };
            let index = menu
                .items()
                .iter()
                .position(|item| item.action == action)
                .unwrap_or_else(|| panic!("{label} missing"));
            assert_eq!(menu.items()[index].label, label);
            shell.activate_context_menu_item(index, &mut Default::default());
        };
        let kind = |shell: &ClientShellState, pane: &str| {
            shell.boss_ledger.badge_for(pane).map(|badge| badge.kind)
        };

        pick(
            &mut shell,
            "w1:p1",
            "Make orchestrator",
            Action::PaneSetOrchestrator,
        );
        assert_eq!(kind(&shell, "w1:p1"), Some(PaneRoleKind::Boss));
        assert_eq!(kind(&shell, "w1:p2"), Some(PaneRoleKind::Steered));
        pick(
            &mut shell,
            "w1:p1",
            "Swap orchestrator",
            Action::PaneSwapOrchestrator,
        );
        assert_eq!(kind(&shell, "w1:p2"), Some(PaneRoleKind::Boss));
        assert_eq!(kind(&shell, "w1:p1"), Some(PaneRoleKind::Steered));
        pick(
            &mut shell,
            "w1:p1",
            "Swap orchestrator to here",
            Action::PaneSetOrchestrator,
        );
        assert_eq!(kind(&shell, "w1:p1"), Some(PaneRoleKind::Boss));
        assert!(shell.boss_ledger.acts_for_user("w1:p1"));
        // An agent's own claim is not the user's choice until they confirm it here.
        let _ = shell.boss_ledger.mutate_ledger(|ledger| {
            ledger.boss_by_tab.get_mut("t1").unwrap().set_by = "claim".into();
            true
        });
        assert!(!shell.boss_ledger.acts_for_user("w1:p1"));
        pick(
            &mut shell,
            "w1:p1",
            "Let it act for me",
            Action::PaneSetOrchestrator,
        );
        assert!(shell.boss_ledger.acts_for_user("w1:p1"));
        pick(
            &mut shell,
            "w1:p1",
            "Clear orchestrator",
            Action::PaneClearOrchestrator,
        );
        assert_eq!(kind(&shell, "w1:p1"), None);
        assert_eq!(kind(&shell, "w1:p2"), None);

        // DeepSeek may be directed but never offered the role.
        shell.open_pane_context_menu("w1:p3".to_owned(), 1, 1);
        assert!(matches!(
            &shell.overlay,
            Some(super::super::state::ClientShellOverlay::ContextMenu(menu))
                if matches!(&menu.target, super::super::state::ClientContextMenuTarget::Pane {
                    orchestrator: PaneOrchestratorMenu::Hidden, ..
                })
        ));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn deepseek_cannot_hold_boss_badge_and_forged_tokens_are_ignored() {
        let dir = std::env::temp_dir().join(format!("nucleon-boss-ds-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut cache = BossLedgerCache::with_dir(dir.clone());
        let mut snap = test_snapshot(&[
            ("w1:p1", "t1", "deepseek", AgentStatus::Idle),
            ("w1:p2", "t1", "claude", AgentStatus::Idle),
        ]);
        snap.agents[1]
            .tokens
            .push(("orch_role".into(), "boss".into()));
        let _ = cache.mutate_ledger(|lg| {
            lg.boss_by_tab.insert(
                "t1".into(),
                BossEntry {
                    pane_id: "w1:p1".into(),
                    set_by: "claim".into(),
                    steered_panes: vec![],
                    updated_at: 1,
                },
            );
            true
        });
        cache.reconcile(&snap);
        assert_eq!(cache.badge_for("w1:p1"), None);
        assert_eq!(cache.badge_for("w1:p2"), None);
        assert_eq!(cache.live_boss_for_tab("t1"), None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn esc_key_in_pane_pauses_open_goal_and_still_forwards_esc() {
        use crossterm::event::{KeyCode, KeyModifiers};
        let dir = std::env::temp_dir().join(format!("nucleon-boss-esc-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut shell = ClientShellState::new(ClientShellConfig::from_config(
            &crate::config::Config::default(),
        ));
        shell.boss_ledger = BossLedgerCache::with_dir(dir.clone());
        let snap = test_snapshot(&[("w1:p1", "t1", "claude", AgentStatus::Working)]);
        let _ = shell.boss_ledger.mutate_ledger(|lg| {
            lg.goals.insert(
                "w1:p1".into(),
                GoalEntry {
                    goal: "finish job".into(),
                    state: "open".into(),
                    last_transcript_offset: 4096,
                    last_workspace_hash: "abc123".into(),
                    ..Default::default()
                },
            );
            true
        });
        shell.set_snapshot(Box::new(snap));
        assert!(shell.boss_ledger.has_open_goal("w1:p1"));

        let mut outcome = ClientShellInput::default();
        let esc = crate::input::TerminalKey::new(KeyCode::Esc, KeyModifiers::NONE);
        shell.handle_key(esc, &mut outcome);

        assert!(!shell.boss_ledger.has_open_goal("w1:p1"));
        let persisted = read_ledger_file(&dir.join("ledger.json")).unwrap();
        assert_eq!(persisted.goals["w1:p1"].state, "paused");
        assert_eq!(persisted.goals["w1:p1"].last_transcript_offset, 4096);
        assert_eq!(persisted.goals["w1:p1"].last_workspace_hash, "abc123");
        // Verify Esc was STILL forwarded to the pane!
        assert!(
            !outcome.actions.is_empty(),
            "Esc key must still be forwarded to the pane"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sidebar_menu_moves_boss_and_shows_recent_approvals() {
        let dir = std::env::temp_dir().join(format!("nucleon-boss-menu-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut cache = BossLedgerCache::with_dir(dir.clone());
        let snap = test_snapshot(&[
            ("w1:p1", "t1", "claude", AgentStatus::Idle),
            ("w1:p2", "t1", "codex", AgentStatus::Idle),
        ]);
        let live: HashSet<String> = ["w1:p1", "w1:p2"].into_iter().map(str::to_owned).collect();

        // First set w1:p1 as boss via split steer
        cache
            .set_boss_from_split_steer("t1", "w1:p1", "w1:p2", &live, Some(&snap))
            .unwrap();
        // Second split-steer attempt while w1:p1 is alive MUST fail
        assert!(cache
            .set_boss_from_split_steer("t1", "w1:p2", "w1:p1", &live, Some(&snap))
            .is_err());
        // Sidebar user menu CAN move boss to w1:p2
        let moved_from = cache.set_boss_by_user("t1", "w1:p2", Some(&snap));
        assert_eq!(moved_from.as_deref(), Some("w1:p1"));
        assert_eq!(cache.live_boss_for_tab("t1"), Some("w1:p2"));

        // Recent approvals footer reads 0600 approvals.jsonl
        fs::write(
            dir.join("approvals.jsonl"),
            "{\"ts\":61920,\"boss\":\"w1:p2\",\"pane\":\"w1:p1\",\"choice\":\"approve_once\",\"reason\":\"cargo test\",\"prompt\":\"Allow?\"}\n",
        )
        .unwrap();
        let lines = cache.recent_approval_lines("w1:p2", &live, 3);
        assert_eq!(lines.len(), 1);
        assert!(
            lines[0].contains("17:12 w1:p1 ✓once cargo test"),
            "{}",
            lines[0]
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
