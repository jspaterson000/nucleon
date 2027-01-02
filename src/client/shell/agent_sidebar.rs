use std::collections::HashMap;

use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Paragraph, Widget},
};

use super::triage::{AgentLane, ManualStatus, TriageState};
use super::*;

pub(super) struct AgentRow {
    pub(super) pane_id: String,
    pub(super) triage_key: String,
    /// The turn is over but background shells or tasks still run.
    pub(super) background: bool,
    /// A recognized test runner is currently active in this session's tab.
    pub(super) testing: bool,
    /// A finished session you have looked at: sorts last, marked "seen".
    pub(super) seen: bool,
    pub(super) status: crate::api::schema::AgentStatus,
    pub(super) focused: bool,
    pub(super) lane: AgentLane,
    pub(super) manual_status: Option<ManualStatus>,
    pub(super) age: Option<String>,
    /// Whisper-quiet host glyph shown only on remote (non-local) sessions.
    pub(super) remote_glyph: Option<String>,
    /// Project folder name from `$folder` token (used for disambiguating multi-repo sessions).
    pub(super) folder: Option<String>,
    /// Non-trunk git branch slug from `$branch` token.
    pub(super) branch: Option<String>,
    /// Quiet right-aligned context anchor shown on Line 2 (short branch or disambiguating folder).
    pub(super) context_tag: Option<String>,
    /// True when `$pr_state == "landed"` so the PR line renders calmly instead of alarming red.
    pub(super) pr_landed: bool,
    pub(super) compact_title: String,
    /// Provider logos, lead pane first. Two or more when the tab is split.
    pub(super) agent_icons: Vec<AgentIcon>,
    /// The second-line text for this pane's own logo: "󵀃 opus", "󵀃 sonnet", "󵀅 pro",
    /// or the bare logo when no `model` token is set. The space lets Ghostty render
    /// the PUA logo at full width.
    pub(super) icon_label: Option<String>,
    /// Optional user-written note shown under the session header (overrides `auto_focus`).
    pub(super) note: Option<String>,
    /// Live 1-line auto-generated status/focus from `session_focus` metadata token,
    /// shown steadily when no manual `note` is set (never clears on click/focus).
    pub(super) auto_focus: Option<String>,
    /// True while a newly-seen session temporarily holds its `Done` sort rank.
    pub(super) hold_done_rank: bool,
    pub(super) rows: Vec<Vec<crate::ui::ResolvedToken>>,
}

impl AgentRow {
    /// Text shown on the single-line subtitle under the session header, plus whether
    /// it is a pinned user note (`true`) or live auto-status (`false`).
    ///
    /// Manual notes always display. Live auto-focus stays visible steadily across
    /// clicks and focus changes (so rows never shrink or lose context when clicked),
    /// hiding only phrases that repeat the header.
    pub(super) fn subtitle(&self) -> Option<(&str, bool)> {
        if let Some(note) = self.note.as_deref() {
            return Some((note, true));
        }
        let focus = self.auto_focus.as_deref()?;
        if is_redundant_focus(&self.compact_title, focus) {
            return None;
        }
        Some((focus, false))
    }

    pub(super) fn display_height(&self) -> u16 {
        let base = self.rows.len().max(1);
        let subtitle = usize::from(self.subtitle().is_some());
        base.saturating_add(subtitle).min(u16::MAX as usize) as u16
    }
}

/// Returns true when an auto-generated focus phrase mostly repeats words already
/// present in the session header (or carries only generic status filler).
pub(super) fn is_redundant_focus(title: &str, focus: &str) -> bool {
    const STOP: &[&str] = &[
        "the",
        "and",
        "for",
        "with",
        "from",
        "into",
        "that",
        "this",
        "are",
        "was",
        "has",
        "have",
        "been",
        "now",
        "all",
        "still",
        "just",
        "bug",
        "fix",
        "fixing",
        "live",
        "done",
        "complete",
        "completed",
        "check",
        "checking",
    ];
    let norm_words = |text: &str| -> Vec<String> {
        text.split(|ch: char| !ch.is_ascii_alphanumeric())
            .filter_map(|raw| {
                let word = raw.to_ascii_lowercase();
                (word.len() >= 3 && !STOP.contains(&word.as_str())).then_some(word)
            })
            .collect()
    };
    let focus_words = norm_words(focus);
    if focus_words.is_empty() {
        return true;
    }
    let title_words = norm_words(title);
    if title_words.is_empty() {
        return false;
    }
    let overlap = focus_words
        .iter()
        .filter(|fw| {
            title_words.iter().any(|tw| {
                tw == *fw
                    || (tw.len() >= 4
                        && fw.len() >= 4
                        && (tw.starts_with(fw.as_str())
                            || fw.starts_with(tw.as_str())
                            || tw[..4] == fw[..4]))
            })
        })
        .count();
    overlap * 4 >= focus_words.len() * 3
}

#[derive(Clone, Debug)]
pub(super) struct AgentIcon {
    pub(super) glyph: String,
    pub(super) color: Color,
    pub(super) model_name: Option<String>,
    /// Optional 1-char account tag (e.g. Claude "1" teal / "2" amber).
    pub(super) account_tag: Option<(String, Color)>,
}

