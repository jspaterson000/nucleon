//! Named virtual desks: client-local isolation for sessions, desk strip UX,
//! switching helpers, and the calm empty-desk canvas.
use super::render::{display_width, put_text};
use super::triage::{TriageState, MAX_DESKS};
use super::*;
use ratatui::style::Color;
use unicode_width::UnicodeWidthChar;

impl ClientShellState {
    pub(super) fn active_desk_has_sessions(&self) -> bool {
        if self.config.agent_first_sidebar {
            return !super::aggregate_navigation::aggregate_agent_rows_triaged(
                &self.endpoints,
                &self.active_endpoint_id,
                self.config.agent_panel_sort,
                &self.triage,
                true,
            )
            .is_empty();
        }
        let merge = self.config.agent_first_sidebar;
        let snapshot = self
            .endpoints
            .iter()
            .find(|endpoint| endpoint.endpoint_id == self.active_endpoint_id)
            .and_then(|endpoint| endpoint.snapshot.as_deref())
            .or(self.snapshot.as_deref());
        snapshot.is_some_and(|snapshot| {
            snapshot.agents.iter().any(|agent| {
                let in_view = snapshot.focused_pane_id.as_deref() == Some(agent.pane_id.as_str());
                !super::tab_sessions::is_companion(snapshot, agent, merge)
                    && !super::session_launcher::is_hidden_shell(snapshot, agent, in_view)
                    && self
                        .triage
                        .matches_active_desk(&self.active_endpoint_id, agent)
            })
        })
    }

    #[cfg(test)]
    pub(super) fn active_desk_is_empty(&self) -> bool {
        self.config.agent_first_sidebar
            && (self.triage.desks().len() > 1
                || self.triage.active_desk_id() != self.triage.default_desk_id())
            && !self.active_desk_has_sessions()
    }

    /// True when the server's currently focused pane does not belong to the
    /// active desk (empty desk, offline/collapsed sessions, or focus in flight)
    /// and must therefore be hidden from rendering, Kitty graphics, and all
    /// focused-pane input/menus/actions.
    pub(super) fn focused_pane_hidden_by_desk(&self) -> bool {
        if !self.config.agent_first_sidebar {
            return false;
        }
        if self.triage.desks().len() <= 1
            && self.triage.active_desk_id() == self.triage.default_desk_id()
        {
            return false;
        }
        let Some(snapshot) = self.snapshot.as_deref() else {
            return !self.active_desk_has_sessions();
        };
        let Some(focused) = snapshot.focused_pane_id.as_deref() else {
            return true;
        };
        self.triage
            .desk_for_tab(&self.active_endpoint_id, snapshot, focused, true)
            != self.triage.active_desk_id()
    }

    pub(super) fn switch_to_desk_index(&mut self, index: usize, outcome: &mut ClientShellInput) {
        if index == self.triage.desks().len() {
            if self.triage.desks().len() < MAX_DESKS {
                self.open_new_desk_overlay();
                outcome.repaint = true;
            }
            return;
        }
        if self.triage.switch_desk_index(index) {
            self.focus_active_desk_session(outcome);
        }
        outcome.repaint = true;
    }

    pub(super) fn switch_to_desk_id(&mut self, desk_id: &str, outcome: &mut ClientShellInput) {
        if self.triage.switch_desk_id(desk_id) {
            self.focus_active_desk_session(outcome);
        }
        outcome.repaint = true;
    }

    pub(super) fn cycle_desk(&mut self, delta: isize, outcome: &mut ClientShellInput) {
        if self.triage.cycle_desk(delta) {
            self.focus_active_desk_session(outcome);
        }
        outcome.repaint = true;
    }

