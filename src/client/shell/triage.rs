//! Client-local session triage: lightweight Now / Next / Later lanes, sticky
//! "done / ready" tracking (so clicking a finished agent doesn't immediately
//! erase its tick and send it to the bottom), and optional manual status tags
//! (`review` / `waiting`), persisted to `~/.local/state/herdr/triage.json` and
//! mirrored via pane metadata tokens.
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::api::schema::AgentStatus;
use crate::protocol::{ClientShellAgent, ClientShellSnapshot};

use super::ClientEndpointId;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum AgentLane {
    #[default]
    // Legacy "done" lane aliases to Now.
    #[serde(alias = "done")]
    Now,
    Next,
    Later,
}

impl AgentLane {
    pub(super) fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "now" => Some(Self::Now),
            "next" => Some(Self::Next),
            "later" => Some(Self::Later),
            _ => None,
        }
    }

    pub(super) fn as_token(self) -> Option<&'static str> {
        match self {
            Self::Now => None,
            Self::Next => Some("next"),
            Self::Later => Some("later"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum ManualStatus {
    Review,
    Waiting,
}

impl ManualStatus {
    pub(super) fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "review" => Some(Self::Review),
            "waiting" => Some(Self::Waiting),
            _ => None,
        }
    }

    pub(super) fn as_token(self) -> &'static str {
        match self {
            Self::Review => "review",
            Self::Waiting => "waiting",
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Review => "review",
            Self::Waiting => "waiting",
        }
    }
}

pub(super) const MAX_DESKS: usize = 9;
pub(super) const DEFAULT_DESK_ID: &str = "main";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Desk {
    pub(super) id: String,
    pub(super) name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) last_endpoint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) last_pane_id: Option<String>,
}

fn default_desks() -> Vec<Desk> {
    vec![Desk {
        id: DEFAULT_DESK_ID.into(),
        name: "Main".into(),
        last_endpoint: None,
        last_pane_id: None,
    }]
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct TriageEntry {
    #[serde(default)]
    pub(super) lane: AgentLane,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) status: Option<ManualStatus>,
    /// Sticky done/ready latch: set when an agent finishes a turn so clicking
    /// to inspect it keeps its green tick and position until you reply or
    /// explicitly mark it handled / move it away.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) ready: bool,
    /// Name the user gave this session. Replaces the auto title in the list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) name: Option<String>,
    /// Optional note the user left on this session (shown under the session
    /// header in the sidebar; hover to view the full note).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) note: Option<String>,
    /// You have looked at this finished session and moved on. It stays in
    /// its lane, below the sessions that still want you, marked "seen".
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) seen: bool,
    /// Day (since 1970) the session was last live. Only used to prune
    /// flag-only entries of sessions that have gone (see `prune_stale`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) live_day: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) desk: Option<String>,
}

/// Flag-only entries of sessions not live for this many days are dropped.
const STALE_DAYS: u32 = 7;

/// Hold a newly-seen session's `Done` sort position briefly so clicking through
/// finished tabs never teleports rows out from under your cursor.
pub(super) const SEEN_SORT_HOLD: Duration = Duration::from_secs(20);
/// Hold relative sidebar row order briefly while actively stepping with Option+Up/Down
/// so transient status/recency updates never make rows jump or ping-pong mid-navigation.
pub(super) const NAV_SORT_FREEZE: Duration = Duration::from_millis(2500);

impl TriageEntry {
    /// Only automatic flags (done / seen): nothing the user chose.
    fn is_flag_only(&self) -> bool {
        self.lane == AgentLane::Now
            && self.status.is_none()
            && self.name.is_none()
            && self.note.is_none()
            && self.desk.is_none()
    }

    fn is_default(&self) -> bool {
        self.lane == AgentLane::Now
            && self.status.is_none()
            && !self.ready
            && self.name.is_none()
            && self.note.is_none()
            && !self.seen
            && self.desk.is_none()
    }
}

/// A pane's display status, and whether it reads as "seen", "background", or "testing".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct RowState {
    pub(super) status: AgentStatus,
    pub(super) seen: bool,
    pub(super) background: bool,
    pub(super) testing: bool,
    /// Temporarily keep this newly-seen row in the `Done` sort bucket so clicking
    /// away from a finished session doesn't instantly teleport rows under your cursor.
    pub(super) hold_done_rank: bool,
}

impl RowState {
    pub(super) fn group(self) -> u8 {
        if self.hold_done_rank {
            1
        } else if self.testing {
            2
        } else {
            TriageState::status_group(self.status, self.seen, self.background)
        }
    }

    /// Which pane speaks for a split session (lower wins): one that needs you, then
    /// running tests or active work, and only then finished panes.
    fn session_rank(self) -> u8 {
        match self.status {
            AgentStatus::Blocked => 0,
            _ if self.testing => 1,
            AgentStatus::Working if self.background => 3,
            AgentStatus::Working => 2,
            _ => self.group().saturating_add(4),
        }
    }

    pub(super) fn sort_status(self) -> AgentStatus {
        if self.hold_done_rank {
            AgentStatus::Done
        } else {
            self.status
        }
    }
}

fn is_zero_u64(value: &u64) -> bool {
    *value == 0
}

#[derive(Clone, Debug)]
enum DeskMutation {
    Create(Desk),
    Rename { id: String, name: String },
    Delete(String),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct TriageState {
    #[serde(default)]
    pub(super) items: HashMap<String, TriageEntry>,
    #[serde(default)]
    pub(super) later_collapsed: bool,
    #[serde(default = "default_desks")]
    pub(super) desks: Vec<Desk>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) active_desk_id: Option<String>,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub(super) next_desk_seq: u64,
    #[serde(skip)]
    pending_desk_ops: Vec<DeskMutation>,
    #[serde(skip)]
    last_created_desk_id: Option<String>,
    /// Finished panes in the tab you are looking at now: (endpoint, tab, key,
    /// fallback). A split tab can hold more than one. When you move to another
    /// tab, they are marked seen.
    #[serde(skip)]
    viewing_done: Vec<(String, String, String, String)>,
    #[serde(skip)]
    last_status: HashMap<String, AgentStatus>,
    #[serde(skip)]
    dismissed_done_seq: HashMap<String, u64>,
    /// Deadline until which a newly-seen session keeps its `Done` sort slot so
    /// clicking between tabs never shuffles the sidebar under your cursor.
    #[serde(skip)]
    seen_sort_hold: HashMap<String, Instant>,
    /// Temporary relative row order snapshot captured during Option+Up/Down stepping
    /// so background status/recency jitter cannot shuffle rows under the cursor.
    #[serde(skip)]
    nav_order_freeze: Option<(Vec<(ClientEndpointId, String)>, Instant)>,
}

