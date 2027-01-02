//! Named virtual desks: persistence, isolation, switching, shortcuts and strip UX.
use super::*;
use crate::client::shell::triage::{TriageEntry, TriageState, DEFAULT_DESK_ID, MAX_DESKS};
use crossterm::event::{KeyModifiers, MouseButton, MouseEventKind};

fn desk_agent(
    pane_id: &str,
    workspace_id: &str,
    tab_id: &str,
    title: &str,
    focused: bool,
) -> ClientShellAgent {
    ClientShellAgent {
        pane_id: pane_id.into(),
        workspace_id: workspace_id.into(),
        tab_id: tab_id.into(),
        name: None,
        display_agent: None,
        agent: Some("claude".into()),
        title: Some(title.into()),
        terminal_title: None,
        terminal_title_stripped: None,
        agent_status: AgentStatus::Idle,
        state_change_seq: 1,
        state_labels: vec![],
        tokens: vec![
            ("session_key".into(), format!("key-{pane_id}")),
            ("session_title".into(), title.into()),
        ],
        focused,
    }
}

fn snapshot_with_agents(agents: Vec<ClientShellAgent>) -> ClientShellSnapshot {
    let mut snap = snapshot();
    snap.workspaces.clear();
    snap.tabs.clear();
    snap.panes.clear();
    snap.agents.clear();
    let focused_agent = agents
        .iter()
        .find(|agent| agent.focused)
        .or_else(|| agents.first());
    snap.focused_workspace_id = focused_agent.map(|agent| agent.workspace_id.clone());
    snap.focused_tab_id = focused_agent.map(|agent| agent.tab_id.clone());
    snap.focused_pane_id = focused_agent.map(|agent| agent.pane_id.clone());
    let mut workspaces = HashSet::new();
    let mut tabs = HashSet::new();
    let mut number = 1usize;
    for agent in agents {
        if workspaces.insert(agent.workspace_id.clone()) {
            let mut workspace = snap
                .workspaces
                .first()
                .cloned()
                .unwrap_or_else(|| snapshot().workspaces[0].clone());
            workspace.workspace_id = agent.workspace_id.clone();
            workspace.label = agent.workspace_id.clone();
            workspace.focused =
                Some(agent.workspace_id.as_str()) == snap.focused_workspace_id.as_deref();
            snap.workspaces.push(workspace);
        }
        if tabs.insert(agent.tab_id.clone()) {
            let mut tab = snapshot().tabs[0].clone();
            tab.tab_id = agent.tab_id.clone();
            tab.workspace_id = agent.workspace_id.clone();
            tab.number = number;
            number += 1;
            tab.focused = Some(agent.tab_id.as_str()) == snap.focused_tab_id.as_deref();
            snap.tabs.push(tab);
        }
        if !snap.panes.iter().any(|pane| pane.pane_id == agent.pane_id) {
            let mut pane = snapshot().panes[0].clone();
            pane.pane_id = agent.pane_id.clone();
            pane.workspace_id = agent.workspace_id.clone();
            pane.tab_id = agent.tab_id.clone();
            pane.focused = Some(agent.pane_id.as_str()) == snap.focused_pane_id.as_deref();
            snap.panes.push(pane);
        }
        snap.agents.push(agent);
    }
    snap
}

fn state_with_snapshot(snap: ClientShellSnapshot) -> ClientShellState {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.config.agent_first_sidebar = true;
    state.config.agent_panel_sort = crate::config::AgentPanelSortConfig::Priority;
    state.set_snapshot(Box::new(snap));
    state.set_pane_surface(surface());
    state
}

fn assign_desk(
    state: &mut ClientShellState,
    endpoint: &ClientEndpointId,
    agent: &ClientShellAgent,
    desk_id: &str,
) {
    let key = TriageState::key_for(endpoint, agent);
    let fallback = TriageState::fallback_key(endpoint, &agent.pane_id);
    state.triage.set_desk(key, fallback, desk_id);
}

fn key_press(code: KeyCode, modifiers: KeyModifiers) -> RawInputEvent {
    RawInputEvent::Key(crate::input::TerminalKey::new(code, modifiers))
}

fn sent_methods(outcome: &ClientShellInput) -> Vec<&crate::api::schema::Method> {
    outcome
        .actions
        .iter()
        .filter_map(|action| match action {
            ClientShellAction::Endpoint { request, .. } => Some(&request.method),
            _ => None,
        })
        .collect()
}