    pub(super) fn focus_active_desk_session(&mut self, outcome: &mut ClientShellInput) {
        self.agent_scroll = 0;
        self.pending_agent_focus = None;
        self.last_attention_origin = None;
        self.copy_mode = None;
        self.selection = None;
        self.stop_selection_autoscroll();
        self.selection_highlight_clear_deadline = None;
        if matches!(
            self.mode,
            ClientShellMode::Copy | ClientShellMode::Resize | ClientShellMode::Navigate
        ) {
            self.mode = ClientShellMode::Terminal;
        }
        let targets = super::aggregate_navigation::online_agent_targets_triaged(
            &self.endpoints,
            &self.active_endpoint_id,
            self.config.agent_panel_sort,
            &self.triage,
            self.config.agent_first_sidebar,
        );
        if targets.is_empty() {
            outcome.repaint = true;
            return;
        }
        let active_id = self.triage.active_desk_id().to_owned();
        let preferred = self.triage.desk_last_focus(&active_id);
        let selected = preferred
            .and_then(|(endpoint_id, pane_id)| {
                if let Some(target) = targets
                    .iter()
                    .find(|target| target.endpoint_id == endpoint_id && target.pane_id == pane_id)
                {
                    return Some((target.endpoint_id.clone(), target.pane_id.clone()));
                }
                let snapshot = self
                    .endpoints
                    .iter()
                    .find(|endpoint| endpoint.endpoint_id == endpoint_id)
                    .and_then(|endpoint| endpoint.snapshot.as_deref());
                let lead = snapshot.map_or_else(
                    || pane_id.clone(),
                    |snapshot| {
                        super::tab_sessions::lead_pane_id(
                            snapshot,
                            &pane_id,
                            self.config.agent_first_sidebar,
                        )
                    },
                );
                targets
                    .iter()
                    .find(|target| target.endpoint_id == endpoint_id && target.pane_id == lead)
                    .map(|target| (target.endpoint_id.clone(), target.pane_id.clone()))
            })
            .unwrap_or_else(|| {
                let target = &targets[0];
                (target.endpoint_id.clone(), target.pane_id.clone())
            });
        let focused = self.focus_or_activate(
            selected.0.clone(),
            ClientEndpointFocusTarget::Pane(selected.1.clone()),
            outcome,
        );
        if focused {
            self.pending_agent_focus = Some((selected.0, selected.1, std::time::Instant::now()));
        }
        outcome.repaint = true;
    }

    pub(super) fn move_session_to_desk(
        &mut self,
        endpoint_id: &ClientEndpointId,
        pane_id: &str,
        desk_id: &str,
        outcome: &mut ClientShellInput,
    ) {
        let merge = self.config.agent_first_sidebar;
        let endpoint_snapshot = self
            .endpoints
            .iter()
            .find(|endpoint| &endpoint.endpoint_id == endpoint_id)
            .and_then(|endpoint| endpoint.snapshot.as_deref());
        let lead_moved = endpoint_snapshot.map_or_else(
            || pane_id.to_owned(),
            |snapshot| super::tab_sessions::lead_pane_id(snapshot, pane_id, merge),
        );
        let was_focused = endpoint_id == &self.active_endpoint_id
            && self
                .snapshot
                .as_deref()
                .and_then(|snapshot| snapshot.focused_pane_id.as_deref())
                .is_some_and(|focused| {
                    self.snapshot.as_deref().is_some_and(|snapshot| {
                        super::tab_sessions::lead_pane_id(snapshot, focused, merge) == lead_moved
                    })
                });
        let moving_off_active = desk_id != self.triage.active_desk_id();
        let updates = endpoint_snapshot.map_or_else(
            || {
                let fallback = super::triage::TriageState::fallback_key(endpoint_id, pane_id);
                vec![(pane_id.to_owned(), fallback.clone(), fallback)]
            },
            |snapshot| {
                let members = super::tab_sessions::members(snapshot, pane_id, merge);
                if members.is_empty() {
                    let fallback = super::triage::TriageState::fallback_key(endpoint_id, pane_id);
                    vec![(pane_id.to_owned(), fallback.clone(), fallback)]
                } else {
                    members
                        .into_iter()
                        .map(|agent| {
                            (
                                agent.pane_id.clone(),
                                super::triage::TriageState::key_for(endpoint_id, agent),
                                super::triage::TriageState::fallback_key(
                                    endpoint_id,
                                    &agent.pane_id,
                                ),
                            )
                        })
                        .collect()
                }
            },
        );
        for (member_pane_id, key, fallback) in updates {
            let entry = self.triage.set_desk(key, fallback, desk_id);
            self.sync_triage_metadata(endpoint_id, &member_pane_id, &entry, outcome);
        }
        if was_focused && moving_off_active {
            self.focus_active_desk_session(outcome);
        }
        outcome.repaint = true;
    }

