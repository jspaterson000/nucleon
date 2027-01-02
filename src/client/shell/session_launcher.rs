//! Presentation for shell sessions and focus following the local new-session chooser.
use super::*;
use std::time::{Duration, Instant};

pub(super) struct PendingSessionLaunch {
    origin: String,
    desk_id: String,
    is_popup: bool,
    existing: HashSet<(ClientEndpointId, String)>,
    deadline: Instant,
}

// Keep server agent detection authoritative. These entries exist only in the
// agent-first client presentation and are replaced by the real agent on its next snapshot.
pub(super) fn include_shell_sessions(snapshot: &mut ClientShellSnapshot, machine: &str) {
    let host = host_glyph(machine);
    let agents = snapshot
        .agents
        .iter()
        .map(|a| a.pane_id.clone())
        .collect::<HashSet<_>>();
    // A pane beside an agent (a split or companion preview pane)
    // belongs to that agent's session; it is not a session of its own.
    let agent_tabs = snapshot
        .agents
        .iter()
        .map(|a| a.tab_id.clone())
        .collect::<HashSet<_>>();
    for pane in &snapshot.panes {
        if agents.contains(&pane.pane_id) || agent_tabs.contains(&pane.tab_id) {
            continue;
        }
        snapshot.agents.push(crate::protocol::ClientShellAgent {
            pane_id: pane.pane_id.clone(),
            workspace_id: pane.workspace_id.clone(),
            tab_id: pane.tab_id.clone(),
            name: None,
            display_agent: None,
            agent: None,
            title: pane.label.clone(),
            terminal_title: None,
            terminal_title_stripped: None,
            agent_status: crate::api::schema::AgentStatus::Unknown,
            state_change_seq: 0,
            state_labels: vec![("unknown".into(), SHELL_LABEL.into())],
            tokens: vec![
                ("session_title".into(), "New session".into()),
                ("host".into(), host.clone()),
            ],
            focused: pane.focused,
        });
    }
}

const SHELL_LABEL: &str = "Shell";

/// Same machine glyphs herdr-titles puts in `$host` for agent rows (Apple / Linux).
fn host_glyph(machine: &str) -> String {
    match machine.to_ascii_lowercase().as_str() {
        "local" if cfg!(target_os = "macos") => "\u{f179}".into(),
        "local" => "\u{e712}".into(),
        "mac" | "macos" => "\u{f179}".into(),
        _ => "\u{e712}".into(),
    }
}

/// Rows added by `include_shell_sessions` (no detected agent behind them).
pub(super) fn is_shell_session(agent: &crate::protocol::ClientShellAgent) -> bool {
    agent.agent.is_none()
        && agent.display_agent.is_none()
        && agent.agent_status == crate::api::schema::AgentStatus::Unknown
        && agent
            .state_labels
            .iter()
            .any(|(state, label)| state == "unknown" && label == SHELL_LABEL)
}

/// Workspace token herdr-launch sets on a shell session opened from the picker.
/// Such a shell is a session in its own right: it stays in the agents list (and out
/// of the herdr-titles reaper) like an agent does, not only while you're in it.
pub(super) const KEPT_SESSION_TOKEN: &str = "session_kind";

pub(super) fn is_kept_session(snapshot: &ClientShellSnapshot, workspace_id: &str) -> bool {
    snapshot
        .workspaces
        .iter()
        .find(|w| w.workspace_id == workspace_id)
        .is_some_and(|w| w.tokens.iter().any(|(key, _)| key == KEPT_SESSION_TOKEN))
}

/// A plain shell the sidebar leaves out: not a picker session and not the one in view.
pub(super) fn is_hidden_shell(
    snapshot: &ClientShellSnapshot,
    agent: &crate::protocol::ClientShellAgent,
    in_view: bool,
) -> bool {
    is_shell_session(agent) && !in_view && !is_kept_session(snapshot, &agent.workspace_id)
}

// Older endpoints expose only opaque command IDs and the launcher's default key.
pub(super) fn is_launcher_command(cmd: &crate::config::CustomCommandKeybind) -> bool {
    cmd.action == crate::config::CustomCommandAction::Popup
        && (["herdr-launch", "nucleon-launch", "nucleonic-launch"]
            .iter()
            .any(|name| cmd.command.contains(name))
            || cmd.description.as_deref() == Some("New session")
            || (cmd.command.starts_with("cmd_")
                && cmd.description.is_none()
                && cmd.bindings.bindings.iter().any(|b| b.label == "alt+n")))
}