#[test]
fn desk_lifecycle_creates_renames_deletes_and_persists() {
    let mut triage = TriageState::default();
    assert_eq!(triage.desks().len(), 1);
    assert_eq!(triage.default_desk_id(), DEFAULT_DESK_ID);
    assert_eq!(triage.active_desk().name, "Main");
    assert_eq!(triage.active_desk_id(), DEFAULT_DESK_ID);

    // Sanitise names, collapse whitespace and cap at 20 chars.
    let work = triage.create_desk("  Work\t\n Desk  ").unwrap();
    assert_eq!(triage.desks()[1].name, "Work Desk");
    assert_eq!(triage.active_desk_id(), work);
    let _long = triage.create_desk("abcdefghijklmnopqrstuvwxyz").unwrap();
    assert_eq!(triage.desks()[2].name.chars().count(), 20);
    let unnamed = triage.create_desk("   ").unwrap();
    assert_eq!(triage.desks()[3].name, "Desk 4");
    assert_eq!(triage.desks()[3].id, unnamed);

    // Unique IDs even after deletions.
    assert!(triage.rename_desk(&work, "  Deep   Work  "));
    assert_eq!(triage.desks()[1].name, "Deep Work");
    assert!(!triage.rename_desk(&work, "   "));
    assert!(!triage.rename_desk("missing", "Nope"));

    // Cap at MAX_DESKS.
    while triage.desks().len() < MAX_DESKS {
        let before = triage.desks().len();
        let created = triage.create_desk("Extra");
        assert!(created.is_some());
        assert_eq!(triage.desks().len(), before + 1);
    }
    assert_eq!(triage.desks().len(), MAX_DESKS);
    assert!(triage.create_desk("Overflow").is_none());

    // Switching and cycling wrap across desks.
    assert!(triage.switch_desk_index(0));
    assert_eq_active(&triage, DEFAULT_DESK_ID);
    assert!(triage.cycle_desk(-1));
    assert_eq!(triage.active_desk_index(), MAX_DESKS - 1);
    assert!(triage.cycle_desk(1));
    assert_eq!(triage.active_desk_index(), 0);
    assert!(!triage.switch_desk_id("missing"));

    // Delete moves sessions to the first desk without dropping any entry.
    triage.items.insert(
        "session:a".into(),
        TriageEntry {
            desk: Some(work.clone()),
            ..TriageEntry::default()
        },
    );
    triage.items.insert(
        "session:b".into(),
        TriageEntry {
            desk: Some("desk-does-not-exist".into()),
            ..TriageEntry::default()
        },
    );
    let count_before = triage.items.len();
    assert!(triage.delete_desk(&work));
    assert_eq!(triage.items.len(), count_before);
    assert_eq!(triage.items["session:a"].desk, None);
    // Deleting down to one desk is refused.
    while triage.desks().len() > 1 {
        let id = triage.desks()[1].id.clone();
        assert!(triage.delete_desk(&id));
    }
    let default_id = triage.default_desk_id().to_owned();
    assert!(!triage.delete_desk(&default_id));

    // JSON round trip preserves desks and assignments.
    let mut persisted = TriageState::default();
    let personal = persisted.create_desk("Personal").unwrap();
    persisted.items.insert(
        "session:kept".into(),
        TriageEntry {
            desk: Some(personal.clone()),
            ..TriageEntry::default()
        },
    );
    let json = serde_json::to_string(&persisted).unwrap();
    let mut loaded: TriageState = serde_json::from_str(&json).unwrap();
    assert_eq!(loaded.desks().len(), 2);
    assert_eq!(loaded.active_desk_id, Some(personal.clone()));
    assert_eq!(
        loaded.items["session:kept"].desk.as_deref(),
        Some(personal.as_str())
    );
    assert!(!loaded.ensure_desks_valid());

    // Old/dangling state normalises cleanly.
    let mut broken: TriageState = serde_json::from_str(
        r#"{"desks":[{"id":"","name":""},{"id":"main","name":""},{"id":"main","name":"Dup"}],"active_desk_id":"gone"}"#,
    )
    .unwrap();
    assert!(broken.ensure_desks_valid());
    assert_eq!(broken.desks().len(), 1);
    assert_eq!(broken.desks()[0].id, "main");
    assert_eq!(broken.desks()[0].name, "Main");
    assert_eq!(broken.active_desk_id, None);
    let mut empty: TriageState = serde_json::from_str(r#"{"desks":[]}"#).unwrap();
    assert!(empty.ensure_desks_valid());
    assert_eq!(empty.desks().len(), 1);
    assert_eq!(empty.desks()[0].id, "main");

    // Stale pruning keeps entries that live on a desk.
    let mut prune = TriageState::default();
    let desk = prune.create_desk("Work").unwrap();
    prune.items.insert(
        "session:assigned".into(),
        TriageEntry {
            ready: true,
            live_day: Some(1),
            desk: Some(desk),
            ..TriageEntry::default()
        },
    );
    prune.items.insert(
        "session:flag".into(),
        TriageEntry {
            ready: true,
            live_day: Some(1),
            ..TriageEntry::default()
        },
    );
    assert!(prune.prune_stale(500));
    assert!(prune.items.contains_key("session:assigned"));
    assert_eq!(
        prune.items["session:assigned"].desk.as_deref(),
        Some("desk-2")
    );
    assert!(!prune.items.contains_key("session:flag"));

    // Last focus survives persistence and records local/remote endpoints.
    let mut focus = TriageState::default();
    let work = focus.create_desk("Work").unwrap();
    focus.record_desk_focus(&work, &ClientEndpointId::Local, "w2:p1");
    assert_eq!(
        focus.desk_last_focus(&work),
        Some((ClientEndpointId::Local, "w2:p1".to_owned()))
    );
}

fn assert_eq_active(triage: &TriageState, expected: &str) {
    assert_eq!(triage.active_desk_id(), expected);
}

#[test]
fn aggregate_rows_and_targets_isolate_to_the_active_desk() {
    let main = desk_agent("pane_1", "ws_1", "tab_1", "Main task", true);
    let work_lead = desk_agent("w2:p1", "w2", "w2:t1", "Work lead", false);
    let work_peer = desk_agent("w2:p2", "w2", "w2:t1", "Work peer", false);
    let snap = snapshot_with_agents(vec![main.clone(), work_lead.clone(), work_peer.clone()]);
    let mut state = state_with_snapshot(snap);
    let work_id = state.triage.create_desk("Work").unwrap();
    state.triage.switch_desk_index(0);
    assign_desk(&mut state, &ClientEndpointId::Local, &work_lead, &work_id);
    assign_desk(&mut state, &ClientEndpointId::Local, &work_peer, &work_id);

    let rows = super::super::aggregate_navigation::aggregate_agent_rows_triaged(
        &state.endpoints,
        &state.active_endpoint_id,
        state.config.agent_panel_sort,
        &state.triage,
        true,
    );
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].agent.pane_id, "pane_1");
    let targets = super::super::aggregate_navigation::online_agent_targets_triaged(
        &state.endpoints,
        &state.active_endpoint_id,
        state.config.agent_panel_sort,
        &state.triage,
        true,
    );
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].pane_id, "pane_1");

    // Single-endpoint sidebar rendering filters the same way.
    state.compose(104, 32).expect("main desk frame");
    let visible = state
        .hits
        .agents
        .iter()
        .map(|(_, pane)| pane.as_str())
        .collect::<Vec<_>>();
    assert_eq!(visible, vec!["pane_1"]);

    // Split companions inherit the lead session's desk.
    let snapshot = state
        .endpoints
        .iter()
        .find(|endpoint| endpoint.endpoint_id == state.active_endpoint_id)
        .and_then(|endpoint| endpoint.snapshot.as_deref())
        .unwrap();
    assert_eq!(
        state
            .triage
            .desk_for_tab(&ClientEndpointId::Local, snapshot, "w2:p2", true),
        work_id
    );

    // Moving to Work shows only its single merged session row.
    let mut outcome = ClientShellInput::default();
    state.switch_to_desk_index(1, &mut outcome);
    assert_eq!(state.triage.active_desk_id(), work_id);
    let rows = super::super::aggregate_navigation::aggregate_agent_rows_triaged(
        &state.endpoints,
        &state.active_endpoint_id,
        state.config.agent_panel_sort,
        &state.triage,
        true,
    );
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].agent.pane_id, "w2:p1");
    state.compose(104, 32).expect("work desk frame");
    let visible = state
        .hits
        .agents
        .iter()
        .map(|(_, pane)| pane.as_str())
        .collect::<Vec<_>>();
    assert_eq!(visible, vec!["w2:p1"]);

    // Moving a split session carries every pane with it.
    let mut outcome = ClientShellInput::default();
    let default_id = state.triage.default_desk_id().to_owned();
    state.move_session_to_desk(&ClientEndpointId::Local, "w2:p2", &default_id, &mut outcome);
    let snapshot = state
        .endpoints
        .iter()
        .find(|endpoint| endpoint.endpoint_id == state.active_endpoint_id)
        .and_then(|endpoint| endpoint.snapshot.as_deref())
        .unwrap();
    let lead = snapshot
        .agents
        .iter()
        .find(|agent| agent.pane_id == "w2:p1")
        .unwrap();
    let peer = snapshot
        .agents
        .iter()
        .find(|agent| agent.pane_id == "w2:p2")
        .unwrap();
    assert_eq!(
        state.triage.desk_for_agent(&ClientEndpointId::Local, lead),
        DEFAULT_DESK_ID
    );
    assert_eq!(
        state.triage.desk_for_agent(&ClientEndpointId::Local, peer),
        DEFAULT_DESK_ID
    );
    assert_eq!(
        state
            .triage
            .desk_for_tab(&ClientEndpointId::Local, snapshot, "w2:p2", true),
        DEFAULT_DESK_ID
    );
}

#[test]
fn empty_desk_shows_calm_canvas_and_blocks_hidden_pane_input() {
    let main = desk_agent("pane_1", "ws_1", "tab_1", "Main task", true);
    let snap = snapshot_with_agents(vec![main]);
    let mut state = state_with_snapshot(snap);
    let personal = state.triage.create_desk("Personal").unwrap();
    state.triage.switch_desk_index(0);
    state.compose(100, 28).expect("main desk");
    let main_rows = frame_rows(&state.compose(100, 28).unwrap());
    assert!(main_rows.iter().any(|row| row.contains("LIVE")));

    let mut outcome = ClientShellInput::default();
    state.switch_to_desk_index(1, &mut outcome);
    assert_eq!(state.triage.active_desk_id(), personal);
    assert!(state.active_desk_is_empty());
    let frame = state.compose(100, 28).expect("empty desk canvas");
    assert!(frame.cursor.is_none());
    let rows = frame_rows(&frame);
    let text = rows.join("\n");
    assert!(text.contains("No sessions in this desk yet"), "{text}");
    assert!(text.contains("Personal"), "{text}");
    assert!(text.contains("⌘N  new session"), "{text}");
    assert!(!text.contains("LIVE"), "hidden pane must not blit");
    assert!(!text.contains("PANE"), "hidden pane must not blit");
    assert!(state.hits.panes.is_empty());
    assert!(state.hits.pane_splits.is_empty());

    // Unmatched keys never reach the hidden background pane.
    let outcome =
        state.handle_raw_events(vec![key_press(KeyCode::Char('x'), KeyModifiers::empty())]);
    assert!(!outcome
        .requests
        .iter()
        .any(|request| matches!(request, ClientMessage::ClientShellPaneInput { .. })));
    let outcome = state.handle_raw_events(vec![RawInputEvent::Text(
        crate::input::TextCommit::new("hello"),
    )]);
    assert!(!outcome
        .requests
        .iter()
        .any(|request| matches!(request, ClientMessage::ClientShellPaneInput { .. })));

    // Bare `n` starts a new session instead.
    let outcome =
        state.handle_raw_events(vec![key_press(KeyCode::Char('n'), KeyModifiers::empty())]);
    assert!(outcome.repaint);
    assert!(sent_methods(&outcome)
        .iter()
        .any(|method| matches!(method, crate::api::schema::Method::WorkspaceCreate(_))));

    // Enter also triggers the new-session action cleanly.
    let outcome = state.handle_raw_events(vec![key_press(KeyCode::Enter, KeyModifiers::empty())]);
    assert!(sent_methods(&outcome)
        .iter()
        .any(|method| matches!(method, crate::api::schema::Method::WorkspaceCreate(_))));
}

