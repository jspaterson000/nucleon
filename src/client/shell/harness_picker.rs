//! New pane, split & steer and worker picker. Independent splits require no role assignment.
use super::render::{display_width, put_text};
use super::*;
use ratatui::style::Color;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HarnessPlacement {
    SplitRight,
    SplitDown,
    NewWorkspace,
}

impl HarnessPlacement {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::SplitRight => "Split right",
            Self::SplitDown => "Split down",
            Self::NewWorkspace => "New session",
        }
    }

    pub(super) fn next(self) -> Self {
        match self {
            Self::SplitRight => Self::SplitDown,
            Self::SplitDown => Self::NewWorkspace,
            Self::NewWorkspace => Self::SplitRight,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HarnessPairMode {
    SteerSibling,
    OrchestratorWorker,
    Independent,
}

impl HarnessPairMode {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::SteerSibling => "Steer sibling",
            Self::OrchestratorWorker => "Spawn worker",
            Self::Independent => "Independent",
        }
    }

    pub(super) fn next(self) -> Self {
        match self {
            Self::SteerSibling => Self::OrchestratorWorker,
            Self::OrchestratorWorker => Self::Independent,
            Self::Independent => Self::SteerSibling,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct HarnessChoice {
    pub(super) id: &'static str,
    pub(super) icon: &'static str,
    pub(super) label: &'static str,
    pub(super) detail: &'static str,
    pub(super) command: &'static str,
    pub(super) brand: Option<&'static str>,
    pub(super) model: Option<&'static str>,
    pub(super) rgb: (u8, u8, u8),
    pub(super) check_privacy_policy: bool,
    pub(super) hide_when_missing: bool,
}

pub(super) const HARNESS_CHOICES: &[HarnessChoice] = &[
    HarnessChoice {
        id: "agy",
        icon: "✦",
        label: "Antigravity",
        detail: "Google · agy",
        command: "agy",
        brand: Some("agy"),
        model: None,
        rgb: (92, 158, 255),
        check_privacy_policy: false,
        hide_when_missing: false,
    },
    HarnessChoice {
        id: "codex",
        icon: "◇",
        label: "Codex",
        detail: "OpenAI · codex",
        command: "codex",
        brand: Some("codex"),
        model: None,
        rgb: (242, 242, 240),
        check_privacy_policy: false,
        hide_when_missing: false,
    },
    HarnessChoice {
        id: "opencode-deepseek",
        icon: "◉",
        label: "OpenCode · DeepSeek Flash",
        detail: "opencode",
        command: "opencode",
        brand: Some("deepseek"),
        model: Some("flash"),
        rgb: (77, 107, 254),
        check_privacy_policy: true,
        hide_when_missing: false,
    },
    HarnessChoice {
        id: "near-repl",
        icon: "◈",
        label: "NEAR · KVM REPL",
        detail: "Isolated microVM · near",
        command: "near",
        brand: Some("near-vm"),
        model: Some("near·vm"),
        rgb: (127, 181, 181),
        check_privacy_policy: true,
        hide_when_missing: true,
    },
    HarnessChoice {
        id: "dsh",
        icon: "◉",
        label: "DeepSeek CLI (dsh)",
        detail: "DeepSeek · dsh",
        command: "dsh",
        brand: Some("deepseek"),
        model: Some("dsh"),
        rgb: (77, 107, 254),
        check_privacy_policy: true,
        hide_when_missing: true,
    },
    HarnessChoice {
        id: "claude",
        icon: "◆",
        label: "Claude Code",
        detail: "Anthropic · claude",
        command: "claude",
        brand: Some("claude"),
        model: None,
        rgb: (218, 119, 86),
        check_privacy_policy: false,
        hide_when_missing: false,
    },
    HarnessChoice {
        id: "shell",
        icon: "$",
        label: "Shell",
        detail: "Interactive terminal",
        command: "",
        brand: None,
        model: None,
        rgb: (176, 176, 174),
        check_privacy_policy: false,
        hide_when_missing: false,
    },
];

#[derive(Debug)]
pub(super) struct ClientHarnessPickerOverlay {
    pub(super) origin_pane_id: String,
    pub(super) origin_workspace_id: String,
    pub(super) origin_agent: Option<String>,
    pub(super) origin_cwd: Option<String>,
    pub(super) placement: HarnessPlacement,
    pub(super) mode: HarnessPairMode,
    pub(super) choices: Vec<HarnessChoice>,
    pub(super) available: Vec<bool>,
    pub(super) selected: usize,
    pub(super) error: Option<String>,
}

fn command_is_available(command: &str) -> bool {
    if command.is_empty() || cfg!(test) {
        return true;
    }
    let path_var = std::env::var_os("PATH");
    if let Some(paths) = path_var.as_ref() {
        for dir in std::env::split_paths(paths) {
            let candidate = dir.join(command);
            if candidate.is_file() {
                return true;
            }
        }
    }
    if let Some(home) = std::env::var_os("HOME").map(std::path::PathBuf::from) {
        for extra in [home.join(".local/bin"), home.join(".opencode/bin")] {
            if extra.join(command).is_file() {
                return true;
            }
        }
    }
    false
}

#[derive(Clone, Debug)]
pub(super) struct PendingHarnessLaunch {
    pub(super) origin_pane_id: String,
    pub(super) origin_agent: Option<String>,
    pub(super) choice: HarnessChoice,
    pub(super) mode: HarnessPairMode,
}

fn sanitize_shell_token(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ':' | '.'))
        .collect()
}

fn build_launch_shell_command(launch: &PendingHarnessLaunch) -> String {
    let mut parts = Vec::new();
    let safe_origin = sanitize_shell_token(&launch.origin_pane_id);
    if launch.mode == HarnessPairMode::SteerSibling {
        parts.push(format!(
            "export NUCLEON_PEER_ROLE=driver NUCLEON_PEER_TARGET='{safe_origin}'"
        ));
    } else if launch.mode == HarnessPairMode::OrchestratorWorker {
        parts.push(format!(
            "export NUCLEON_ORCH_ROLE=worker NUCLEON_ORCH_PARENT='{safe_origin}'"
        ));
    }
    let origin_agent = sanitize_shell_token(launch.origin_agent.as_deref().unwrap_or("session"));
    let banner = match launch.mode {
        HarnessPairMode::SteerSibling => format!(
            "printf '\\033[2m⇄ paired with sibling {safe_origin} ({origin_agent}) · nucleon MCP & ambient sibling context active\\033[0m\\n'"
        ),
        HarnessPairMode::OrchestratorWorker => format!(
            "printf '\\033[2m◎ worker for orchestrator {safe_origin} ({origin_agent}) · report via nucleon MCP `orch_report_result`\\033[0m\\n'"
        ),
        HarnessPairMode::Independent => String::new(),
    };
    if !banner.is_empty() {
        parts.push(banner);
    }
    if !launch.choice.command.is_empty() {
        parts.push(launch.choice.command.to_owned());
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!("{}\r", parts.join(" && "))
    }
}

impl ClientShellState {
    pub(super) fn open_split_picker(&mut self, pane: Option<String>, steer: bool) {
        self.open_harness_picker(
            pane,
            HarnessPlacement::SplitRight,
            if steer {
                HarnessPairMode::SteerSibling
            } else {
                HarnessPairMode::Independent
            },
        );
    }

    pub(super) fn open_harness_picker(
        &mut self,
        pane_id: Option<String>,
        placement: HarnessPlacement,
        mode: HarnessPairMode,
    ) {
        if pane_id.is_none() && self.focused_pane_hidden_by_desk() {
            return;
        }
        let Some(snapshot) = self.snapshot.as_deref() else {
            return;
        };
        let Some(origin_pane_id) = pane_id.or_else(|| snapshot.focused_pane_id.clone()) else {
            self.set_endpoint_error("Open a session before adding a pane");
            return;
        };
        let Some(pane) = snapshot.panes.iter().find(|p| p.pane_id == origin_pane_id) else {
            self.set_endpoint_error("Select the session first to add a pane");
            return;
        };
        let origin_agent = snapshot
            .agents
            .iter()
            .find(|a| a.pane_id == origin_pane_id)
            .and_then(|a| a.agent.clone());
        let origin_cwd = pane
            .foreground_cwd
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| pane.cwd.as_deref().map(str::trim).filter(|s| !s.is_empty()))
            .map(str::to_owned);
        let mut choices = Vec::new();
        let mut available = Vec::new();
        for &choice in HARNESS_CHOICES {
            let installed = command_is_available(choice.command);
            if choice.hide_when_missing && !installed {
                continue;
            }
            if mode == HarnessPairMode::Independent && choice.command.is_empty() {
                choices.insert(0, choice);
                available.insert(0, true);
            } else {
                choices.push(choice);
                available.push(installed);
            }
        }
        let selected = available.iter().position(|ok| *ok).unwrap_or(0);
        self.overlay = Some(ClientShellOverlay::HarnessPicker(
            ClientHarnessPickerOverlay {
                origin_pane_id,
                origin_workspace_id: pane.workspace_id.clone(),
                origin_agent,
                origin_cwd,
                placement,
                mode,
                choices,
                available,
                selected,
                error: None,
            },
        ));
    }

    pub(super) fn toggle_orchestrator_role(
        &mut self,
        endpoint_id: &ClientEndpointId,
        pane_id: &str,
        enable: bool,
        outcome: &mut ClientShellInput,
    ) {
        let mut tokens = HashMap::new();
        if enable {
            tokens.insert("orch_role".to_owned(), Some("boss".to_owned()));
            tokens.insert("orch_id".to_owned(), Some(pane_id.to_owned()));
            tokens.insert("orch_parent".to_owned(), None);
        } else {
            tokens.insert("orch_role".to_owned(), None);
            tokens.insert("orch_id".to_owned(), None);
            tokens.insert("orch_parent".to_owned(), None);
            tokens.insert("orch_task".to_owned(), None);
            tokens.insert("orch_state".to_owned(), None);
        }
        self.push_optional_metadata_method(
            endpoint_id,
            crate::api::schema::Method::PaneReportMetadata(
                crate::api::schema::PaneReportMetadataParams {
                    pane_id: pane_id.to_owned(),
                    source: "nucleon-orch".to_owned(),
                    agent: None,
                    applies_to_source: None,
                    title: None,
                    display_agent: None,
                    state_labels: HashMap::new(),
                    tokens,
                    clear_title: false,
                    clear_display_agent: false,
                    clear_state_labels: false,
                    seq: None,
                    ttl_ms: None,
                },
            ),
            outcome,
        );
    }

    /// Best-effort display-only token sync: skips silently when the endpoint
    /// does not advertise `pane.report_metadata` so generation-1 clients never
    /// pop up an "Action unavailable" banner on Esc or sidebar Boss Mode actions.
    fn push_optional_metadata_method(
        &mut self,
        endpoint_id: &ClientEndpointId,
        method: crate::api::schema::Method,
        outcome: &mut ClientShellInput,
    ) {
        let supported = self
            .endpoints
            .iter()
            .find(|endpoint| &endpoint.endpoint_id == endpoint_id)
            .and_then(|endpoint| endpoint.methods.as_ref())
            .is_none_or(|methods| methods.contains(crate::api::api_method_name(&method)));
        if !supported {
            return;
        }
        self.push_method_for_endpoint(endpoint_id, method, outcome);
    }

    pub(super) fn sync_goal_state_token(
        &mut self,
        endpoint_id: &ClientEndpointId,
        pane_id: &str,
        state: &str,
        outcome: &mut ClientShellInput,
    ) {
        let mut tokens = HashMap::new();
        tokens.insert("orch_state".to_owned(), Some(state.to_owned()));
        self.push_optional_metadata_method(
            endpoint_id,
            crate::api::schema::Method::PaneReportMetadata(
                crate::api::schema::PaneReportMetadataParams {
                    pane_id: pane_id.to_owned(),
                    source: "nucleon-orch".to_owned(),
                    agent: None,
                    applies_to_source: None,
                    title: None,
                    display_agent: None,
                    state_labels: HashMap::new(),
                    tokens,
                    clear_title: false,
                    clear_display_agent: false,
                    clear_state_labels: false,
                    seq: None,
                    ttl_ms: None,
                },
            ),
            outcome,
        );
    }

    pub(super) fn submit_harness_picker(&mut self, outcome: &mut ClientShellInput) {
        let Some(ClientShellOverlay::HarnessPicker(mut picker)) = self.overlay.take() else {
            return;
        };
        let Some(&choice) = picker.choices.get(picker.selected) else {
            return;
        };
        if !picker
            .available
            .get(picker.selected)
            .copied()
            .unwrap_or(true)
        {
            picker.error = Some(format!(
                "Not installed: `{}` was not found on PATH",
                choice.command
            ));
            self.overlay = Some(ClientShellOverlay::HarnessPicker(picker));
            outcome.repaint = true;
            return;
        }
        if choice.check_privacy_policy
            && super::quick_ask::is_restricted_or_unknown_cwd(picker.origin_cwd.as_deref())
        {
            picker.error = Some(format!(
                "Blocked: {} is restricted in this workspace by privacy policy",
                choice.label
            ));
            self.overlay = Some(ClientShellOverlay::HarnessPicker(picker));
            outcome.repaint = true;
            return;
        }

        let mut env = HashMap::new();
        env.insert(
            "HERDR_SPLIT_ORIGIN_PANE_ID".to_owned(),
            picker.origin_pane_id.clone(),
        );
        match picker.mode {
            HarnessPairMode::SteerSibling => {
                env.insert("NUCLEON_PEER_ROLE".to_owned(), "driver".to_owned());
                env.insert(
                    "NUCLEON_PEER_TARGET".to_owned(),
                    picker.origin_pane_id.clone(),
                );
            }
            HarnessPairMode::OrchestratorWorker => {
                env.insert("NUCLEON_ORCH_ROLE".to_owned(), "worker".to_owned());
                env.insert(
                    "NUCLEON_ORCH_PARENT".to_owned(),
                    picker.origin_pane_id.clone(),
                );
                env.insert("NUCLEON_ORCH_ID".to_owned(), picker.origin_pane_id.clone());
            }
            HarnessPairMode::Independent => {}
        }

        let pending = PendingHarnessLaunch {
            origin_pane_id: picker.origin_pane_id.clone(),
            origin_agent: picker.origin_agent.clone(),
            choice,
            mode: picker.mode,
        };

        let method = match picker.placement {
            HarnessPlacement::SplitRight | HarnessPlacement::SplitDown => {
                crate::api::schema::Method::PaneSplit(crate::api::schema::PaneSplitParams {
                    workspace_id: Some(picker.origin_workspace_id),
                    target_pane_id: Some(picker.origin_pane_id),
                    direction: if picker.placement == HarnessPlacement::SplitRight {
                        crate::api::schema::SplitDirection::Right
                    } else {
                        crate::api::schema::SplitDirection::Down
                    },
                    ratio: None,
                    cwd: picker.origin_cwd,
                    focus: true,
                    right_click: Default::default(),
                    env,
                })
            }
            HarnessPlacement::NewWorkspace => crate::api::schema::Method::WorkspaceCreate(
                crate::api::schema::WorkspaceCreateParams {
                    source_workspace_id: Some(picker.origin_workspace_id),
                    cwd: picker.origin_cwd,
                    focus: true,
                    label: None,
                    env,
                },
            ),
        };

        self.push_endpoint_method_with_kind(
            method,
            PendingEndpointKind::HarnessLaunch(Box::new(pending)),
            outcome,
        );
        outcome.repaint = true;
    }

    pub(super) fn complete_harness_launch(
        &mut self,
        launch: PendingHarnessLaunch,
        result: Result<crate::api::schema::ResponseResult, ClientShellEndpointError>,
    ) -> (bool, Vec<ClientShellAction>) {
        let (new_pane_id, new_tab_id) = match result {
            Ok(crate::api::schema::ResponseResult::PaneInfo { pane }) => {
                (pane.pane_id, pane.tab_id)
            }
            Ok(crate::api::schema::ResponseResult::WorkspaceCreated { root_pane, .. }) => {
                (root_pane.pane_id, root_pane.tab_id)
            }
            _ => return (true, Vec::new()),
        };

        let live_tab_panes: HashSet<String> = self
            .snapshot
            .as_deref()
            .map(|snap| {
                snap.panes
                    .iter()
                    .filter(|p| p.tab_id == new_tab_id)
                    .map(|p| p.pane_id.clone())
                    .collect()
            })
            .unwrap_or_default();

        let mut outcome = ClientShellInput::default();
        let active_ep = self.active_endpoint_id.clone();
        let origin_desk = self
            .desk_for_workspace_or_tab(&active_ep, None, None, Some(&launch.origin_pane_id))
            .unwrap_or_else(|| self.triage.active_desk_id().to_owned());
        self.assign_pane_to_desk(&active_ep, &new_pane_id, &origin_desk, &mut outcome);
        let mut tokens = HashMap::new();
        if let Some(brand) = launch.choice.brand {
            tokens.insert("agent_brand".to_owned(), Some(brand.to_owned()));
        }
        if let Some(model) = launch.choice.model {
            tokens.insert("model".to_owned(), Some(model.to_owned()));
        }
        match launch.mode {
            HarnessPairMode::SteerSibling => {
                tokens.insert("peer_role".to_owned(), Some("driver".to_owned()));
                tokens.insert(
                    "peer_target".to_owned(),
                    Some(launch.origin_pane_id.clone()),
                );
                // DeepSeek / NEAR can never be boss.
                if !launch.choice.check_privacy_policy {
                    let set_res = {
                        let snap = self.snapshot.as_deref();
                        self.boss_ledger.set_boss_from_split_steer(
                            &new_tab_id,
                            &new_pane_id,
                            &launch.origin_pane_id,
                            &live_tab_panes,
                            snap,
                        )
                    };
                    match set_res {
                        Ok(()) => {
                            tokens.insert("orch_role".to_owned(), Some("boss".to_owned()));
                            tokens.insert("orch_id".to_owned(), Some(new_pane_id.clone()));
                            let mut steered_tokens = HashMap::new();
                            steered_tokens
                                .insert("orch_role".to_owned(), Some("steered".to_owned()));
                            steered_tokens
                                .insert("orch_parent".to_owned(), Some(new_pane_id.clone()));
                            let active_ep = self.active_endpoint_id.clone();
                            self.push_optional_metadata_method(
                                &active_ep,
                                crate::api::schema::Method::PaneReportMetadata(
                                    crate::api::schema::PaneReportMetadataParams {
                                        pane_id: launch.origin_pane_id.clone(),
                                        source: "nucleon-orch".to_owned(),
                                        agent: None,
                                        applies_to_source: None,
                                        title: None,
                                        display_agent: None,
                                        state_labels: HashMap::new(),
                                        tokens: steered_tokens,
                                        clear_title: false,
                                        clear_display_agent: false,
                                        clear_state_labels: false,
                                        seq: None,
                                        ttl_ms: None,
                                    },
                                ),
                                &mut outcome,
                            );
                        }
                        Err(msg) => {
                            self.set_endpoint_error(msg);
                        }
                    }
                }
            }
            HarnessPairMode::OrchestratorWorker => {
                tokens.insert("orch_role".to_owned(), Some("worker".to_owned()));
                tokens.insert("orch_id".to_owned(), Some(launch.origin_pane_id.clone()));
                tokens.insert(
                    "orch_parent".to_owned(),
                    Some(launch.origin_pane_id.clone()),
                );
                tokens.insert("orch_state".to_owned(), Some("delegated".to_owned()));
                let origin_tab_id = self
                    .snapshot
                    .as_deref()
                    .and_then(|snap| {
                        snap.panes
                            .iter()
                            .find(|p| p.pane_id == launch.origin_pane_id)
                            .map(|p| p.tab_id.clone())
                    })
                    .unwrap_or_default();
                let origin_tab_panes: HashSet<String> = self
                    .snapshot
                    .as_deref()
                    .map(|snap| {
                        snap.panes
                            .iter()
                            .filter(|p| p.tab_id == origin_tab_id)
                            .map(|p| p.pane_id.clone())
                            .collect()
                    })
                    .unwrap_or_default();
                let origin_can_be_boss = !self
                    .snapshot
                    .as_deref()
                    .and_then(|snap| {
                        snap.agents
                            .iter()
                            .find(|a| a.pane_id == launch.origin_pane_id)
                    })
                    .is_some_and(super::boss_ledger::is_restricted_agent);
                {
                    let snap = self.snapshot.as_deref();
                    self.boss_ledger.record_worker_from_split_picker(
                        &origin_tab_id,
                        &launch.origin_pane_id,
                        &new_pane_id,
                        origin_can_be_boss,
                        &origin_tab_panes,
                        snap,
                    );
                }
                if origin_can_be_boss
                    && self.boss_ledger.live_boss_for_tab(&origin_tab_id)
                        == Some(launch.origin_pane_id.as_str())
                {
                    let active_ep = self.active_endpoint_id.clone();
                    self.toggle_orchestrator_role(
                        &active_ep,
                        &launch.origin_pane_id,
                        true,
                        &mut outcome,
                    );
                }
            }
            HarnessPairMode::Independent => {}
        }
        if !tokens.is_empty() {
            let active_ep = self.active_endpoint_id.clone();
            self.push_optional_metadata_method(
                &active_ep,
                crate::api::schema::Method::PaneReportMetadata(
                    crate::api::schema::PaneReportMetadataParams {
                        pane_id: new_pane_id.clone(),
                        source: "nucleon-orch".to_owned(),
                        agent: None,
                        applies_to_source: None,
                        title: None,
                        display_agent: None,
                        state_labels: HashMap::new(),
                        tokens,
                        clear_title: false,
                        clear_display_agent: false,
                        clear_state_labels: false,
                        seq: None,
                        ttl_ms: None,
                    },
                ),
                &mut outcome,
            );
        }

        let cmd_text = build_launch_shell_command(&launch);
        if !cmd_text.is_empty() {
            self.push_endpoint_method(
                crate::api::schema::Method::PaneSendText(crate::api::schema::PaneSendTextParams {
                    pane_id: new_pane_id,
                    text: cmd_text,
                }),
                &mut outcome,
            );
        }
        (true, outcome.actions)
    }

    pub(super) fn route_harness_picker_key(
        &mut self,
        key: &crate::input::TerminalKey,
        outcome: &mut ClientShellInput,
    ) -> bool {
        let Some(ClientShellOverlay::HarnessPicker(picker)) = self.overlay.as_mut() else {
            return false;
        };
        match key.code {
            KeyCode::Esc => {
                self.overlay = None;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                picker.selected = picker.selected.saturating_sub(1);
                picker.error = None;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                picker.selected = (picker.selected + 1).min(picker.choices.len().saturating_sub(1));
                picker.error = None;
            }
            KeyCode::Tab => {
                picker.placement = picker.placement.next();
            }
            KeyCode::Char(' ') => {
                picker.mode = picker.mode.next();
            }
            KeyCode::Enter => {
                self.submit_harness_picker(outcome);
                return true;
            }
            _ => return true,
        }
        outcome.repaint = true;
        true
    }
}