pub(super) fn is_telemetry_command(cmd: &crate::config::CustomCommandKeybind) -> bool {
    cmd.action == crate::config::CustomCommandAction::Popup
        && ([
            "herdr-telemetry",
            "nucleon-telemetry",
            "nucleonic-telemetry",
        ]
        .iter()
        .any(|name| cmd.command.contains(name))
            || (cmd.command.starts_with("cmd_")
                && cmd.description.is_none()
                && cmd.bindings.bindings.iter().any(|b| b.label == "alt+u")))
}

pub(super) fn launcher(keys: &LiveKeybindConfig) -> Option<&crate::config::CustomCommandKeybind> {
    keys.keybinds
        .custom_commands
        .iter()
        .find(|cmd| is_launcher_command(cmd))
}

pub(super) fn shortcut(keys: &LiveKeybindConfig) -> Option<&str> {
    let bindings = &launcher(keys)?.bindings.bindings;
    bindings
        .iter()
        .find(|b| b.label == "alt+n")
        .or_else(|| bindings.first())
        .map(|b| b.label.as_str())
}

impl ClientShellState {
    pub(super) fn new_session(&mut self, outcome: &mut ClientShellInput) {
        let picker = launcher(&self.config.keybinds).filter(|_| self.config.agent_first_sidebar);
        self.record_binding(
            match picker {
                Some(command) => crate::input::KeybindMatch::Command(command.clone()),
                None => {
                    crate::input::KeybindMatch::Action(crate::input::KeybindAction::NewWorkspace)
                }
            },
            outcome,
        );
    }

    pub(super) fn arm_session_launch(&mut self) {
        self.arm_session_launch_with(true, Duration::from_secs(600));
    }

    pub(super) fn arm_direct_session_launch(&mut self) {
        self.arm_session_launch_with(false, Duration::from_secs(15));
    }

    fn arm_session_launch_with(&mut self, is_popup: bool, ttl: Duration) {
        let Some(origin) = self
            .snapshot
            .as_ref()
            .and_then(|s| s.focused_pane_id.clone())
        else {
            return;
        };
        self.pending_session_launch = Some(PendingSessionLaunch {
            origin,
            desk_id: self.triage.active_desk_id().to_owned(),
            is_popup,
            existing: self
                .endpoints
                .iter()
                .flat_map(|e| {
                    e.snapshot.iter().flat_map(|s| {
                        s.workspaces
                            .iter()
                            .map(|w| (e.endpoint_id.clone(), w.workspace_id.clone()))
                    })
                })
                .collect(),
            deadline: Instant::now() + ttl,
        });
    }

    pub(super) fn take_pending_launch_desk(&mut self) -> Option<String> {
        self.pending_session_launch
            .take()
            .map(|pending| pending.desk_id)
    }

    /// Follow a session made by the new-session picker (herdr-launch).
    ///
    /// The picker's key is resolved by the server, so the client is never told a
    /// launch started. Instead herdr-launch tags the new workspace with
    /// `launch_origin=<pane the picker was opened from>` (30s TTL), and while that
    /// pane is still the one in view we switch to the tagged workspace once. This is
    /// what moves the view when the picker runs on one machine and the session is
    /// created on the other (the server's own --focus only covers its own machine).
    pub(super) fn assign_workspace_to_desk(
        &mut self,
        endpoint_id: &ClientEndpointId,
        workspace_id: &str,
        desk_id: &str,
        outcome: &mut ClientShellInput,
    ) {
        let target_desk = if self.triage.desks().iter().any(|desk| desk.id == desk_id) {
            desk_id.to_owned()
        } else {
            self.triage.active_desk_id().to_owned()
        };
        if target_desk == self.triage.default_desk_id() {
            return;
        }
        let (agents, pane_ids) = self
            .endpoints
            .iter()
            .find(|endpoint| &endpoint.endpoint_id == endpoint_id)
            .and_then(|endpoint| endpoint.snapshot.as_deref())
            .map(|snapshot| {
                let agents = snapshot
                    .agents
                    .iter()
                    .filter(|agent| agent.workspace_id == workspace_id)
                    .cloned()
                    .collect::<Vec<_>>();
                let pane_ids = snapshot
                    .panes
                    .iter()
                    .filter(|pane| pane.workspace_id == workspace_id)
                    .map(|pane| pane.pane_id.clone())
                    .collect::<Vec<_>>();
                (agents, pane_ids)
            })
            .unwrap_or_default();
        let mut assigned_panes = HashSet::new();
        for agent in agents {
            let key = super::triage::TriageState::key_for(endpoint_id, &agent);
            let fallback = super::triage::TriageState::fallback_key(endpoint_id, &agent.pane_id);
            let entry = self.triage.set_desk(key, fallback, &target_desk);
            self.sync_triage_metadata(endpoint_id, &agent.pane_id, &entry, outcome);
            assigned_panes.insert(agent.pane_id);
        }
        for pane_id in pane_ids {
            if assigned_panes.contains(&pane_id) {
                continue;
            }
            let fallback = super::triage::TriageState::fallback_key(endpoint_id, &pane_id);
            let entry = self
                .triage
                .set_desk(fallback.clone(), fallback, &target_desk);
            self.sync_triage_metadata(endpoint_id, &pane_id, &entry, outcome);
        }
    }