    pub(super) fn assign_pane_to_desk(
        &mut self,
        endpoint_id: &ClientEndpointId,
        pane_id: &str,
        desk_id: &str,
        outcome: &mut ClientShellInput,
    ) {
        if !self.config.agent_first_sidebar {
            return;
        }
        if desk_id == self.triage.default_desk_id()
            || !self.triage.desks().iter().any(|desk| desk.id == desk_id)
        {
            return;
        }
        let (key, fallback) = self
            .endpoints
            .iter()
            .find(|endpoint| &endpoint.endpoint_id == endpoint_id)
            .and_then(|endpoint| endpoint.snapshot.as_deref())
            .and_then(|snapshot| {
                snapshot
                    .agents
                    .iter()
                    .find(|agent| agent.pane_id == pane_id)
            })
            .map(|agent| {
                (
                    super::triage::TriageState::key_for(endpoint_id, agent),
                    super::triage::TriageState::fallback_key(endpoint_id, pane_id),
                )
            })
            .unwrap_or_else(|| {
                let fb = super::triage::TriageState::fallback_key(endpoint_id, pane_id);
                (fb.clone(), fb)
            });
        let entry = self.triage.set_desk(key, fallback, desk_id);
        self.sync_triage_metadata(endpoint_id, pane_id, &entry, outcome);
    }

    pub(super) fn desk_for_workspace_or_tab(
        &self,
        endpoint_id: &ClientEndpointId,
        workspace_id: Option<&str>,
        tab_id: Option<&str>,
        pane_id: Option<&str>,
    ) -> Option<String> {
        let snapshot = self
            .endpoints
            .iter()
            .find(|endpoint| &endpoint.endpoint_id == endpoint_id)
            .and_then(|endpoint| endpoint.snapshot.as_deref())?;
        if let Some(pane_id) = pane_id {
            return Some(
                self.triage
                    .desk_for_tab(endpoint_id, snapshot, pane_id, true)
                    .to_owned(),
            );
        }
        if let Some(tab_id) = tab_id {
            if let Some(agent) = snapshot.agents.iter().find(|agent| agent.tab_id == tab_id) {
                return Some(
                    self.triage
                        .desk_for_tab(endpoint_id, snapshot, &agent.pane_id, true)
                        .to_owned(),
                );
            }
        }
        if let Some(workspace_id) = workspace_id {
            if let Some(agent) = snapshot
                .agents
                .iter()
                .find(|agent| agent.workspace_id == workspace_id)
            {
                return Some(
                    self.triage
                        .desk_for_tab(endpoint_id, snapshot, &agent.pane_id, true)
                        .to_owned(),
                );
            }
        }
        None
    }

    pub(super) fn switch_desk_for_target(
        &mut self,
        endpoint_id: &ClientEndpointId,
        workspace_id: Option<&str>,
        tab_id: Option<&str>,
        pane_id: Option<&str>,
    ) {
        if !self.config.agent_first_sidebar {
            return;
        }
        if let Some(target_desk) =
            self.desk_for_workspace_or_tab(endpoint_id, workspace_id, tab_id, pane_id)
        {
            if target_desk != self.triage.active_desk_id() {
                self.triage.switch_desk_id(&target_desk);
            }
        }
    }

    pub(super) fn open_new_desk_overlay(&mut self) {
        self.open_new_desk_overlay_with(None);
    }

    pub(super) fn open_new_desk_overlay_with(
        &mut self,
        move_session: Option<(ClientEndpointId, String)>,
    ) {
        if self.triage.desks().len() >= MAX_DESKS {
            return;
        }
        self.overlay = Some(ClientShellOverlay::Rename(ClientRenameOverlay {
            title: "New desk",
            input: TextEditor::default(),
            target: ClientRenameTarget::NewDesk { move_session },
        }));
    }

    pub(super) fn open_rename_desk_overlay(&mut self, desk_id: &str) {
        let Some(name) = self
            .triage
            .desks()
            .iter()
            .find(|desk| desk.id == desk_id)
            .map(|desk| desk.name.clone())
        else {
            return;
        };
        self.overlay = Some(ClientShellOverlay::Rename(ClientRenameOverlay {
            title: "Rename desk",
            input: TextEditor::new(&name, false),
            target: ClientRenameTarget::RenameDesk {
                desk_id: desk_id.to_owned(),
            },
        }));
    }
}

pub(super) fn render_desk_strip_and_remainder(
    buffer: &mut Buffer,
    area: Rect,
    config: &ClientShellConfig,
    triage: &TriageState,
    hovered_desk: Option<&str>,
    hovered_new_desk: bool,
    hits: &mut ShellHitMap,
) -> Rect {
    if !config.agent_first_sidebar || area.height == 0 {
        return area;
    }
    let strip = Rect::new(area.x, area.y, area.width, 1);
    render_desk_strip(
        buffer,
        strip,
        config,
        triage,
        hovered_desk,
        hovered_new_desk,
        hits,
    );
    Rect::new(
        area.x,
        area.y.saturating_add(1),
        area.width,
        area.height.saturating_sub(1),
    )
}