#[test]
fn keyboard_shortcuts_switch_and_cycle_desks_while_alt_digits_focus_sessions() {
    let main = desk_agent("pane_1", "ws_1", "tab_1", "Main task", true);
    let work = desk_agent("w2:p1", "w2", "w2:t1", "Work task", false);
    let snap = snapshot_with_agents(vec![main, work]);
    let config: Config = toml::from_str("[keys]\nfocus_agent = \"alt+1..9\"").unwrap();
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    state.config.agent_first_sidebar = true;
    state.set_snapshot(Box::new(snap));
    state.set_pane_surface(surface());
    let work_id = state.triage.create_desk("Work").unwrap();
    state.triage.switch_desk_index(0);
    let work_agent = state
        .endpoints
        .iter()
        .find(|endpoint| endpoint.endpoint_id == state.active_endpoint_id)
        .and_then(|endpoint| endpoint.snapshot.as_deref())
        .and_then(|snapshot| {
            snapshot
                .agents
                .iter()
                .find(|agent| agent.pane_id == "w2:p1")
                .cloned()
        })
        .unwrap();
    assign_desk(&mut state, &ClientEndpointId::Local, &work_agent, &work_id);

    // Ctrl+2 switches to desk 2.
    state.handle_raw_events(vec![key_press(KeyCode::Char('2'), KeyModifiers::CONTROL)]);
    assert_eq!(state.triage.active_desk_id(), work_id);

    // Alt+] / Alt+[ cycle with wrap.
    state.handle_raw_events(vec![key_press(KeyCode::Char(']'), KeyModifiers::ALT)]);
    assert_eq!(state.triage.active_desk_id(), DEFAULT_DESK_ID);
    state.handle_raw_events(vec![key_press(KeyCode::Char('['), KeyModifiers::ALT)]);
    assert_eq!(state.triage.active_desk_id(), work_id);

    // Ctrl+<next desk> opens the New desk overlay when under the cap.
    state.handle_raw_events(vec![key_press(KeyCode::Char('3'), KeyModifiers::CONTROL)]);
    assert!(matches!(
        state.overlay,
        Some(ClientShellOverlay::Rename(ClientRenameOverlay {
            title: "New desk",
            target: ClientRenameTarget::NewDesk { .. },
            ..
        }))
    ));
    state.overlay = None;

    // Alt+1 resolves FocusAgent within the active desk only.
    let outcome = state.handle_raw_events(vec![key_press(KeyCode::Char('1'), KeyModifiers::ALT)]);
    let methods = sent_methods(&outcome);
    assert!(
        methods.iter().any(|method| matches!(
            method,
            crate::api::schema::Method::PaneFocus(target) if target.pane_id == "w2:p1"
        )),
        "{methods:?}"
    );
    assert!(!methods.iter().any(|method| matches!(
        method,
        crate::api::schema::Method::PaneFocus(target) if target.pane_id == "pane_1"
    )));
}

#[test]
fn switching_desks_remembers_last_focused_session_per_desk() {
    let main = desk_agent("pane_1", "ws_1", "tab_1", "Main task", true);
    let work = desk_agent("w2:p1", "w2", "w2:t1", "Work task", false);
    let snap = snapshot_with_agents(vec![main.clone(), work.clone()]);
    let mut state = state_with_snapshot(snap);
    let work_id = state.triage.create_desk("Work").unwrap();
    state.triage.switch_desk_index(0);
    assign_desk(&mut state, &ClientEndpointId::Local, &work, &work_id);
    state
        .triage
        .record_desk_focus(DEFAULT_DESK_ID, &ClientEndpointId::Local, "pane_1");
    state
        .triage
        .record_desk_focus(&work_id, &ClientEndpointId::Local, "w2:p1");
    assert_eq!(
        state.triage.desk_last_focus(DEFAULT_DESK_ID),
        Some((ClientEndpointId::Local, "pane_1".to_owned()))
    );
    assert_eq!(
        state.triage.desk_last_focus(&work_id),
        Some((ClientEndpointId::Local, "w2:p1".to_owned()))
    );

    let mut outcome = ClientShellInput::default();
    state.switch_to_desk_index(1, &mut outcome);
    assert_eq!(state.triage.active_desk_id(), work_id);
    assert_eq!(
        state
            .pending_agent_focus
            .as_ref()
            .map(|(_, pane, _)| pane.as_str()),
        Some("w2:p1")
    );
    assert!(sent_methods(&outcome).iter().any(|method| matches!(
        method,
        crate::api::schema::Method::PaneFocus(target) if target.pane_id == "w2:p1"
    )));

    let mut outcome = ClientShellInput::default();
    state.switch_to_desk_index(0, &mut outcome);
    assert_eq!(state.triage.active_desk_id(), DEFAULT_DESK_ID);
    assert_eq!(
        state
            .pending_agent_focus
            .as_ref()
            .map(|(_, pane, _)| pane.as_str()),
        Some("pane_1")
    );
    assert!(sent_methods(&outcome).iter().any(|method| matches!(
        method,
        crate::api::schema::Method::PaneFocus(target) if target.pane_id == "pane_1"
    )));
}

#[test]
fn new_sessions_from_pending_launch_land_on_the_active_desk() {
    let main = desk_agent("pane_1", "ws_1", "tab_1", "Main task", true);
    let snap = snapshot_with_agents(vec![main.clone()]);
    let mut state = state_with_snapshot(snap.clone());
    let work_id = state.triage.create_desk("Work").unwrap();
    state.arm_session_launch();
    let new_agent = desk_agent("w2:p1", "w2", "w2:t1", "New work", true);
    let mut next = snapshot_with_agents(vec![main, new_agent.clone()]);
    next.revision += 1;
    next.workspaces[1].tokens = vec![("launch_origin".into(), "pane_1".into())];
    next.focused_workspace_id = Some("w2".into());
    next.focused_tab_id = Some("w2:t1".into());
    next.focused_pane_id = Some("w2:p1".into());
    state.set_endpoint_snapshot(&ClientEndpointId::Local, Box::new(next));
    let mut outcome = ClientShellInput::default();
    state.tick_session_launch(std::time::Instant::now(), &mut outcome);
    assert_eq!(
        state
            .triage
            .desk_for_agent(&ClientEndpointId::Local, &new_agent),
        work_id
    );
    assert!(sent_methods(&outcome).iter().any(|method| matches!(
        method,
        crate::api::schema::Method::PaneReportMetadata(params)
            if params.pane_id == "w2:p1"
                && params.tokens.get("triage_desk").and_then(|v| v.as_deref())
                    == Some(work_id.as_str())
    )));
    let snapshot = state.snapshot.as_deref().unwrap();
    let main_agent = snapshot
        .agents
        .iter()
        .find(|agent| agent.pane_id == "pane_1")
        .unwrap();
    assert_eq!(
        state
            .triage
            .desk_for_agent(&ClientEndpointId::Local, main_agent),
        DEFAULT_DESK_ID
    );
}