pub(super) fn ordered_agent_pane_ids(
    snapshot: &ClientShellSnapshot,
    sort: crate::config::AgentPanelSortConfig,
) -> Vec<String> {
    if snapshot.agent_view_label.is_some() {
        return snapshot
            .agent_order
            .iter()
            .filter(|pane_id| {
                snapshot
                    .agents
                    .iter()
                    .any(|agent| agent.pane_id == pane_id.as_str())
            })
            .cloned()
            .collect();
    }
    let mut agents = snapshot.agents.iter().collect::<Vec<_>>();
    if sort == crate::config::AgentPanelSortConfig::Priority {
        agents.sort_by_key(|agent| {
            (
                std::cmp::Reverse(status_priority(agent.agent_status)),
                std::cmp::Reverse(agent.state_change_seq),
            )
        });
    }
    agents
        .into_iter()
        .map(|agent| agent.pane_id.clone())
        .collect()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct AttentionSummary {
    pub(super) blocked: usize,
    pub(super) done: usize,
    pub(super) testing: usize,
    pub(super) working: usize,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_agent_panel(
    buffer: &mut Buffer,
    area: Rect,
    snapshot: &ClientShellSnapshot,
    config: &ClientShellConfig,
    triage: &TriageState,
    hovered_pane: Option<&str>,
    hovered_agent_note: Option<&str>,
    spinner_frame: usize,
    agent_scroll: &mut usize,
    hits: &mut ShellHitMap,
) {
    let mut rows = agent_rows(snapshot, config, None, &ClientEndpointId::Local, triage);
    assign_context_tags(&mut rows, |row| row);
    if config.agent_panel_sort == crate::config::AgentPanelSortConfig::Priority {
        rows.sort_by_key(|row| {
            let group = if row.hold_done_rank {
                1
            } else if row.testing {
                2
            } else {
                TriageState::status_group(row.status, row.seen, row.background)
            };
            let sort_status = if row.hold_done_rank {
                crate::api::schema::AgentStatus::Done
            } else {
                row.status
            };
            (
                row.lane,
                group,
                std::cmp::Reverse(TriageState::lane_priority(sort_status, row.manual_status)),
            )
        });
    }
    let summary = attention_summary(rows.iter());
    if !render_agent_panel_header(
        buffer,
        area,
        snapshot.agent_view_label.as_deref(),
        summary,
        spinner_frame,
        config,
        hits,
    ) {
        return;
    }

    render_triaged_agent_list(
        buffer,
        area,
        &rows,
        snapshot
            .agent_view_label
            .as_ref()
            .map(|_| " no matching agents"),
        config,
        triage,
        agent_scroll,
        hits,
        |row| row,
        |buffer, rect, row, compact, slot, hits| {
            hits.agents.push((rect, row.pane_id.clone()));
            let hovered = hovered_pane == Some(row.pane_id.as_str());
            let note_hovered = hovered_agent_note == Some(row.pane_id.as_str());
            if compact {
                render_compact_later_row(buffer, rect, row, slot, hovered, note_hovered, config);
                if row.note.is_some() {
                    hits.agent_note_rows
                        .push((rect, ClientEndpointId::Local, row.pane_id.clone()));
                }
            } else if let Some(note_rect) = render_agent_row(
                buffer,
                rect,
                row,
                slot,
                hovered,
                note_hovered,
                spinner_frame,
                config,
            ) {
                hits.agent_note_rows.push((
                    note_rect,
                    ClientEndpointId::Local,
                    row.pane_id.clone(),
                ));
            }
        },
    );
}

pub(super) fn attention_summary<'a>(rows: impl Iterator<Item = &'a AgentRow>) -> AttentionSummary {
    use crate::api::schema::AgentStatus;
    let mut summary = AttentionSummary::default();
    for row in rows {
        if row.status == AgentStatus::Blocked {
            summary.blocked += 1;
        } else if row.status == AgentStatus::Done && !row.seen {
            summary.done += 1;
        } else if row.testing {
            summary.testing += 1;
        } else if row.status == AgentStatus::Working && !row.background {
            summary.working += 1;
        }
    }
    summary
}

/// Populate quiet right-aligned context anchors (`branch` or disambiguating `folder`)
/// across all visible sessions so users can instantly distinguish multi-repo or
/// multi-branch work without repeating identical repo names on every row.
pub(super) fn assign_context_tags<T>(
    rows: &mut [T],
    mut agent_of: impl FnMut(&mut T) -> &mut AgentRow,
) {
    let mut distinct_folders = std::collections::HashSet::<String>::new();
    for item in rows.iter_mut() {
        let row = agent_of(item);
        if let Some(folder) = row.folder.as_deref().filter(|f| !f.is_empty()) {
            distinct_folders.insert(folder.to_ascii_lowercase());
        }
    }
    let show_folder = distinct_folders.len() > 1;
    for item in rows.iter_mut() {
        let row = agent_of(item);
        row.context_tag = row
            .branch
            .as_deref()
            .and_then(compact_branch_slug)
            .or_else(|| show_folder.then(|| row.folder.clone()).flatten());
    }
}

/// Remove redundant Claude superscript account tags (`¹` / `²`) from session rows
/// whenever only one Claude account is active (e.g. after hiding a 2nd account).
pub(super) fn strip_single_account_tags<T>(
    rows: &mut [T],
    show_claude_tags: bool,
    mut agent_of: impl FnMut(&mut T) -> &mut AgentRow,
) {
    if show_claude_tags {
        return;
    }
    for item in rows.iter_mut() {
        let row = agent_of(item);
        for icon in &mut row.agent_icons {
            icon.account_tag = None;
        }
        for line in row.rows.iter_mut().skip(1) {
            for tok in line.iter_mut() {
                if let crate::ui::ResolvedTokenKind::Custom(text) = &mut tok.kind {
                    if text.ends_with('¹') || text.ends_with('²') {
                        text.pop();
                    }
                }
            }
        }
    }
}

fn compact_branch_slug(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || matches!(
            trimmed.to_ascii_lowercase().as_str(),
            "main" | "master" | "head" | "trunk"
        )
    {
        return None;
    }
    let stripped = [
        "feat/",
        "feature/",
        "fix/",
        "bugfix/",
        "chore/",
        "refactor/",
        "docs/",
        "perf/",
        "test/",
        "ci/",
    ]
    .iter()
    .find_map(|prefix| trimmed.strip_prefix(prefix))
    .unwrap_or(trimmed);
    let slug = stripped.trim();
    (!slug.is_empty()).then(|| slug.to_owned())
}

pub(super) fn render_agent_panel_header(
    buffer: &mut Buffer,
    area: Rect,
    agent_view_label: Option<&str>,
    attention: AttentionSummary,
    spinner_frame: usize,
    config: &ClientShellConfig,
    hits: &mut ShellHitMap,
) -> bool {
    if area.height == 0 {
        return false;
    }
    // In agent-first mode, match the razor-sharp Omarchy embedded hairline headers
    // used by `─ usage ─` and `─ machines ─`, reclaiming vertical air for sessions.
    if config.agent_first_sidebar && agent_view_label.is_none() {
        hits.agent_sort_toggle = Rect::default();
        put_text(
            buffer,
            area.x,
            area.y,
            area.width,
            &"─".repeat(area.width as usize),
            Style::default().fg(config.palette.surface_dim),
        );
        put_text(
            buffer,
            area.x.saturating_add(1),
            area.y,
            area.width.saturating_sub(1),
            " Sessions ",
            Style::default()
                .fg(config.palette.subtext0)
                .add_modifier(Modifier::BOLD),
        );
        let badge = if attention.blocked > 0 {
            Some((
                format!(" ● {} needs me ", attention.blocked),
                config.palette.red,
            ))
        } else if attention.done > 0 {
            Some((format!(" ✓ {} done ", attention.done), config.palette.green))
        } else if attention.testing > 0 {
            Some((
                format!(
                    " {} {} testing ",
                    super::spinner_glyph(spinner_frame),
                    attention.testing
                ),
                config.palette.yellow,
            ))
        } else if attention.working > 0 {
            Some((
                format!(
                    " {} {} active ",
                    super::spinner_glyph(spinner_frame),
                    attention.working
                ),
                config.palette.overlay0,
            ))
        } else {
            None
        };
        let badge_width = badge
            .as_ref()
            .map_or(0, |(text, _)| display_width(text) as u16);
        let mut edge = area.right();
        if config.mouse_capture && area.width >= 23 + badge_width {
            edge -= 9;
            hits.new_pane = Rect::new(edge, area.y, 8, 1);
            put_text(
                buffer,
                edge,
                area.y,
                8,
                " + pane ",
                Style::default().fg(config.palette.accent),
            );
        }
        if config.mouse_capture && badge.is_none() && area.width >= 45 {
            put_text(
                buffer,
                edge - 22,
                area.y,
                21,
                " right-click actions ",
                Style::default().fg(config.palette.overlay0),
            );
        }
        if let Some((text, color)) = badge {
            let w = display_width(&text).min(area.width.saturating_sub(13) as usize) as u16;
            if w > 0 && area.width > w + 12 {
                put_text(
                    buffer,
                    edge.saturating_sub(w + 1),
                    area.y,
                    w,
                    &text,
                    Style::default().fg(color),
                );
            }
        }
        return true;
    }

    put_text(
        buffer,
        area.x,
        area.y,
        area.width,
        &"─".repeat(area.width as usize),
        Style::default().fg(config.palette.surface_dim),
    );
    if area.height < 2 {
        return false;
    }
    put_text(
        buffer,
        area.x,
        area.y + 1,
        area.width,
        "  Sessions",
        Style::default()
            .fg(config.palette.text)
            .add_modifier(Modifier::BOLD),
    );
    let sort_label = agent_view_label.unwrap_or(match config.agent_panel_sort {
        crate::config::AgentPanelSortConfig::Spaces => "grouped",
        crate::config::AgentPanelSortConfig::Priority => "priority",
    });
    let sort_width = display_width(sort_label).min(area.width as usize) as u16;
    let sort_rect = Rect::new(
        area.right().saturating_sub(sort_width),
        area.y + 1,
        sort_width,
        1,
    );
    hits.agent_sort_toggle = if config.mouse_capture && agent_view_label.is_none() {
        sort_rect
    } else {
        Rect::default()
    };
    put_text(
        buffer,
        sort_rect.x,
        sort_rect.y,
        sort_rect.width,
        sort_label,
        Style::default()
            .fg(if agent_view_label.is_some() {
                config.palette.accent
            } else {
                config.palette.overlay0
            })
            .add_modifier(Modifier::DIM),
    );
    true
}

enum TriagedItem<'a, T> {
    Section {
        lane: AgentLane,
        count: usize,
        collapsed: bool,
    },
    Row {
        item: &'a T,
        compact: bool,
    },
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_triaged_agent_list<T>(
    buffer: &mut Buffer,
    area: Rect,
    rows: &[T],
    empty_message: Option<&str>,
    config: &ClientShellConfig,
    triage: &TriageState,
    agent_scroll: &mut usize,
    hits: &mut ShellHitMap,
    agent_of: impl Fn(&T) -> &AgentRow,
    mut render_row: impl FnMut(&mut Buffer, Rect, &T, bool, Option<usize>, &mut ShellHitMap),
) {
    let header_rows = if config.agent_first_sidebar && empty_message.is_none() {
        2
    } else {
        3
    };
    let body = Rect::new(
        area.x,
        area.y.saturating_add(header_rows),
        area.width,
        area.height.saturating_sub(header_rows),
    );
    hits.agent_body = body;
    hits.later_toggle = Rect::default();
    if body.is_empty() || rows.is_empty() {
        *agent_scroll = 0;
        if let Some(message) = empty_message.filter(|_| !body.is_empty()) {
            put_text(
                buffer,
                body.x,
                body.y,
                body.width,
                message,
                Style::default()
                    .fg(config.palette.overlay0)
                    .add_modifier(Modifier::DIM),
            );
        } else if config.agent_first_sidebar && body.height >= 2 && body.width >= 10 {
            let desk_name = triage.active_desk().name.as_str();
            put_text(
                buffer,
                body.x,
                body.y,
                body.width,
                &format!(" No sessions in {desk_name}"),
                Style::default().fg(config.palette.subtext0),
            );
            put_text(
                buffer,
                body.x,
                body.y.saturating_add(1),
                body.width,
                " + new  ⌘N",
                Style::default().fg(config.palette.overlay0),
            );
        }
        return;
    }

    let has_triage = config.agent_first_sidebar
        && config.agent_panel_sort == crate::config::AgentPanelSortConfig::Priority
        && rows.iter().any(|r| agent_of(r).lane != AgentLane::Now);

    let mut items: Vec<TriagedItem<'_, T>> = Vec::with_capacity(rows.len() + 3);
    if has_triage {
        for lane in [AgentLane::Now, AgentLane::Next, AgentLane::Later] {
            let group: Vec<&T> = rows.iter().filter(|r| agent_of(r).lane == lane).collect();
            if group.is_empty() {
                continue;
            }
            let collapsed = lane == AgentLane::Later && triage.later_collapsed;
            items.push(TriagedItem::Section {
                lane,
                count: group.len(),
                collapsed,
            });
            if !collapsed {
                let compact = lane == AgentLane::Later;
                for item in group {
                    items.push(TriagedItem::Row { item, compact });
                }
            }
        }
    } else {
        for item in rows {
            items.push(TriagedItem::Row {
                item,
                compact: false,
            });
        }
    }

    let (row_heights, gaps) = triaged_item_metrics(&items, config, &agent_of);

    let metrics =
        super::scroll::list_scroll_metrics(&row_heights, &gaps, body.height, *agent_scroll);
    hits.agent_max_scroll = metrics.max_offset_from_bottom;
    hits.agent_scroll_metrics = Some(metrics);
    *agent_scroll = metrics
        .max_offset_from_bottom
        .saturating_sub(metrics.offset_from_bottom);
    let show_scrollbar = metrics.max_offset_from_bottom > 0 && body.width > 1;
    let content_width = body.width.saturating_sub(u16::from(show_scrollbar));
    let mut row_slot: usize = 0;
    for entry in items.iter().take(*agent_scroll) {
        if matches!(entry, TriagedItem::Row { .. }) {
            row_slot += 1;
        }
    }
    let mut y = body.y;
    for (index, entry) in items.iter().enumerate().skip(*agent_scroll) {
        let height = row_heights[index].min(body.height);
        if y.saturating_add(height) > body.bottom() {
            break;
        }
        let rect = Rect::new(body.x, y, content_width, height);
        match entry {
            TriagedItem::Section {
                lane,
                count,
                collapsed,
            } => {
                render_lane_header(buffer, rect, *lane, *count, *collapsed, &config.palette);
                if *lane == AgentLane::Later && config.mouse_capture {
                    hits.later_toggle = rect;
                }
            }
            TriagedItem::Row { item, compact } => {
                row_slot += 1;
                let slot = (row_slot <= 9).then_some(row_slot);
                render_row(buffer, rect, item, *compact, slot, hits);
            }
        }
        y = y.saturating_add(height).saturating_add(gaps[index]);
    }

    if show_scrollbar {
        let track = Rect::new(body.right().saturating_sub(1), body.y, 1, body.height);
        hits.agent_scrollbar = track;
        super::scroll::render_list_scrollbar(buffer, track, metrics, &config.palette);
    }
}

fn triaged_item_metrics<T>(
    items: &[TriagedItem<'_, T>],
    config: &ClientShellConfig,
    agent_of: &impl Fn(&T) -> &AgentRow,
) -> (Vec<u16>, Vec<u16>) {
    let row_heights = items
        .iter()
        .map(|entry| match entry {
            TriagedItem::Section { .. } => 1,
            TriagedItem::Row { item, compact } => {
                if *compact {
                    1
                } else {
                    agent_of(item).display_height()
                }
            }
        })
        .collect();
    let gaps = items
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let Some(next) = items.get(index + 1) else {
                return 0;
            };
            match (entry, next) {
                (TriagedItem::Section { .. }, _) => 0,
                (TriagedItem::Row { .. }, TriagedItem::Section { .. }) => 1,
                (
                    TriagedItem::Row { compact: true, .. },
                    TriagedItem::Row { compact: true, .. },
                ) => 0,
                (TriagedItem::Row { .. }, TriagedItem::Row { .. }) => config.agents.row_gap,
            }
        })
        .collect();
    (row_heights, gaps)
}