impl Default for TriageState {
    fn default() -> Self {
        Self {
            items: HashMap::new(),
            later_collapsed: false,
            desks: default_desks(),
            active_desk_id: None,
            next_desk_seq: 0,
            pending_desk_ops: Vec::new(),
            last_created_desk_id: None,
            viewing_done: Vec::new(),
            last_status: HashMap::new(),
            dismissed_done_seq: HashMap::new(),
            seen_sort_hold: HashMap::new(),
            nav_order_freeze: None,
        }
    }
}

fn is_invisible_or_bidi(ch: char) -> bool {
    matches!(
        ch,
        '\u{00AD}'
            | '\u{061C}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}'
            | '\u{FEFF}'
    )
}

fn sanitize_desk_text(raw: &str) -> String {
    let cleaned = raw
        .chars()
        .map(|ch| {
            if matches!(ch, '\r' | '\n' | '\t') {
                ' '
            } else if ch.is_control() || is_invisible_or_bidi(ch) {
                '\0'
            } else {
                ch
            }
        })
        .filter(|ch| *ch != '\0')
        .collect::<String>();
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let capped = collapsed.chars().take(20).collect::<String>();
    capped.trim().to_owned()
}

impl TriageState {
    pub(super) fn load() -> Self {
        if cfg!(test) {
            return Self::default();
        }
        let Some(path) = state_path() else {
            return Self::default();
        };
        let Ok(content) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        let mut state: Self = serde_json::from_str(&content).unwrap_or_default();
        let desks_changed = state.ensure_desks_valid();
        if state.prune_stale(today()) || desks_changed {
            state.save();
        }
        state
    }

    pub(super) fn ensure_desks_valid(&mut self) -> bool {
        let before_desks = self.desks.clone();
        let before_active = self.active_desk_id.clone();
        let mut seen = std::collections::HashSet::<String>::new();
        let mut cleaned = Vec::new();
        for mut desk in std::mem::take(&mut self.desks) {
            let id = desk.id.trim().to_owned();
            if id.is_empty() || !seen.insert(id.clone()) {
                continue;
            }
            desk.id = id;
            let name = sanitize_desk_text(&desk.name);
            if name.is_empty() {
                desk.name = if desk.id == DEFAULT_DESK_ID {
                    "Main".to_owned()
                } else {
                    format!("Desk {}", cleaned.len() + 1)
                };
            } else {
                desk.name = name;
            }
            cleaned.push(desk);
            if cleaned.len() >= MAX_DESKS {
                break;
            }
        }
        if cleaned.is_empty() {
            cleaned = default_desks();
        }
        self.desks = cleaned;
        let valid_active = self
            .active_desk_id
            .as_deref()
            .is_some_and(|id| self.desks.iter().any(|desk| desk.id == id));
        if !valid_active {
            self.active_desk_id = None;
        }
        self.desks != before_desks || self.active_desk_id != before_active
    }

    pub(super) fn desks(&self) -> &[Desk] {
        &self.desks
    }

    pub(super) fn default_desk_id(&self) -> &str {
        self.desks
            .first()
            .map(|desk| desk.id.as_str())
            .unwrap_or(DEFAULT_DESK_ID)
    }

    pub(super) fn active_desk_id(&self) -> &str {
        self.active_desk_id
            .as_deref()
            .filter(|id| self.desks.iter().any(|desk| desk.id == *id))
            .unwrap_or_else(|| self.default_desk_id())
    }

    pub(super) fn active_desk_index(&self) -> usize {
        let active = self.active_desk_id();
        self.desks
            .iter()
            .position(|desk| desk.id == active)
            .unwrap_or(0)
    }

    pub(super) fn active_desk(&self) -> &Desk {
        let index = self.active_desk_index();
        self.desks
            .get(index)
            .or_else(|| self.desks.first())
            .expect("TriageState always has a default desk")
    }

    pub(super) fn desk_for_agent(
        &self,
        endpoint_id: &ClientEndpointId,
        agent: &ClientShellAgent,
    ) -> &str {
        let entry = self.resolve(endpoint_id, agent);
        let candidate = entry
            .desk
            .as_deref()
            .or_else(|| token_value(&agent.tokens, "triage_desk"))
            .map(str::trim)
            .filter(|id| !id.is_empty());
        if let Some(id) = candidate {
            if let Some(desk) = self.desks.iter().find(|desk| desk.id == id) {
                return desk.id.as_str();
            }
        }
        self.default_desk_id()
    }

    pub(super) fn matches_active_desk(
        &self,
        endpoint_id: &ClientEndpointId,
        agent: &ClientShellAgent,
    ) -> bool {
        self.desk_for_agent(endpoint_id, agent) == self.active_desk_id()
    }

    pub(super) fn desk_for_tab(
        &self,
        endpoint_id: &ClientEndpointId,
        snapshot: &ClientShellSnapshot,
        pane_id: &str,
        merge: bool,
    ) -> &str {
        let lead = super::tab_sessions::lead_pane_id(snapshot, pane_id, merge);
        if let Some(agent) = snapshot.agents.iter().find(|agent| agent.pane_id == lead) {
            return self.desk_for_agent(endpoint_id, agent);
        }
        self.default_desk_id()
    }

    pub(super) fn switch_desk_index(&mut self, index: usize) -> bool {
        let Some(desk) = self.desks.get(index) else {
            return false;
        };
        let id = desk.id.clone();
        self.nav_order_freeze = None;
        self.active_desk_id = Some(id);
        self.save();
        true
    }

    pub(super) fn switch_desk_id(&mut self, id: &str) -> bool {
        let Some(index) = self.desks.iter().position(|desk| desk.id == id) else {
            return false;
        };
        self.switch_desk_index(index)
    }