#[test]
fn desk_strip_renders_compact_and_wide_with_hits_inside_sidebar() {
    let main = desk_agent("pane_1", "ws_1", "tab_1", "Main task", true);
    let snap = snapshot_with_agents(vec![main]);
    let mut state = state_with_snapshot(snap);
    state.triage.create_desk("Work");
    state.triage.create_desk("Personal");
    state.triage.switch_desk_index(0);
    // Widen the sidebar to exercise natural pill names.
    state.sidebar_width = 36;
    state.compose(120, 30).expect("wide strip");
    assert_eq!(state.hits.desk_tabs.len(), 3);
    let sidebar = state.layout(120, 30).sidebar;
    assert!(state.hits.new_desk_button.width > 0);
    assert!(
        state.hits.new_desk_button.right() <= sidebar.right(),
        "{:?} {:?}",
        state.hits.new_desk_button,
        sidebar
    );
    for (rect, id) in &state.hits.desk_tabs {
        assert!(!id.is_empty());
        assert!(rect.x >= sidebar.x);
        assert!(rect.right() <= sidebar.right());
        assert_eq!(rect.y, state.hits.desk_tabs[0].0.y);
    }
    for pair in state.hits.desk_tabs.windows(2) {
        assert!(pair[0].0.right() <= pair[1].0.x);
    }
    assert!(state.hits.desk_tabs.last().unwrap().0.right() <= state.hits.new_desk_button.x);
    let rows = frame_rows(&state.compose(120, 30).unwrap());
    let text = rows.join("\n");
    assert!(text.contains("1 Main"), "{text}");
    assert!(text.contains("2 Work"), "{text}");
    assert!(text.contains("3 Personal"), "{text}");

    // Max desks on the narrowest sidebar must still stay inside the strip row.
    while state.triage.desks().len() < MAX_DESKS {
        state.triage.create_desk("Desk");
    }
    state.triage.switch_desk_index(0);
    state.sidebar_width = 18;
    state.compose(80, 30).expect("narrow strip");
    let sidebar = state.layout(80, 30).sidebar;
    assert_eq!(state.hits.desk_tabs.len(), MAX_DESKS);
    for (rect, _) in &state.hits.desk_tabs {
        assert!(rect.x >= sidebar.x);
        assert!(rect.right() <= sidebar.right());
        assert_eq!(rect.width, 1);
        assert_eq_rect_y(rect, state.hits.desk_tabs[0].0.y);
    }
    assert_eq!(state.hits.new_desk_button, Rect::default());
}

fn assert_eq_rect_y(rect: &Rect, y: u16) {
    assert_eq!(rect.y, y);
}

#[test]
fn right_clicking_desk_tab_offers_rename_new_and_safe_delete() {
    let main = desk_agent("pane_1", "ws_1", "tab_1", "Main task", true);
    let snap = snapshot_with_agents(vec![main]);
    let mut state = state_with_snapshot(snap);
    let work_id = state.triage.create_desk("Work").unwrap();
    state.triage.create_desk("Personal");
    state.compose(120, 30).expect("strip");
    let rect = state
        .hits
        .desk_tabs
        .iter()
        .find(|(_, id)| id == &work_id)
        .map(|(rect, _)| *rect)
        .expect("work tab");
    state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Right),
        column: rect.x + 1,
        row: rect.y,
        modifiers: KeyModifiers::empty(),
    })]);
    let labels = match state.overlay.as_ref() {
        Some(ClientShellOverlay::ContextMenu(menu)) => menu
            .items()
            .into_iter()
            .map(|item| item.label)
            .collect::<Vec<_>>(),
        other => panic!("expected desk context menu, got {other:?}"),
    };
    assert_eq!(labels, vec!["Rename desk", "New desk", "Delete desk"]);

    // Delete moves the desk's sessions to the first desk, never closes them.
    let snapshot = state
        .endpoints
        .iter()
        .find(|endpoint| endpoint.endpoint_id == state.active_endpoint_id)
        .and_then(|endpoint| endpoint.snapshot.as_deref())
        .unwrap();
    let agent = snapshot.agents[0].clone();
    assign_desk(&mut state, &ClientEndpointId::Local, &agent, &work_id);
    state.triage.switch_desk_id(&work_id);
    assert!(state.triage.delete_desk(&work_id));
    assert_eq!(state.triage.active_desk_id(), DEFAULT_DESK_ID);
    assert_eq!(
        state
            .triage
            .desk_for_agent(&ClientEndpointId::Local, &agent),
        DEFAULT_DESK_ID
    );
}

#[test]
fn empty_desk_blocks_destructive_pane_actions_on_hidden_desks() {
    let main = desk_agent("pane_1", "ws_1", "tab_1", "Work task", true);
    let snap = snapshot_with_agents(vec![main]);
    let mut state = state_with_snapshot(snap);
    state.triage.create_desk("Personal");
    assert!(state.active_desk_is_empty());

    let mut outcome = ClientShellInput::default();
    state.record_binding(
        crate::input::KeybindMatch::Action(crate::input::KeybindAction::CloseWorkspace),
        &mut outcome,
    );
    assert!(
        outcome.actions.is_empty(),
        "CloseWorkspace must not touch hidden desk"
    );
    assert!(
        state.overlay.is_none(),
        "must not open close confirmation for hidden desk"
    );

    let split_outcome = state.handle_raw_events(vec![RawInputEvent::Key(
        crossterm::event::KeyEvent::new(
            KeyCode::Char('S'),
            KeyModifiers::ALT | KeyModifiers::SHIFT,
        )
        .into(),
    )]);
    assert!(split_outcome.actions.is_empty());
    assert!(
        state.overlay.is_none(),
        "Alt+Shift+S must not split hidden desk pane"
    );
}

#[test]
fn hidden_desk_blocks_prefix_menus_triage_global_menu_tab_bar_and_resize() {
    let main = desk_agent("pane_1", "ws_1", "tab_1", "Work task", true);
    let snap = snapshot_with_agents(vec![main]);
    let config: Config = toml::from_str("[keys]\nprefix = \"ctrl+space\"\n").unwrap();
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    state.config.agent_first_sidebar = true;
    state.set_snapshot(Box::new(snap));
    state.set_pane_surface(surface());
    state.triage.create_desk("Personal");
    assert!(state.focused_pane_hidden_by_desk());

    // Tab bar and + pane hits must be cleared on hidden desks.
    state.compose(120, 32).expect("hidden desk frame");
    assert!(
        state.hits.tabs.is_empty(),
        "hidden desk must clear tab hits"
    );
    assert_eq!(state.hits.new_tab, Rect::default());
    assert_eq!(state.hits.tab_scroll_left, Rect::default());
    assert_eq!(state.hits.tab_scroll_right, Rect::default());
    assert_eq!(state.hits.new_pane, Rect::default());

    let prefix = || key_press(KeyCode::Char(' '), KeyModifiers::CONTROL);

    // Prefix twice must NOT forward the prefix key to the hidden pane.
    let doubled = state.handle_raw_events(vec![prefix(), prefix()]);
    assert!(
        !doubled
            .requests
            .iter()
            .any(|req| matches!(req, ClientMessage::ClientShellPaneInput { .. })),
        "prefix twice leaked input to hidden pane"
    );

    // Prefix + '.', 't', 'S', 'a', 'l', 'u' must all be blocked on a hidden desk.
    for ch in ['.', 't', 'S', 'a', 'l', 'u'] {
        let out = state.handle_raw_events(vec![
            prefix(),
            key_press(KeyCode::Char(ch), KeyModifiers::empty()),
        ]);
        assert!(
            state.overlay.is_none(),
            "prefix+{ch} opened overlay on hidden desk: {:?}",
            state.overlay
        );
        assert!(
            out.actions.is_empty(),
            "prefix+{ch} sent actions to hidden desk: {:?}",
            out.actions
        );
    }

    // SwapPane, EnterResizeMode, ResizePane, NewTab, EditScrollback, ClearPane are blocked.
    for action in [
        crate::input::KeybindAction::SwapPaneLeft,
        crate::input::KeybindAction::EnterResizeMode,
        crate::input::KeybindAction::ResizePaneLeft,
        crate::input::KeybindAction::NewTab,
        crate::input::KeybindAction::EditScrollback,
        crate::input::KeybindAction::ClearPane,
    ] {
        let mut out = ClientShellInput::default();
        state.record_binding(crate::input::KeybindMatch::Action(action), &mut out);
        assert!(out.actions.is_empty(), "{action:?} leaked action");
        assert_eq!(
            state.mode,
            ClientShellMode::Terminal,
            "{action:?} changed mode"
        );
        assert!(state.overlay.is_none(), "{action:?} opened overlay");
    }

    // Global menu (prefix+m) opens, omits pane actions, and open_split_picker(None, _) is a no-op.
    state.handle_raw_events(vec![
        prefix(),
        key_press(KeyCode::Char('m'), KeyModifiers::empty()),
    ]);
    assert!(matches!(
        state.overlay,
        Some(ClientShellOverlay::GlobalMenu(_))
    ));
    let menu_frame = state.compose(120, 32).expect("global menu frame");
    let menu_text = frame_rows(&menu_frame).join("\n");
    assert!(menu_text.contains("New session"), "{menu_text}");
    assert!(
        !menu_text.contains("New pane"),
        "hidden desk menu showed New pane:\n{menu_text}"
    );
    assert!(
        !menu_text.contains("Split & steer"),
        "hidden desk menu showed Split & steer:\n{menu_text}"
    );
    state.overlay = None;

    state.open_split_picker(None, false);
    assert!(
        state.overlay.is_none(),
        "open_split_picker(None, false) opened on hidden desk"
    );
    state.open_split_picker(None, true);
    assert!(
        state.overlay.is_none(),
        "open_split_picker(None, true) opened on hidden desk"
    );
}