/// Exact scroll layout (heights, gaps, and item index for a target row) matching
/// `render_triaged_agent_list`, including Now/Next/Later headers and compact Later rows.
pub(super) fn triaged_reveal_metrics<T>(
    rows: &[T],
    config: &ClientShellConfig,
    triage: &TriageState,
    agent_of: impl Fn(&T) -> &AgentRow,
    matches_target: impl Fn(&T) -> bool,
) -> Option<(Vec<u16>, Vec<u16>, usize)> {
    let has_triage = config.agent_first_sidebar
        && config.agent_panel_sort == crate::config::AgentPanelSortConfig::Priority
        && rows.iter().any(|r| agent_of(r).lane != AgentLane::Now);
    let mut items: Vec<TriagedItem<'_, T>> = Vec::with_capacity(rows.len() + 3);
    if has_triage {
        for lane in [AgentLane::Now, AgentLane::Next, AgentLane::Later] {
            let group: Vec<&T> = rows.iter().filter(|r| agent_of(r).lane == lane).collect();
            if group.is_empty() {
                continue;
            }
            let collapsed = lane == AgentLane::Later && triage.later_collapsed;
            items.push(TriagedItem::Section {
                lane,
                count: group.len(),
                collapsed,
            });
            if !collapsed {
                let compact = lane == AgentLane::Later;
                for item in group {
                    items.push(TriagedItem::Row { item, compact });
                }
            }
        }
    } else {
        for item in rows {
            items.push(TriagedItem::Row {
                item,
                compact: false,
            });
        }
    }
    let target = items.iter().position(|entry| match entry {
        TriagedItem::Row { item, .. } => matches_target(item),
        TriagedItem::Section { .. } => false,
    })?;
    let (heights, gaps) = triaged_item_metrics(&items, config, &agent_of);
    Some((heights, gaps, target))
}

fn render_lane_header(
    buffer: &mut Buffer,
    rect: Rect,
    lane: AgentLane,
    count: usize,
    collapsed: bool,
    palette: &Palette,
) {
    let label = match lane {
        AgentLane::Now => "  Now".to_string(),
        AgentLane::Next => "  Next".to_string(),
        AgentLane::Later => {
            let arrow = if collapsed { "▸" } else { "▾" };
            format!("  Later {arrow}")
        }
    };
    put_text(
        buffer,
        rect.x,
        rect.y,
        rect.width,
        &label,
        Style::default().fg(palette.subtext0),
    );
    let count = count.to_string();
    let x = rect.x + display_width(&label) as u16 + 1;
    if x < rect.right() {
        put_text(
            buffer,
            x,
            rect.y,
            rect.right() - x,
            &count,
            Style::default().fg(palette.overlay0),
        );
    }
}

pub(super) fn agent_rows(
    snapshot: &ClientShellSnapshot,
    config: &ClientShellConfig,
    machine: Option<&str>,
    endpoint_id: &ClientEndpointId,
    triage: &TriageState,
) -> Vec<AgentRow> {
    let merge = config.agent_first_sidebar;
    ordered_agent_pane_ids(snapshot, config.agent_panel_sort)
        .into_iter()
        .filter(|pane_id| {
            snapshot.agents.iter().any(|agent| {
                &agent.pane_id == pane_id
                    && !super::tab_sessions::is_companion(snapshot, agent, merge)
                    && !super::session_launcher::is_hidden_shell(
                        snapshot,
                        agent,
                        super::tab_sessions::any_focused(snapshot, pane_id, merge),
                    )
                    && (!merge || triage.matches_active_desk(endpoint_id, agent))
            })
        })
        .filter_map(|pane_id| session_row(snapshot, &pane_id, config, machine, endpoint_id, triage))
        .collect()
}

pub(super) fn agent_row(
    snapshot: &ClientShellSnapshot,
    pane_id: &str,
    config: &ClientShellConfig,
    machine: Option<&str>,
    endpoint_id: &ClientEndpointId,
    triage: &TriageState,
) -> Option<AgentRow> {
    let agent = snapshot
        .agents
        .iter()
        .find(|agent| agent.pane_id == pane_id)?;
    let workspace = snapshot
        .workspaces
        .iter()
        .find(|workspace| workspace.workspace_id == agent.workspace_id)?;
    let tab = snapshot.tabs.iter().find(|tab| tab.tab_id == agent.tab_id);
    let pane = snapshot
        .panes
        .iter()
        .find(|pane| pane.pane_id == agent.pane_id);
    let tab_count = snapshot
        .tabs
        .iter()
        .filter(|candidate| candidate.workspace_id == agent.workspace_id)
        .count();
    let tab_label = tab
        .filter(|tab| tab_count > 1 || tab.custom_label)
        .map(|tab| tab.label.as_str());
    let agent_label = agent
        .display_agent
        .as_deref()
        .or(agent.name.as_deref())
        .or(agent.agent.as_deref())
        .or(agent.title.as_deref());
    let labels = agent
        .state_labels
        .iter()
        .cloned()
        .collect::<HashMap<_, _>>();
    let mut tokens = agent.tokens.iter().cloned().collect::<HashMap<_, _>>();
    let entry = triage.resolve(endpoint_id, agent);
    if let Some(name) = &entry.name {
        tokens.insert("session_title".to_owned(), name.clone());
    }
    let super::triage::RowState {
        status: effective_status,
        seen,
        background,
        testing,
        hold_done_rank,
    } = triage.row_state(endpoint_id, agent);
    let state_text = if testing {
        "testing"
    } else if background {
        "background"
    } else if seen {
        "seen"
    } else {
        labels
            .get(status_text(effective_status))
            .map(String::as_str)
            .unwrap_or_else(|| sidebar_status_text(effective_status))
    };
    let canonical_agent = agent
        .agent
        .as_deref()
        .and_then(crate::detect::parse_agent_label);
    let lane = TriageState::display_lane(&entry, effective_status);

    let mut rows = crate::ui::sidebar_agent_rows(
        &config.agents,
        crate::ui::AgentTokenContext {
            machine,
            workspace: &workspace.label,
            tab: tab_label,
            pane: agent
                .title
                .as_deref()
                .or_else(|| pane.and_then(|pane| pane.label.as_deref())),
            agent_label,
            terminal_title: agent.terminal_title.as_deref(),
            terminal_title_stripped: agent.terminal_title_stripped.as_deref(),
            canonical_agent,
            tokens: &tokens,
        },
        state_text,
    );

    // Inject manual status badge ("review" / "waiting") onto row 2 when not blocked.
    if effective_status != crate::api::schema::AgentStatus::Blocked {
        if let Some(manual) = entry.status {
            // Review is a to-do for you, so it reads as text; waiting is quiet.
            let color = match manual {
                ManualStatus::Review => crate::config::SidebarTokenColor::rgb(226, 226, 224),
                ManualStatus::Waiting => crate::config::SidebarTokenColor::rgb(110, 110, 114),
            };
            let badge = crate::ui::ResolvedToken {
                kind: crate::ui::ResolvedTokenKind::Custom(manual.label().to_string()),
                style: crate::config::SidebarTokenStyle {
                    fg: Some(color),
                    bold: Some(false),
                    dim: Some(false),
                },
            };
            if rows.len() >= 2 {
                rows[1].retain(|t| !matches!(t.kind, crate::ui::ResolvedTokenKind::StateText(_)));
                rows[1].insert(0, badge);
            } else {
                rows.push(vec![badge]);
            }
        }
    }

    let age = tokens.get("age").filter(|v| !v.is_empty()).cloned();
    let folder = tokens
        .get("folder")
        .map(|v| v.trim())
        .filter(|v| !v.is_empty())
        .map(str::to_owned);
    let branch = tokens
        .get("branch")
        .map(|v| v.trim())
        .filter(|v| !v.is_empty())
        .map(str::to_owned);
    let pr_landed = tokens
        .get("pr_state")
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("landed"));
    let remote_glyph = (config.agent_first_sidebar && !endpoint_id.is_local()).then(|| {
        tokens
            .get("host")
            .filter(|v| !v.is_empty())
            .cloned()
            .unwrap_or_else(|| "\u{e712}".to_owned())
    });
    let compact_title = tokens
        .get("session_title")
        .filter(|v| !v.is_empty())
        .cloned()
        .or_else(|| agent.title.clone())
        .or_else(|| agent.terminal_title_stripped.clone())
        .unwrap_or_else(|| workspace.label.clone());
    // Provider logos always keep their brand colour. A space followed by the model
    // name ("󵀃 opus", "󵀃 sonnet", "󵀅 pro") lets Ghostty draw the icon at full width
    // and tints the model word in a soft version of the logo's brand colour.
    // Falls back to crisp universal Unicode glyphs when no `$agent_icon` token is set.
    let model_name = tokens
        .get("model")
        .map(|v| v.trim().to_ascii_lowercase())
        .filter(|v| !v.is_empty());
    let account_tag = tokens
        .get("claude_account")
        .map(|v| v.trim())
        .and_then(|v| match v {
            "1" => Some(("¹".to_owned(), Color::Rgb(110, 150, 148))),
            "2" => Some(("²".to_owned(), Color::Rgb(212, 169, 95))),
            _ => None,
        });
    let agent_brand = tokens
        .get("agent_brand")
        .map(|v| v.trim().to_ascii_lowercase())
        .filter(|v| !v.is_empty());
    let effective_brand = agent_brand
        .as_deref()
        .or_else(|| {
            let model = model_name.as_deref()?;
            if model.contains("near·mac") || model.contains("near-mac") {
                Some("near-mac")
            } else if model.contains("near·vm")
                || model.contains("near-vm")
                || model.contains("near")
            {
                Some("near-vm")
            } else if model.contains("deepseek") || model == "flash" || model.starts_with("v4") {
                Some("deepseek")
            } else {
                None
            }
        })
        .or(agent.agent.as_deref());
    let default_glyph = effective_brand
        .and_then(default_agent_glyph)
        .or_else(|| agent.agent.as_deref().and_then(default_agent_glyph))
        .map(str::to_owned);
    let glyph = tokens
        .get("agent_icon")
        .filter(|v| !v.is_empty())
        .cloned()
        .or(default_glyph);
    let agent_icons = glyph.as_ref().map(|glyph| {
        let color = icon_brand_color(glyph, effective_brand, config.palette.subtext0);
        AgentIcon {
            glyph: super::usage::client_provider_glyph(glyph).to_owned(),
            color,
            model_name: model_name.clone(),
            account_tag: account_tag.clone(),
        }
    });
    let icon_label = glyph.as_deref().map(|glyph| {
        let mut s = super::usage::client_provider_glyph(glyph).to_owned();
        match (&model_name, &account_tag) {
            (Some(model), Some((tag, _))) => {
                s.push(' ');
                s.push_str(model);
                s.push_str(tag);
            }
            (Some(model), None) => {
                s.push(' ');
                s.push_str(model);
            }
            (None, Some((tag, _))) => {
                s.push(' ');
                s.push_str(tag);
            }
            (None, None) => {}
        }
        s
    });
    if let (Some(glyph), Some(label)) = (&glyph, &icon_label) {
        for token in rows.iter_mut().flatten() {
            if let crate::ui::ResolvedTokenKind::Custom(text) = &mut token.kind {
                if text == glyph {
                    *text = label.clone();
                }
            }
        }
    }
    let agent_icons = agent_icons.into_iter().collect();

    let auto_focus = tokens
        .get("session_focus")
        .or_else(|| tokens.get("orch_task"))
        .map(|v| v.trim())
        .filter(|v| !v.is_empty())
        .map(str::to_owned);

    let orch_role = tokens
        .get("orch_role")
        .map(|v| v.trim().to_ascii_lowercase());
    let mut compact_title = compact_title;
    if matches!(orch_role.as_deref(), Some("orchestrator" | "boss")) {
        let worker_count = snapshot
            .agents
            .iter()
            .filter(|candidate| {
                candidate.pane_id != agent.pane_id
                    && candidate.tokens.iter().any(|(k, v)| {
                        (k == "orch_parent" && v == &agent.pane_id)
                            || (k == "orch_id"
                                && v == &agent.pane_id
                                && candidate
                                    .tokens
                                    .iter()
                                    .any(|(rk, rv)| rk == "orch_role" && rv == "worker"))
                    })
            })
            .count();
        let prefix = if worker_count > 0 {
            format!("◎{worker_count}w ")
        } else {
            "◎ ".to_owned()
        };
        if !compact_title.starts_with('◎') {
            compact_title = format!("{prefix}{compact_title}");
            if let Some(first_row) = rows.first_mut() {
                if let Some(tok) = first_row
                    .iter_mut()
                    .find(|t| matches!(t.kind, crate::ui::ResolvedTokenKind::Custom(_)))
                {
                    if let crate::ui::ResolvedTokenKind::Custom(ref mut text) = tok.kind {
                        if !text.starts_with('◎') {
                            *text = format!("{prefix}{text}");
                        }
                    }
                }
            }
        }
    } else if orch_role.as_deref() == Some("worker") && !compact_title.starts_with('└') {
        compact_title = format!("└ {compact_title}");
        if let Some(first_row) = rows.first_mut() {
            if let Some(tok) = first_row
                .iter_mut()
                .find(|t| matches!(t.kind, crate::ui::ResolvedTokenKind::Custom(_)))
            {
                if let crate::ui::ResolvedTokenKind::Custom(ref mut text) = tok.kind {
                    if !text.starts_with('└') {
                        *text = format!("└ {text}");
                    }
                }
            }
        }
    } else if orch_role.as_deref() == Some("steered") && !compact_title.starts_with('⇄') {
        compact_title = format!("⇄ {compact_title}");
        if let Some(first_row) = rows.first_mut() {
            if let Some(tok) = first_row
                .iter_mut()
                .find(|t| matches!(t.kind, crate::ui::ResolvedTokenKind::Custom(_)))
            {
                if let crate::ui::ResolvedTokenKind::Custom(ref mut text) = tok.kind {
                    if !text.starts_with('⇄') {
                        *text = format!("⇄ {text}");
                    }
                }
            }
        }
    }

    Some(AgentRow {
        pane_id: agent.pane_id.clone(),
        triage_key: TriageState::key_for(endpoint_id, agent),
        background,
        testing,
        seen,
        status: effective_status,
        focused: agent.focused,
        lane,
        manual_status: entry.status,
        age,
        remote_glyph,
        folder,
        branch,
        context_tag: None,
        pr_landed,
        compact_title,
        agent_icons,
        icon_label,
        note: entry.note,
        auto_focus,
        hold_done_rank,
        rows,
    })
}