    pub(super) fn cycle_desk(&mut self, delta: isize) -> bool {
        let len = self.desks.len();
        if len <= 1 {
            return false;
        }
        let current = self.active_desk_index() as isize;
        let next = (current + delta).rem_euclid(len as isize) as usize;
        self.switch_desk_index(next)
    }

    fn next_desk_number(&self) -> u64 {
        let max_existing = self
            .desks
            .iter()
            .filter_map(|desk| desk.id.strip_prefix("desk-")?.parse::<u64>().ok())
            .max()
            .unwrap_or(1);
        self.next_desk_seq
            .max(max_existing.saturating_add(1))
            .max((self.desks.len() as u64).saturating_add(1))
    }

    pub(super) fn create_desk(&mut self, raw_name: &str) -> Option<String> {
        if self.desks.len() >= MAX_DESKS {
            return None;
        }
        let mut name = sanitize_desk_text(raw_name);
        if name.is_empty() {
            name = format!("Desk {}", self.desks.len() + 1);
        }
        let mut number = self.next_desk_number();
        let mut id = format!("desk-{number}");
        while self.desks.iter().any(|desk| desk.id == id) {
            number = number.saturating_add(1);
            id = format!("desk-{number}");
        }
        self.next_desk_seq = number.saturating_add(1);
        let desk = Desk {
            id: id.clone(),
            name,
            last_endpoint: None,
            last_pane_id: None,
        };
        self.desks.push(desk.clone());
        self.pending_desk_ops.push(DeskMutation::Create(desk));
        self.nav_order_freeze = None;
        self.active_desk_id = Some(id.clone());
        self.last_created_desk_id = Some(id);
        self.save();
        self.last_created_desk_id.take()
    }

    pub(super) fn rename_desk(&mut self, desk_id: &str, raw_name: &str) -> bool {
        let name = sanitize_desk_text(raw_name);
        if name.is_empty() {
            return false;
        }
        let Some(desk) = self.desks.iter_mut().find(|desk| desk.id == desk_id) else {
            return false;
        };
        desk.name = name.clone();
        self.pending_desk_ops.push(DeskMutation::Rename {
            id: desk_id.to_owned(),
            name,
        });
        self.save();
        true
    }

    pub(super) fn delete_desk(&mut self, desk_id: &str) -> bool {
        if self.desks.len() <= 1 {
            return false;
        }
        let Some(index) = self.desks.iter().position(|desk| desk.id == desk_id) else {
            return false;
        };
        self.desks.remove(index);
        let fallback_id = self.desks[0].id.clone();
        for entry in self.items.values_mut() {
            if entry.desk.as_deref() == Some(desk_id) {
                entry.desk = None;
            }
        }
        if self.active_desk_id.as_deref() == Some(desk_id) {
            self.active_desk_id = Some(fallback_id);
        }
        self.nav_order_freeze = None;
        self.pending_desk_ops
            .push(DeskMutation::Delete(desk_id.to_owned()));
        self.save();
        true
    }

    pub(super) fn set_desk(&mut self, key: String, fallback: String, desk_id: &str) -> TriageEntry {
        let mut entry = self
            .items
            .remove(&fallback)
            .or_else(|| self.items.get(&key).cloned())
            .unwrap_or_default();
        // Record even explicit moves to the default desk so they immediately
        // override a stale server `triage_desk` token (including offline hosts)
        // until the server confirms the token has been cleared.
        entry.desk = Some(desk_id.to_owned());
        if entry.is_default() {
            self.items.remove(&key);
        } else {
            self.items.insert(key, entry.clone());
        }
        self.save();
        entry
    }

    pub(super) fn record_desk_focus(
        &mut self,
        desk_id: &str,
        endpoint_id: &ClientEndpointId,
        pane_id: &str,
    ) {
        if let Some(desk) = self.desks.iter_mut().find(|desk| desk.id == desk_id) {
            desk.last_endpoint = Some(match endpoint_id {
                ClientEndpointId::Local => "local".to_owned(),
                ClientEndpointId::Ssh(id) => id.as_str().to_owned(),
            });
            desk.last_pane_id = Some(pane_id.to_owned());
        }
    }

    pub(super) fn desk_last_focus(&self, desk_id: &str) -> Option<(ClientEndpointId, String)> {
        let desk = self.desks.iter().find(|desk| desk.id == desk_id)?;
        let endpoint = match desk.last_endpoint.as_deref()? {
            "local" => ClientEndpointId::Local,
            id => ClientEndpointId::Ssh(crate::client::endpoint::ProfileId::parse(id).ok()?),
        };
        let pane_id = desk.last_pane_id.as_deref().filter(|id| !id.is_empty())?;
        Some((endpoint, pane_id.to_owned()))
    }

    /// Drop flag-only entries (a done or seen flag) of sessions that have not
    /// been live for `STALE_DAYS`. Names, lanes, tags and manual order are
    /// kept, so a machine that is offline for a while loses nothing you chose.
    /// An entry without a recorded day starts its count now.
    pub(super) fn prune_stale(&mut self, today: u32) -> bool {
        let mut changed = false;
        self.items.retain(|_, entry| {
            if !entry.is_flag_only() {
                return true;
            }
            match entry.live_day {
                None => {
                    entry.live_day = Some(today);
                    changed = true;
                    true
                }
                Some(day) if today.saturating_sub(day) > STALE_DAYS => {
                    changed = true;
                    false
                }
                Some(_) => true,
            }
        });
        changed
    }

