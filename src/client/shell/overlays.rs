use super::*;

mod settings_overlay;
mod worktree_overlays;

#[derive(Default)]
pub(crate) struct OverlayRender {
    pub(crate) area: Rect,
    pub(crate) menu_rows: Vec<(Rect, usize)>,
    pub(crate) primary: Rect,
    pub(crate) clear: Rect,
    pub(crate) cancel: Rect,
    pub(crate) navigator_popup: Rect,
    pub(crate) navigator_search: Rect,
    pub(crate) navigator_rows: Vec<(Rect, ClientNavigatorTarget)>,
    pub(crate) navigator_scrollbar: Rect,
    pub(crate) navigator_scroll_metrics: Option<crate::pane::ScrollMetrics>,
    pub(crate) worktree_search: Rect,
    pub(crate) worktree_rows: Vec<(Rect, usize)>,
    pub(crate) help_popup: Rect,
    pub(crate) help_scrollbar: Rect,
    pub(crate) help_scroll_metrics: Option<crate::pane::ScrollMetrics>,
    pub(crate) help_max_scroll: usize,
    pub(crate) settings_popup: Rect,
    pub(crate) settings_tabs: Vec<(Rect, ClientSettingsSection)>,
    pub(crate) settings_choices: Vec<(Rect, usize)>,
    pub(crate) usage_editor_rows: Vec<(Rect, usize)>,
    pub(crate) product_announcement_scrollbar: Rect,
    pub(crate) product_announcement_scroll_metrics: Option<crate::pane::ScrollMetrics>,
    pub(crate) product_announcement_max_scroll: usize,
    pub(crate) release_notes_scrollbar: Rect,
    pub(crate) release_notes_scroll_metrics: Option<crate::pane::ScrollMetrics>,
    pub(crate) release_notes_max_scroll: usize,
    pub(crate) cursor: Option<crate::protocol::CursorState>,
}

pub(crate) fn render_client_overlay(
    b: &mut Buffer,
    o: &ClientShellOverlay,
    s: &ClientShellSnapshot,
    endpoints: &[ClientShellEndpoint],
    active_endpoint_id: &ClientEndpointId,
    triage: &super::triage::TriageState,
    config: &ClientShellConfig,
) -> Option<OverlayRender> {
    let (k, p) = (&config.keybinds, &config.palette);
    if !matches!(
        o,
        ClientShellOverlay::Navigator(_)
            | ClientShellOverlay::ContextMenu(_)
            | ClientShellOverlay::GlobalMenu(_)
    ) {
        for y in b.area.y..b.area.bottom() {
            for x in b.area.x..b.area.right() {
                let c = &mut b[(x, y)];
                c.set_style(c.style().add_modifier(Modifier::DIM));
            }
        }
    }
    match o {
        ClientShellOverlay::Onboarding => render_onboarding_overlay(b, k, p),
        ClientShellOverlay::ProductAnnouncement(v) => render_product_announcement_overlay(b, v, p),
        ClientShellOverlay::ReleaseNotes(v) => {
            render_release_notes_overlay(b, v, &s.update_install_command, p)
        }
        ClientShellOverlay::Rename(v) => render_rename_overlay(b, v, p),
        ClientShellOverlay::ConfirmClose(v) => render_confirm_close_overlay(b, v, p),
        ClientShellOverlay::Help(v) => render_help_overlay(b, v, config),
        ClientShellOverlay::Navigator(v) => {
            render_navigator_overlay(b, v, endpoints, active_endpoint_id, triage, p)
        }
        ClientShellOverlay::Settings(v) => {
            settings_overlay::render_settings_overlay(b, v, s.integration_updates_available, p)
        }
        ClientShellOverlay::WorktreeCreate(v) => {
            worktree_overlays::render_worktree_create_overlay(b, v, p)
        }
        ClientShellOverlay::WorktreeOpen(v) => {
            worktree_overlays::render_worktree_open_overlay(b, v, p)
        }
        ClientShellOverlay::WorktreeRemove(v) => {
            worktree_overlays::render_worktree_remove_overlay(b, v, p)
        }
        ClientShellOverlay::UsageAccountEditor(v) => render_usage_account_editor_overlay(b, v, p),
        ClientShellOverlay::QuickAsk(v) => {
            super::super::quick_ask::render_quick_ask_overlay(b, v, p)
        }
        ClientShellOverlay::HarnessPicker(v) => {
            super::super::harness_picker::render_harness_picker_overlay(b, v, p)
        }
        ClientShellOverlay::ContextMenu(_) | ClientShellOverlay::GlobalMenu(_) => None,
    }
}

struct MenuRow<'a> {
    label: &'a str,
    section: &'static str,
    hint: &'a str,
    danger: bool,
    badge: bool,
}

fn hint(keys: &crate::config::ActionKeybinds) -> &str {
    keys.bindings
        .iter()
        .find(|b| b.trigger.is_direct())
        .or_else(|| keys.bindings.first())
        .map_or("", |b| &b.label)
}

fn session_hint(keys: &LiveKeybindConfig) -> &str {
    super::super::session_launcher::shortcut(keys)
        .unwrap_or_else(|| hint(&keys.keybinds.new_workspace))
}

pub(crate) fn render_global_menu(
    buffer: &mut Buffer,
    launcher: Rect,
    menu: &ClientGlobalMenuOverlay,
    snapshot: &ClientShellSnapshot,
    config: &ClientShellConfig,
    pane_visible: bool,
) -> Option<OverlayRender> {
    use super::super::global_menu::{self, ClientGlobalMenuAction::*};
    use crate::input::KeybindAction as Key;
    let k = &config.keybinds.keybinds;
    let items = global_menu::global_menu_items_for_state(
        snapshot,
        config.agent_first_sidebar,
        pane_visible,
    );
    let entries = items
        .into_iter()
        .map(|(label, action)| MenuRow {
            label,
            section: match action {
                NewSession | NewPane | QuickAsk | SplitSteer => "",
                Binding(Key::Detach) => "connection",
                _ => "preferences",
            },
            hint: match action {
                NewSession => session_hint(&config.keybinds),
                NewPane => "alt+shift+p",
                QuickAsk => "alt+q",
                SplitSteer => "alt+shift+s",
                Binding(Key::Help) => hint(&k.help),
                Binding(Key::Settings) => hint(&k.settings),
                Binding(Key::ReloadConfig) => hint(&k.reload_config),
                Binding(Key::Detach) => hint(&k.detach),
                _ => "",
            },
            danger: false,
            badge: global_menu::global_menu_item_has_badge(snapshot, action),
        })
        .collect::<Vec<_>>();
    render_menu(
        buffer,
        launcher,
        "Menu",
        &entries,
        menu.highlighted,
        &[],
        &config.palette,
    )
}