/// One row for a tab's session: the lead pane's name, lane and order, the most
/// urgent pane's state, and every pane's logo ("A / B"). See `tab_sessions`.
pub(super) fn session_row(
    snapshot: &ClientShellSnapshot,
    pane_id: &str,
    config: &ClientShellConfig,
    machine: Option<&str>,
    endpoint_id: &ClientEndpointId,
    triage: &TriageState,
) -> Option<AgentRow> {
    let mut lead = agent_row(snapshot, pane_id, config, machine, endpoint_id, triage)?;
    let tab_members = super::tab_sessions::members(snapshot, pane_id, config.agent_first_sidebar);
    let peer_steered = tab_members.iter().any(|member| {
        member
            .tokens
            .iter()
            .any(|(k, v)| k == "peer_role" && v == "driver")
    });
    let others = tab_members
        .into_iter()
        .filter(|member| member.pane_id != pane_id)
        .filter_map(|member| {
            agent_row(
                snapshot,
                &member.pane_id,
                config,
                machine,
                endpoint_id,
                triage,
            )
        })
        .collect::<Vec<_>>();
    if others.is_empty() {
        return Some(lead);
    }
    let group = |row: &AgentRow| {
        if row.hold_done_rank {
            1
        } else if row.testing {
            2
        } else {
            TriageState::status_group(row.status, row.seen, row.background)
        }
    };
    let rank = |row: &AgentRow| match row.status {
        crate::api::schema::AgentStatus::Blocked => 0u8,
        _ if row.testing => 1,
        crate::api::schema::AgentStatus::Working if row.background => 3,
        crate::api::schema::AgentStatus::Working => 2,
        _ => group(row).saturating_add(4),
    };
    lead.focused |= others.iter().any(|row| row.focused);
    lead.hold_done_rank |= others.iter().any(|row| row.hold_done_rank);
    lead.pr_landed |= others.iter().any(|row| row.pr_landed);
    if lead.branch.is_none() {
        lead.branch = others.iter().find_map(|row| row.branch.clone());
    }
    if lead.folder.is_none() {
        lead.folder = others.iter().find_map(|row| row.folder.clone());
    }
    if let Some(best) = others
        .iter()
        .filter(|row| rank(row) < rank(&lead))
        .min_by_key(|row| rank(row))
    {
        lead.status = best.status;
        lead.seen = best.seen;
        lead.background = best.background;
        lead.testing = best.testing;
        lead.age = best.age.clone();
        if best.auto_focus.is_some() {
            lead.auto_focus = best.auto_focus.clone();
        }
        if best.status == crate::api::schema::AgentStatus::Blocked {
            lead.lane = AgentLane::Now;
        }
        let state_text = best
            .rows
            .iter()
            .flatten()
            .find(|token| matches!(token.kind, crate::ui::ResolvedTokenKind::StateText(_)))
            .cloned();
        if let Some(state_text) = state_text {
            let mut replaced = false;
            for token in lead.rows.iter_mut().flatten() {
                if matches!(token.kind, crate::ui::ResolvedTokenKind::StateText(_)) {
                    *token = state_text.clone();
                    replaced = true;
                }
            }
            // A manual badge took the lead's state slot; a pane that needs you still shows.
            if !replaced && best.status == crate::api::schema::AgentStatus::Blocked {
                if let Some(row) = lead.rows.get_mut(1) {
                    row.insert(0, state_text);
                }
            }
        }
    }
    if lead.auto_focus.is_none() {
        lead.auto_focus = others.iter().find_map(|row| row.auto_focus.clone());
    }
    let lead_label = lead.icon_label.clone();
    let labels = lead
        .icon_label
        .iter()
        .chain(others.iter().filter_map(|row| row.icon_label.as_ref()))
        .cloned()
        .collect::<Vec<_>>();
    lead.agent_icons
        .extend(others.into_iter().flat_map(|row| row.agent_icons));
    if let Some(lead_label) = lead_label.filter(|_| labels.len() > 1) {
        let sep = if peer_steered { " ⇄ " } else { " / " };
        let joined = labels.join(sep);
        for token in lead.rows.iter_mut().flatten() {
            if let crate::ui::ResolvedTokenKind::Custom(text) = &mut token.kind {
                if *text == lead_label {
                    *text = joined.clone();
                }
            }
        }
    }
    Some(lead)
}

/// Universal Unicode provider glyph fallback when no custom `$agent_icon` token is set.
fn default_agent_glyph(agent: &str) -> Option<&'static str> {
    match agent.trim().to_ascii_lowercase().as_str() {
        "claude" | "claude-code" => Some("◆"),
        "codex" | "openai-codex" => Some("◇"),
        "agy" | "antigravity" | "antigravity-cli" | "gemini" => Some("✦"),
        "deepseek" | "dsh" | "deepseek-cli" | "deepseek-tui" | "deepcode" => Some("◉"),
        "near" | "near-vm" | "near-lab" | "near-mac" => Some("◈"),
        "opencode" => Some("◈"),
        "cursor" => Some("▸"),
        _ => None,
    }
}