#[test]
fn non_empty_desk_with_collapsed_later_or_offline_machine_still_hides_other_desk_pane() {
    // Case 1: Personal desk has a session, but it is in collapsed Later.
    let main = desk_agent("pane_1", "ws_1", "tab_1", "Work task", true);
    let personal_agent = desk_agent("w2:p1", "w2", "w2:t1", "Personal later", false);
    let snap = snapshot_with_agents(vec![main.clone(), personal_agent.clone()]);
    let mut state = state_with_snapshot(snap);
    let personal_id = state.triage.create_desk("Personal").unwrap();
    state.triage.switch_desk_index(0);
    assign_desk(
        &mut state,
        &ClientEndpointId::Local,
        &personal_agent,
        &personal_id,
    );
    let key = TriageState::key_for(&ClientEndpointId::Local, &personal_agent);
    let fb = TriageState::fallback_key(&ClientEndpointId::Local, &personal_agent.pane_id);
    state
        .triage
        .set_lane(key, fb, super::super::triage::AgentLane::Later);
    state.triage.later_collapsed = true;

    let mut outcome = ClientShellInput::default();
    state.switch_to_desk_index(1, &mut outcome);
    assert_eq!(state.triage.active_desk_id(), personal_id);
    assert!(state.active_desk_has_sessions());
    assert!(
        state.focused_pane_hidden_by_desk(),
        "desk with only collapsed Later session must still hide Work's focused pane"
    );

    let frame = state.compose(100, 28).expect("collapsed later desk frame");
    let text = frame_rows(&frame).join("\n");
    assert!(
        text.contains("No active session selected in this desk"),
        "{text}"
    );
    assert!(
        !text.contains("LIVE"),
        "Work pane leaked onto Personal desk"
    );
    assert!(state.hits.panes.is_empty());

    // Typing (including bare 'n') must neither leak to Work nor spawn a spurious session.
    let typed = state.handle_raw_events(vec![
        key_press(KeyCode::Char('x'), KeyModifiers::empty()),
        key_press(KeyCode::Char('n'), KeyModifiers::empty()),
    ]);
    assert!(typed.requests.is_empty());
    assert!(typed.actions.is_empty());

    // Case 2: Personal desk has a session only on an offline remote machine.
    let (mut multi, remote_id) = super::endpoints::state_with_remote();
    multi.config.agent_first_sidebar = true;
    multi.set_snapshot(Box::new(snapshot_with_agents(vec![main])));
    multi.set_pane_surface(surface());
    let remote_agent = desk_agent("r1:p1", "r1", "r1:t1", "Remote personal", false);
    multi.set_endpoint_snapshot(
        &remote_id,
        Box::new(snapshot_with_agents(vec![remote_agent.clone()])),
    );
    let off_desk = multi.triage.create_desk("Personal").unwrap();
    multi.triage.switch_desk_index(0);
    assign_desk(&mut multi, &remote_id, &remote_agent, &off_desk);
    if let Some(ep) = multi
        .endpoints
        .iter_mut()
        .find(|ep| ep.endpoint_id == remote_id)
    {
        ep.status = ClientEndpointStatus::Reconnecting;
    }
    let mut out = ClientShellInput::default();
    multi.switch_to_desk_index(1, &mut out);
    assert!(multi.active_desk_has_sessions());
    assert!(
        multi.focused_pane_hidden_by_desk(),
        "desk with only offline remote session must still hide local Work pane"
    );
    let frame = multi.compose(100, 28).expect("offline desk frame");
    let text = frame_rows(&frame).join("\n");
    assert!(
        !text.contains("LIVE"),
        "Work pane leaked onto offline Personal desk"
    );
    let leaked =
        multi.handle_raw_events(vec![key_press(KeyCode::Char('a'), KeyModifiers::empty())]);
    assert!(leaked.requests.is_empty());
}

#[test]
fn hidden_desk_occludes_kitty_graphics_from_hidden_panes() {
    use crate::protocol::{
        SurfaceGraphicsAsset, SurfaceGraphicsAssetKey, SurfaceGraphicsFormat,
        SurfaceGraphicsPlacement, SurfaceGraphicsSource, SurfaceGraphicsTarget,
    };

    let main = desk_agent("pane_1", "ws_1", "tab_1", "Work task", true);
    let snap = snapshot_with_agents(vec![main]);
    let mut state = state_with_snapshot(snap);
    let mut pane_surface = surface();
    let key = SurfaceGraphicsAssetKey {
        source: SurfaceGraphicsSource::Terminal {
            target: SurfaceGraphicsTarget::Pane {
                pane_id: "pane_1".into(),
            },
            image_id: 91,
        },
        image_width: 1,
        image_height: 1,
        format: SurfaceGraphicsFormat::Rgba,
        data_len: 4,
        data_fingerprint: 91,
    };
    pane_surface.graphics.assets.push(SurfaceGraphicsAsset {
        key: key.clone(),
        data: vec![1, 2, 3, 4],
    });
    pane_surface
        .graphics
        .placements
        .push(SurfaceGraphicsPlacement {
            asset: key,
            logical_placement_id: 91,
            x: 0,
            y: 0,
            cols: 2,
            rows: 2,
            source_x: 0,
            source_y: 0,
            source_width: 1,
            source_height: 1,
            x_offset: 0,
            y_offset: 0,
            z: 0,
            scrollback_offset: 0,
        });
    state.set_pane_surface(pane_surface);

    // On Main desk, the Kitty image is uploaded and placed.
    let main_frame = state.compose(100, 28).expect("main graphics frame");
    let main_gfx = String::from_utf8_lossy(&main_frame.graphics.into_inline_bytes()).into_owned();
    assert!(
        main_gfx.contains("a=p") || main_gfx.contains("a=T"),
        "expected placement on Main: {main_gfx:?}"
    );

    // Switching to Personal hides the main-pane image (emits delete, no placement).
    state.triage.create_desk("Personal");
    assert!(state.focused_pane_hidden_by_desk());
    let hidden_frame = state.compose(100, 28).expect("hidden desk graphics frame");
    let hidden_gfx =
        String::from_utf8_lossy(&hidden_frame.graphics.into_inline_bytes()).into_owned();
    assert!(
        hidden_gfx.contains("a=d"),
        "expected hidden desk to delete Work's Kitty image placement: {hidden_gfx:?}"
    );
    assert!(
        !hidden_gfx.contains("a=p") && !hidden_gfx.contains("a=T"),
        "Work's Kitty image must not be placed on Personal desk: {hidden_gfx:?}"
    );
}