pub(crate) fn render_context_menu(
    buffer: &mut Buffer,
    menu: &ClientContextMenuOverlay,
    config: &ClientShellConfig,
) -> Option<OverlayRender> {
    use ClientContextMenuAction::*;
    use ClientContextMenuTarget as Target;
    let title = if menu.orchestration {
        "Orchestration"
    } else {
        match &menu.target {
            Target::Agent { .. } => "Session",
            Target::Pane { .. } => "Pane",
            Target::Workspace { .. } => "Workspace",
            Target::Tab { .. } => "Tab",
            Target::Desk { .. } => "Desk",
            Target::UsageAccount { .. } => "Account",
            Target::UsagePanel { .. } => "Usage",
        }
    };
    let k = &config.keybinds.keybinds;
    let items = menu.items();
    let entries = items
        .iter()
        .map(|item| MenuRow {
            label: item.label.as_str(),
            section: match item.action {
                Zoom
                | RenamePane
                | ClearPaneName
                | SwapWithFocusedPane
                | ToggleRightClickPassthrough => "layout",
                AgentMarkHandled | AgentMoveNow | AgentMoveNext | AgentMoveLater => "priority",
                AgentMoveToDesk(_) | AgentMoveToNewDesk => "desk",
                DeskRename | DeskNew | DeskDelete => "desk",
                Orchestration | AgentStopGoal | AgentSplitSteer if !menu.orchestration => "agents",
                Back => "back",
                ClosePane | AgentClose | AgentRemoveWorktree => "close",
                _ => "",
            },
            hint: match item.action {
                SplitLaunchHarness if config.agent_first_sidebar => "alt+shift+p",
                AgentSplitSteer => "alt+shift+s",
                Orchestration => "›",
                Back => "esc",
                SplitRight => hint(&k.split_vertical),
                SplitDown => hint(&k.split_horizontal),
                RenamePane => hint(&k.rename_pane),
                Zoom => hint(&k.zoom),
                ClosePane => hint(&k.close_pane),
                AgentMarkHandled => "alt+shift+d",
                AgentMoveLater => "alt+shift+l",
                AgentMoveNext => "alt+shift+u",
                _ => "",
            },
            danger: matches!(
                item.action,
                Close
                    | ClosePane
                    | AgentClose
                    | RemoveWorktree
                    | AgentRemoveWorktree
                    | DeskDelete
                    | UsageRemoveAccount
            ),
            badge: false,
        })
        .collect::<Vec<_>>();
    render_menu(
        buffer,
        Rect::new(menu.x, menu.y, 0, 0),
        title,
        &entries,
        menu.highlighted,
        menu.footer_lines(),
        &config.palette,
    )
}