    pub(super) fn merge_desks_with_disk(&mut self, mut disk: TriageState) -> TriageState {
        disk.ensure_desks_valid();
        let disk_seq = disk.next_desk_seq;
        let mut merged = disk.desks;
        let mut seq = self.next_desk_seq.max(disk_seq);
        for op in self.pending_desk_ops.drain(..) {
            match op {
                DeskMutation::Create(mut desk) => {
                    if merged.len() >= MAX_DESKS {
                        if self.active_desk_id.as_deref() == Some(desk.id.as_str()) {
                            self.active_desk_id = None;
                        }
                        self.last_created_desk_id = None;
                        continue;
                    }
                    let id_below_disk_seq = desk
                        .id
                        .strip_prefix("desk-")
                        .and_then(|s| s.parse::<u64>().ok())
                        .is_some_and(|n| n < disk_seq);
                    if merged.iter().any(|existing| existing.id == desk.id) || id_below_disk_seq {
                        let old_id = desk.id.clone();
                        let max_existing = merged
                            .iter()
                            .filter_map(|d| d.id.strip_prefix("desk-")?.parse::<u64>().ok())
                            .max()
                            .unwrap_or(1);
                        let mut number = seq.max(max_existing.saturating_add(1));
                        let mut new_id = format!("desk-{number}");
                        while merged.iter().any(|d| d.id == new_id) {
                            number = number.saturating_add(1);
                            new_id = format!("desk-{number}");
                        }
                        seq = seq.max(number.saturating_add(1));
                        desk.id = new_id.clone();
                        if self.active_desk_id.as_deref() == Some(old_id.as_str()) {
                            self.active_desk_id = Some(new_id);
                        }
                    }
                    self.last_created_desk_id = Some(desk.id.clone());
                    merged.push(desk);
                }
                DeskMutation::Rename { id, name } => {
                    if let Some(existing) = merged.iter_mut().find(|desk| desk.id == id) {
                        existing.name = name;
                    }
                }
                DeskMutation::Delete(id) => {
                    if merged.len() > 1 {
                        merged.retain(|desk| desk.id != id);
                    }
                }
            }
        }
        // Preserve per-desk last-focus memory from our in-memory desks when present.
        for desk in &mut merged {
            if let Some(local) = self.desks.iter().find(|d| d.id == desk.id) {
                if local.last_pane_id.is_some() {
                    desk.last_endpoint = local.last_endpoint.clone();
                    desk.last_pane_id = local.last_pane_id.clone();
                }
            }
        }
        self.next_desk_seq = seq;
        self.desks = merged;
        self.ensure_desks_valid();
        let mut to_write = self.clone();
        to_write.next_desk_seq = seq;
        to_write
    }

    pub(super) fn save(&mut self) {
        if cfg!(test) {
            return;
        }
        let Some(path) = state_path() else {
            self.pending_desk_ops.clear();
            return;
        };
        let Some(parent) = path.parent() else {
            self.pending_desk_ops.clear();
            return;
        };
        if std::fs::create_dir_all(parent).is_err() {
            self.pending_desk_ops.clear();
            return;
        }
        // Merge by desk ID against disk so a second open client switching desks
        // or saving lane/seen changes never erases another client's desks or
        // rolls back `next_desk_seq`.
        let to_write = if let Ok(existing) = std::fs::read_to_string(&path) {
            if let Ok(disk) = serde_json::from_str::<TriageState>(&existing) {
                self.merge_desks_with_disk(disk)
            } else {
                self.pending_desk_ops.clear();
                self.clone()
            }
        } else {
            self.pending_desk_ops.clear();
            self.clone()
        };
        let Ok(bytes) = serde_json::to_vec_pretty(&to_write) else {
            return;
        };
        let tmp = path.with_extension(format!("json.tmp-{}", std::process::id()));
        if std::fs::write(&tmp, bytes).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }

    pub(super) fn key_for(endpoint_id: &ClientEndpointId, agent: &ClientShellAgent) -> String {
        if let Some(session_key) = token_value(&agent.tokens, "session_key") {
            if !session_key.is_empty() {
                return format!("session:{session_key}");
            }
        }
        let host = match endpoint_id {
            ClientEndpointId::Local => "local",
            ClientEndpointId::Ssh(id) => id.as_str(),
        };
        format!("pane:{host}:{}", agent.pane_id)
    }

    pub(super) fn fallback_key(endpoint_id: &ClientEndpointId, pane_id: &str) -> String {
        let host = match endpoint_id {
            ClientEndpointId::Local => "local",
            ClientEndpointId::Ssh(id) => id.as_str(),
        };
        format!("pane:{host}:{pane_id}")
    }

    /// Observe agent transitions from incoming snapshots:
    /// - When an agent reaches `Done` (or finishes `Working -> Idle` while focused),
    ///   latch `ready = true` so clicking to read it keeps its tick & position.
    /// - When an agent starts `Working` again, automatically clear `ready = false`.
    pub(super) fn observe_snapshot(
        &mut self,
        endpoint_id: &ClientEndpointId,
        snapshot: &ClientShellSnapshot,
        active: bool,
    ) {
        self.observe_agents(endpoint_id, &snapshot.agents);
        self.observe_viewing(endpoint_id, &snapshot.agents, active);
    }

    /// Mark a finished session seen once you have looked at it and moved on.
    /// Replying to it first (it starts working) leaves it unmarked.
    pub(super) fn observe_viewing(
        &mut self,
        endpoint_id: &ClientEndpointId,
        agents: &[ClientShellAgent],
        active: bool,
    ) {
        let endpoint = endpoint_label(endpoint_id);
        let focused = agents
            .iter()
            .find(|agent| active && agent.focused && agent.agent.is_some());
        let focused_tab = focused.map(|agent| agent.tab_id.clone());
        let mut dirty = false;
        let viewing = std::mem::take(&mut self.viewing_done);
        for (viewed_endpoint, tab, key, fallback) in viewing {
            if viewed_endpoint != endpoint || focused_tab.as_deref() == Some(tab.as_str()) {
                self.viewing_done
                    .push((viewed_endpoint, tab, key, fallback));
                continue;
            }
            if let Some(agent) = agents
                .iter()
                .find(|agent| Self::key_for(endpoint_id, agent) == key)
            {
                if matches!(agent.agent_status, AgentStatus::Idle | AgentStatus::Done) {
                    self.dismissed_done_seq
                        .insert(key.clone(), agent.state_change_seq);
                    self.seen_sort_hold
                        .insert(key.clone(), Instant::now() + SEEN_SORT_HOLD);
                    let mut entry = self.resolve(endpoint_id, agent);
                    entry.ready = false;
                    entry.seen = true;
                    self.items.remove(&fallback);
                    self.items.insert(key, entry);
                    dirty = true;
                }
            }
        }
        if dirty {
            self.save();
        }
        if let Some(tab) = &focused_tab {
            // Every finished pane on screen in this tab, not only the focused one.
            for agent in agents
                .iter()
                .filter(|agent| &agent.tab_id == tab && agent.agent.is_some())
            {
                let key = Self::key_for(endpoint_id, agent);
                let fb = Self::fallback_key(endpoint_id, &agent.pane_id);
                let entry = self.resolve(endpoint_id, agent);
                if self.effective_status(endpoint_id, agent, &entry) != AgentStatus::Done {
                    continue;
                }
                if !self
                    .viewing_done
                    .iter()
                    .any(|(e, _, k, _)| *e == endpoint && *k == key)
                {
                    self.viewing_done
                        .push((endpoint.clone(), tab.clone(), key, fb));
                }
            }
        }
        if let Some(focused) = focused {
            // You typed into a parked session (it is working while you look
            // at it): bring it back to Now. In a split tab the lane lives on
            // the first pane, so unpark every pane of the tab.
            if focused.agent_status == AgentStatus::Working {
                for agent in agents
                    .iter()
                    .filter(|agent| agent.tab_id == focused.tab_id && agent.agent.is_some())
                {
                    let entry = self.resolve(endpoint_id, agent);
                    if matches!(entry.lane, AgentLane::Next | AgentLane::Later) {
                        let key = Self::key_for(endpoint_id, agent);
                        let fallback = Self::fallback_key(endpoint_id, &agent.pane_id);
                        self.set_lane(key, fallback, AgentLane::Now);
                    }
                }
            }
        }
    }