#[test]
fn activating_notification_for_another_desk_switches_to_that_desk() {
    let mut main = desk_agent("pane_1", "ws_1", "tab_1", "Work task", true);
    main.agent_status = AgentStatus::Blocked;
    let snap = snapshot_with_agents(vec![main]);
    let mut state = state_with_snapshot(snap);
    state.config.toast_delivery = crate::config::ToastDelivery::Herdr;
    state.config.toast_delay_seconds = 0;
    state.triage.create_desk("Personal");
    assert!(state.focused_pane_hidden_by_desk());

    let event = SemanticNotification {
        kind: SemanticNotificationKind::NeedsAttention,
        title: "Work needs you".into(),
        body: Some("Approve?".into()),
        agent: Some("claude".into()),
        workspace_id: Some("ws_1".into()),
        tab_id: Some("tab_1".into()),
        pane_id: Some("pane_1".into()),
        sound: None,
        position: None,
    };
    let (_, repaint) =
        state.receive_notification(&ClientEndpointId::Local, event, std::time::Instant::now());
    assert!(repaint);
    assert!(
        state.visible_notification.is_some(),
        "notification for hidden Work desk must not be suppressed as active"
    );

    let mut outcome = ClientShellInput::default();
    state.focus_visible_notification(&mut outcome);
    assert_eq!(state.triage.active_desk_id(), DEFAULT_DESK_ID);
    assert!(!state.focused_pane_hidden_by_desk());
    assert!(sent_methods(&outcome).iter().any(|method| matches!(
        method,
        crate::api::schema::Method::PaneFocus(target) if target.pane_id == "pane_1"
    )));
}

#[test]
fn deleting_desk_clears_server_metadata_and_never_reuses_desk_id() {
    let mut work_agent = desk_agent("pane_1", "ws_1", "tab_1", "Work task", true);
    work_agent
        .tokens
        .push(("triage_desk".into(), "desk-2".into()));
    let snap = snapshot_with_agents(vec![work_agent.clone()]);
    let mut state = state_with_snapshot(snap);
    let desk_2 = state.triage.create_desk("\u{202E}Work\u{200B}").unwrap();
    assert_eq!(desk_2, "desk-2");
    assert_eq!(state.triage.active_desk().name, "Work");
    assign_desk(&mut state, &ClientEndpointId::Local, &work_agent, &desk_2);

    // Delete via desk context menu to exercise server metadata clearing.
    state.compose(120, 30).expect("strip");
    let rect = state
        .hits
        .desk_tabs
        .iter()
        .find(|(_, id)| id == &desk_2)
        .map(|(rect, _)| *rect)
        .expect("desk-2 tab");
    state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Right),
        column: rect.x + 1,
        row: rect.y,
        modifiers: KeyModifiers::empty(),
    })]);
    let delete_index = match state.overlay.as_ref() {
        Some(ClientShellOverlay::ContextMenu(menu)) => menu
            .items()
            .iter()
            .position(|item| item.action == ClientContextMenuAction::DeskDelete)
            .expect("Delete desk item"),
        other => panic!("expected desk menu, got {other:?}"),
    };
    let mut outcome = ClientShellInput::default();
    state.activate_context_menu_item(delete_index, &mut outcome);
    assert!(
        sent_methods(&outcome).iter().any(|method| matches!(
            method,
            crate::api::schema::Method::PaneReportMetadata(params)
                if params.pane_id == "pane_1"
                    && matches!(params.tokens.get("triage_desk"), Some(None))
        )),
        "deleting desk must clear triage_desk token on server: {:?}",
        sent_methods(&outcome)
    );

    // Persisting and creating a new desk allocates desk-3, never reusing desk-2.
    let json = serde_json::to_string(&state.triage).unwrap();
    let mut reloaded: TriageState = serde_json::from_str(&json).unwrap();
    let next_id = reloaded.create_desk("Personal").unwrap();
    assert_eq!(next_id, "desk-3", "deleted desk ID must never be reused");
    assert_eq!(
        reloaded.desk_for_agent(&ClientEndpointId::Local, &work_agent),
        DEFAULT_DESK_ID,
        "stale triage_desk=desk-2 token must not pull old session into desk-3"
    );
}

#[test]
fn opaque_cmd_launcher_on_empty_desk_lands_new_local_session_on_active_desk() {
    let main = desk_agent("pane_1", "ws_1", "tab_1", "Work task", true);
    let mut snap = snapshot_with_agents(vec![main.clone()]);
    snap.commands = vec![crate::protocol::ClientShellCommand {
        command_id: "cmd_1".into(),
        binding_label: "alt+n".into(),
        binding_labels: vec!["alt+n".into()],
        action: crate::protocol::ClientShellCommandAction::Popup,
        description: None,
    }];
    let config: Config = toml::from_str(
        r#"
[[keys.command]]
key = ["alt+n"]
type = "popup"
command = "cmd_1"
"#,
    )
    .unwrap();
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    state.config.agent_first_sidebar = true;
    state.set_snapshot(Box::new(snap));
    state.set_pane_surface(surface());

    let personal_id = state.triage.create_desk("Personal").unwrap();
    assert!(state.focused_pane_hidden_by_desk());

    // Pressing bare 'n' on empty Personal must invoke opaque cmd_1 AND arm launch for Personal.
    let launch_out =
        state.handle_raw_events(vec![key_press(KeyCode::Char('n'), KeyModifiers::empty())]);
    assert!(
        sent_methods(&launch_out).iter().any(|method| matches!(
            method,
            crate::api::schema::Method::CommandInvoke(params) if params.command_id == "cmd_1"
        )),
        "bare 'n' must invoke opaque launcher cmd_1: {:?}",
        sent_methods(&launch_out)
    );
    assert!(
        state.pending_session_launch.is_some(),
        "opaque launcher cmd_1 must arm pending_session_launch"
    );

    // Server creates a local workspace, tags launch_origin=pane_1, and ALREADY moves focus to w2:p1.
    let new_agent = desk_agent("w2:p1", "w2", "w2:t1", "Personal task", true);
    let mut next = snapshot_with_agents(vec![main, new_agent.clone()]);
    next.revision += 1;
    next.workspaces[1].tokens = vec![("launch_origin".into(), "pane_1".into())];
    next.focused_workspace_id = Some("w2".into());
    next.focused_tab_id = Some("w2:t1".into());
    next.focused_pane_id = Some("w2:p1".into());
    state.set_endpoint_snapshot(&ClientEndpointId::Local, Box::new(next));
    state.popup_pending = false;
    state.popup_terminal_id = None;

    let mut tick_out = ClientShellInput::default();
    state.tick_session_launch(std::time::Instant::now(), &mut tick_out);
    assert_eq!(
        state
            .triage
            .desk_for_agent(&ClientEndpointId::Local, &new_agent),
        personal_id,
        "new local session from opaque cmd_1 must land on Personal desk"
    );
    assert!(
        !state.focused_pane_hidden_by_desk(),
        "new local session must be immediately visible on Personal desk"
    );
    assert!(
        state.pending_session_launch.is_none(),
        "pending_session_launch must disarm once the launched session is assigned"
    );
    assert!(sent_methods(&tick_out).iter().any(|method| matches!(
        method,
        crate::api::schema::Method::PaneReportMetadata(params)
            if params.pane_id == "w2:p1"
                && params.tokens.get("triage_desk").and_then(|v| v.as_deref())
                    == Some(personal_id.as_str())
    )));
}

