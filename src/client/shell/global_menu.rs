use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ClientGlobalMenuAction {
    Binding(crate::input::KeybindAction),
    WhatsNew,
    QuickAsk,
    SplitSteer,
    NewSession,
    NewPane,
    AddAccount,
}

pub(super) fn global_menu_attention(snapshot: &ClientShellSnapshot) -> bool {
    snapshot.update_available.is_some() || snapshot.integration_updates_available
}

pub(super) fn global_menu_item_has_badge(
    snapshot: &ClientShellSnapshot,
    action: ClientGlobalMenuAction,
) -> bool {
    (action == ClientGlobalMenuAction::WhatsNew && snapshot.update_available.is_some())
        || (action == ClientGlobalMenuAction::Binding(crate::input::KeybindAction::Settings)
            && snapshot.integration_updates_available)
}

pub(super) fn global_menu_items(
    snapshot: &ClientShellSnapshot,
) -> Vec<(&'static str, ClientGlobalMenuAction)> {
    global_menu_items_for_state(snapshot, false, true)
}

pub(super) fn global_menu_items_for_state(
    snapshot: &ClientShellSnapshot,
    agent_first: bool,
    pane_visible: bool,
) -> Vec<(&'static str, ClientGlobalMenuAction)> {
    use crate::input::KeybindAction as Key;
    use ClientGlobalMenuAction::*;
    let mut items = Vec::new();
    if agent_first {
        items.push(("New session…", NewSession));
        if pane_visible {
            items.push(("New pane…", NewPane));
        }
        items.push(("Quick ask…", QuickAsk));
        if pane_visible {
            items.push(("Split & steer…", SplitSteer));
        }
        items.push(("Add usage account…", AddAccount));
    }
    let label = |classic, nucleon| if agent_first { nucleon } else { classic };
    items.extend([
        (label("settings", "Settings"), Binding(Key::Settings)),
        (label("keybinds", "Help & shortcuts"), Binding(Key::Help)),
        (
            label("reload config", "Reload config"),
            Binding(Key::ReloadConfig),
        ),
    ]);
    if snapshot.update_available.is_some() || snapshot.latest_release_notes_available {
        let title = if snapshot.update_available.is_some() {
            label("update ready", "Update ready")
        } else {
            label("what's new", "What’s new")
        };
        items.push((title, WhatsNew));
    }
    items.push((label("detach", "Detach"), Binding(Key::Detach)));
    items
}

impl ClientShellState {
    pub(super) fn toggle_global_menu(&mut self) {
        if matches!(self.overlay, Some(ClientShellOverlay::GlobalMenu(_))) {
            self.overlay = None;
        } else {
            self.overlay = Some(ClientShellOverlay::GlobalMenu(ClientGlobalMenuOverlay {
                highlighted: 0,
            }));
        }
    }

    pub(super) fn move_global_menu_selection(&mut self, delta: isize) {
        let agent_first = self.config.agent_first_sidebar;
        let pane_visible = !self.focused_pane_hidden_by_desk();
        let item_count = self
            .snapshot
            .as_deref()
            .map(|s| global_menu_items_for_state(s, agent_first, pane_visible))
            .map_or(0, |items| items.len());
        let Some(ClientShellOverlay::GlobalMenu(menu)) = self.overlay.as_mut() else {
            return;
        };
        menu.highlighted = (menu.highlighted as isize + delta)
            .clamp(0, item_count.saturating_sub(1) as isize) as usize;
    }

    pub(super) fn activate_global_menu_item(
        &mut self,
        index: usize,
        outcome: &mut ClientShellInput,
    ) {
        let agent_first = self.config.agent_first_sidebar;
        let pane_visible = !self.focused_pane_hidden_by_desk();
        let Some(action) = self.snapshot.as_deref().and_then(|snapshot| {
            global_menu_items_for_state(snapshot, agent_first, pane_visible)
                .get(index)
                .map(|(_, action)| *action)
        }) else {
            return;
        };
        if action == ClientGlobalMenuAction::WhatsNew
            && self
                .snapshot
                .as_deref()
                .and_then(|snapshot| snapshot.release_notes.as_ref())
                .is_none()
        {
            return;
        }
        self.overlay = None;
        match action {
            ClientGlobalMenuAction::Binding(binding) => {
                self.record_binding(crate::input::KeybindMatch::Action(binding), outcome)
            }
            ClientGlobalMenuAction::WhatsNew => self.open_release_notes(),
            ClientGlobalMenuAction::QuickAsk => self.open_quick_ask_overlay(),
            ClientGlobalMenuAction::NewSession => self.new_session(outcome),
            ClientGlobalMenuAction::NewPane if pane_visible => self.open_split_picker(None, false),
            ClientGlobalMenuAction::SplitSteer if pane_visible => {
                self.open_split_picker(None, true)
            }
            ClientGlobalMenuAction::NewPane | ClientGlobalMenuAction::SplitSteer => {}
            ClientGlobalMenuAction::AddAccount => self.open_usage_add_account_overlay(),
        }
        outcome.repaint = true;
    }
}