    pub(super) fn observe_agents(
        &mut self,
        endpoint_id: &ClientEndpointId,
        agents: &[ClientShellAgent],
    ) {
        let mut dirty = false;
        let day = today();
        for agent in agents {
            if agent.agent.is_none() {
                continue;
            }
            let key = Self::key_for(endpoint_id, agent);
            let fb = Self::fallback_key(endpoint_id, &agent.pane_id);
            let prev = self.last_status.insert(key.clone(), agent.agent_status);
            // Live today: at most one write per session per day.
            // Also normalize explicit default-desk overrides once the server
            // has confirmed `triage_desk` is absent.
            let default_desk = self.default_desk_id().to_owned();
            let server_has_desk = token_value(&agent.tokens, "triage_desk")
                .is_some_and(|desk| !desk.trim().is_empty());
            for candidate in [&key, &fb] {
                if let Some(entry) = self.items.get_mut(candidate) {
                    if entry.live_day != Some(day) {
                        entry.live_day = Some(day);
                        dirty = true;
                    }
                    if !server_has_desk && entry.desk.as_deref() == Some(default_desk.as_str()) {
                        entry.desk = None;
                        dirty = true;
                    }
                }
                if self
                    .items
                    .get(candidate)
                    .is_some_and(TriageEntry::is_default)
                {
                    self.items.remove(candidate);
                    dirty = true;
                }
            }

            if matches!(
                agent.agent_status,
                AgentStatus::Working | AgentStatus::Blocked
            ) {
                self.seen_sort_hold.remove(&key);
                self.seen_sort_hold.remove(&fb);
                // Active again: no longer just "seen".
                for candidate in [&key, &fb] {
                    let clear = self
                        .items
                        .get_mut(candidate)
                        .is_some_and(|entry| std::mem::replace(&mut entry.seen, false));
                    if clear {
                        if self
                            .items
                            .get(candidate)
                            .is_some_and(TriageEntry::is_default)
                        {
                            self.items.remove(candidate);
                        }
                        dirty = true;
                    }
                }
            }
            match agent.agent_status {
                AgentStatus::Working | AgentStatus::Blocked => {
                    self.dismissed_done_seq.remove(&key);
                    if let Some(entry) = self.items.get_mut(&key) {
                        if entry.ready {
                            entry.ready = false;
                            if entry.is_default() {
                                self.items.remove(&key);
                            }
                            dirty = true;
                        }
                    }
                    if let Some(entry) = self.items.get_mut(&fb) {
                        if entry.ready {
                            entry.ready = false;
                            if entry.is_default() {
                                self.items.remove(&fb);
                            }
                            dirty = true;
                        }
                    }
                }
                AgentStatus::Done => {
                    let dismissed = self
                        .dismissed_done_seq
                        .get(&key)
                        .is_some_and(|&seq| seq == agent.state_change_seq);
                    if !dismissed {
                        let mut entry = self.resolve(endpoint_id, agent);
                        if !entry.ready {
                            entry.ready = true;
                            self.items.remove(&fb);
                            self.items.insert(key, entry);
                            dirty = true;
                        }
                    }
                }
                AgentStatus::Idle if prev == Some(AgentStatus::Working) && agent.focused => {
                    // Finished while focused: server marks it Idle immediately,
                    // so latch `ready` here too. Unfocused panes go through the
                    // server's guarded `AgentStatus::Done` transition instead,
                    // preventing transient Working->Idle blips from flashing Done.
                    let mut entry = self.resolve(endpoint_id, agent);
                    if !entry.ready {
                        entry.ready = true;
                        self.items.remove(&fb);
                        self.items.insert(key, entry);
                        dirty = true;
                    }
                }
                _ => {}
            }
        }
        if dirty {
            self.save();
        }
    }