/// Brand colour for either a custom PUA logo glyph or a universal Unicode provider glyph.
fn icon_brand_color(glyph: &str, agent: Option<&str>, fallback: Color) -> Color {
    // Explicit agent/model brand overrides neutral OpenCode glyphs so DeepSeek & NEAR stand out.
    if let Some(kind) = agent {
        match kind.trim().to_ascii_lowercase().as_str() {
            "deepseek" | "dsh" | "deepseek-cli" | "deepseek-tui" | "deepcode" => {
                return Color::Rgb(77, 107, 254); // DeepSeek cobalt
            }
            "near-mac" => return Color::Rgb(226, 185, 100), // NEAR Mac guarded amber
            "near" | "near-vm" | "near-lab" => return Color::Rgb(127, 181, 181), // NEAR remote VM teal
            _ => {}
        }
    }
    if glyph.contains('\u{f5003}') || glyph == "◆" {
        Color::Rgb(218, 119, 86) // Claude
    } else if glyph.contains('\u{f5002}') || glyph == "◇" {
        Color::Rgb(242, 242, 240) // Codex
    } else if glyph == "◉" {
        Color::Rgb(77, 107, 254) // DeepSeek
    } else if glyph.contains('\u{f5004}') || glyph == "◈" {
        Color::Rgb(207, 207, 207) // OpenCode
    } else if glyph.contains('\u{f5005}') || glyph == "✦" {
        Color::Rgb(92, 158, 255) // Antigravity / Gemini
    } else if glyph == "▸" {
        Color::Rgb(127, 181, 181) // Cursor
    } else if let Some(kind) = agent {
        match kind.trim().to_ascii_lowercase().as_str() {
            "claude" | "claude-code" => Color::Rgb(218, 119, 86),
            "codex" | "openai-codex" => Color::Rgb(242, 242, 240),
            "agy" | "antigravity" | "antigravity-cli" | "gemini" => Color::Rgb(92, 158, 255),
            "opencode" => Color::Rgb(207, 207, 207),
            "cursor" => Color::Rgb(127, 181, 181),
            _ => fallback,
        }
    } else {
        fallback
    }
}

/// Blend a brand colour gently into calm obsidian zinc so model labels carry a
/// quiet hint of their provider without turning split rows into a rainbow.
fn muted_model_brand(color: Color, resting: bool) -> Color {
    let (base_r, base_g, base_b, weight) = if resting {
        (92.0f32, 92.0, 100.0, 0.25)
    } else {
        (124.0f32, 124.0, 132.0, 0.36)
    };
    match color {
        Color::Rgb(r, g, b) => Color::Rgb(
            (base_r * (1.0 - weight) + f32::from(r) * weight).round() as u8,
            (base_g * (1.0 - weight) + f32::from(g) * weight).round() as u8,
            (base_b * (1.0 - weight) + f32::from(b) * weight).round() as u8,
        ),
        other => other,
    }
}

/// Soften provider icon luminance on resting (unfocused idle/seen/background) rows
/// so inactive sessions visually step back from active work.
fn dim_brand(color: Color) -> Color {
    match color {
        Color::Rgb(r, g, b) => Color::Rgb(
            (f32::from(r) * 0.68).round() as u8,
            (f32::from(g) * 0.68).round() as u8,
            (f32::from(b) * 0.68).round() as u8,
        ),
        other => other,
    }
}

/// Give each logo its own brand colour (softened on resting rows), whisper-tint
/// its following model word in calm obsidian zinc, and keep split separators muted.
fn recolour_session_icons(
    buffer: &mut Buffer,
    rect: Rect,
    row: &AgentRow,
    resting: bool,
    muted: Color,
) {
    if row.agent_icons.is_empty() {
        return;
    }
    for y in rect.top()..rect.bottom() {
        let mut first = None;
        let mut last = None;
        let mut next = 0;
        for x in rect.left()..rect.right() {
            let symbol = match buffer.cell((x, y)) {
                Some(cell) => cell.symbol().to_owned(),
                None => continue,
            };
            let at = (next..row.agent_icons.len())
                .chain(0..row.agent_icons.len())
                .find(|&i| row.agent_icons[i].glyph == symbol);
            if let Some(i) = at {
                let icon = &row.agent_icons[i];
                next = i + 1;
                let glyph_color = if resting {
                    dim_brand(icon.color)
                } else {
                    icon.color
                };
                if let Some(cell) = buffer.cell_mut((x, y)) {
                    cell.set_fg(glyph_color);
                }
                first.get_or_insert(x);
                last = Some(x);
                let mut after = x.saturating_add(2); // skip the space after the icon
                if let Some(model) = &icon.model_name {
                    let word_color = muted_model_brand(icon.color, resting);
                    let mut matched = 0u16;
                    for (offset, ch) in model.chars().enumerate() {
                        let cx = after.saturating_add(offset as u16);
                        if cx >= rect.right() {
                            break;
                        }
                        if let Some(cell) = buffer.cell_mut((cx, y)) {
                            if cell.symbol().chars().next() == Some(ch) {
                                cell.set_fg(word_color);
                                last = Some(cx);
                                matched = offset as u16 + 1;
                            } else {
                                break;
                            }
                        }
                    }
                    if matched > 0 {
                        after = after.saturating_add(matched);
                    }
                }
                if let Some((tag, tag_color)) = &icon.account_tag {
                    if after < rect.right() {
                        if let Some(cell) = buffer.cell_mut((after, y)) {
                            if cell.symbol() == tag {
                                cell.set_fg(if resting {
                                    dim_brand(*tag_color)
                                } else {
                                    *tag_color
                                });
                                last = Some(after);
                            }
                        }
                    }
                }
            }
        }
        if let (Some(first), Some(last)) = (first, last) {
            for x in first..last {
                if let Some(cell) = buffer.cell_mut((x, y)) {
                    if cell.symbol() == "/" {
                        cell.set_fg(muted);
                    }
                }
            }
        }
    }
}

/// Draw a session's logos right-aligned, ending two columns from the edge:
/// "󵀃" or "󵀃/󵀅", each logo in its brand colour.
pub(super) fn put_session_icons(
    buffer: &mut Buffer,
    rect: Rect,
    icons: &[AgentIcon],
    bg: Color,
    muted: Color,
) -> u16 {
    if icons.is_empty() {
        return 0;
    }
    let width = session_icons_content_width(icons) as u16;
    if rect.width < width + 2 {
        return 0;
    }
    let mut x = rect.right().saturating_sub(width + 2);
    for (index, icon) in icons.iter().enumerate() {
        if index > 0 {
            put_text(buffer, x, rect.y, 1, "/", Style::default().fg(muted).bg(bg));
            x += 1;
        }
        put_text(
            buffer,
            x,
            rect.y,
            1,
            &icon.glyph,
            Style::default().fg(icon.color).bg(bg),
        );
        x += 1;
    }
    width
}

fn session_icons_content_width(icons: &[AgentIcon]) -> usize {
    if icons.is_empty() {
        0
    } else {
        icons.len() * 2 - 1
    }
}

fn render_compact_later_row(
    buffer: &mut Buffer,
    rect: Rect,
    row: &AgentRow,
    slot: Option<usize>,
    hovered: bool,
    note_hovered: bool,
    config: &ClientShellConfig,
) {
    let palette = &config.palette;
    let bg = if row.focused {
        palette.active_row_bg
    } else if hovered {
        Color::Rgb(11, 11, 14)
    } else {
        palette.sidebar_bg
    };
    let row_style = Style::default().bg(bg);
    buffer.set_style(rect, row_style);

    let rail = if row.focused {
        Span::styled("▎  ", Style::default().fg(palette.accent).bg(bg))
    } else {
        Span::styled("   ", row_style)
    };
    let icon_w = session_icons_width(&row.agent_icons);
    let note_w = usize::from(row.note.is_some()) * 2;
    let title_budget = (rect.width as usize).saturating_sub(6 + icon_w + note_w);
    let title = truncate_chars(&row.compact_title, title_budget);
    let title_style = if row.focused {
        Style::default().fg(palette.text).bg(bg)
    } else {
        Style::default().fg(palette.subtext0).bg(bg)
    };
    let (marker_text, dot_style) = match (row.manual_status, slot) {
        (Some(ManualStatus::Review), _) => {
            ("· ".to_owned(), Style::default().fg(palette.text).bg(bg))
        }
        (_, Some(n)) if config.agent_first_sidebar => (
            format!("{n} "),
            Style::default().fg(Color::Rgb(74, 74, 78)).bg(bg),
        ),
        _ => (
            "· ".to_owned(),
            Style::default().fg(palette.surface1).bg(bg),
        ),
    };
    let spans = vec![
        rail,
        Span::styled(marker_text, dot_style),
        Span::styled(title, title_style),
    ];
    Paragraph::new(Line::from(spans))
        .style(row_style)
        .render(rect, buffer);

    if row.note.is_some() {
        put_compact_note_marker(buffer, rect, &row.agent_icons, bg, note_hovered, palette);
    }
    put_session_icons(buffer, rect, &row.agent_icons, bg, palette.overlay0);
}

/// Quiet `↳` marker drawn before the logos on a compact `Later` row that carries a note.
pub(super) fn put_compact_note_marker(
    buffer: &mut Buffer,
    rect: Rect,
    icons: &[AgentIcon],
    bg: Color,
    note_hovered: bool,
    palette: &Palette,
) {
    let icon_w = session_icons_width(icons) as u16;
    let reserve = if icon_w > 0 { icon_w + 2 } else { 3 };
    if rect.width <= reserve + 5 {
        return;
    }
    let x = rect.right().saturating_sub(reserve);
    let fg = if note_hovered {
        palette.text
    } else {
        palette.overlay0
    };
    put_text(buffer, x, rect.y, 1, "↳", Style::default().fg(fg).bg(bg));
}

/// Columns the logos take on a compact row, with their right margin.
pub(super) fn session_icons_width(icons: &[AgentIcon]) -> usize {
    if icons.is_empty() {
        0
    } else {
        session_icons_content_width(icons) + 2
    }
}