#[test]
fn splits_workers_tabs_and_worktrees_inherit_origin_desk() {
    let main = desk_agent("pane_1", "ws_1", "tab_1", "Personal task", true);
    let snap = snapshot_with_agents(vec![main.clone()]);
    let mut state = state_with_snapshot(snap);
    let personal_id = state.triage.create_desk("Personal").unwrap();
    assign_desk(&mut state, &ClientEndpointId::Local, &main, &personal_id);

    // 1. Direct TabCreate inherits workspace desk.
    let mut out = ClientShellInput::default();
    state.push_endpoint_method(
        crate::api::schema::Method::TabCreate(crate::api::schema::TabCreateParams {
            workspace_id: Some("ws_1".into()),
            cwd: None,
            focus: true,
            label: None,
            env: Default::default(),
        }),
        &mut out,
    );
    let req_id = match &out.actions[0] {
        ClientShellAction::Endpoint { request, .. } => request.id.clone(),
        other => panic!("expected endpoint request, got {other:?}"),
    };
    let mut new_pane = crate::api::schema::PaneInfo {
        pane_id: "pane_tab2".into(),
        terminal_id: "term_tab2".into(),
        workspace_id: "ws_1".into(),
        tab_id: "tab_2".into(),
        focused: true,
        cwd: None,
        foreground_cwd: None,
        restore_error: None,
        label: None,
        agent: None,
        title: None,
        terminal_title: None,
        terminal_title_stripped: None,
        display_agent: None,
        agent_status: AgentStatus::Idle,
        state_labels: HashMap::new(),
        tokens: HashMap::new(),
        agent_session: None,
        scroll: None,
        revision: 1,
    };
    let tab_info = crate::api::schema::TabInfo {
        tab_id: "tab_2".into(),
        workspace_id: "ws_1".into(),
        number: 2,
        label: "2".into(),
        focused: true,
        pane_count: 1,
        agent_status: AgentStatus::Idle,
    };
    let (_, actions) = state.handle_endpoint_result(
        "boot-1",
        &req_id,
        Ok(crate::api::schema::ResponseResult::TabCreated {
            tab: tab_info,
            root_pane: new_pane.clone(),
        }),
    );
    assert!(actions.iter().any(|action| matches!(
        action,
        ClientShellAction::Endpoint { request, .. }
            if matches!(
                &request.method,
                crate::api::schema::Method::PaneReportMetadata(params)
                    if params.pane_id == "pane_tab2"
                        && params.tokens.get("triage_desk").and_then(|v| v.as_deref())
                            == Some(personal_id.as_str())
            )
    )));

    // 2. Direct PaneSplit inherits tab desk (so closing first pane keeps remaining pane on Personal).
    let mut split_out = ClientShellInput::default();
    state.push_endpoint_method(
        crate::api::schema::Method::PaneSplit(crate::api::schema::PaneSplitParams {
            workspace_id: Some("ws_1".into()),
            target_pane_id: Some("pane_1".into()),
            direction: crate::api::schema::SplitDirection::Right,
            ratio: None,
            cwd: None,
            focus: true,
            right_click: Default::default(),
            env: Default::default(),
        }),
        &mut split_out,
    );
    let split_req_id = match &split_out.actions[0] {
        ClientShellAction::Endpoint { request, .. } => request.id.clone(),
        other => panic!("expected split request, got {other:?}"),
    };
    new_pane.pane_id = "pane_split2".into();
    new_pane.tab_id = "tab_1".into();
    let (_, split_actions) = state.handle_endpoint_result(
        "boot-1",
        &split_req_id,
        Ok(crate::api::schema::ResponseResult::PaneInfo { pane: new_pane }),
    );
    assert!(split_actions.iter().any(|action| matches!(
        action,
        ClientShellAction::Endpoint { request, .. }
            if matches!(
                &request.method,
                crate::api::schema::Method::PaneReportMetadata(params)
                    if params.pane_id == "pane_split2"
                        && params.tokens.get("triage_desk").and_then(|v| v.as_deref())
                            == Some(personal_id.as_str())
            )
    )));
    // Even if pane_1 closes, pane_split2 alone still resolves to Personal.
    let split_survivor = desk_agent("pane_split2", "ws_1", "tab_1", "Survivor", true);
    let survivor_snap = snapshot_with_agents(vec![split_survivor]);
    assert_eq!(
        state.triage.desk_for_tab(
            &ClientEndpointId::Local,
            &survivor_snap,
            "pane_split2",
            true
        ),
        personal_id
    );
}

#[test]
fn hidden_desk_isolates_quick_ask_and_blocks_non_shipped_custom_commands() {
    let main = desk_agent("pane_1", "ws_1", "tab_1", "Secret Work", true);
    let mut snap = snapshot_with_agents(vec![main]);
    snap.panes[0].label = Some("Secret Work Pane".into());
    snap.panes[0].cwd = Some("/secret/work/repo".into());
    snap.commands = vec![
        crate::protocol::ClientShellCommand {
            command_id: "cmd_shell".into(),
            binding_label: "alt+x".into(),
            binding_labels: vec!["alt+x".into()],
            action: crate::protocol::ClientShellCommandAction::Shell,
            description: None,
        },
        crate::protocol::ClientShellCommand {
            command_id: "cmd_2".into(),
            binding_label: "alt+u".into(),
            binding_labels: vec!["alt+u".into()],
            action: crate::protocol::ClientShellCommandAction::Popup,
            description: None,
        },
    ];
    let config: Config = toml::from_str(
        r#"
[[keys.command]]
key = ["alt+x"]
type = "shell"
command = "cmd_shell"

[[keys.command]]
key = ["alt+u"]
type = "popup"
command = "cmd_2"
"#,
    )
    .unwrap();
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    state.config.agent_first_sidebar = true;
    state.set_snapshot(Box::new(snap));
    state.set_pane_surface(surface());
    state.triage.create_desk("Personal");
    assert!(state.focused_pane_hidden_by_desk());

    // Quick Ask opens with NO hidden pane label or cwd, and +pane refuses PaneRead.
    state.handle_raw_events(vec![key_press(KeyCode::Char('q'), KeyModifiers::ALT)]);
    match state.overlay.as_ref() {
        Some(ClientShellOverlay::QuickAsk(qa)) => {
            assert_eq!(
                qa.pane_label, None,
                "Quick Ask must not leak hidden pane label"
            );
            assert_eq!(qa.pane_cwd, None, "Quick Ask must not leak hidden pane cwd");
        }
        other => panic!("expected QuickAsk overlay, got {other:?}"),
    }
    let mut qa_out = ClientShellInput::default();
    state.toggle_quick_ask_pane_context(&mut qa_out);
    assert!(
        qa_out.actions.is_empty(),
        "Quick Ask +pane must not issue PaneRead on hidden desk: {:?}",
        qa_out.actions
    );
    if let Some(ClientShellOverlay::QuickAsk(qa)) = state.overlay.as_ref() {
        assert!(!qa.include_pane_context);
    }
    state.overlay = None;

    // Arbitrary user custom shell command is blocked on hidden desk.
    let blocked = state.handle_raw_events(vec![key_press(KeyCode::Char('x'), KeyModifiers::ALT)]);
    assert!(
        blocked.actions.is_empty(),
        "non-shipped custom command must be blocked on hidden desk"
    );

    // Opaque telemetry popup (cmd_2 / alt+u) is still allowed on hidden desk.
    let allowed = state.handle_raw_events(vec![key_press(KeyCode::Char('u'), KeyModifiers::ALT)]);
    assert!(
        sent_methods(&allowed).iter().any(|method| matches!(
            method,
            crate::api::schema::Method::CommandInvoke(params) if params.command_id == "cmd_2"
        )),
        "telemetry popup should remain allowed on hidden desk"
    );
}