    /// Resolve stored lane + manual status + ready latch for an agent, combining
    /// local state with any server-synced `triage_lane` / `triage_status` tokens.
    pub(super) fn resolve(
        &self,
        endpoint_id: &ClientEndpointId,
        agent: &ClientShellAgent,
    ) -> TriageEntry {
        let primary = Self::key_for(endpoint_id, agent);
        let fallback = Self::fallback_key(endpoint_id, &agent.pane_id);
        if let Some(entry) = self
            .items
            .get(&primary)
            .or_else(|| self.items.get(&fallback))
        {
            let mut entry = entry.clone();
            if entry.desk.is_none() {
                entry.desk = token_value(&agent.tokens, "triage_desk")
                    .map(str::trim)
                    .filter(|desk| !desk.is_empty())
                    .map(str::to_owned);
            }
            return entry;
        }
        let lane = token_value(&agent.tokens, "triage_lane")
            .and_then(AgentLane::parse)
            .unwrap_or(AgentLane::Now);
        let status = token_value(&agent.tokens, "triage_status").and_then(ManualStatus::parse);
        let name = token_value(&agent.tokens, "triage_name")
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned);
        let note = token_value(&agent.tokens, "triage_note")
            .map(str::trim)
            .filter(|note| !note.is_empty())
            .map(str::to_owned);
        let desk = token_value(&agent.tokens, "triage_desk")
            .map(str::trim)
            .filter(|desk| !desk.is_empty())
            .map(str::to_owned);
        TriageEntry {
            lane,
            status,
            ready: false,
            name,
            note,
            seen: false,
            live_day: None,
            desk,
        }
    }

    /// Give a session its own name; `None` or blank goes back to the auto title.
    pub(super) fn set_name(
        &mut self,
        key: String,
        fallback: String,
        base: TriageEntry,
        name: Option<String>,
    ) -> TriageEntry {
        let mut entry = self
            .items
            .remove(&fallback)
            .or_else(|| self.items.get(&key).cloned())
            .unwrap_or(base);
        entry.name = name
            .map(|name| name.trim().to_owned())
            .filter(|name| !name.is_empty());
        if entry.is_default() {
            self.items.remove(&key);
        } else {
            self.items.insert(key, entry.clone());
        }
        self.save();
        entry
    }

    /// Attach a personal note to a session; `None` or blank clears it.
    pub(super) fn set_note(
        &mut self,
        key: String,
        fallback: String,
        base: TriageEntry,
        note: Option<String>,
    ) -> TriageEntry {
        let mut entry = self
            .items
            .remove(&fallback)
            .or_else(|| self.items.get(&key).cloned())
            .unwrap_or(base);
        entry.note = note.and_then(|note| {
            let cleaned = note
                .chars()
                .map(|ch| {
                    if matches!(ch, '\r' | '\n' | '\t') {
                        ' '
                    } else {
                        ch
                    }
                })
                .filter(|ch| !ch.is_control())
                .collect::<String>();
            let trimmed = cleaned.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        });
        if entry.is_default() {
            self.items.remove(&key);
        } else {
            self.items.insert(key, entry.clone());
        }
        self.save();
        entry
    }

    #[cfg(test)]
    pub(super) fn expire_seen_sort_hold(&mut self) {
        self.seen_sort_hold.clear();
    }

    /// Snapshot or extend the temporary Option+Up/Down sort-order freeze.
    pub(super) fn touch_nav_order_freeze(&mut self, order: Vec<(ClientEndpointId, String)>) {
        let deadline = Instant::now() + NAV_SORT_FREEZE;
        match &mut self.nav_order_freeze {
            Some((_, prev_deadline)) if Instant::now() < *prev_deadline => {
                *prev_deadline = deadline;
            }
            slot => {
                *slot = Some((order, deadline));
            }
        }
    }

    pub(super) fn clear_nav_order_freeze(&mut self) {
        self.nav_order_freeze = None;
    }

    pub(super) fn nav_frozen_position(
        &self,
        endpoint_id: &ClientEndpointId,
        pane_id: &str,
    ) -> Option<usize> {
        let (order, deadline) = self.nav_order_freeze.as_ref()?;
        if Instant::now() >= *deadline {
            return None;
        }
        order
            .iter()
            .position(|(ep, pid)| ep == endpoint_id && pid == pane_id)
    }

    /// Effective display status: keeps `Done` sticky across focus/clicks while
    /// `entry.ready` is latched, and honours explicit dismissal for the current
    /// server `state_change_seq`.
    pub(super) fn effective_status(
        &self,
        endpoint_id: &ClientEndpointId,
        agent: &ClientShellAgent,
        entry: &TriageEntry,
    ) -> AgentStatus {
        let key = Self::key_for(endpoint_id, agent);
        match agent.agent_status {
            AgentStatus::Done => {
                let dismissed = self
                    .dismissed_done_seq
                    .get(&key)
                    .is_some_and(|&seq| seq == agent.state_change_seq);
                if dismissed {
                    AgentStatus::Idle
                } else {
                    AgentStatus::Done
                }
            }
            AgentStatus::Idle if entry.ready => AgentStatus::Done,
            other => other,
        }
    }

    /// What a session row shows for one pane. The row and the sort both use it.
    pub(super) fn row_state(
        &self,
        endpoint_id: &ClientEndpointId,
        agent: &ClientShellAgent,
    ) -> RowState {
        let entry = self.resolve(endpoint_id, agent);
        let status = self.effective_status(endpoint_id, agent, &entry);
        let testing = status != AgentStatus::Blocked
            && token_value(&agent.tokens, "activity") == Some("testing");
        let seen = !testing && entry.seen && status == AgentStatus::Idle;
        let key = Self::key_for(endpoint_id, agent);
        let hold_done_rank = seen
            && self
                .seen_sort_hold
                .get(&key)
                .is_some_and(|&until| Instant::now() < until);
        RowState {
            status,
            seen,
            background: !testing
                && status == AgentStatus::Working
                && token_value(&agent.tokens, "activity") == Some("background"),
            testing,
            hold_done_rank,
        }
    }

    /// One state for a session's panes; the first pane wins a tie. A session is
    /// done or seen only once every pane has stopped, so running work wins over those.
    pub(super) fn session_state(
        &self,
        endpoint_id: &ClientEndpointId,
        members: &[&ClientShellAgent],
    ) -> Option<RowState> {
        members
            .iter()
            .map(|agent| self.row_state(endpoint_id, agent))
            .min_by_key(|state| state.session_rank())
    }

    /// Effective display lane: any agent that needs attention (`Blocked`)
    /// surfaces into `Now` automatically so nothing stalls while parked.
    pub(super) fn display_lane(entry: &TriageEntry, status: AgentStatus) -> AgentLane {
        if status == AgentStatus::Blocked {
            AgentLane::Now
        } else {
            entry.lane
        }
    }

    /// Display order inside a lane (lower sorts first):
    /// needs you, done, working, seen, background, then idle.
    pub(super) fn status_group(status: AgentStatus, seen: bool, background: bool) -> u8 {
        match status {
            AgentStatus::Blocked => 0,
            AgentStatus::Done => 1,
            AgentStatus::Working if background => 4,
            AgentStatus::Working => 2,
            AgentStatus::Idle if seen => 3,
            AgentStatus::Idle | AgentStatus::Unknown => 5,
        }
    }

    /// Priority rank inside a lane (higher sorts first).
    pub(super) fn lane_priority(status: AgentStatus, manual: Option<ManualStatus>) -> u8 {
        match (status, manual) {
            (AgentStatus::Blocked, _) => 5,
            (AgentStatus::Done, _) => 4,
            (_, Some(ManualStatus::Review)) => 3,
            (AgentStatus::Working, _) => 2,
            (_, Some(ManualStatus::Waiting)) => 1,
            (AgentStatus::Idle | AgentStatus::Unknown, None) => 0,
        }
    }

    pub(super) fn set_lane(
        &mut self,
        key: String,
        fallback: String,
        lane: AgentLane,
    ) -> TriageEntry {
        self.seen_sort_hold.remove(&key);
        self.seen_sort_hold.remove(&fallback);
        let mut entry = self
            .items
            .remove(&fallback)
            .or_else(|| self.items.get(&key).cloned())
            .unwrap_or_default();
        entry.lane = lane;
        if lane == AgentLane::Later {
            entry.ready = false;
        }
        if entry.is_default() {
            self.items.remove(&key);
        } else {
            self.items.insert(key, entry.clone());
        }
        self.save();
        entry
    }

    pub(super) fn set_status(
        &mut self,
        key: String,
        fallback: String,
        status: Option<ManualStatus>,
    ) -> TriageEntry {
        let mut entry = self
            .items
            .remove(&fallback)
            .or_else(|| self.items.get(&key).cloned())
            .unwrap_or_default();
        entry.status = status;
        if status.is_some() {
            entry.ready = false;
        }
        if entry.is_default() {
            self.items.remove(&key);
        } else {
            self.items.insert(key, entry.clone());
        }
        self.save();
        entry
    }

    /// Explicitly mark a finished ("done / ready") session as handled so it
    /// calmly drops to Idle.
    pub(super) fn mark_handled(
        &mut self,
        key: String,
        fallback: String,
        state_change_seq: u64,
    ) -> TriageEntry {
        self.seen_sort_hold.remove(&key);
        self.seen_sort_hold.remove(&fallback);
        self.dismissed_done_seq
            .insert(key.clone(), state_change_seq);
        let mut entry = self
            .items
            .remove(&fallback)
            .or_else(|| self.items.get(&key).cloned())
            .unwrap_or_default();
        entry.ready = false;
        entry.seen = true;
        if entry.is_default() {
            self.items.remove(&key);
        } else {
            self.items.insert(key, entry.clone());
        }
        self.save();
        entry
    }

    pub(super) fn toggle_later_collapsed(&mut self) {
        self.later_collapsed = !self.later_collapsed;
        self.save();
    }
}