pub(super) fn render_agent_row(
    buffer: &mut Buffer,
    rect: Rect,
    row: &AgentRow,
    slot: Option<usize>,
    hovered: bool,
    note_hovered: bool,
    spinner_frame: usize,
    config: &ClientShellConfig,
) -> Option<Rect> {
    use crate::api::schema::AgentStatus;
    let palette = &config.palette;
    let is_resting = !row.focused
        && !hovered
        && !row.testing
        && (row.seen
            || row.background
            || matches!(row.status, AgentStatus::Idle | AgentStatus::Unknown));
    let row_bg = if row.focused {
        Some(palette.active_row_bg)
    } else if hovered {
        Some(Color::Rgb(11, 11, 14))
    } else {
        None
    };
    let row_style = match row_bg {
        Some(bg) => Style::default().bg(bg),
        None => Style::default(),
    };
    // Four-tier Linear luminance hierarchy:
    // 1. Attention (blocked / unread done) & focused: bold crisp white
    // 2. Active working / testing / hovered: crisp white
    // 3. Resting (idle / seen / background, unfocused): stepped-down calm silver
    let title_style = if matches!(row.status, AgentStatus::Blocked | AgentStatus::Done) && !row.seen
    {
        Style::default()
            .fg(palette.text)
            .add_modifier(Modifier::BOLD)
    } else if row.focused {
        Style::default()
            .fg(palette.text)
            .add_modifier(Modifier::BOLD)
    } else if row.testing || (row.status == AgentStatus::Working && !row.background) || hovered {
        Style::default().fg(palette.text)
    } else {
        Style::default().fg(palette.subtext0)
    };
    let status_style = if row.testing {
        Style::default()
            .fg(palette.yellow)
            .add_modifier(Modifier::BOLD)
    } else if row.seen {
        Style::default().fg(palette.overlay0)
    } else if row.background {
        Style::default().fg(palette.overlay0)
    } else {
        Style::default()
            .fg(status_color(row.status, palette))
            .add_modifier(Modifier::BOLD)
    };
    let secondary = Style::default().fg(palette.overlay0);
    // Animated Antigravity-style Braille spinner for active working & testing rows;
    // quiet static glyphs for everything else.
    let icon = if row.status == AgentStatus::Blocked {
        (
            status_icon(row.status, config.status_indicators),
            Style::default().fg(palette.red),
        )
    } else if row.testing {
        (
            super::spinner_glyph(spinner_frame),
            Style::default().fg(palette.yellow),
        )
    } else if row.seen {
        ("✓", Style::default().fg(palette.overlay0))
    } else if row.background {
        ("◌", Style::default().fg(palette.overlay0))
    } else if row.status == AgentStatus::Working && config.agent_first_sidebar {
        (
            super::spinner_glyph(spinner_frame),
            Style::default().fg(status_color(row.status, palette)),
        )
    } else if row.status == AgentStatus::Idle && config.agent_first_sidebar {
        ("·", Style::default().fg(Color::Rgb(74, 74, 82)))
    } else {
        (
            status_icon(row.status, config.status_indicators),
            Style::default().fg(status_color(row.status, palette)),
        )
    };
    let rows = if row.rows.is_empty() {
        vec![vec![crate::ui::ResolvedToken {
            kind: crate::ui::ResolvedTokenKind::StateIcon,
            style: Default::default(),
        }]]
    } else {
        row.rows.clone()
    };
    let age_label = row.age.as_deref().filter(|_| {
        row.testing || matches!(row.status, AgentStatus::Working | AgentStatus::Blocked)
    });
    let right_meta = match (row.remote_glyph.as_deref(), age_label) {
        (Some(host), Some(age)) => Some(format!("{host} {age}")),
        (Some(host), None) => Some(host.to_owned()),
        (None, Some(age)) => Some(age.to_owned()),
        (None, None) => None,
    };
    let age_reserve = right_meta.as_deref().map_or(0, |m| display_width(m) + 3);
    let context_tag = config
        .agent_first_sidebar
        .then(|| row.context_tag.as_deref())
        .flatten()
        .map(|tag| truncate_chars(tag, 18));

    let make_rail = |first_line: bool| -> Span<'static> {
        let pad = if first_line { " " } else { "   " };
        if !config.agent_first_sidebar {
            return Span::raw(if first_line { "  " } else { "    " });
        }
        if row.status == AgentStatus::Blocked {
            Span::styled(
                format!("▎{pad}"),
                Style::default()
                    .fg(palette.red)
                    .add_modifier(Modifier::BOLD),
            )
        } else if row.focused {
            Span::styled(format!("▎{pad}"), Style::default().fg(palette.accent))
        } else if row.status == AgentStatus::Done && !row.seen {
            Span::styled(format!("▏{pad}"), Style::default().fg(palette.green))
        } else if row.testing {
            Span::styled(format!("▏{pad}"), Style::default().fg(palette.yellow))
        } else {
            Span::raw(if first_line { "  " } else { "    " })
        }
    };

    for (index, tokens) in rows.iter().take(rect.height as usize).enumerate() {
        // Two columns of air on the left, so rows do not hug the edge.
        let indent = if index == 0 { 2 } else { 4 };
        let mut spans = vec![make_rail(index == 0)];
        let right_pad = if index == 0 { age_reserve } else { 0 };
        let mut row_tokens = tokens.clone();
        // Ensure a landed PR renders calmly rather than alarming red even when config sets red on `$pr`.
        if index >= 2 && row.pr_landed {
            for tok in &mut row_tokens {
                if let crate::ui::ResolvedTokenKind::Custom(_) = tok.kind {
                    tok.style.fg = None;
                }
            }
        }
        // Ensure `testing` stays amber even if an older user config lacks a `testing` rule.
        if index == 1 && row.testing {
            for tok in &mut row_tokens {
                if matches!(tok.kind, crate::ui::ResolvedTokenKind::StateText(_)) {
                    tok.style.fg = None;
                }
            }
        }
        let line_secondary = if index >= 2 && row.pr_landed {
            Style::default().fg(if is_resting {
                palette.overlay0
            } else {
                palette.green
            })
        } else {
            secondary
        };
        let line_custom = if index == 0 {
            title_style
        } else {
            line_secondary
        };
        let rendered_spans = crate::ui::resolved_token_spans(
            &row_tokens,
            icon,
            status_style,
            title_style,
            line_secondary,
            line_custom,
            palette,
            (rect.width as usize).saturating_sub(indent + right_pad),
        );
        let left_width: usize = indent
            + rendered_spans
                .iter()
                .map(|span| display_width(span.content.as_ref()))
                .sum::<usize>();
        spans.extend(rendered_spans);
        Paragraph::new(Line::from(spans)).style(row_style).render(
            Rect::new(rect.x, rect.y + index as u16, rect.width, 1),
            buffer,
        );
        if index == 1 && config.agent_first_sidebar {
            if let Some(n) = slot.filter(|&n| (1..=9).contains(&n)) {
                if rect.width > 3 {
                    let hint_style = Style::default().fg(Color::Rgb(68, 68, 76));
                    let hint_style = match row_bg {
                        Some(bg) => hint_style.bg(bg),
                        None => hint_style,
                    };
                    put_text(
                        buffer,
                        rect.x + 2,
                        rect.y + 1,
                        1,
                        &n.to_string(),
                        hint_style,
                    );
                }
            }
        }
        recolour_session_icons(
            buffer,
            Rect::new(rect.x, rect.y + index as u16, rect.width, 1),
            row,
            is_resting,
            palette.overlay0,
        );
        if index == 0 {
            if let Some(meta) = right_meta.as_deref() {
                let w = display_width(meta).min(rect.width as usize) as u16;
                if w > 0 && rect.width > w + 2 {
                    let meta_style = Style::default().fg(palette.overlay0);
                    let meta_style = match row_bg {
                        Some(bg) => meta_style.bg(bg),
                        None => meta_style,
                    };
                    put_text(
                        buffer,
                        rect.right().saturating_sub(w + 2),
                        rect.y,
                        w,
                        meta,
                        meta_style,
                    );
                }
            }
        } else if index == 1 {
            if let Some(tag) = context_tag.as_deref() {
                let avail = rect
                    .width
                    .saturating_sub((left_width as u16).saturating_add(4));
                if avail >= 6 {
                    let fitted = truncate_chars(tag, usize::from(avail.min(18)));
                    let w = display_width(&fitted) as u16;
                    if w > 0 {
                        let tag_fg = if row.focused || hovered {
                            palette.subtext0
                        } else {
                            Color::Rgb(84, 84, 92)
                        };
                        let tag_style = Style::default().fg(tag_fg);
                        let tag_style = match row_bg {
                            Some(bg) => tag_style.bg(bg),
                            None => tag_style,
                        };
                        put_text(
                            buffer,
                            rect.right().saturating_sub(w + 2),
                            rect.y + 1,
                            w,
                            &fitted,
                            tag_style,
                        );
                    }
                }
            }
        }
    }

    let (subtitle, is_manual_note) = row.subtitle()?;
    let note_offset = rows.len() as u16;
    if note_offset >= rect.height {
        return None;
    }
    let note_rect = Rect::new(rect.x, rect.y.saturating_add(note_offset), rect.width, 1);
    let note_bg = if row.focused {
        Some(palette.active_row_bg)
    } else if note_hovered {
        Some(Color::Rgb(16, 16, 20))
    } else if hovered {
        Some(Color::Rgb(11, 11, 14))
    } else {
        None
    };
    let note_row_style = match note_bg {
        Some(bg) => Style::default().bg(bg),
        None => Style::default(),
    };
    let rail_span = make_rail(false);
    let spans = if is_manual_note {
        let m_style = if note_hovered {
            Style::default().fg(palette.text)
        } else {
            Style::default().fg(palette.subtext0)
        };
        let t_style = if note_hovered {
            Style::default()
                .fg(palette.text)
                .add_modifier(Modifier::ITALIC)
        } else {
            Style::default()
                .fg(palette.subtext0)
                .add_modifier(Modifier::ITALIC)
        };
        let text_budget = (rect.width as usize).saturating_sub(8);
        let preview = truncate_chars(subtitle, text_budget);
        vec![
            rail_span,
            Span::styled("↳ ", m_style),
            Span::styled(preview, t_style),
        ]
    } else {
        let chevron_style = if note_hovered || row.focused {
            Style::default().fg(palette.subtext0)
        } else {
            Style::default().fg(Color::Rgb(72, 72, 80))
        };
        let t_style = if note_hovered {
            Style::default().fg(palette.subtext0)
        } else if is_resting {
            Style::default().fg(Color::Rgb(86, 86, 94))
        } else {
            Style::default().fg(palette.overlay0)
        };
        let text_budget = (rect.width as usize).saturating_sub(8);
        let preview = truncate_chars(subtitle, text_budget);
        vec![
            rail_span,
            Span::styled("› ", chevron_style),
            Span::styled(preview, t_style),
        ]
    };
    Paragraph::new(Line::from(spans))
        .style(note_row_style)
        .render(note_rect, buffer);
    Some(note_rect)
}