#[test]
fn hidden_work_is_not_marked_seen_and_moves_and_triage_preserve_desks() {
    let mut work = desk_agent("pane_1", "ws_1", "tab_1", "Work task", true);
    work.agent_status = AgentStatus::Done;
    work.state_change_seq = 5;
    let snap = snapshot_with_agents(vec![work.clone()]);
    let mut state = state_with_snapshot(snap.clone());
    let personal_id = state.triage.create_desk("Personal").unwrap();
    assert!(state.focused_pane_hidden_by_desk());

    // 1. Receiving a Done snapshot & acknowledging surface while hidden behind Personal
    // must NEVER mark Work as seen or clear its Done status.
    let mut next_snap = snap.clone();
    next_snap.revision += 1;
    state.set_endpoint_snapshot(&ClientEndpointId::Local, Box::new(next_snap));
    assert!(!state.acknowledge_active_surface_agents(&surface()));
    // Switch away/observe another snapshot while still on Personal: Work remains Done & unseen.
    let mut next_snap2 = snap.clone();
    next_snap2.revision += 2;
    state.set_endpoint_snapshot(&ClientEndpointId::Local, Box::new(next_snap2));
    let row_state = state.triage.row_state(&ClientEndpointId::Local, &work);
    assert_eq!(row_state.status, AgentStatus::Done);
    assert!(
        !row_state.seen,
        "hidden Work pane must not be marked seen behind Personal"
    );

    // 2. Moving a session with server token triage_desk=desk-2 back to Main takes effect immediately.
    let mut server_tagged = desk_agent("pane_1", "ws_1", "tab_1", "Tagged", true);
    server_tagged
        .tokens
        .push(("triage_desk".into(), personal_id.clone()));
    let mut tagged_snap = snapshot_with_agents(vec![server_tagged.clone()]);
    tagged_snap.revision = 8;
    state.set_snapshot(Box::new(tagged_snap));
    let mut move_out = ClientShellInput::default();
    state.move_session_to_desk(
        &ClientEndpointId::Local,
        "pane_1",
        DEFAULT_DESK_ID,
        &mut move_out,
    );
    assert_eq!(
        state
            .triage
            .desk_for_agent(&ClientEndpointId::Local, &server_tagged),
        DEFAULT_DESK_ID,
        "moving back to Main must override stale server token immediately"
    );
    assert!(sent_methods(&move_out).iter().any(|method| matches!(
        method,
        crate::api::schema::Method::PaneReportMetadata(params)
            if params.pane_id == "pane_1"
                && matches!(params.tokens.get("triage_desk"), Some(None))
    )));

    // 3. Lane change on a session whose desk lives ONLY in the server token preserves triage_desk.
    let mut token_only = desk_agent("pane_2", "ws_2", "tab_2", "Token Only", true);
    token_only
        .tokens
        .push(("triage_desk".into(), personal_id.clone()));
    state.triage.switch_desk_id(&personal_id);
    let mut token_snap = snapshot_with_agents(vec![token_only]);
    token_snap.revision = 10;
    state.set_snapshot(Box::new(token_snap));
    let mut lane_out = ClientShellInput::default();
    state.toggle_focused_agent_lane(super::super::triage::AgentLane::Later, &mut lane_out);
    assert!(
        sent_methods(&lane_out).iter().any(|method| matches!(
            method,
            crate::api::schema::Method::PaneReportMetadata(params)
                if params.pane_id == "pane_2"
                    && params.tokens.get("triage_desk").and_then(|v| v.as_deref())
                        == Some(personal_id.as_str())
        )),
        "lane change must preserve server-only triage_desk token: {:?}",
        sent_methods(&lane_out)
    );

    // 4. Mobile switcher target helper switches desk when picking a session from another desk.
    let mut work_snap = snapshot_with_agents(vec![work]);
    work_snap.revision = 11;
    state.set_snapshot(Box::new(work_snap));
    assert_eq!(state.triage.active_desk_id(), personal_id);
    state.switch_desk_for_target(&ClientEndpointId::Local, None, None, Some("pane_1"));
    assert_eq!(state.triage.active_desk_id(), DEFAULT_DESK_ID);
}

#[test]
fn cancelled_picker_does_not_steal_later_untagged_workspaces() {
    let main = desk_agent("pane_1", "ws_1", "tab_1", "Work task", true);
    let mut snap = snapshot_with_agents(vec![main.clone()]);
    snap.commands = vec![crate::protocol::ClientShellCommand {
        command_id: "cmd_1".into(),
        binding_label: "alt+n".into(),
        binding_labels: vec!["alt+n".into()],
        action: crate::protocol::ClientShellCommandAction::Popup,
        description: None,
    }];
    let config: Config = toml::from_str(
        r#"
[[keys.command]]
key = ["alt+n"]
type = "popup"
command = "cmd_1"
"#,
    )
    .unwrap();
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    state.config.agent_first_sidebar = true;
    state.set_snapshot(Box::new(snap));
    state.set_pane_surface(surface());

    let personal_id = state.triage.create_desk("Personal").unwrap();
    assert_eq!(state.triage.active_desk_id(), personal_id);

    // Open picker on Personal, then cancel (Esc) without creating a workspace.
    state.handle_raw_events(vec![key_press(KeyCode::Char('n'), KeyModifiers::empty())]);
    assert!(state.pending_session_launch.is_some());
    state.popup_pending = false;
    state.popup_terminal_id = None;

    // Switch back to Main and create an untagged workspace (e.g. worktree or MCP worker).
    let mut switch_out = ClientShellInput::default();
    state.switch_to_desk_index(0, &mut switch_out);
    assert_eq!(state.triage.active_desk_id(), DEFAULT_DESK_ID);

    let worker = desk_agent("w2:p1", "w2", "w2:t1", "Worktree / MCP worker", true);
    let mut next = snapshot_with_agents(vec![main, worker.clone()]);
    next.revision += 1;
    // Deliberately NO launch_origin token.
    state.set_snapshot(Box::new(next));

    let mut tick_out = ClientShellInput::default();
    state.tick_session_launch(std::time::Instant::now(), &mut tick_out);
    assert_eq!(
        state
            .triage
            .desk_for_agent(&ClientEndpointId::Local, &worker),
        DEFAULT_DESK_ID,
        "cancelled Personal picker must NOT steal later untagged workspaces on Main"
    );
    assert!(
        !state.focused_pane_hidden_by_desk(),
        "new untagged workspace on Main must remain visible on Main"
    );
    assert!(sent_methods(&tick_out).is_empty());
}

#[test]
fn multi_client_desk_merge_preserves_other_clients_desks_on_switch_and_edits() {
    // Client A and Client B start from the same on-disk state (Main + Work).
    let mut disk = TriageState::default();
    let mut client_a = disk.clone();
    let work_id = client_a.create_desk("Work").unwrap();
    disk = client_a.merge_desks_with_disk(disk);
    let mut client_b = disk.clone();

    // Client A creates Personal (desk-3) and saves to disk.
    let personal_id = client_a.create_desk("Personal").unwrap();
    assert_eq!(personal_id, "desk-3");
    disk = client_a.merge_desks_with_disk(disk);

    // Client B switches desks (to Work) and saves against disk: Personal MUST survive!
    assert!(client_b.switch_desk_id(&work_id));
    disk = client_b.merge_desks_with_disk(disk);
    assert!(
        disk.desks().iter().any(|d| d.id == personal_id),
        "Client B switching desks must not erase Client A's Personal desk"
    );
    assert_eq!(disk.next_desk_seq, 4, "next_desk_seq must stay monotonic");

    // Client A deletes Work; Client B renames Main concurrently; merge keeps BOTH edits.
    let mut client_b2 = disk.clone();
    assert!(client_a.delete_desk(&work_id));
    disk = client_a.merge_desks_with_disk(disk);
    assert!(client_b2.rename_desk(DEFAULT_DESK_ID, "Home"));
    disk = client_b2.merge_desks_with_disk(disk);
    assert!(
        !disk.desks().iter().any(|d| d.id == work_id),
        "deleted desk must not resurrect when another client renames Main"
    );
    assert_eq!(disk.desks()[0].name, "Home");
    assert!(disk.desks().iter().any(|d| d.id == personal_id));

    // Concurrent creates from two clients both survive with distinct monotonic IDs,
    // and the re-allocated ID is reflected in client_d's active_desk_id and last_created_desk_id.
    let mut client_c = disk.clone();
    let mut client_d = disk.clone();
    let c_id = client_c.create_desk("Labs").unwrap();
    disk = client_c.merge_desks_with_disk(disk);
    let _initial_d = client_d.create_desk("Side").unwrap();
    disk = client_d.merge_desks_with_disk(disk);
    assert!(disk
        .desks()
        .iter()
        .any(|d| d.id == c_id && d.name == "Labs"));
    let side_id = client_d.active_desk_id().to_owned();
    assert_ne!(side_id, c_id);
    assert!(disk
        .desks()
        .iter()
        .any(|d| d.id == side_id && d.name == "Side"));

    // An out-of-date client never reuses an ID another client already created & deleted.
    let mut stale_client = disk.clone();
    let mut creator = disk.clone();
    let transient = creator.create_desk("Temp").unwrap();
    disk = creator.merge_desks_with_disk(disk);
    assert!(creator.delete_desk(&transient));
    disk = creator.merge_desks_with_disk(disk);
    let _stale_initial = stale_client.create_desk("Fresh").unwrap();
    disk = stale_client.merge_desks_with_disk(disk);
    let fresh_id = stale_client.active_desk_id().to_owned();
    assert_ne!(
        fresh_id, transient,
        "out-of-date client must not reuse a deleted desk ID"
    );
    assert!(disk
        .desks()
        .iter()
        .any(|d| d.id == fresh_id && d.name == "Fresh"));
}