    fn assign_pending_launch_workspaces(&mut self, outcome: &mut ClientShellInput) {
        let mut new_targets = Vec::new();
        let mut target_desk = None;
        if let Some(pending) = self.pending_session_launch.as_ref() {
            // Popup picker launches (`nucleon-launch`) always tag the workspace
            // with `launch_origin=<origin>`, handled below. Never claim untagged
            // workspaces (worktrees, spawned workers, MCP panes) on a popup arm.
            if pending.is_popup {
                return;
            }
            target_desk = Some(pending.desk_id.clone());
            for endpoint in &self.endpoints {
                if endpoint.status != ClientEndpointStatus::Online {
                    continue;
                }
                let Some(snapshot) = endpoint.snapshot.as_deref() else {
                    continue;
                };
                for workspace in &snapshot.workspaces {
                    let key = (endpoint.endpoint_id.clone(), workspace.workspace_id.clone());
                    if pending.existing.contains(&key) {
                        continue;
                    }
                    let has_launch_origin =
                        workspace.tokens.iter().any(|(k, _)| k == "launch_origin");
                    if has_launch_origin {
                        continue;
                    }
                    new_targets.push(key);
                }
            }
        }
        let Some(desk_id) = target_desk else {
            return;
        };
        let assigned_any = !new_targets.is_empty();
        for (endpoint_id, workspace_id) in new_targets {
            self.assign_workspace_to_desk(&endpoint_id, &workspace_id, &desk_id, outcome);
            if let Some(pending) = self.pending_session_launch.as_mut() {
                pending.existing.insert((endpoint_id, workspace_id));
            }
        }
        if assigned_any {
            self.pending_session_launch = None;
        }
    }

    pub(crate) fn tick_session_launch(&mut self, now: Instant, outcome: &mut ClientShellInput) {
        if let Some(pending) = self.pending_session_launch.as_ref() {
            if now >= pending.deadline {
                self.pending_session_launch = None;
            }
        }
        if !self.config.agent_first_sidebar
            || self.popup_pending
            || self.popup_terminal_id.is_some()
        {
            return;
        }
        self.assign_pending_launch_workspaces(outcome);
        let pending_origin = self
            .pending_session_launch
            .as_ref()
            .map(|pending| pending.origin.clone());
        let focused_origin = self
            .snapshot
            .as_ref()
            .and_then(|s| s.focused_pane_id.clone());
        if pending_origin.is_none() && focused_origin.is_none() {
            return;
        }
        let target = self
            .endpoints
            .iter()
            .filter(|e| e.status == ClientEndpointStatus::Online)
            .find_map(|e| {
                e.snapshot
                    .as_ref()?
                    .workspaces
                    .iter()
                    .find(|w| {
                        !self
                            .followed_session_launches
                            .contains(&(e.endpoint_id.clone(), w.workspace_id.clone()))
                            && w.tokens.iter().any(|(key, value)| {
                                key == "launch_origin"
                                    && (pending_origin.as_deref() == Some(value.as_str())
                                        || focused_origin.as_deref() == Some(value.as_str()))
                            })
                    })
                    .map(|w| (e.endpoint_id.clone(), w.workspace_id.clone()))
            });
        let Some((endpoint, workspace)) = target else {
            return;
        };
        let desk_id = self
            .pending_session_launch
            .as_ref()
            .map(|pending| pending.desk_id.clone())
            .unwrap_or_else(|| self.triage.active_desk_id().to_owned());
        self.assign_workspace_to_desk(&endpoint, &workspace, &desk_id, outcome);
        self.followed_session_launches
            .insert((endpoint.clone(), workspace.clone()));
        self.pending_session_launch = None;
        if self.snapshot.as_ref().is_some_and(|s| {
            endpoint == self.active_endpoint_id
                && s.focused_workspace_id.as_deref() == Some(workspace.as_str())
        }) {
            return; // already there (same-machine launch: the server focused it)
        }
        self.mode = ClientShellMode::Terminal;
        self.focus_or_activate(
            endpoint,
            ClientEndpointFocusTarget::Workspace(workspace),
            outcome,
        );
        outcome.repaint = true;
    }
}