fn today() -> u32 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| (elapsed.as_secs() / 86_400) as u32)
}

fn endpoint_label(endpoint_id: &ClientEndpointId) -> String {
    match endpoint_id {
        ClientEndpointId::Local => "local".to_owned(),
        ClientEndpointId::Ssh(id) => id.as_str().to_owned(),
    }
}

pub(super) fn token_value<'a>(tokens: &'a [(String, String)], name: &str) -> Option<&'a str> {
    tokens
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

fn state_path() -> Option<PathBuf> {
    Some(crate::config::state_dir().join("triage.json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(pane_id: &str, status: AgentStatus, tokens: Vec<(&str, &str)>) -> ClientShellAgent {
        ClientShellAgent {
            pane_id: pane_id.into(),
            workspace_id: "w1".into(),
            tab_id: "w1:t1".into(),
            name: None,
            display_agent: None,
            agent: Some("claude".into()),
            title: None,
            terminal_title: None,
            terminal_title_stripped: None,
            agent_status: status,
            state_change_seq: 1,
            state_labels: vec![],
            tokens: tokens
                .into_iter()
                .map(|(k, v)| (k.into(), v.into()))
                .collect(),
            focused: false,
        }
    }

    #[test]
    fn blocked_agent_surfaces_to_now_without_losing_saved_lane() {
        let mut triage = TriageState::default();
        let a = agent(
            "w1:p1",
            AgentStatus::Blocked,
            vec![("session_key", "abc-123")],
        );
        let key = TriageState::key_for(&ClientEndpointId::Local, &a);
        let fb = TriageState::fallback_key(&ClientEndpointId::Local, &a.pane_id);
        triage.set_lane(key, fb, AgentLane::Later);
        let entry = triage.resolve(&ClientEndpointId::Local, &a);
        assert_eq!(entry.lane, AgentLane::Later);
        assert_eq!(
            TriageState::display_lane(&entry, AgentStatus::Blocked),
            AgentLane::Now
        );
        assert_eq!(
            TriageState::display_lane(&entry, AgentStatus::Idle),
            AgentLane::Later
        );
    }

    #[test]
    fn done_stays_sticky_after_click_until_working_or_handled() {
        let mut triage = TriageState::default();
        // 1. Agent finishes -> Done
        let done_agent = agent("w1:p1", AgentStatus::Done, vec![("session_key", "s1")]);
        triage.observe_agents(&ClientEndpointId::Local, &[done_agent]);
        // 2. User clicks it -> server flips to Idle, but effective_status stays Done!
        let clicked_idle = agent("w1:p1", AgentStatus::Idle, vec![("session_key", "s1")]);
        triage.observe_agents(&ClientEndpointId::Local, &[clicked_idle.clone()]);
        let entry = triage.resolve(&ClientEndpointId::Local, &clicked_idle);
        assert!(entry.ready);
        assert_eq!(
            triage.effective_status(&ClientEndpointId::Local, &clicked_idle, &entry),
            AgentStatus::Done
        );
        // 3. User replies -> Working clears ready latch
        let working = agent("w1:p1", AgentStatus::Working, vec![("session_key", "s1")]);
        triage.observe_agents(&ClientEndpointId::Local, &[working.clone()]);
        let entry = triage.resolve(&ClientEndpointId::Local, &working);
        assert!(!entry.ready);

        // 4. Finishes again -> explicit mark_handled clears it to Idle
        let done2 = agent("w1:p1", AgentStatus::Done, vec![("session_key", "s1")]);
        triage.observe_agents(&ClientEndpointId::Local, &[done2.clone()]);
        let key = TriageState::key_for(&ClientEndpointId::Local, &done2);
        let fb = TriageState::fallback_key(&ClientEndpointId::Local, &done2.pane_id);
        triage.mark_handled(key, fb, done2.state_change_seq);
        let entry = triage.resolve(&ClientEndpointId::Local, &done2);
        assert_eq!(
            triage.effective_status(&ClientEndpointId::Local, &done2, &entry),
            AgentStatus::Idle
        );
    }

    #[test]
    fn resolves_server_synced_tokens_when_absent_locally() {
        let triage = TriageState::default();
        let a = agent(
            "w1:p1",
            AgentStatus::Idle,
            vec![
                ("triage_lane", "next"),
                ("triage_status", "review"),
                ("triage_note", "check webhook retries before merge"),
            ],
        );
        let entry = triage.resolve(&ClientEndpointId::Local, &a);
        assert_eq!(entry.lane, AgentLane::Next);
        assert_eq!(entry.status, Some(ManualStatus::Review));
        assert_eq!(
            entry.note.as_deref(),
            Some("check webhook retries before merge")
        );
    }

    #[test]
    fn note_persists_survives_pruning_and_clears_when_blank() {
        let mut triage = TriageState::default();
        let ep = ClientEndpointId::Local;
        let a = agent("w1:p1", AgentStatus::Idle, vec![("session_key", "s-note")]);
        let key = TriageState::key_for(&ep, &a);
        let fb = TriageState::fallback_key(&ep, &a.pane_id);

        let saved = triage.set_note(
            key.clone(),
            fb.clone(),
            TriageEntry::default(),
            Some("  check rounding\non negative totals\t ".into()),
        );
        assert_eq!(
            saved.note.as_deref(),
            Some("check rounding on negative totals")
        );

        // User notes must never be pruned as stale automatic flags.
        triage.items.get_mut(&key).unwrap().live_day = Some(1);
        assert!(!triage.prune_stale(500));
        assert_eq!(
            triage.resolve(&ep, &a).note.as_deref(),
            Some("check rounding on negative totals")
        );

        // Serde round-trip preserves the note.
        let json = serde_json::to_string(&triage).unwrap();
        let loaded: TriageState = serde_json::from_str(&json).unwrap();
        assert_eq!(
            loaded.resolve(&ep, &a).note.as_deref(),
            Some("check rounding on negative totals")
        );

        // Clearing via whitespace-only note drops the entry when otherwise default.
        let base = triage.resolve(&ep, &a);
        let cleared = triage.set_note(key.clone(), fb, base, Some("   \n\t ".into()));
        assert_eq!(cleared.note, None);
        assert!(!triage.items.contains_key(&key));
    }

    #[test]
    fn blocked_clears_ready_latch_and_unfocused_working_to_idle_does_not_latch() {
        let mut triage = TriageState::default();
        let ep = ClientEndpointId::Local;

        // 1. Unfocused Working -> Idle blip without Done must NOT latch ready.
        let mut a = agent("w1:p1", AgentStatus::Working, vec![("session_key", "s1")]);
        a.focused = false;
        triage.observe_agents(&ep, &[a.clone()]);
        a.agent_status = AgentStatus::Idle;
        triage.observe_agents(&ep, &[a.clone()]);
        assert_eq!(triage.row_state(&ep, &a).status, AgentStatus::Idle);

        // 2. Focused Working -> Idle latches ready (Done), then Blocked clears it
        // so approving a prompt (Blocked -> Idle) does not flash false Done.
        let mut b = agent("w1:p2", AgentStatus::Working, vec![("session_key", "s2")]);
        b.focused = true;
        triage.observe_agents(&ep, &[b.clone()]);
        b.agent_status = AgentStatus::Idle;
        triage.observe_agents(&ep, &[b.clone()]);
        assert_eq!(triage.row_state(&ep, &b).status, AgentStatus::Done);

        b.agent_status = AgentStatus::Blocked;
        triage.observe_agents(&ep, &[b.clone()]);
        assert_eq!(triage.row_state(&ep, &b).status, AgentStatus::Blocked);

        b.agent_status = AgentStatus::Idle;
        triage.observe_agents(&ep, &[b.clone()]);
        assert_eq!(triage.row_state(&ep, &b).status, AgentStatus::Idle);
    }
}

#[cfg(test)]
mod compat_tests {
    use super::*;

    #[test]
    fn pruning_drops_only_old_flags_and_keeps_what_you_chose() {
        let entry = |json: &str| serde_json::from_str::<TriageEntry>(json).unwrap();
        let mut state = TriageState::default();
        state
            .items
            .insert("old-done".into(), entry(r#"{"ready":true,"live_day":100}"#));
        state
            .items
            .insert("old-seen".into(), entry(r#"{"seen":true,"live_day":100}"#));
        state
            .items
            .insert("recent".into(), entry(r#"{"ready":true,"live_day":105}"#));
        state
            .items
            .insert("legacy".into(), entry(r#"{"ready":true}"#));
        state
            .items
            .insert("named".into(), entry(r#"{"name":"Kept","live_day":1}"#));
        state.items.insert(
            "parked".into(),
            entry(r#"{"lane":"later","seen":true,"live_day":1}"#),
        );
        state.items.insert(
            "tagged".into(),
            entry(r#"{"status":"review","live_day":1}"#),
        );

        assert!(state.prune_stale(110));
        let mut kept = state.items.keys().cloned().collect::<Vec<_>>();
        kept.sort();
        assert_eq!(kept, ["legacy", "named", "parked", "recent", "tagged"]);
        // A legacy entry starts its count on the day it is first pruned.
        assert_eq!(state.items["legacy"].live_day, Some(110));
        assert!(!state.prune_stale(110));
        assert!(state.prune_stale(118));
        assert!(!state.items.contains_key("legacy"));
    }

    #[test]
    fn a_saved_done_lane_still_loads_as_now() {
        let state: TriageState = serde_json::from_str(
            r#"{"items":{"session:x":{"lane":"done","name":"Kept"}},"order":["session:x"]}"#,
        )
        .unwrap();
        let entry = &state.items["session:x"];
        assert_eq!(entry.lane, AgentLane::Now);
        assert_eq!(entry.name.as_deref(), Some("Kept"));
    }
}