// A launcher opens upwards. A point opens at the pointer. Separators and the
// approval history never consume an action index or become keyboard targets.
fn render_menu(
    b: &mut Buffer,
    anchor: Rect,
    title: &str,
    items: &[MenuRow<'_>],
    selected: usize,
    footer: &[String],
    p: &Palette,
) -> Option<OverlayRender> {
    let screen = b.area;
    if screen.height < 3 || screen.width < 5 {
        return None;
    }
    let selected = selected.min(items.len().saturating_sub(1));
    let breaks = items
        .windows(2)
        .filter(|pair| pair[0].section != pair[1].section)
        .count();
    let group = items.len() + breaks + 2 <= usize::from(screen.height);
    let count = items.len() + if group { breaks } else { 0 };
    let mut width = 30;
    for row in items {
        let extra = if row.hint.is_empty() {
            0
        } else {
            display_width(row.hint).saturating_add(3)
        };
        width = width.max(
            display_width(row.label)
                .saturating_add(extra)
                .saturating_add(6),
        );
    }
    for text in footer {
        width = width.max(display_width(text).min(44) + 6);
    }
    let width = width.min(screen.width);
    let foot = if footer.is_empty() || count + 4 > usize::from(screen.height) {
        0
    } else {
        footer.len() + 1
    };
    let height = (count + foot + 2).min(usize::from(screen.height)) as u16;
    let (x, y) = if anchor.width == 0 {
        (anchor.x, anchor.y)
    } else {
        (
            anchor.right().saturating_sub(width),
            anchor.y.saturating_sub(height),
        )
    };
    let rect = Rect::new(
        x.clamp(screen.x, screen.right() - width),
        y.clamp(screen.y, screen.bottom() - height),
        width,
        height,
    );
    let inner = panel(b, rect, p.overlay0, p.panel_bg)?;
    let base = Style::default().bg(p.panel_bg);
    let dim = base.fg(p.subtext0);
    let bold = base.fg(p.text).add_modifier(Modifier::BOLD);
    let visible = usize::from(inner.height);
    let start = (selected + 1).saturating_sub(visible);
    let caption = if items.len() > visible {
        format!(" {title}  {}/{} ", selected + 1, items.len())
    } else {
        format!(" {title} ")
    };
    put_text(b, rect.x + 2, rect.y, width - 3, &caption, bold);
    let divider = |b: &mut Buffer, y, section: &str| {
        put_text(
            b,
            inner.x,
            y,
            inner.width,
            &"─".repeat(inner.width.into()),
            base.fg(p.surface1),
        );
        if matches!(section, "layout" | "priority" | "preferences") {
            put_text(
                b,
                inner.x + 1,
                y,
                inner.width - 1,
                &format!(" {section} "),
                dim,
            );
        }
    };
    let mut rows = Vec::new();
    let mut y = inner.y;
    for (index, item) in items.iter().enumerate().skip(start).take(visible) {
        if group && index > 0 && items[index - 1].section != item.section {
            divider(b, y, item.section);
            y += 1;
        }
        let row = Rect::new(inner.x, y, inner.width, 1);
        let active = selected == index;
        let color = if item.danger { p.red } else { p.text };
        let style = if active {
            bold.fg(color).bg(p.selection_bg)
        } else {
            base.fg(color)
        };
        b.set_style(row, style);
        if active || item.badge {
            put_text(
                b,
                row.x,
                y,
                1,
                if item.badge { "●" } else { "▏" },
                style.fg(if item.danger { p.red } else { p.accent }),
            );
        }
        let available = row.width.saturating_sub(3);
        put_text(b, row.x + 2, y, available, item.label, style);
        let key_width = display_width(item.hint);
        if available
            >= display_width(item.label)
                .saturating_add(key_width)
                .saturating_add(2)
        {
            put_text(
                b,
                row.right() - 1 - key_width,
                y,
                key_width,
                item.hint,
                if active {
                    style.fg(p.overlay1).remove_modifier(Modifier::BOLD)
                } else {
                    dim
                },
            );
        }
        rows.push((row, index));
        y += 1;
    }
    if foot > 0 {
        divider(b, y, "recent approvals");
        for (line, y) in footer.iter().zip(y + 1..inner.bottom()) {
            put_text(b, inner.x + 2, y, inner.width.saturating_sub(3), line, dim);
        }
    }
    Some(OverlayRender {
        area: rect,
        menu_rows: rows,
        ..OverlayRender::default()
    })
}

pub(in crate::client::shell) fn panel(
    b: &mut Buffer,
    a: Rect,
    c: ratatui::style::Color,
    bg: ratatui::style::Color,
) -> Option<Rect> {
    if a.width < 2 || a.height < 2 {
        return None;
    }
    let background = Style::default().bg(bg).remove_modifier(Modifier::DIM);
    let border = Style::default().fg(c).bg(bg).remove_modifier(Modifier::DIM);
    for y in a.y..a.bottom() {
        for x in a.x..a.right() {
            b[(x, y)].set_symbol(" ").set_style(background);
        }
    }
    for x in a.x..a.right() {
        b[(x, a.y)]
            .set_symbol(if x == a.x {
                "┌"
            } else if x + 1 == a.right() {
                "┐"
            } else {
                "─"
            })
            .set_style(border);
        let y = a.bottom() - 1;
        b[(x, y)]
            .set_symbol(if x == a.x {
                "└"
            } else if x + 1 == a.right() {
                "┘"
            } else {
                "─"
            })
            .set_style(border);
    }
    for y in a.y + 1..a.bottom() - 1 {
        b[(a.x, y)].set_symbol("│").set_style(border);
        b[(a.right() - 1, y)].set_symbol("│").set_style(border);
    }
    Some(Rect::new(a.x + 1, a.y + 1, a.width - 2, a.height - 2))
}
fn popup(a: Rect, w: u16, h: u16) -> Option<Rect> {
    popup_with_width_cap(a, w, h, 4)
}

fn popup_with_width_cap(a: Rect, w: u16, h: u16, width_cap: u16) -> Option<Rect> {
    let w = w.min(a.width.saturating_sub(width_cap));
    let h = h.min(a.height.saturating_sub(2));
    if w < 4 || h < 4 {
        return None;
    }
    Some(Rect::new(
        a.x + (a.width - w) / 2,
        a.y + (a.height - h) / 2,
        w,
        h,
    ))
}
fn button(b: &mut Buffer, r: Rect, t: &str, s: Style) {
    b.set_style(r, s);
    let w = display_width(t).min(r.width);
    put_text(b, r.x + (r.width - w) / 2, r.y, w, t, s)
}
fn row(i: Rect, ws: &[u16], gap: u16, off: u16) -> Vec<Rect> {
    let total = ws.iter().sum::<u16>() + gap * (ws.len().saturating_sub(1) as u16);
    let mut x = i.x + i.width.saturating_sub(total) / 2;
    ws.iter()
        .map(|w| {
            let r = Rect::new(
                x,
                i.y + off.min(i.height.saturating_sub(1)),
                (*w).min(i.width.saturating_sub(x - i.x)),
                1,
            );
            x += *w + gap;
            r
        })
        .collect()
}
fn contrast(p: &Palette) -> ratatui::style::Color {
    match p.panel_bg {
        ratatui::style::Color::Reset => p.surface_dim,
        c => c,
    }
}
fn render_release_notes_overlay(
    b: &mut Buffer,
    notes: &crate::app::state::ReleaseNotesState,
    install_command: &str,
    p: &Palette,
) -> Option<OverlayRender> {
    let outer = popup(
        b.area,
        crate::ui::RELEASE_NOTES_MODAL_SIZE.0,
        crate::ui::RELEASE_NOTES_MODAL_SIZE.1,
    )?;
    let inner = panel(b, outer, p.accent, p.panel_bg)?;
    if inner.height < 8 || inner.width < 20 {
        return Some(OverlayRender {
            area: outer,
            ..OverlayRender::default()
        });
    }

    let stack = crate::ui::modal_stack_areas(inner, 2, 1, 0, 1);
    let title_area = Rect::new(
        stack.header.x.saturating_add(1),
        stack.header.y,
        stack.header.width.saturating_sub(2),
        1,
    );
    let subtitle_area = Rect::new(
        stack.header.x.saturating_add(1),
        stack.header.y.saturating_add(1),
        stack.header.width.saturating_sub(2),
        1,
    );
    let base = Style::default()
        .bg(p.panel_bg)
        .remove_modifier(Modifier::DIM);
    put_text(
        b,
        title_area.x,
        title_area.y,
        title_area.width,
        &format!("v{}", notes.version),
        base.fg(p.text).add_modifier(Modifier::BOLD),
    );
    put_text(
        b,
        subtitle_area.x,
        subtitle_area.y,
        subtitle_area.width,
        if notes.preview {
            "update ready"
        } else {
            "what's new in this release"
        },
        base.fg(p.overlay1),
    );
    let close = crate::ui::release_notes_close_button_rect(Rect::new(
        stack.header.x,
        stack.header.y,
        stack.header.width,
        1,
    ));
    button(
        b,
        close,
        " esc close ",
        Style::default()
            .fg(contrast(p))
            .bg(p.accent)
            .add_modifier(Modifier::BOLD)
            .remove_modifier(Modifier::DIM),
    );

    let body = stack.content;
    let lines = crate::ui::release_notes_display_lines(notes, install_command, p);
    let metrics = crate::ui::release_notes_scroll_metrics(notes, install_command, body, p);
    let max_scroll = metrics.max_offset_from_bottom;
    let scroll = usize::from(notes.scroll).min(max_scroll);
    let track = crate::ui::release_notes_scrollbar_rect(body, metrics);
    let text_area = track
        .map(|_| Rect::new(body.x, body.y, body.width.saturating_sub(1), body.height))
        .unwrap_or(body);
    let paragraph = ratatui::widgets::Paragraph::new(
        lines.into_iter().map(|(_, line)| line).collect::<Vec<_>>(),
    )
    .wrap(ratatui::widgets::Wrap { trim: false })
    .scroll((u16::try_from(scroll).unwrap_or(u16::MAX), 0));
    ratatui::widgets::Widget::render(paragraph, text_area, b);
    if let Some(track) = track {
        crate::ui::render_scrollbar_buffer(b, metrics, track, p.overlay0, p.overlay1, "▐");
    }

    if let Some(footer_area) = stack.footer {
        let footer_line = ratatui::text::Line::from(vec![
            ratatui::text::Span::styled(" scroll ", base.fg(p.overlay0)),
            ratatui::text::Span::styled("wheel ↑↓", base.fg(p.text)),
            ratatui::text::Span::styled("  ·  ", base.fg(p.overlay0)),
            ratatui::text::Span::styled("close", base.fg(p.overlay0)),
            ratatui::text::Span::styled(" esc / enter ", base.fg(p.text)),
        ]);
        ratatui::widgets::Widget::render(
            ratatui::widgets::Paragraph::new(footer_line),
            footer_area,
            b,
        );
    }

    Some(OverlayRender {
        area: outer,
        primary: close,
        release_notes_scrollbar: track.unwrap_or_default(),
        release_notes_scroll_metrics: Some(metrics),
        release_notes_max_scroll: max_scroll,
        ..OverlayRender::default()
    })
}

fn render_product_announcement_overlay(
    b: &mut Buffer,
    announcement: &crate::app::state::ProductAnnouncementState,
    p: &Palette,
) -> Option<OverlayRender> {
    let outer = popup(
        b.area,
        crate::ui::PRODUCT_ANNOUNCEMENT_MODAL_SIZE.0,
        crate::ui::PRODUCT_ANNOUNCEMENT_MODAL_SIZE.1,
    )?;
    let inner = panel(b, outer, p.accent, p.panel_bg)?;
    if inner.height < 8 || inner.width < 20 {
        return Some(OverlayRender {
            area: outer,
            ..OverlayRender::default()
        });
    }

    let stack = crate::ui::modal_stack_areas(inner, 2, 1, 0, 1);
    let title_area = Rect::new(
        stack.header.x.saturating_add(1),
        stack.header.y,
        stack.header.width.saturating_sub(2),
        1,
    );
    let subtitle_area = Rect::new(
        stack.header.x.saturating_add(1),
        stack.header.y.saturating_add(1),
        stack.header.width.saturating_sub(2),
        1,
    );
    let base = Style::default()
        .bg(p.panel_bg)
        .remove_modifier(Modifier::DIM);
    put_text(
        b,
        title_area.x,
        title_area.y,
        title_area.width,
        &announcement.title,
        base.fg(p.text).add_modifier(Modifier::BOLD),
    );
    let subtitle = if announcement.preview {
        "product announcement preview"
    } else {
        "product announcement"
    };
    put_text(
        b,
        subtitle_area.x,
        subtitle_area.y,
        subtitle_area.width,
        &format!("{subtitle} · v{}", announcement.version),
        base.fg(p.overlay1),
    );
    let close = crate::ui::release_notes_close_button_rect(Rect::new(
        stack.header.x,
        stack.header.y,
        stack.header.width,
        1,
    ));
    button(
        b,
        close,
        " esc close ",
        Style::default()
            .fg(contrast(p))
            .bg(p.accent)
            .add_modifier(Modifier::BOLD)
            .remove_modifier(Modifier::DIM),
    );

    let body = stack.content;
    let lines = crate::ui::product_announcement_display_lines(announcement, p);
    let metrics = crate::ui::product_announcement_scroll_metrics(announcement, body, p);
    let max_scroll = metrics.max_offset_from_bottom;
    let scroll = usize::from(announcement.scroll).min(max_scroll);
    let track = crate::ui::release_notes_scrollbar_rect(body, metrics);
    let text_area = track
        .map(|_| Rect::new(body.x, body.y, body.width.saturating_sub(1), body.height))
        .unwrap_or(body);
    let paragraph = ratatui::widgets::Paragraph::new(
        lines.into_iter().map(|(_, line)| line).collect::<Vec<_>>(),
    )
    .wrap(ratatui::widgets::Wrap { trim: false })
    .scroll((u16::try_from(scroll).unwrap_or(u16::MAX), 0));
    ratatui::widgets::Widget::render(paragraph, text_area, b);
    if let Some(track) = track {
        crate::ui::render_scrollbar_buffer(b, metrics, track, p.overlay0, p.overlay1, "▐");
    }

    if let Some(footer_area) = stack.footer {
        let footer_line = ratatui::text::Line::from(vec![
            ratatui::text::Span::styled(" scroll ", base.fg(p.overlay0)),
            ratatui::text::Span::styled("wheel ↑↓", base.fg(p.text)),
            ratatui::text::Span::styled("  ·  ", base.fg(p.overlay0)),
            ratatui::text::Span::styled("close", base.fg(p.overlay0)),
            ratatui::text::Span::styled(" esc / enter ", base.fg(p.text)),
        ]);
        ratatui::widgets::Widget::render(
            ratatui::widgets::Paragraph::new(footer_line),
            footer_area,
            b,
        );
    }

    Some(OverlayRender {
        area: outer,
        primary: close,
        product_announcement_scrollbar: track.unwrap_or_default(),
        product_announcement_scroll_metrics: Some(metrics),
        product_announcement_max_scroll: max_scroll,
        ..OverlayRender::default()
    })
}

fn render_onboarding_overlay(
    b: &mut Buffer,
    k: &LiveKeybindConfig,
    p: &Palette,
) -> Option<OverlayRender> {
    let prefix = k.primary_prefix_label();
    let hint_width = display_width("  ")
        + display_width(&prefix)
        + display_width(crate::ui::ONBOARDING_PREFIX_SUFFIX)
        + display_width(crate::ui::ONBOARDING_HELP_LABEL)
        + display_width(crate::ui::ONBOARDING_HELP_SUFFIX);
    let outer = popup_with_width_cap(b.area, (hint_width + 5).max(64), 16, 3)?;
    let inner = panel(b, outer, p.accent, p.panel_bg)?;
    if inner.height < 11 {
        return Some(OverlayRender {
            area: outer,
            ..OverlayRender::default()
        });
    }
    let stack = crate::ui::modal_stack_areas(inner, 2, 0, 1, 1);
    let base = Style::default()
        .bg(p.panel_bg)
        .remove_modifier(Modifier::DIM);
    let title = base.fg(p.text).add_modifier(Modifier::BOLD);
    let muted = base.fg(p.overlay0);
    let text = base.fg(p.overlay1);
    let accent = base.fg(p.accent).add_modifier(Modifier::BOLD);

    put_text(
        b,
        stack.header.x,
        stack.header.y,
        stack.header.width,
        crate::ui::ONBOARDING_TITLE,
        title,
    );
    put_text(
        b,
        stack.header.x,
        stack.header.y.saturating_add(1),
        stack.header.width,
        crate::ui::ONBOARDING_SUBTITLE,
        muted,
    );

    let content = stack.content;
    for (offset, line) in crate::ui::ONBOARDING_DESCRIPTION.iter().enumerate() {
        put_text(
            b,
            content.x,
            content.y.saturating_add(offset as u16),
            content.width,
            line,
            text,
        );
    }

    let key_y = content.y.saturating_add(4);
    let mut key_x = content.x;
    for (value, style) in [
        ("  ", base),
        (prefix.as_str(), accent),
        (crate::ui::ONBOARDING_PREFIX_SUFFIX, text),
        (crate::ui::ONBOARDING_HELP_LABEL, accent),
        (crate::ui::ONBOARDING_HELP_SUFFIX, text),
    ] {
        let width = display_width(value);
        put_text(
            b,
            key_x,
            key_y,
            content.right().saturating_sub(key_x),
            value,
            style,
        );
        key_x = key_x.saturating_add(width);
    }
    put_text(
        b,
        content.x,
        content.y.saturating_add(5),
        content.width,
        crate::ui::ONBOARDING_NEXT,
        text,
    );

    let primary = crate::ui::onboarding_welcome_continue_rect(stack.actions.unwrap_or_default());
    button(
        b,
        primary,
        " ↵ continue ",
        Style::default()
            .fg(contrast(p))
            .bg(p.accent)
            .add_modifier(Modifier::BOLD)
            .remove_modifier(Modifier::DIM),
    );
    Some(OverlayRender {
        area: outer,
        primary,
        ..OverlayRender::default()
    })
}

fn render_rename_overlay(
    b: &mut Buffer,
    v: &ClientRenameOverlay,
    p: &Palette,
) -> Option<OverlayRender> {
    let width = if matches!(v.target, ClientRenameTarget::SessionNote { .. }) {
        72
    } else {
        56
    };
    let q = popup(b.area, width, 7)?;
    let i = panel(b, q, p.accent, p.panel_bg)?;
    put_text(
        b,
        i.x,
        i.y,
        i.width,
        v.title,
        Style::default()
            .fg(p.text)
            .bg(p.panel_bg)
            .add_modifier(Modifier::BOLD),
    );
    let input = Rect::new(i.x, i.y + 2, i.width, 1);
    b.set_style(input, Style::default().fg(p.text).bg(p.surface0));
    let cursor = text_editor::render(
        b,
        Rect::new(input.x + 1, input.y, input.width.saturating_sub(1), 1),
        &v.input,
        Style::default().fg(p.text).bg(p.surface0),
    );
    let rs = row(i, &[8, 10, 12], 2, 3);
    let [save, clear, cancel] = rs.as_slice() else {
        return None;
    };
    button(
        b,
        *save,
        " ↵ save ",
        Style::default()
            .fg(contrast(p))
            .bg(p.accent)
            .add_modifier(Modifier::BOLD),
    );
    let n = Style::default()
        .fg(p.text)
        .bg(p.surface0)
        .add_modifier(Modifier::BOLD);
    button(b, *clear, " ^c clear ", n);
    button(b, *cancel, " esc cancel ", n);
    Some(OverlayRender {
        area: q,
        primary: *save,
        clear: *clear,
        cancel: *cancel,
        navigator_popup: Rect::default(),
        navigator_search: Rect::default(),
        navigator_rows: Vec::new(),
        worktree_search: Rect::default(),
        worktree_rows: Vec::new(),
        cursor,
        ..OverlayRender::default()
    })
}

fn render_navigator_overlay(
    b: &mut Buffer,
    n: &ClientNavigatorOverlay,
    endpoints: &[ClientShellEndpoint],
    active_endpoint_id: &ClientEndpointId,
    triage: &super::triage::TriageState,
    p: &Palette,
) -> Option<OverlayRender> {
    let a = b.area;
    let width = a.width.saturating_sub(4).min(116);
    let height = a.height.saturating_sub(2).min(42);
    if width < 4 || height < 9 {
        return None;
    }
    let q = Rect::new(
        a.x + (a.width - width) / 2,
        a.y + (a.height - height) / 2,
        width,
        height,
    )
    .intersection(a);
    let i = panel(b, q, p.accent, p.panel_bg)?;
    put_text(
        b,
        q.x + 2,
        q.y,
        q.width.saturating_sub(4),
        " Go to ",
        Style::default().fg(p.accent).bg(p.panel_bg),
    );
    let rows = super::aggregate_navigation::navigator_rows_in_desk(
        endpoints,
        active_endpoint_id,
        n,
        triage,
    );
    let search = if n.search_focused {
        " / ".to_owned()
    } else if let Some(f) = n.filter {
        format!(
            " / {}",
            match f {
                ClientNavigatorFilter::Blocked => "blocked",
                ClientNavigatorFilter::Working => "working",
                ClientNavigatorFilter::Idle => "idle",
                ClientNavigatorFilter::Done => "done",
            }
        )
    } else if n.query.is_empty() {
        " / search agents and terminals".to_owned()
    } else {
        format!(" / {}", n.query)
    };
    let terminal_count = rows
        .iter()
        .filter(|row| matches!(row.target, ClientNavigatorTarget::Pane { .. }))
        .count();
    let count = format!(
        "{terminal_count} {}",
        if terminal_count == 1 {
            "terminal"
        } else {
            "terminals"
        }
    );
    put_text(
        b,
        i.x,
        i.y,
        i.width.saturating_sub(display_width(&count) + 1),
        &search,
        Style::default()
            .fg(if n.search_focused { p.text } else { p.overlay0 })
            .bg(p.panel_bg),
    );
    let cursor = if n.search_focused {
        text_editor::render(
            b,
            Rect::new(
                i.x + 3,
                i.y,
                i.width.saturating_sub(4 + display_width(&count)),
                1,
            ),
            &n.query,
            Style::default().fg(p.text).bg(p.panel_bg),
        )
    } else {
        None
    };
    put_right_text(
        b,
        i,
        i.y,
        &count,
        Style::default().fg(p.overlay0).bg(p.panel_bg),
    );
    put_text(
        b,
        i.x,
        i.y + 1,
        i.width,
        &"─".repeat(i.width as usize),
        Style::default().fg(p.surface1).bg(p.panel_bg),
    );
    let body = Rect::new(i.x, i.y + 2, i.width, i.height.saturating_sub(5));
    let selected = super::aggregate_navigation::navigator_selected_index(&rows, n).unwrap_or(0);
    let max = rows.len().saturating_sub(body.height as usize);
    let scroll = n
        .scroll
        .max(selected.saturating_sub(body.height.saturating_sub(1) as usize))
        .min(selected)
        .min(max);
    let metrics = crate::pane::ScrollMetrics {
        offset_from_bottom: max.saturating_sub(scroll),
        max_offset_from_bottom: max,
        viewport_rows: usize::from(body.height),
    };
    let scrollbar =
        (max > 0 && body.width > 1).then_some(Rect::new(body.right() - 1, body.y, 1, body.height));
    let row_width = body.width.saturating_sub(u16::from(scrollbar.is_some()));
    let mut row_hits = Vec::new();
    if rows.is_empty() {
        put_text(
            b,
            body.x,
            body.y,
            body.width,
            " No matching agents or terminals",
            Style::default().fg(p.overlay0).bg(p.panel_bg),
        );
    }
    for (ix, r) in rows
        .iter()
        .enumerate()
        .skip(scroll)
        .take(body.height as usize)
    {
        let rect = Rect::new(body.x, body.y + (ix - scroll) as u16, row_width, 1);
        row_hits.push((rect, r.target.clone()));
        let st = if r.stale {
            Style::default()
                .fg(p.overlay0)
                .bg(if ix == selected {
                    p.surface0
                } else {
                    p.panel_bg
                })
                .add_modifier(Modifier::DIM)
        } else if ix == selected {
            Style::default()
                .fg(contrast(p))
                .bg(p.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .fg(
                    if matches!(r.target, ClientNavigatorTarget::Machine { .. }) {
                        p.subtext0
                    } else {
                        p.text
                    },
                )
                .bg(p.panel_bg)
        };
        let is_pane = matches!(r.target, ClientNavigatorTarget::Pane { .. });
        let connector = if !is_pane {
            ""
        } else if rows
            .get(ix + 1)
            .is_some_and(|next| matches!(next.target, ClientNavigatorTarget::Pane { .. }))
        {
            "├─ "
        } else {
            "└─ "
        };
        let padding = u16::from(r.depth.saturating_sub(u8::from(is_pane))) * 2 + 1;
        let connector_x = rect.x + padding;
        let indent = format!("{:width$}{connector}", "", width = usize::from(padding));
        let current = if r.current { "◆ " } else { "" };
        let status = r.status.map(status_dot).unwrap_or_default();
        let status_separator = if status.is_empty() { "" } else { " " };
        let label = format!("{indent}{current}{status}{status_separator}{}", r.label);
        let st = if r.status.is_none() {
            st.add_modifier(Modifier::BOLD)
        } else {
            st
        };
        b.set_style(rect, st);
        let columns = if r.status.is_some() {
            if rect.width >= 64 {
                24
            } else if rect.width >= 36 {
                12
            } else {
                0
            }
        } else {
            0
        };
        put_text(
            b,
            rect.x,
            rect.y,
            rect.width.saturating_sub(columns),
            &label,
            st,
        );
        if is_pane {
            put_text(
                b,
                connector_x,
                rect.y,
                rect.right().saturating_sub(connector_x).min(2),
                connector,
                if r.stale || ix == selected {
                    st
                } else {
                    st.fg(p.overlay0)
                },
            );
        }
        if let Some(status) = r.status {
            let prefix = format!("{indent}{current}");
            let status_style = if r.stale || ix == selected {
                st
            } else {
                Style::default().fg(status_color(status, p)).bg(p.panel_bg)
            };
            put_text(
                b,
                rect.x.saturating_add(display_width(&prefix)),
                rect.y,
                display_width(status_dot(status)),
                status_dot(status),
                status_style,
            );
            let meta_style = if r.stale || ix == selected {
                st
            } else {
                st.fg(p.overlay0)
            };
            if columns > 0 {
                put_text(
                    b,
                    rect.right() - columns + 1,
                    rect.y,
                    11,
                    r.agent.as_deref().unwrap_or("terminal"),
                    meta_style,
                );
            }
            if columns == 24 {
                put_text(
                    b,
                    rect.right() - 11,
                    rect.y,
                    11,
                    if r.agent.is_some() {
                        status_text(status)
                    } else {
                        "shell"
                    },
                    meta_style,
                );
            }
        }
        let machine_status = match &r.target {
            ClientNavigatorTarget::Machine { endpoint_id } if !endpoint_id.is_local() => endpoints
                .iter()
                .find(|endpoint| &endpoint.endpoint_id == endpoint_id)
                .map(|endpoint| endpoint.status),
            _ => None,
        };
        if let Some(status) = machine_status {
            let (glyph, state, color) = endpoint_status_presentation(status, p);
            let signal = if status == ClientEndpointStatus::Online {
                glyph.to_owned()
            } else {
                format!("{glyph} {state}")
            };
            let signal_style = if ix == selected {
                st
            } else {
                Style::default()
                    .fg(color)
                    .bg(p.panel_bg)
                    .add_modifier(if r.stale {
                        Modifier::DIM
                    } else {
                        Modifier::empty()
                    })
            };
            put_right_text(b, rect, rect.y, &signal, signal_style);
        } else if r.status.is_none() && !r.meta.is_empty() {
            let label_width = display_width(&label).min(rect.width);
            let meta = Rect::new(
                rect.x.saturating_add(label_width).saturating_add(1),
                rect.y,
                rect.width.saturating_sub(label_width.saturating_add(1)),
                1,
            );
            put_right_text(b, meta, rect.y, &r.meta, st)
        }
    }
    if let Some(track) = scrollbar {
        crate::ui::render_scrollbar_buffer(b, metrics, track, p.overlay0, p.overlay1, "▐");
    }
    if let Some(r) = rows.get(selected) {
        put_text(
            b,
            i.x,
            i.bottom() - 3,
            i.width,
            &format!(" {}", r.detail),
            Style::default().fg(p.subtext0).bg(p.panel_bg),
        );
        put_text(
            b,
            i.x,
            i.bottom() - 2,
            i.width,
            &format!(" {}", r.meta),
            Style::default().fg(p.overlay0).bg(p.panel_bg),
        );
    }
    put_text(
        b,
        i.x,
        i.bottom() - 1,
        i.width,
        if n.search_focused {
            " search type · move ↑↓/ctrl+n/p · open enter · back esc"
        } else {
            " ↑↓/j/k rows · ←→ workspace · / search · a/b/w/i/d filter · enter open · esc close"
        },
        Style::default().fg(p.overlay0).bg(p.panel_bg),
    );
    Some(OverlayRender {
        area: q,
        primary: Rect::default(),
        clear: Rect::default(),
        cancel: Rect::default(),
        navigator_popup: q,
        navigator_search: Rect::new(i.x, i.y, i.width, 1),
        navigator_rows: row_hits,
        navigator_scrollbar: scrollbar.unwrap_or_default(),
        navigator_scroll_metrics: Some(metrics),
        worktree_search: Rect::default(),
        worktree_rows: Vec::new(),
        cursor,
        ..OverlayRender::default()
    })
}

fn help_lines(config: &ClientShellConfig, query: &str) -> Vec<ratatui::text::Line<'static>> {
    use ratatui::text::{Line, Span};
    use std::borrow::Cow;

    let palette = &config.palette;
    let keys = &config.keybinds;
    let k = &keys.keybinds;
    let mut groups = crate::input::keybind_help_groups(k, &keys.prefix);
    if config.agent_first_sidebar {
        groups.insert(
            0,
            (
                "Start here",
                vec![
                    (session_hint(keys).to_owned(), Cow::Borrowed("New session")),
                    (
                        "alt+shift+p".into(),
                        Cow::Borrowed("New pane · shell or agent"),
                    ),
                    (
                        "right-click session".into(),
                        Cow::Borrowed("Add a pane, rename, pin a note or set priority"),
                    ),
                    (
                        "right-click pane".into(),
                        Cow::Borrowed("Split, zoom or open Orchestration"),
                    ),
                    (
                        hint(&k.split_vertical).to_owned(),
                        Cow::Borrowed("Split right · shell"),
                    ),
                    (
                        hint(&k.split_horizontal).to_owned(),
                        Cow::Borrowed("Split down · shell"),
                    ),
                    (
                        "alt+shift+s".into(),
                        Cow::Borrowed("Split & steer · pair two agents"),
                    ),
                    ("alt+q".into(), Cow::Borrowed("Quick ask")),
                ],
            ),
        );
        groups.insert(
            2,
            (
                "Sessions & panes",
                vec![
                    ("prefix+m".into(), Cow::Borrowed("Open main menu")),
                    ("prefix+t".into(), Cow::Borrowed("Session menu")),
                    ("prefix+.".into(), Cow::Borrowed("Pane menu")),
                    (
                        "Orchestration ›".into(),
                        Cow::Borrowed("Set or clear the orchestrator, spawn a worker"),
                    ),
                    (
                        "alt+j".into(),
                        Cow::Borrowed("Next needs me or done · repeat to return"),
                    ),
                    ("alt+shift+d".into(), Cow::Borrowed("Mark handled")),
                    ("alt+shift+l".into(), Cow::Borrowed("Move to Later")),
                    ("alt+shift+u".into(), Cow::Borrowed("Move to Next")),
                    (
                        "ctrl+1..9".into(),
                        Cow::Borrowed("Switch desk (Cmd+1..9 in Ghostty)"),
                    ),
                    (
                        "alt+[ / alt+]".into(),
                        Cow::Borrowed("Previous / next desk"),
                    ),
                    (
                        "right-click desk".into(),
                        Cow::Borrowed("Rename, create or delete desk"),
                    ),
                    ("click usage".into(), Cow::Borrowed("Open telemetry")),
                    (
                        "right-click usage".into(),
                        Cow::Borrowed("Edit, add or restore accounts"),
                    ),
                ],
            ),
        );
        groups.push((
            "Terminal commands",
            vec![
                (
                    "nucleon pane siblings".into(),
                    Cow::Borrowed("List panes in this tab"),
                ),
                (
                    "nucleon agent steer <id>".into(),
                    Cow::Borrowed("Send a prompt to a sibling agent"),
                ),
                (
                    "nucleon-mcp --install-all".into(),
                    Cow::Borrowed("Set up agent integrations"),
                ),
            ],
        ));
    }
    let groups = crate::input::filter_keybind_help_groups(groups, query);
    if groups.is_empty() {
        return vec![Line::from(Span::styled(
            " no matching keybinds",
            Style::default().fg(palette.overlay1).bg(palette.panel_bg),
        ))];
    }

    let mut lines = Vec::new();
    let base = Style::default().bg(palette.panel_bg);
    for (group, entries) in groups {
        let key_width = entries
            .iter()
            .map(|(key, _)| display_width(key))
            .max()
            .unwrap_or(0)
            .clamp(19, 26);
        lines.push(Line::from(Span::styled(
            format!(" {group}"),
            base.fg(palette.subtext0).add_modifier(Modifier::BOLD),
        )));
        for (key, label) in entries {
            let pad = " ".repeat(usize::from(key_width.saturating_sub(display_width(&key))) + 2);
            lines.push(Line::from(vec![
                Span::styled(format!(" {key}{pad}"), base.fg(palette.accent)),
                Span::styled(label.into_owned(), base.fg(palette.text)),
            ]));
        }
        lines.push(Line::raw(""));
    }
    lines
}

fn render_help_overlay(
    b: &mut Buffer,
    h: &ClientHelpOverlay,
    config: &ClientShellConfig,
) -> Option<OverlayRender> {
    use ratatui::widgets::{Paragraph, Widget, Wrap};
    let p = &config.palette;
    let q = popup(b.area, 80, 28)?;
    let i = panel(b, q, p.overlay0, p.panel_bg)?;
    if i.width < 20 || i.height < 6 {
        return None;
    }
    put_text(
        b,
        i.x,
        i.y,
        i.width - 13,
        " Help & shortcuts",
        Style::default()
            .fg(p.text)
            .bg(p.panel_bg)
            .add_modifier(Modifier::BOLD),
    );
    let close = Rect::new(i.right() - 13, i.y, 13, 1);
    button(
        b,
        close,
        if h.search_focused {
            " esc back "
        } else {
            " esc close "
        },
        Style::default()
            .fg(p.subtext0)
            .bg(p.panel_bg)
            .add_modifier(Modifier::BOLD),
    );
    let sy = i.y + 1;
    put_text(
        b,
        i.x,
        sy,
        i.width,
        &if h.search_focused {
            " / ".to_owned()
        } else {
            " /  Search actions and shortcuts".to_owned()
        },
        Style::default()
            .fg(if h.search_focused { p.text } else { p.overlay0 })
            .bg(p.panel_bg),
    );
    let cursor = if h.search_focused {
        text_editor::render(
            b,
            Rect::new(i.x + 3, sy, i.width.saturating_sub(3), 1),
            &h.query,
            Style::default().fg(p.text).bg(p.panel_bg),
        )
    } else {
        None
    };

    let body = Rect::new(i.x, i.y + 3, i.width, i.height.saturating_sub(5));
    let paragraph = Paragraph::new(help_lines(config, &h.query)).wrap(Wrap { trim: false });
    let viewport_rows = usize::from(body.height.max(1));
    let needs_scrollbar = paragraph.line_count(body.width) > viewport_rows;
    let text_area = if needs_scrollbar {
        Rect::new(body.x, body.y, body.width.saturating_sub(1), body.height)
    } else {
        body
    };
    let total_rows = paragraph.line_count(text_area.width);
    let max_scroll = total_rows.saturating_sub(viewport_rows);
    let scroll = h.scroll.min(max_scroll);
    let metrics = crate::pane::ScrollMetrics {
        offset_from_bottom: max_scroll.saturating_sub(scroll),
        max_offset_from_bottom: max_scroll,
        viewport_rows,
    };
    let scrollbar = needs_scrollbar.then_some(Rect::new(
        body.right().saturating_sub(1),
        body.y,
        1,
        body.height,
    ));
    Widget::render(
        paragraph.scroll((u16::try_from(scroll).unwrap_or(u16::MAX), 0)),
        text_area,
        b,
    );
    if let Some(track) = scrollbar {
        if let Some(thumb) = crate::ui::scrollbar_thumb(metrics, track) {
            for y in track.y..track.bottom() {
                b[(track.x, y)]
                    .set_symbol("▐")
                    .set_style(Style::default().fg(p.overlay0).bg(p.panel_bg));
            }
            for y in thumb.top..thumb.top.saturating_add(thumb.len) {
                b[(track.x, y)]
                    .set_symbol("▐")
                    .set_style(Style::default().fg(p.overlay1).bg(p.panel_bg));
            }
        }
    }

    put_text(
        b,
        i.x,
        i.bottom() - 1,
        i.width,
        if h.search_focused {
            " ↑↓ scroll    esc clear filter    enter close"
        } else {
            " ↑↓ scroll    / search    esc close"
        },
        Style::default().fg(p.overlay0).bg(p.panel_bg),
    );
    Some(OverlayRender {
        area: q,
        cancel: close,
        help_popup: q,
        help_scrollbar: scrollbar.unwrap_or_default(),
        help_scroll_metrics: Some(metrics),
        help_max_scroll: max_scroll,
        cursor,
        ..OverlayRender::default()
    })
}
fn render_confirm_close_overlay(
    b: &mut Buffer,
    c: &ClientConfirmCloseOverlay,
    p: &Palette,
) -> Option<OverlayRender> {
    let q = popup(b.area, 72, 6)?;
    let i = panel(b, q, p.red, p.panel_bg)?;
    put_text(
        b,
        i.x,
        i.y,
        i.width,
        &format!(" {}", c.title),
        Style::default()
            .fg(p.red)
            .bg(p.panel_bg)
            .add_modifier(Modifier::BOLD),
    );
    put_text(
        b,
        i.x,
        i.y + 1,
        i.width,
        &format!(" {}", c.detail),
        Style::default().fg(p.text).bg(p.panel_bg),
    );
    let rs = row(i, &[13, 12], 2, 3);
    let [ok, cancel] = rs.as_slice() else {
        return None;
    };
    button(
        b,
        *ok,
        " ↵ confirm ",
        Style::default()
            .fg(contrast(p))
            .bg(p.red)
            .add_modifier(Modifier::BOLD),
    );
    button(
        b,
        *cancel,
        " esc cancel ",
        Style::default()
            .fg(p.text)
            .bg(p.surface0)
            .add_modifier(Modifier::BOLD),
    );
    Some(OverlayRender {
        area: q,
        primary: *ok,
        clear: Rect::default(),
        cancel: *cancel,
        navigator_popup: Rect::default(),
        navigator_search: Rect::default(),
        navigator_rows: Vec::new(),
        worktree_search: Rect::default(),
        worktree_rows: Vec::new(),
        cursor: None,
        ..OverlayRender::default()
    })
}

fn render_usage_account_editor_overlay(
    b: &mut Buffer,
    editor: &ClientUsageAccountEditorOverlay,
    p: &Palette,
) -> Option<OverlayRender> {
    use super::super::usage::{parse_hex_rgb, provider_visual};
    use super::super::usage_accounts::PROVIDER_PRESETS;

    let base = Style::default()
        .bg(p.panel_bg)
        .remove_modifier(Modifier::DIM);
    let muted = base.fg(p.overlay0);
    let text_style = base.fg(p.text);
    let bold_text = text_style.add_modifier(Modifier::BOLD);

    if let UsageAccountEditorMode::RestoreHidden { items, selected } = &editor.mode {
        let list_h = (items.len().clamp(1, 8)) as u16;
        let q = popup(b.area, 54, list_h + 7)?;
        let i = panel(b, q, p.accent, p.panel_bg)?;
        put_text(b, i.x, i.y, i.width, " Restore hidden accounts", bold_text);
        put_text(
            b,
            i.x,
            i.y + 1,
            i.width,
            " Select an account to bring back into the usage panel",
            muted,
        );
        let mut row_hits = Vec::new();
        for (idx, key) in items.iter().take(list_h as usize).enumerate() {
            let r = Rect::new(i.x + 1, i.y + 3 + idx as u16, i.width.saturating_sub(2), 1);
            let active = idx == *selected;
            let st = if active {
                Style::default()
                    .fg(contrast(p))
                    .bg(p.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                text_style
            };
            b.set_style(r, st);
            let provider = key.split(':').next().unwrap_or(key);
            let (icon, rgb) = provider_visual(provider, false);
            put_text(
                b,
                r.x,
                r.y,
                2,
                &format!(" {icon}"),
                if active {
                    st
                } else {
                    base.fg(ratatui::style::Color::Rgb(rgb.0, rgb.1, rgb.2))
                },
            );
            put_text(b, r.x + 3, r.y, r.width.saturating_sub(3), key, st);
            row_hits.push((r, idx));
        }
        let rs = row(i, &[12, 15, 12], 2, i.height.saturating_sub(1));
        let [ok, all_btn, cancel] = rs.as_slice() else {
            return None;
        };
        button(
            b,
            *ok,
            " ↵ restore ",
            Style::default()
                .fg(contrast(p))
                .bg(p.accent)
                .add_modifier(Modifier::BOLD),
        );
        button(
            b,
            *all_btn,
            " restore all ",
            Style::default()
                .fg(p.text)
                .bg(p.surface0)
                .add_modifier(Modifier::BOLD),
        );
        button(
            b,
            *cancel,
            " esc close ",
            Style::default()
                .fg(p.text)
                .bg(p.surface0)
                .add_modifier(Modifier::BOLD),
        );
        return Some(OverlayRender {
            area: q,
            primary: *ok,
            clear: *all_btn,
            cancel: *cancel,
            usage_editor_rows: row_hits,
            ..OverlayRender::default()
        });
    }

    let title = match &editor.mode {
        UsageAccountEditorMode::Add => " Add usage account",
        UsageAccountEditorMode::Edit { .. } => " Edit usage account",
        UsageAccountEditorMode::RestoreHidden { .. } => unreachable!(),
    };
    let q = popup(b.area, 64, 15)?;
    let i = panel(b, q, p.accent, p.panel_bg)?;
    put_text(b, i.x, i.y, i.width, title, bold_text);
    put_text(
        b,
        i.x,
        i.y + 1,
        i.width,
        " Pick a preset or edit fields · tab next · enter save",
        muted,
    );

    // Preset strip (indices 0..PROVIDER_PRESETS.len() in usage_editor_rows)
    let mut row_hits = Vec::new();
    let mut px = i.x + 1;
    let py = i.y + 3;
    let current_provider = editor.provider.trim().to_ascii_lowercase();
    for (idx, preset) in PROVIDER_PRESETS.iter().enumerate() {
        let label = format!(" {} {} ", preset.icon, preset.label);
        let w = display_width(&label);
        if px.saturating_add(w) > i.right().saturating_sub(1) {
            break;
        }
        let rect = Rect::new(px, py, w, 1);
        let active = current_provider == preset.id;
        let rgb = parse_hex_rgb(preset.color_hex).unwrap_or((176, 176, 174));
        let st = if active {
            Style::default()
                .fg(contrast(p))
                .bg(ratatui::style::Color::Rgb(rgb.0, rgb.1, rgb.2))
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .fg(ratatui::style::Color::Rgb(rgb.0, rgb.1, rgb.2))
                .bg(p.surface0)
        };
        put_text(b, rect.x, rect.y, rect.width, &label, st);
        row_hits.push((rect, idx));
        px = px.saturating_add(w + 1);
    }

    // Fields (indices 100, 101, 102 in usage_editor_rows for click-to-focus)
    let fields: [(&str, &TextEditor, &str); 3] = [
        (
            "Provider",
            &editor.provider,
            "deepseek / codex / near / custom",
        ),
        ("Tag", &editor.tag, "optional 1-char tag (e.g. 1, 2, w)"),
        (
            "Colour",
            &editor.color,
            "#rrggbb (blank = provider default)",
        ),
    ];
    let mut cursor = None;
    for (field_idx, (label, input, hint)) in fields.iter().enumerate() {
        let fy = i.y + 5 + (field_idx as u16) * 2;
        let focused = editor.focused_field == field_idx;
        let label_st = if focused { bold_text } else { muted };
        put_text(b, i.x + 1, fy, 10, label, label_st);
        let field_rect = Rect::new(i.x + 11, fy, i.width.saturating_sub(12), 1);
        row_hits.push((field_rect, 100 + field_idx));
        let field_bg = if focused { p.surface1 } else { p.surface0 };
        let field_st = Style::default().fg(p.text).bg(field_bg);
        b.set_style(field_rect, field_st);
        if input.is_empty() && !focused {
            put_text(
                b,
                field_rect.x + 1,
                field_rect.y,
                field_rect.width.saturating_sub(2),
                hint,
                Style::default().fg(p.overlay0).bg(field_bg),
            );
        } else {
            let inner_field = Rect::new(
                field_rect.x + 1,
                field_rect.y,
                field_rect.width.saturating_sub(2),
                1,
            );
            let field_cursor = text_editor::render(b, inner_field, input, field_st);
            if focused {
                cursor = field_cursor;
            }
        }
    }

    // Live preview row
    let preview_y = i.y + 11;
    let prov = if editor.provider.trim().is_empty() {
        "custom"
    } else {
        editor.provider.trim()
    };
    let (icon, default_rgb) = provider_visual(prov, false);
    let rgb = parse_hex_rgb(editor.color.trim()).unwrap_or(default_rgb);
    let brand_col = ratatui::style::Color::Rgb(rgb.0, rgb.1, rgb.2);
    put_text(b, i.x + 1, preview_y, 9, "Preview", muted);
    put_text(b, i.x + 11, preview_y, 1, icon, base.fg(brand_col));
    if let Some(ch) = editor.tag.trim().chars().next() {
        let mut buf = [0u8; 4];
        put_text(
            b,
            i.x + 12,
            preview_y,
            1,
            ch.encode_utf8(&mut buf),
            base.fg(p.teal),
        );
    }
    put_text(
        b,
        i.x + 14,
        preview_y,
        12,
        "━━━━━━──────",
        base.fg(brand_col),
    );
    put_text(
        b,
        i.x + 28,
        preview_y,
        i.width.saturating_sub(29),
        prov,
        muted,
    );

    let rs = row(i, &[11, 12], 2, i.height.saturating_sub(1));
    let [ok, cancel] = rs.as_slice() else {
        return None;
    };
    button(
        b,
        *ok,
        " ↵ save ",
        Style::default()
            .fg(contrast(p))
            .bg(p.accent)
            .add_modifier(Modifier::BOLD),
    );
    button(
        b,
        *cancel,
        " esc cancel ",
        Style::default()
            .fg(p.text)
            .bg(p.surface0)
            .add_modifier(Modifier::BOLD),
    );
    Some(OverlayRender {
        area: q,
        primary: *ok,
        clear: Rect::default(),
        cancel: *cancel,
        usage_editor_rows: row_hits,
        cursor,
        ..OverlayRender::default()
    })
}