pub(super) fn render_desk_strip(
    buffer: &mut Buffer,
    area: Rect,
    config: &ClientShellConfig,
    triage: &TriageState,
    hovered_desk: Option<&str>,
    hovered_new_desk: bool,
    hits: &mut ShellHitMap,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let palette = &config.palette;
    let desks = triage.desks();
    if desks.is_empty() {
        return;
    }
    let active_id = triage.active_desk_id();
    let can_add = desks.len() < MAX_DESKS;
    let plus_area = if can_add && area.width >= 4 {
        Some(Rect::new(area.right().saturating_sub(3), area.y, 3, 1))
    } else if can_add && area.width >= 1 {
        Some(Rect::new(area.right().saturating_sub(1), area.y, 1, 1))
    } else {
        None
    };
    if let Some(rect) = plus_area {
        if config.mouse_capture {
            hits.new_desk_button = rect;
        }
        let hovered_bg = hovered_new_desk.then_some(Color::Rgb(12, 12, 16));
        if let Some(bg) = hovered_bg {
            buffer.set_style(rect, Style::default().bg(bg));
        }
        let style = Style::default()
            .fg(if hovered_new_desk {
                palette.text
            } else {
                palette.overlay0
            })
            .bg(hovered_bg.unwrap_or(palette.sidebar_bg));
        put_text(
            buffer,
            rect.x,
            rect.y,
            rect.width,
            if rect.width >= 3 { " + " } else { "+" },
            style,
        );
    }
    let pills_right = plus_area.map_or(area.right(), |rect| rect.x);
    let avail = pills_right.saturating_sub(area.x);
    if avail == 0 {
        return;
    }

    let natural = desks
        .iter()
        .map(|desk| display_width(&desk.name).max(1) as usize)
        .collect::<Vec<_>>();
    let slot_width = 3usize;
    let total = |widths: &[usize]| {
        widths
            .iter()
            .map(|width| slot_width + *width + 1)
            .sum::<usize>()
    };
    let mut name_widths = natural.clone();
    let mut width_total = total(&name_widths);
    if width_total > avail as usize {
        while width_total > avail as usize {
            let Some((index, _)) = name_widths
                .iter()
                .enumerate()
                .filter(|(_, width)| **width > 1)
                .max_by_key(|(_, width)| **width)
            else {
                break;
            };
            name_widths[index] -= 1;
            width_total -= 1;
        }
    }
    if width_total <= avail as usize {
        let mut x = area.x;
        for (index, desk) in desks.iter().enumerate() {
            let name_width = name_widths[index];
            let name = truncate_name(&desk.name, name_width);
            let actual_name_width = display_width(&name) as usize;
            let pill_width = (slot_width + actual_name_width + 1)
                .min(pills_right.saturating_sub(x) as usize) as u16;
            if pill_width == 0 {
                break;
            }
            let rect = Rect::new(x, area.y, pill_width, 1);
            if config.mouse_capture {
                hits.desk_tabs.push((rect, desk.id.clone()));
            }
            let active = desk.id == active_id;
            let hovered = hovered_desk == Some(desk.id.as_str());
            let bg = if active {
                Some(palette.active_row_bg)
            } else if hovered {
                Some(Color::Rgb(12, 12, 16))
            } else {
                None
            };
            if let Some(bg) = bg {
                buffer.set_style(rect, Style::default().bg(bg));
            }
            let with_bg = |style: Style| match bg {
                Some(bg) => style.bg(bg),
                None => style,
            };
            let slot = format!(" {} ", index + 1);
            let slot_style = with_bg(Style::default().fg(if active {
                palette.subtext0
            } else {
                palette.overlay0
            }));
            put_text(buffer, x, area.y, slot_width as u16, &slot, slot_style);
            let mut name_style = Style::default().fg(if active {
                palette.text
            } else if hovered {
                palette.subtext0
            } else {
                palette.overlay0
            });
            if active {
                name_style = name_style.add_modifier(Modifier::BOLD);
            }
            put_text(
                buffer,
                x.saturating_add(slot_width as u16),
                area.y,
                actual_name_width as u16,
                &name,
                with_bg(name_style),
            );
            x = x.saturating_add(pill_width);
        }
        return;
    }

    // Very narrow sidebar: compact slot digits so every desk still fits.
    let step = if desks.len().saturating_mul(2) <= avail as usize + 1 {
        2
    } else {
        1
    };
    let mut x = area.x;
    for (index, desk) in desks.iter().enumerate() {
        if x >= pills_right {
            break;
        }
        let active = desk.id == active_id;
        let hovered = hovered_desk == Some(desk.id.as_str());
        let rect = Rect::new(x, area.y, 1, 1);
        if config.mouse_capture {
            hits.desk_tabs.push((rect, desk.id.clone()));
        }
        let bg = if active {
            Some(palette.active_row_bg)
        } else if hovered {
            Some(Color::Rgb(12, 12, 16))
        } else {
            None
        };
        let style = match bg {
            Some(bg) => Style::default()
                .fg(if active {
                    palette.text
                } else {
                    palette.overlay0
                })
                .bg(bg),
            None => Style::default().fg(if active {
                palette.text
            } else {
                palette.overlay0
            }),
        };
        put_text(buffer, x, area.y, 1, &(index + 1).to_string(), style);
        x = x.saturating_add(step);
    }
}