/// Floating card beside the sidebar showing the full wrapped text of a hovered
/// session note or live auto-focus status. Falls back below/above on narrow terminals.
pub(super) fn render_note_tooltip(
    buffer: &mut Buffer,
    sidebar_area: Rect,
    anchor_rect: Rect,
    label: &str,
    note: &str,
    palette: &Palette,
) -> Option<Rect> {
    let note = note.trim();
    let screen = buffer.area;
    if note.is_empty() || screen.width < 12 || screen.height < 3 {
        return None;
    }

    let right_edge = sidebar_area.right().max(anchor_rect.right());
    let avail_right = screen.right().saturating_sub(right_edge);
    let place_right = avail_right >= 12;
    let (box_x, max_box_w) = if avail_right >= 18 {
        let x = right_edge.saturating_add(1);
        (x, screen.right().saturating_sub(x).saturating_sub(1))
    } else if place_right {
        (right_edge, avail_right)
    } else {
        (screen.x.saturating_add(1), screen.width.saturating_sub(2))
    };

    let max_text_w = usize::from(max_box_w.saturating_sub(4)).min(52);
    if max_text_w < 4 {
        return None;
    }
    let min_text_w = 12.min(max_text_w);
    let target_text_w = display_width(note).clamp(min_text_w, max_text_w);
    let mut lines = wrap_note_lines(note, target_text_w);
    if lines.is_empty() {
        return None;
    }

    let max_lines = usize::from(screen.height.saturating_sub(2)).clamp(1, 16);
    if lines.len() > max_lines {
        lines.truncate(max_lines);
        if let Some(last) = lines.last_mut() {
            let truncated = truncate_chars(last, target_text_w.saturating_sub(1));
            *last = if truncated.ends_with('…') {
                truncated
            } else {
                format!("{truncated}…")
            };
        }
    }

    let content_w = lines
        .iter()
        .map(|line| display_width(line))
        .max()
        .unwrap_or(0)
        .max(8);
    let box_w = (content_w as u16).saturating_add(4).min(max_box_w);
    let box_h = (lines.len() as u16).saturating_add(2).min(screen.height);

    let box_y = if place_right {
        let max_y = screen.bottom().saturating_sub(box_h);
        anchor_rect.y.saturating_sub(1).clamp(screen.y, max_y)
    } else if anchor_rect.bottom().saturating_add(box_h) <= screen.bottom() {
        anchor_rect.bottom()
    } else {
        anchor_rect.y.saturating_sub(box_h).max(screen.y)
    };

    let rect = Rect::new(box_x, box_y, box_w, box_h).intersection(screen);
    if rect.width < 4 || rect.height < 3 {
        return None;
    }

    let bg = Style::default()
        .bg(palette.panel_bg)
        .remove_modifier(Modifier::DIM);
    let border = Style::default()
        .fg(palette.surface1)
        .bg(palette.panel_bg)
        .remove_modifier(Modifier::DIM);
    for y in rect.top()..rect.bottom() {
        for x in rect.left()..rect.right() {
            if let Some(cell) = buffer.cell_mut((x, y)) {
                cell.set_symbol(" ").set_style(bg);
            }
        }
    }
    for x in rect.left()..rect.right() {
        let top_sym = if x == rect.left() {
            "┌"
        } else if x + 1 == rect.right() {
            "┐"
        } else {
            "─"
        };
        let bot_sym = if x == rect.left() {
            "└"
        } else if x + 1 == rect.right() {
            "┘"
        } else {
            "─"
        };
        if let Some(cell) = buffer.cell_mut((x, rect.top())) {
            cell.set_symbol(top_sym).set_style(border);
        }
        if let Some(cell) = buffer.cell_mut((x, rect.bottom() - 1)) {
            cell.set_symbol(bot_sym).set_style(border);
        }
    }
    for y in rect.top() + 1..rect.bottom() - 1 {
        if let Some(cell) = buffer.cell_mut((rect.left(), y)) {
            cell.set_symbol("│").set_style(border);
        }
        if let Some(cell) = buffer.cell_mut((rect.right() - 1, y)) {
            cell.set_symbol("│").set_style(border);
        }
    }
    if rect.width >= 10 {
        put_text(
            buffer,
            rect.x + 2,
            rect.y,
            rect.width.saturating_sub(4),
            label,
            Style::default()
                .fg(palette.overlay0)
                .bg(palette.panel_bg)
                .remove_modifier(Modifier::DIM),
        );
    }

    let text_style = Style::default()
        .fg(palette.text)
        .bg(palette.panel_bg)
        .remove_modifier(Modifier::DIM);
    let inner_w = rect.width.saturating_sub(4);
    for (idx, line) in lines
        .iter()
        .take(usize::from(rect.height.saturating_sub(2)))
        .enumerate()
    {
        let line_rect = Rect::new(rect.x + 2, rect.y + 1 + idx as u16, inner_w, 1);
        Paragraph::new(Line::from(Span::styled(line.as_str(), text_style)))
            .render(line_rect, buffer);
    }
    Some(rect)
}