pub(super) fn render_harness_picker_overlay(
    b: &mut Buffer,
    picker: &ClientHarnessPickerOverlay,
    p: &Palette,
) -> Option<super::render::OverlayRender> {
    let screen = b.area;
    let w = screen.width.min(66);
    let h = (picker.choices.len() as u16 + 8).min(screen.height);
    if w < 28 || h < 9 {
        return None;
    }
    let area = Rect::new(
        screen.x + (screen.width - w) / 2,
        screen.y + (screen.height - h) / 2,
        w,
        h,
    );
    let inner = super::render::panel(b, area, p.overlay0, p.panel_bg)?;
    let bg = Style::default().bg(p.panel_bg);
    let title = if picker.placement == HarnessPlacement::NewWorkspace {
        "New session"
    } else {
        "New pane"
    };
    let origin = picker.origin_agent.as_deref().unwrap_or("shell");
    put_text(
        b,
        inner.x + 1,
        inner.y,
        inner.width - 5,
        &format!("{title}  ·  {origin}  {}", picker.origin_pane_id),
        bg.fg(p.text).add_modifier(Modifier::BOLD),
    );
    let close_rect = Rect::new(inner.right() - 3, inner.y, 3, 1);
    put_text(b, close_rect.x, close_rect.y, 3, " × ", bg.fg(p.subtext0));

    let place = format!(" {} ▾ ", picker.placement.label());
    let mode = format!(" {} ▾ ", picker.mode.label());
    let place_rect = Rect::new(
        inner.x + 1,
        inner.y + 1,
        display_width(&place).min(inner.width / 2 - 1),
        1,
    );
    let mode_rect = Rect::new(
        place_rect.right() + 1,
        place_rect.y,
        display_width(&mode).min(inner.right() - place_rect.right() - 2),
        1,
    );
    for (rect, text) in [(place_rect, place), (mode_rect, mode)] {
        put_text(
            b,
            rect.x,
            rect.y,
            rect.width,
            &text,
            bg.fg(p.accent).bg(p.surface0),
        );
    }
    let description = match picker.mode {
        HarnessPairMode::Independent => "Opens in the same folder. No agent controls the other.",
        HarnessPairMode::SteerSibling => "The new agent can direct the current pane.",
        HarnessPairMode::OrchestratorWorker => "The new worker reports to the current pane.",
    };
    put_text(
        b,
        inner.x + 1,
        inner.y + 2,
        inner.width - 2,
        description,
        bg.fg(p.subtext0),
    );
    put_text(
        b,
        inner.x,
        inner.y + 3,
        inner.width,
        &"─".repeat(inner.width.into()),
        bg.fg(p.surface1),
    );

    let mut row_hits = Vec::new();
    let visible = usize::from(inner.height - 6);
    let start = (picker.selected + 1).saturating_sub(visible);
    for (idx, choice) in picker.choices.iter().enumerate().skip(start).take(visible) {
        let ry = inner.y + 4 + (idx - start) as u16;
        let row_rect = Rect::new(inner.x + 1, ry, inner.width.saturating_sub(2), 1);
        let active = idx == picker.selected;
        let installed = picker.available.get(idx).copied().unwrap_or(true);
        let row_bg = if active { p.selection_bg } else { p.panel_bg };
        b.set_style(row_rect, Style::default().bg(row_bg));
        let brand = if installed {
            Color::Rgb(choice.rgb.0, choice.rgb.1, choice.rgb.2)
        } else {
            p.surface1
        };
        put_text(
            b,
            row_rect.x + 1,
            ry,
            2,
            choice.icon,
            Style::default().fg(brand).bg(row_bg),
        );
        let name_fg = if installed { p.text } else { p.overlay0 };
        let name_style = if active {
            Style::default()
                .fg(name_fg)
                .bg(row_bg)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(name_fg).bg(row_bg)
        };
        if active {
            put_text(b, row_rect.x, ry, 1, "▏", bg.fg(p.accent).bg(row_bg));
        }
        put_text(
            b,
            row_rect.x + 4,
            ry,
            row_rect.width.saturating_sub(4).min(28),
            choice.label,
            name_style,
        );
        let detail_x = row_rect.x + 33;
        if detail_x < row_rect.right() {
            let detail_text = if installed {
                choice.detail.to_owned()
            } else {
                "Not installed".to_owned()
            };
            put_text(
                b,
                detail_x,
                ry,
                row_rect.right().saturating_sub(detail_x),
                &detail_text,
                Style::default()
                    .fg(if installed { p.subtext0 } else { p.overlay0 })
                    .bg(row_bg),
            );
        }
        row_hits.push((row_rect, idx));
    }

    let status_y = inner.bottom().saturating_sub(2);
    if let Some(err) = picker.error.as_deref() {
        put_text(
            b,
            inner.x + 1,
            status_y,
            inner.width.saturating_sub(2),
            err,
            bg.fg(p.red),
        );
    }
    let footer_y = inner.bottom().saturating_sub(1);
    put_text(
        b,
        inner.x + 1,
        footer_y,
        inner.width.saturating_sub(2),
        if inner.width >= 52 {
            "enter open    tab layout    space mode    esc cancel"
        } else {
            "tab layout   space mode"
        },
        bg.fg(p.overlay0),
    );

    Some(super::render::OverlayRender {
        area,
        primary: place_rect,
        clear: mode_rect,
        cancel: close_rect,
        usage_editor_rows: row_hits,
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn harness_picker_blocks_restricted_provider_in_restricted_workspace() {
        let _lock = super::super::quick_ask::POLICY_TEST_LOCK.lock().unwrap();
        let prev = std::env::var_os("NUCLEON_RESTRICTED_PATHS");
        std::env::set_var("NUCLEON_RESTRICTED_PATHS", "acme-corp");
        let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
        state.overlay = Some(ClientShellOverlay::HarnessPicker(
            ClientHarnessPickerOverlay {
                origin_pane_id: "w1:p1".into(),
                origin_workspace_id: "w1".into(),
                origin_agent: Some("agy".into()),
                origin_cwd: Some("/dev/acme-corp".into()),
                placement: HarnessPlacement::SplitRight,
                mode: HarnessPairMode::SteerSibling,
                choices: HARNESS_CHOICES.to_vec(),
                available: vec![true; HARNESS_CHOICES.len()],
                selected: 2, // OpenCode · DeepSeek Flash
                error: None,
            },
        ));
        let mut outcome = ClientShellInput::default();
        state.submit_harness_picker(&mut outcome);
        if let Some(prev) = prev {
            std::env::set_var("NUCLEON_RESTRICTED_PATHS", prev);
        } else {
            std::env::remove_var("NUCLEON_RESTRICTED_PATHS");
        }
        let Some(ClientShellOverlay::HarnessPicker(picker)) = state.overlay.as_ref() else {
            panic!("picker should remain open with error");
        };
        assert!(picker
            .error
            .as_deref()
            .is_some_and(|e| e.contains("privacy policy")));
    }

    #[test]
    fn harness_picker_refuses_missing_cli() {
        let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
        let choices = HARNESS_CHOICES.to_vec();
        let mut available = vec![true; choices.len()];
        let dsh_idx = choices.iter().position(|c| c.id == "dsh").unwrap();
        available[dsh_idx] = false;
        state.overlay = Some(ClientShellOverlay::HarnessPicker(
            ClientHarnessPickerOverlay {
                origin_pane_id: "w1:p1".into(),
                origin_workspace_id: "w1".into(),
                origin_agent: Some("agy".into()),
                origin_cwd: Some("/tmp".into()),
                placement: HarnessPlacement::SplitRight,
                mode: HarnessPairMode::SteerSibling,
                choices,
                available,
                selected: dsh_idx,
                error: None,
            },
        ));
        let mut outcome = ClientShellInput::default();
        state.submit_harness_picker(&mut outcome);
        let Some(ClientShellOverlay::HarnessPicker(picker)) = state.overlay.as_ref() else {
            panic!("picker should remain open with error");
        };
        assert!(picker
            .error
            .as_deref()
            .is_some_and(|e| e.contains("Not installed")));
    }

    #[test]
    fn launch_command_includes_sibling_and_worker_env() {
        let steer = PendingHarnessLaunch {
            origin_pane_id: "w1:p1".into(),
            origin_agent: Some("agy".into()),
            choice: HARNESS_CHOICES[1], // Codex
            mode: HarnessPairMode::SteerSibling,
        };
        let cmd = build_launch_shell_command(&steer);
        assert!(cmd.contains("NUCLEON_PEER_TARGET='w1:p1'"));
        assert!(cmd.contains("codex"));

        let worker = PendingHarnessLaunch {
            origin_pane_id: "w1:p1".into(),
            origin_agent: Some("agy".into()),
            choice: HARNESS_CHOICES[2], // OpenCode
            mode: HarnessPairMode::OrchestratorWorker,
        };
        let cmd = build_launch_shell_command(&worker);
        assert!(cmd.contains("NUCLEON_ORCH_PARENT='w1:p1'"));
        assert!(cmd.contains("opencode"));
    }
}