pub(super) fn render_collapsed_desk_indicator(
    buffer: &mut Buffer,
    area: Rect,
    config: &ClientShellConfig,
    triage: &TriageState,
    hovered: bool,
    hits: &mut ShellHitMap,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let palette = &config.palette;
    let len = triage.desks().len();
    let label = if len > 1 {
        format!(" {}/{} ", triage.active_desk_index() + 1, len)
    } else {
        " 1 ".to_owned()
    };
    let bg = if hovered {
        Color::Rgb(12, 12, 16)
    } else {
        palette.active_row_bg
    };
    buffer.set_style(area, Style::default().bg(bg));
    put_text(
        buffer,
        area.x,
        area.y,
        area.width,
        &label,
        Style::default()
            .fg(palette.text)
            .bg(bg)
            .add_modifier(Modifier::BOLD),
    );
    if config.mouse_capture {
        hits.desk_tabs
            .push((area, triage.active_desk_id().to_owned()));
    }
}

pub(super) fn render_empty_desk_canvas(
    buffer: &mut Buffer,
    area: Rect,
    config: &ClientShellConfig,
    triage: &TriageState,
    has_sessions: bool,
) {
    if area.is_empty() {
        return;
    }
    let palette = &config.palette;
    buffer.set_style(area, Style::default().fg(palette.text).bg(palette.panel_bg));
    let name = triage.active_desk().name.clone();
    let (subtitle, hint) = if has_sessions {
        (
            "No active session selected in this desk",
            "Select a session in the sidebar   ·   ⌘N  new session   ·   ⌘1..9  switch desk",
        )
    } else {
        (
            "No sessions in this desk yet",
            "⌘N  new session   ·   ⌘1..9  switch desk   ·   ⌥[ / ⌥]  prev / next",
        )
    };
    let lines = [
        (
            name,
            Style::default()
                .fg(palette.text)
                .bg(palette.panel_bg)
                .add_modifier(Modifier::BOLD),
        ),
        (
            subtitle.to_owned(),
            Style::default().fg(palette.overlay0).bg(palette.panel_bg),
        ),
        (
            hint.to_owned(),
            Style::default().fg(palette.subtext0).bg(palette.panel_bg),
        ),
    ];
    let top = area
        .y
        .saturating_add(area.height.saturating_sub(lines.len() as u16) / 2);
    for (index, (text, style)) in lines.iter().enumerate() {
        let y = top.saturating_add(index as u16);
        if y >= area.bottom() {
            break;
        }
        let width = display_width(text).min(area.width);
        let x = area.x.saturating_add(area.width.saturating_sub(width) / 2);
        put_text(buffer, x, y, width, text, *style);
    }
}

fn truncate_name(text: &str, max_width: usize) -> String {
    if display_width(text) as usize <= max_width {
        return text.to_owned();
    }
    if max_width == 0 {
        return String::new();
    }
    if max_width == 1 {
        return "…".to_owned();
    }
    let mut out = String::new();
    let mut width = 0usize;
    for ch in text.chars() {
        let ch_width = UnicodeWidthChar::width(ch).unwrap_or(0);
        if width + ch_width + 1 > max_width {
            break;
        }
        out.push(ch);
        width += ch_width;
    }
    out.push('…');
    out
}