fn wrap_note_lines(text: &str, max_width: usize) -> Vec<String> {
    let max_width = max_width.max(1);
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut current_w = 0usize;

    for word in text.split_whitespace() {
        let word_w = display_width(word);
        if current.is_empty() {
            if word_w <= max_width {
                current.push_str(word);
                current_w = word_w;
            } else {
                push_broken_word(word, max_width, &mut lines, &mut current, &mut current_w);
            }
        } else if current_w + 1 + word_w <= max_width {
            current.push(' ');
            current.push_str(word);
            current_w += 1 + word_w;
        } else {
            lines.push(std::mem::take(&mut current));
            current_w = 0;
            if word_w <= max_width {
                current.push_str(word);
                current_w = word_w;
            } else {
                push_broken_word(word, max_width, &mut lines, &mut current, &mut current_w);
            }
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    lines
}

fn push_broken_word(
    word: &str,
    max_width: usize,
    lines: &mut Vec<String>,
    current: &mut String,
    current_w: &mut usize,
) {
    for ch in word.chars() {
        let cw = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if *current_w > 0 && *current_w + cw > max_width {
            lines.push(std::mem::take(current));
            *current_w = 0;
        }
        current.push(ch);
        *current_w += cw;
    }
}

fn truncate_chars(text: &str, max_width: usize) -> String {
    if max_width == 0 {
        return String::new();
    }
    if display_width(text) <= max_width {
        return text.to_string();
    }
    let mut out = String::new();
    let mut used = 0usize;
    for ch in text.chars() {
        let cw = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + cw + 1 > max_width {
            out.push('…');
            break;
        }
        out.push(ch);
        used += cw;
    }
    out
}

fn put_text(buffer: &mut Buffer, x: u16, y: u16, width: u16, text: &str, style: Style) {
    for (offset, character) in text.chars().take(width as usize).enumerate() {
        if let Some(cell) = buffer.cell_mut((x + offset as u16, y)) {
            cell.set_char(character).set_style(style);
        }
    }
}

fn display_width(text: &str) -> usize {
    unicode_width::UnicodeWidthStr::width(text)
}

fn sidebar_status_text(status: crate::api::schema::AgentStatus) -> &'static str {
    use crate::api::schema::AgentStatus;
    match status {
        AgentStatus::Blocked => "needs me",
        AgentStatus::Done => "done",
        AgentStatus::Working => "working",
        AgentStatus::Idle => "idle",
        AgentStatus::Unknown => "unknown",
    }
}

#[cfg(test)]
mod status_tests {
    use super::*;
    use crate::api::schema::AgentStatus;

    #[test]
    fn explicit_states_and_attention_rail_remain_visible_at_narrow_widths() {
        let mut config = ClientShellConfig::from_config(&Config::default());
        config.agent_first_sidebar = true;
        for status in [
            AgentStatus::Blocked,
            AgentStatus::Working,
            AgentStatus::Done,
            AgentStatus::Idle,
            AgentStatus::Unknown,
        ] {
            let label = sidebar_status_text(status);
            let row = AgentRow {
                pane_id: "test".into(),
                triage_key: "test".into(),
                background: false,
                testing: false,
                seen: false,
                status,
                focused: false,
                lane: AgentLane::Now,
                manual_status: None,
                age: None,
                remote_glyph: None,
                folder: None,
                branch: None,
                context_tag: None,
                pr_landed: false,
                compact_title: "Build pipeline".into(),
                agent_icons: Vec::new(),
                icon_label: None,
                note: None,
                auto_focus: None,
                hold_done_rank: false,
                rows: vec![
                    vec![crate::ui::ResolvedToken {
                        kind: crate::ui::ResolvedTokenKind::Custom("Build pipeline".into()),
                        style: Default::default(),
                    }],
                    vec![crate::ui::ResolvedToken {
                        kind: crate::ui::ResolvedTokenKind::StateText(label.into()),
                        style: Default::default(),
                    }],
                ],
            };
            for width in [28, 40, 48] {
                let area = Rect::new(0, 0, width, 2);
                let mut buffer = Buffer::empty(area);
                render_agent_row(&mut buffer, area, &row, None, false, false, 0, &config);
                let text: String = buffer.content.iter().map(|cell| cell.symbol()).collect();
                assert!(text.contains(label));
                let cell = &buffer[(4, 1)];
                assert_eq!(cell.fg, status_color(status, &config.palette));
                assert!(cell.modifier.contains(Modifier::BOLD));
                assert_eq!(
                    buffer[(0, 0)].symbol() == "▎",
                    status == AgentStatus::Blocked
                );
            }
        }
    }

    #[test]
    fn agent_first_renders_slot_hint_remote_glyph_and_claude_account_tag() {
        let mut config = ClientShellConfig::from_config(&Config::default());
        config.agent_first_sidebar = true;
        let row = AgentRow {
            pane_id: "p1".into(),
            triage_key: "k1".into(),
            background: false,
            testing: false,
            seen: false,
            status: AgentStatus::Working,
            focused: false,
            lane: AgentLane::Now,
            manual_status: None,
            age: Some("4m".into()),
            remote_glyph: Some("\u{e712}".into()),
            folder: None,
            branch: None,
            context_tag: None,
            pr_landed: false,
            compact_title: "Refactor auth".into(),
            agent_icons: vec![AgentIcon {
                glyph: "◆".into(),
                color: Color::Rgb(218, 119, 86),
                model_name: Some("opus".into()),
                account_tag: Some(("²".into(), Color::Rgb(212, 169, 95))),
            }],
            icon_label: Some("◆ opus²".into()),
            note: None,
            auto_focus: None,
            hold_done_rank: false,
            rows: vec![
                vec![crate::ui::ResolvedToken {
                    kind: crate::ui::ResolvedTokenKind::Custom("Refactor auth".into()),
                    style: Default::default(),
                }],
                vec![crate::ui::ResolvedToken {
                    kind: crate::ui::ResolvedTokenKind::Custom("◆ opus²".into()),
                    style: Default::default(),
                }],
            ],
        };
        let area = Rect::new(0, 0, 40, 2);
        let mut buffer = Buffer::empty(area);
        render_agent_row(&mut buffer, area, &row, Some(3), false, false, 0, &config);
        let line0: String = (0..40).map(|x| buffer[(x, 0)].symbol()).collect();
        assert!(
            line0.contains("\u{e712} 4m"),
            "expected remote glyph + age in {line0:?}"
        );
        assert_eq!(buffer[(2, 1)].symbol(), "3");
        // Find the superscript account tag cell and verify its amber colour.
        let tag_x = (0..40)
            .find(|&x| buffer[(x, 1)].symbol() == "²")
            .expect("account tag '²' rendered");
        assert_eq!(buffer[(tag_x, 1)].fg, Color::Rgb(212, 169, 95));
    }

    #[test]
    fn note_line_renders_under_header_truncates_and_tracks_rect() {
        let mut config = ClientShellConfig::from_config(&Config::default());
        config.agent_first_sidebar = true;
        let long_note = "Reviewed the migration; double-check rollback path before shipping";
        let row = AgentRow {
            pane_id: "p1".into(),
            triage_key: "k1".into(),
            background: false,
            testing: false,
            seen: true,
            status: AgentStatus::Idle,
            focused: true,
            lane: AgentLane::Now,
            manual_status: None,
            age: None,
            remote_glyph: None,
            folder: None,
            branch: None,
            context_tag: None,
            pr_landed: false,
            compact_title: "DB migration".into(),
            agent_icons: Vec::new(),
            icon_label: None,
            note: Some(long_note.into()),
            auto_focus: Some("Running DB migration check".into()),
            hold_done_rank: false,
            rows: vec![
                vec![crate::ui::ResolvedToken {
                    kind: crate::ui::ResolvedTokenKind::Custom("DB migration".into()),
                    style: Default::default(),
                }],
                vec![crate::ui::ResolvedToken {
                    kind: crate::ui::ResolvedTokenKind::StateText("seen".into()),
                    style: Default::default(),
                }],
            ],
        };
        assert_eq!(row.display_height(), 3);
        let area = Rect::new(0, 0, 34, 3);
        let mut buffer = Buffer::empty(area);
        let note_rect =
            render_agent_row(&mut buffer, area, &row, Some(1), false, false, 0, &config)
                .expect("note line rect");
        assert_eq!(note_rect, Rect::new(0, 2, 34, 1));
        assert_eq!(buffer[(0, 2)].symbol(), "▎");
        assert_eq!(buffer[(4, 2)].symbol(), "↳");
        let line2: String = (0..34).map(|x| buffer[(x, 2)].symbol()).collect();
        assert!(line2.contains("Reviewed"), "note text missing: {line2:?}");
        assert!(line2.contains('…'), "long note should truncate: {line2:?}");
        assert!(buffer[(6, 2)].modifier.contains(Modifier::ITALIC));
        assert_eq!(buffer[(6, 2)].fg, config.palette.subtext0);

        // Hovering the note line brightens the glyph and note text.
        let mut hover_buf = Buffer::empty(area);
        render_agent_row(&mut hover_buf, area, &row, Some(1), true, true, 0, &config);
        assert_eq!(hover_buf[(4, 2)].fg, config.palette.text);
        assert_eq!(hover_buf[(6, 2)].fg, config.palette.text);
    }

    #[test]
    fn auto_focus_stays_steady_on_focus_and_suppresses_redundant_phrases() {
        let make = |status: AgentStatus, focused: bool, seen: bool, focus: &str| AgentRow {
            pane_id: "p1".into(),
            triage_key: "k1".into(),
            background: false,
            testing: false,
            seen,
            status,
            focused,
            lane: AgentLane::Now,
            manual_status: None,
            age: None,
            remote_glyph: None,
            folder: None,
            branch: None,
            context_tag: None,
            pr_landed: false,
            compact_title: "Form editing".into(),
            agent_icons: Vec::new(),
            icon_label: None,
            note: None,
            auto_focus: Some(focus.into()),
            hold_done_rank: false,
            rows: vec![vec![], vec![]],
        };

        // Focused and unfocused sessions both keep their status line steady (no vanish on click).
        assert_eq!(
            make(AgentStatus::Working, true, false, "Doing a prod release").subtitle(),
            Some(("Doing a prod release", false))
        );
        assert_eq!(
            make(
                AgentStatus::Idle,
                true,
                true,
                "Live audit done, ready to close"
            )
            .subtitle(),
            Some(("Live audit done, ready to close", false))
        );
        assert_eq!(
            make(
                AgentStatus::Done,
                false,
                true,
                "Shipped to prod, monitoring"
            )
            .subtitle(),
            Some(("Shipped to prod, monitoring", false))
        );
        assert_eq!(
            make(AgentStatus::Blocked, false, false, "Needs deploy approval").subtitle(),
            Some(("Needs deploy approval", false))
        );
        // Redundant focus that mostly repeats the header is suppressed.
        assert!(is_redundant_focus(
            "Fix workspace tab prefix",
            "Fixing workspace tab prefix bug"
        ));
        assert!(is_redundant_focus(
            "Completed-form editing release",
            "Completed-form editing release live"
        ));
        assert!(!is_redundant_focus("Form editing", "Doing a prod release"));
        assert_eq!(
            make(AgentStatus::Working, false, false, "Form editing bug fix").subtitle(),
            None
        );
    }

    #[test]
    fn note_tooltip_wraps_long_text_and_respects_screen_bounds() {
        let palette = Palette::catppuccin();
        let note = "Reviewed PR #412 — double-check tax rounding on negative items https://example.com/very/long/unbroken/path/for/wrapping";
        let screen = Rect::new(0, 0, 100, 24);
        let mut buffer = Buffer::empty(screen);
        let sidebar = Rect::new(0, 0, 40, 24);
        let anchor = Rect::new(0, 8, 39, 1);

        let card = render_note_tooltip(&mut buffer, sidebar, anchor, " note ", note, &palette)
            .expect("tooltip rect");
        assert!(card.x >= sidebar.right(), "card should sit beside sidebar");
        assert!(card.right() <= screen.right());
        assert!(card.bottom() <= screen.bottom());
        let buffer_ref = &buffer;
        let card_text: String = (card.top()..card.bottom())
            .flat_map(|y| (card.left()..card.right()).map(move |x| buffer_ref[(x, y)].symbol()))
            .collect();
        assert!(card_text.contains("note"), "{card_text:?}");
        assert!(card_text.contains("tax rounding"), "{card_text:?}");
        assert!(card_text.contains("negative items"), "{card_text:?}");
        assert!(
            card_text.contains("unbroken/path/for/wrap"),
            "{card_text:?}"
        );
        assert!(card_text.contains("ping"), "{card_text:?}");

        // Narrow terminal fallback stacks below/above without panicking.
        let narrow = Rect::new(0, 0, 30, 12);
        let mut narrow_buf = Buffer::empty(narrow);
        let narrow_card = render_note_tooltip(
            &mut narrow_buf,
            Rect::new(0, 0, 26, 12),
            Rect::new(0, 3, 25, 1),
            " note ",
            note,
            &palette,
        )
        .expect("narrow tooltip");
        assert!(narrow_card.right() <= narrow.right());
        assert!(narrow_card.bottom() <= narrow.bottom());
    }

    #[test]
    fn deepseek_near_brands_and_orchestrator_steering_indicators_render() {
        let mut config = ClientShellConfig::from_config(&Config::default());
        config.agent_first_sidebar = true;
        let triage = TriageState::default();
        let mut snapshot = crate::client::shell::tests::snapshot();
        snapshot.agents = vec![
            crate::protocol::ClientShellAgent {
                pane_id: "ws_1:p1".into(),
                workspace_id: "ws_1".into(),
                tab_id: "tab_1".into(),
                name: None,
                display_agent: None,
                agent: Some("agy".into()),
                title: Some("Lead session".into()),
                terminal_title: None,
                terminal_title_stripped: None,
                agent_status: AgentStatus::Working,
                state_change_seq: 1,
                state_labels: vec![],
                tokens: vec![
                    ("session_title".into(), "Lead session".into()),
                    ("orch_role".into(), "orchestrator".into()),
                    ("orch_id".into(), "ws_1:p1".into()),
                ],
                focused: true,
            },
            crate::protocol::ClientShellAgent {
                pane_id: "ws_1:p2".into(),
                workspace_id: "ws_1".into(),
                tab_id: "tab_1".into(),
                name: None,
                display_agent: None,
                agent: Some("opencode".into()),
                title: Some("Companion".into()),
                terminal_title: None,
                terminal_title_stripped: None,
                agent_status: AgentStatus::Idle,
                state_change_seq: 1,
                state_labels: vec![],
                tokens: vec![
                    ("agent_brand".into(), "deepseek".into()),
                    ("model".into(), "flash".into()),
                    ("peer_role".into(), "driver".into()),
                    ("peer_target".into(), "ws_1:p1".into()),
                ],
                focused: false,
            },
            crate::protocol::ClientShellAgent {
                pane_id: "ws_1:p3".into(),
                workspace_id: "ws_1".into(),
                tab_id: "tab_2".into(),
                name: None,
                display_agent: None,
                agent: Some("deepseek".into()),
                title: Some("Device tool".into()),
                terminal_title: None,
                terminal_title_stripped: None,
                agent_status: AgentStatus::Working,
                state_change_seq: 1,
                state_labels: vec![],
                tokens: vec![
                    ("session_title".into(), "Device tool".into()),
                    ("agent_brand".into(), "near-mac".into()),
                    ("model".into(), "near·mac".into()),
                    ("orch_role".into(), "worker".into()),
                    ("orch_parent".into(), "ws_1:p1".into()),
                    ("orch_task".into(), "Flash firmware over USB".into()),
                ],
                focused: false,
            },
        ];

        let lead = session_row(
            &snapshot,
            "ws_1:p1",
            &config,
            None,
            &ClientEndpointId::Local,
            &triage,
        )
        .expect("lead session row");
        assert!(
            lead.compact_title.starts_with("◎1w "),
            "expected orchestrator worker badge: {}",
            lead.compact_title
        );
        assert_eq!(lead.agent_icons.len(), 2);
        assert_eq!(lead.agent_icons[1].color, Color::Rgb(77, 107, 254));

        let worker = session_row(
            &snapshot,
            "ws_1:p3",
            &config,
            None,
            &ClientEndpointId::Local,
            &triage,
        )
        .expect("worker session row");
        assert!(
            worker.compact_title.starts_with("└ "),
            "expected worker tree prefix: {}",
            worker.compact_title
        );
        assert_eq!(
            worker.auto_focus.as_deref(),
            Some("Flash firmware over USB")
        );
        assert_eq!(worker.agent_icons[0].color, Color::Rgb(226, 185, 100));
    }
}
