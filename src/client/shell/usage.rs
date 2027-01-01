//! Client-local account display. Collection is off the UI thread and independent
//! of panes/endpoints. It neither changes the runtime protocol nor starts turns.
use super::render::put_text;
use super::*;
use serde::Deserialize;
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Default, Deserialize)]
pub(super) struct Snapshot {
    /// Versatile dynamic account list. When non-empty, renders these rows in order
    /// (any providers, any count, optional custom icon/color/tag). When omitted or
    /// empty, falls back to the fixed `claude` / `claude2` / `codex` / `antigravity`
    /// fields below for backwards compatibility.
    #[serde(default)]
    accounts: Vec<AccountEntry>,
    #[serde(default)]
    codex: Provider,
    #[serde(default)]
    claude: Provider,
    #[serde(default)]
    claude2: Option<Provider>,
    #[serde(default)]
    antigravity: Option<Provider>,
}

#[derive(Default, Deserialize)]
struct AccountEntry {
    /// Provider kind ("claude", "codex", "antigravity", "gemini", "opencode", "cursor", ...).
    #[serde(default)]
    provider: String,
    /// Optional short 1-char tag beside the icon (e.g. "1", "2", "w").
    #[serde(default)]
    tag: Option<String>,
    /// Optional custom icon glyph (overrides the built-in provider glyph).
    #[serde(default)]
    icon: Option<String>,
    /// Optional custom `#rrggbb` brand colour (overrides the built-in provider colour).
    #[serde(default)]
    color: Option<String>,
    #[serde(flatten)]
    data: Provider,
}

#[derive(Default, Deserialize)]
struct Provider {
    #[serde(default)]
    checked_at: u64,
    #[serde(default)]
    windows: Vec<Window>,
    #[serde(default)]
    status: String,
    #[serde(default)]
    banked_resets: Option<BankedResets>,
    /// Per-model weekly limits. Only the first is drawn.
    #[serde(default)]
    scoped: Vec<Window>,
}

#[derive(Deserialize)]
struct BankedResets {
    available_count: u64,
    next_expiry: Option<u64>,
}

#[derive(Deserialize)]
struct Window {
    minutes: u64,
    used_percent: f64,
    resets_at: Option<u64>,
}

#[derive(Clone, Debug)]
pub(super) struct UsageAccountMeta {
    pub(super) key: String,
    pub(super) provider: String,
    pub(super) tag: Option<String>,
    pub(super) color_hex: String,
    pub(super) is_custom: bool,
}

enum UsageWorkerCmd {
    Refresh,
}

#[derive(Default)]
pub(super) struct Usage {
    receiver: Option<mpsc::Receiver<Snapshot>>,
    control: Option<mpsc::Sender<UsageWorkerCmd>>,
    pub(super) snapshot: Snapshot,
    pub(super) accounts: super::usage_accounts::UsageAccountsConfig,
    pub(super) enabled: bool,
    now: u64,
    next_clock: Option<Instant>,
}

impl Usage {
    pub(super) fn from_env() -> Self {
        // Tests must never launch collectors inherited from a user terminal.
        if cfg!(test) {
            return Self::default();
        }
        let accounts = super::usage_accounts::load_default();
        let Some(command) = std::env::var_os("NUCLEON_USAGE_COMMAND")
            .or_else(|| std::env::var_os("NUCLEONIC_USAGE_COMMAND"))
            .or_else(|| std::env::var_os("HERDR_USAGE_COMMAND"))
        else {
            let enabled = !accounts.custom.is_empty();
            return Self {
                accounts,
                enabled,
                ..Self::default()
            };
        };
        let (sender, receiver) = mpsc::channel();
        let (control, worker_rx) = mpsc::channel();
        std::thread::spawn(move || {
            loop {
                // Bound collector execution so a hung custom script never stalls updates.
                if let Some(stdout) = run_collector_bounded(&command, Duration::from_secs(12)) {
                    if let Ok(snapshot) = serde_json::from_slice(&stdout) {
                        if sender.send(snapshot).is_err() {
                            break;
                        }
                    }
                }
                // 15 s: a cached run costs ~0.1 s, keeping the panel responsive.
                match worker_rx.recv_timeout(Duration::from_secs(15)) {
                    Ok(UsageWorkerCmd::Refresh) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        });
        Self {
            receiver: Some(receiver),
            control: Some(control),
            accounts,
            enabled: true,
            ..Self::default()
        }
    }

    pub(super) fn refresh_now(&self) {
        if let Some(control) = &self.control {
            let _ = control.send(UsageWorkerCmd::Refresh);
        }
    }

    pub(super) fn hide_account(&mut self, key: &str) {
        self.accounts.hide(key);
        super::usage_accounts::remove_stale_cache_files(key);
        let _ = super::usage_accounts::save_default(&self.accounts);
        self.refresh_now();
    }

    pub(super) fn unhide_account(&mut self, key: &str) -> bool {
        let changed = self.accounts.unhide(key);
        if changed {
            let _ = super::usage_accounts::save_default(&self.accounts);
            self.refresh_now();
        }
        changed
    }

    pub(super) fn unhide_all_accounts(&mut self) -> bool {
        let changed = self.accounts.unhide_all();
        if changed {
            let _ = super::usage_accounts::save_default(&self.accounts);
            self.refresh_now();
        }
        changed
    }

    pub(super) fn upsert_account(
        &mut self,
        original_key: Option<&str>,
        provider: &str,
        tag: Option<&str>,
        color: Option<&str>,
        icon: Option<&str>,
    ) {
        self.accounts
            .upsert_account(original_key, provider, tag, color, icon);
        if !self.accounts.custom.is_empty() {
            self.enabled = true;
        }
        let _ = super::usage_accounts::save_default(&self.accounts);
        self.refresh_now();
    }

    pub(super) fn show_claude_account_tags(&self) -> bool {
        let visible_claude = resolve_rows(self, false)
            .into_iter()
            .filter(|r| r.provider_id == "claude")
            .count();
        if visible_claude > 1 {
            return true;
        }
        // When usage is disabled in unit tests with no hidden accounts, keep explicit tokens.
        !self.enabled && self.accounts.hidden.is_empty()
    }

    pub(super) fn row_meta(&self, row_idx: usize) -> Option<UsageAccountMeta> {
        let custom_pua = use_custom_pua_icons();
        resolve_rows(self, custom_pua)
            .into_iter()
            .nth(row_idx)
            .map(|row| UsageAccountMeta {
                key: row.key,
                provider: row.provider_id,
                tag: row.tag.map(|(t, _)| t),
                color_hex: format!(
                    "#{:02x}{:02x}{:02x}",
                    row.icon_rgb.0, row.icon_rgb.1, row.icon_rgb.2
                ),
                is_custom: row.is_custom,
            })
    }

    pub(super) fn tick(&mut self, now: Instant) -> bool {
        if !self.enabled {
            return false;
        }
        let mut changed = false;
        if let Some(receiver) = &self.receiver {
            while let Ok(snapshot) = receiver.try_recv() {
                self.snapshot = snapshot;
                changed = true;
            }
        }
        if self.next_clock.is_none_or(|deadline| now >= deadline) {
            self.now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            self.next_clock = Some(now + Duration::from_secs(30));
            changed = true;
        }
        changed
    }
}

impl Usage {
    /// A fixed reading for the local style preview (tests/calm_preview.rs).
    #[cfg(test)]
    pub(super) fn preview(json: &str) -> Self {
        Self {
            enabled: true,
            now: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
            snapshot: serde_json::from_str(json).unwrap_or_default(),
            ..Self::default()
        }
    }
}

impl ClientShellState {
    pub(crate) fn tick_usage(&mut self, now: Instant) -> bool {
        self.usage.tick(now)
    }
}

fn run_collector_bounded(command: &std::ffi::OsStr, timeout: Duration) -> Option<Vec<u8>> {
    use std::io::Read;
    use std::process::{Command, Stdio};

    let mut child = Command::new(command)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.by_ref().take(256 * 1024).read_to_end(&mut buf);
        buf
    });
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let buf = reader.join().ok()?;
                return status.success().then_some(buf);
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = reader.join();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return None;
            }
        }
    }
}

/// Compact reset countdown: "3h20m", "1d3h", "45m".
fn short_countdown(seconds: u64) -> String {
    let minutes = seconds.div_ceil(60);
    match (minutes / 1440, minutes % 1440 / 60, minutes % 60) {
        (0, 0, m) => format!("{m}m"),
        (0, h, 0) => format!("{h}h"),
        (0, h, m) => format!("{h}h{m}m"),
        (d, 0, _) => format!("{d}d"),
        (d, h, _) => format!("{d}d{h}h"),
    }
}

fn shade((r, g, b): (u8, u8, u8), level: f32) -> ratatui::style::Color {
    let f = |c: u8| (f32::from(c) * level).round() as u8;
    ratatui::style::Color::Rgb(f(r), f(g), f(b))
}

const CLAUDE_RGB: (u8, u8, u8) = (218, 119, 86);
const CLAUDE1_TAG_RGB: (u8, u8, u8) = (110, 150, 148);
const CLAUDE2_TAG_RGB: (u8, u8, u8) = (212, 169, 95);
// Codex uses a white logo, so keep its bar neutral grey.
const CODEX_RGB: (u8, u8, u8) = (196, 196, 194);
const ANTIGRAVITY_RGB: (u8, u8, u8) = (92, 158, 255);
const DEEPSEEK_RGB: (u8, u8, u8) = (77, 107, 254);
const NEAR_RGB: (u8, u8, u8) = (127, 181, 181);
const OPENCODE_RGB: (u8, u8, u8) = (207, 207, 207);
const CURSOR_RGB: (u8, u8, u8) = (127, 181, 181);
const DEFAULT_RGB: (u8, u8, u8) = (176, 176, 174);
/// A per-model weekly limit shares its account's line: a tick on the bar and a
/// percentage, both in this lavender, so it never reads as the account's own bar.
const SCOPED_RGB: (u8, u8, u8) = (178, 160, 240);

fn use_custom_pua_icons() -> bool {
    !cfg!(test)
        && (std::env::var("NUCLEON_CUSTOM_ICONS").as_deref() == Ok("1")
            || std::env::var("NUCLEONIC_CUSTOM_ICONS").as_deref() == Ok("1")
            || std::env::var("HERDR_CUSTOM_ICONS").as_deref() == Ok("1"))
}

/// Show a provider glyph in the form this terminal can draw. The titles helper publishes one
/// glyph for every client, but only the client knows if its terminal has the logo font.
pub(super) fn client_provider_glyph(glyph: &str) -> &str {
    if cfg!(test) {
        return glyph;
    }
    provider_glyph_for(glyph, use_custom_pua_icons())
}

fn provider_glyph_for(glyph: &str, custom_pua: bool) -> &str {
    const GLYPHS: [(&str, &str); 4] = [
        ("\u{f5002}", "◇"),
        ("\u{f5003}", "◆"),
        ("\u{f5004}", "◈"),
        ("\u{f5005}", "✦"),
    ];
    GLYPHS
        .iter()
        .find(|(logo, plain)| glyph == *logo || glyph == *plain)
        .map_or(
            glyph,
            |(logo, plain)| if custom_pua { *logo } else { *plain },
        )
}

pub(super) fn provider_visual(provider: &str, custom_pua: bool) -> (&'static str, (u8, u8, u8)) {
    match provider.trim().to_ascii_lowercase().as_str() {
        "claude" | "anthropic" => (if custom_pua { "\u{f5003}" } else { "◆" }, CLAUDE_RGB),
        "codex" | "openai" => (if custom_pua { "\u{f5002}" } else { "◇" }, CODEX_RGB),
        "antigravity" | "agy" | "antigravity-cli" | "gemini" => {
            (if custom_pua { "\u{f5005}" } else { "✦" }, ANTIGRAVITY_RGB)
        }
        "deepseek" | "dsh" | "deepseek-cli" | "deepseek-tui" | "deepcode" => ("◉", DEEPSEEK_RGB),
        "near" | "near-ai" | "near-lab" | "nearai" => ("◈", NEAR_RGB),
        "opencode" => (if custom_pua { "\u{f5004}" } else { "◈" }, OPENCODE_RGB),
        "cursor" => ("▸", CURSOR_RGB),
        _ => ("●", DEFAULT_RGB),
    }
}

pub(super) fn parse_hex_rgb(raw: &str) -> Option<(u8, u8, u8)> {
    let hex = raw.trim().strip_prefix('#')?;
    if hex.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some((r, g, b))
}

struct AccountRow<'a> {
    key: String,
    provider_id: String,
    icon: String,
    icon_rgb: (u8, u8, u8),
    is_white_icon: bool,
    tag: Option<(String, (u8, u8, u8))>,
    is_custom: bool,
    provider: Option<&'a Provider>,
}

fn apply_override_and_push<'a>(
    rows: &mut Vec<AccountRow<'a>>,
    accounts_cfg: &super::usage_accounts::UsageAccountsConfig,
    idx: usize,
    raw_provider: &str,
    raw_tag: Option<&str>,
    raw_icon: Option<&str>,
    raw_color: Option<&str>,
    provider_data: Option<&'a Provider>,
    is_custom: bool,
    custom_pua: bool,
) {
    let key = super::usage_accounts::canonical_account_key(raw_provider, raw_tag);
    if !is_custom && accounts_cfg.is_hidden(&key, raw_provider) {
        return;
    }
    let ov = accounts_cfg.override_for(&key);
    let eff_provider = ov
        .and_then(|o| o.provider.as_deref())
        .unwrap_or(raw_provider);
    let (default_icon, default_rgb) = provider_visual(eff_provider, custom_pua);
    let icon = ov
        .and_then(|o| o.icon.as_deref())
        .or(raw_icon)
        .filter(|v| !v.is_empty())
        .unwrap_or(default_icon)
        .to_owned();
    let icon_rgb = ov
        .and_then(|o| o.color.as_deref())
        .and_then(parse_hex_rgb)
        .or_else(|| raw_color.and_then(parse_hex_rgb))
        .unwrap_or(default_rgb);
    let is_white_icon = ov.and_then(|o| o.color.as_deref()).is_none()
        && raw_color.is_none()
        && (eff_provider.eq_ignore_ascii_case("codex")
            || eff_provider.eq_ignore_ascii_case("openai"));
    let tag_rgb = if idx % 2 == 0 {
        CLAUDE1_TAG_RGB
    } else {
        CLAUDE2_TAG_RGB
    };
    let eff_tag = ov
        .and_then(|o| o.tag.as_deref())
        .or(raw_tag)
        .and_then(|v| {
            let ch = v.trim().chars().next()?;
            Some(v.trim()[..ch.len_utf8()].to_owned())
        })
        .map(|t| (t, tag_rgb));
    rows.push(AccountRow {
        key,
        provider_id: super::usage_accounts::normalize_provider(eff_provider),
        icon,
        icon_rgb,
        is_white_icon,
        tag: eff_tag,
        is_custom,
        provider: provider_data,
    });
}

fn resolve_rows<'a>(usage: &'a Usage, custom_pua: bool) -> Vec<AccountRow<'a>> {
    let mut rows: Vec<AccountRow<'a>> = Vec::with_capacity(6);
    if !usage.snapshot.accounts.is_empty() {
        for (idx, account) in usage.snapshot.accounts.iter().enumerate() {
            apply_override_and_push(
                &mut rows,
                &usage.accounts,
                idx,
                &account.provider,
                account.tag.as_deref(),
                account.icon.as_deref(),
                account.color.as_deref(),
                Some(&account.data),
                false,
                custom_pua,
            );
        }
    } else if usage.enabled {
        let has_claude2 = usage.snapshot.claude2.is_some();
        apply_override_and_push(
            &mut rows,
            &usage.accounts,
            0,
            "claude",
            has_claude2.then_some("1"),
            None,
            None,
            Some(&usage.snapshot.claude),
            false,
            custom_pua,
        );
        if let Some(claude2) = usage.snapshot.claude2.as_ref() {
            apply_override_and_push(
                &mut rows,
                &usage.accounts,
                1,
                "claude",
                Some("2"),
                None,
                None,
                Some(claude2),
                false,
                custom_pua,
            );
        }
        apply_override_and_push(
            &mut rows,
            &usage.accounts,
            2,
            "codex",
            None,
            None,
            None,
            Some(&usage.snapshot.codex),
            false,
            custom_pua,
        );
        if let Some(agy) = usage.snapshot.antigravity.as_ref() {
            apply_override_and_push(
                &mut rows,
                &usage.accounts,
                3,
                "antigravity",
                None,
                None,
                None,
                Some(agy),
                false,
                custom_pua,
            );
        }
    }
    // Append manually added accounts that are not already provided by the collector.
    for (offset, custom) in usage.accounts.custom.iter().enumerate() {
        let key = custom.key();
        if rows.iter().any(|existing| existing.key == key) {
            continue;
        }
        let row_idx = rows.len() + offset;
        apply_override_and_push(
            &mut rows,
            &usage.accounts,
            row_idx,
            &custom.provider,
            custom.tag.as_deref(),
            custom.icon.as_deref(),
            custom.color.as_deref(),
            None,
            true,
            custom_pua,
        );
    }
    // Drop redundant auto-generated "1" / "2" tag when only a single Claude account is visible
    // (unless the user explicitly assigned a custom override tag for that key).
    let visible_claude = rows.iter().filter(|r| r.provider_id == "claude").count();
    if visible_claude <= 1 {
        for row in &mut rows {
            if row.provider_id == "claude" {
                let has_explicit_tag = usage
                    .accounts
                    .override_for(&row.key)
                    .and_then(|ov| ov.tag.as_deref())
                    .is_some_and(|t| !t.trim().is_empty());
                if !has_explicit_tag
                    && row
                        .tag
                        .as_ref()
                        .is_some_and(|(t, _)| matches!(t.as_str(), "1" | "2"))
                {
                    row.tag = None;
                }
            }
        }
    }
    rows
}

fn weekly_window(provider: &Provider) -> Option<&Window> {
    provider.windows.iter().find(|w| w.minutes >= 1440)
}

fn session_window(provider: &Provider) -> Option<&Window> {
    provider.windows.iter().find(|w| w.minutes < 1440)
}

/// Sleek one-line usage bar: solid `━` (with `╸` half-step) on a thin `─` track.
fn draw_bar(
    buffer: &mut Buffer,
    x: u16,
    y: u16,
    width: u16,
    used: f64,
    brand: (u8, u8, u8),
    quiet: bool,
    palette: &Palette,
) {
    if width == 0 {
        return;
    }
    let used = used.clamp(0.0, 100.0);
    let bar_color = if quiet {
        palette.surface1
    } else if used >= 90.0 {
        palette.red
    } else if used >= 70.0 {
        palette.yellow
    } else {
        shade(brand, 0.95)
    };
    let halves = ((used / 100.0) * f64::from(width) * 2.0).round() as u16;
    let halves = if !quiet && used > 0.0 {
        halves.max(1)
    } else {
        halves
    };
    let full = (halves / 2).min(width);
    let half = halves % 2 == 1 && full < width;
    let track_style = Style::default().fg(palette.surface1);

    for i in 0..width {
        let cx = x + i;
        if i < full {
            put_text(buffer, cx, y, 1, "━", Style::default().fg(bar_color));
        } else if i == full && half {
            put_text(buffer, cx, y, 1, "╸", Style::default().fg(bar_color));
        } else {
            put_text(buffer, cx, y, 1, "─", track_style);
        }
    }
}

/// Minimalistic one-line-per-account usage panel:
/// bar (7d) + 5h % (where applicable) + 7d % + time until weekly reset.
/// Hovering a row replaces the top rule with live 7-day pacing telemetry for that account.
pub(super) fn render(
    buffer: &mut Buffer,
    area: Rect,
    usage: &Usage,
    hovered_row: Option<usize>,
    hits: Option<&mut ShellHitMap>,
    palette: &Palette,
) -> Rect {
    let active =
        usage.enabled || !usage.accounts.custom.is_empty() || !usage.accounts.hidden.is_empty();
    if !active || area.width < 28 {
        return area;
    }
    let custom_pua = use_custom_pua_icons();
    let rows = resolve_rows(usage, custom_pua);

    // 1 top rule (carrying "usage", banked resets, and 5h / 7d / reset headers) + 1 row per
    // account (or 1 subtle placeholder row when all accounts are hidden/removed).
    let row_lines = rows.len().max(1) as u16;
    let height = 1 + row_lines;
    if area.height < height + 8 {
        return area;
    }

    let panel = Rect::new(area.x, area.bottom() - height, area.width, height);
    let dim = Style::default().fg(palette.overlay0);
    let faint = Style::default().fg(palette.surface_dim);

    // Column geometry:
    //  [icon][tag] [bar............] [ m%] [ 5h] [ 7d] [reset]
    // `m%` is the per-model weekly limit; it has no header, only its colour.
    let show_5h_col = rows
        .iter()
        .any(|r| r.provider.is_some_and(|p| session_window(p).is_some()));
    let show_scoped_col = rows
        .iter()
        .any(|r| r.provider.is_some_and(|p| !p.scoped.is_empty()));
    let reset_w: u16 = 5;
    let w7_w: u16 = 4;
    let w5_w: u16 = if show_5h_col { 4 } else { 0 };
    let end = panel.right().saturating_sub(1);
    let reset_x = end.saturating_sub(reset_w);
    let w7_x = reset_x.saturating_sub(1 + w7_w);
    let w5_x = if show_5h_col {
        w7_x.saturating_sub(1 + w5_w)
    } else {
        w7_x
    };
    let scoped_w: u16 = if show_scoped_col { 4 } else { 0 };
    let scoped_x = if show_scoped_col {
        w5_x.saturating_sub(1 + scoped_w)
    } else {
        w5_x
    };
    let icon_x = panel.x + 1;
    let bar_x = icon_x + 3;
    let bar_end = scoped_x.saturating_sub(1);
    let bar_w = bar_end.saturating_sub(bar_x);

    // Top rule: shows live 7-day pacing telemetry when hovering an account row,
    // otherwise subtle lowercase "usage", banked resets, and 5h / 7d / reset headers.
    let hovered_info = hovered_row
        .and_then(|idx| rows.get(idx))
        .and_then(|row| row.provider)
        .and_then(|provider| pacing_hover_label(provider, usage.now, palette));
    if let Some((text, style)) = hovered_info {
        let hover_bg = ratatui::style::Color::Rgb(14, 14, 18);
        buffer.set_style(
            Rect::new(panel.x, panel.y, panel.width, 1),
            Style::default().bg(hover_bg),
        );
        put_text(
            buffer,
            panel.x + 1,
            panel.y,
            panel.width.saturating_sub(2),
            &text,
            style.bg(hover_bg),
        );
    } else {
        put_text(
            buffer,
            panel.x,
            panel.y,
            panel.width,
            &"─".repeat(panel.width as usize),
            faint,
        );
        put_text(buffer, panel.x + 1, panel.y, 7, " usage ", dim);
        let banked_source = rows.iter().find_map(|r| {
            r.provider?
                .banked_resets
                .as_ref()
                .filter(|b| b.available_count > 0)
        });
        if let Some(banked) = banked_source {
            let n = banked.available_count;
            let soon = banked
                .next_expiry
                .is_some_and(|e| e > usage.now && e - usage.now < 2 * 86_400);
            let text = format!("· \u{f099b}{n} ");
            let len = text.chars().count() as u16;
            if panel.x + 8 + len < w5_x {
                put_text(
                    buffer,
                    panel.x + 8,
                    panel.y,
                    len,
                    &text,
                    if soon {
                        Style::default().fg(palette.yellow)
                    } else {
                        dim
                    },
                );
            }
        }
        if !rows.is_empty() {
            let header_start = if show_5h_col {
                w5_x + w5_w - 3
            } else {
                w7_x + w7_w - 3
            };
            let header_end = panel.right();
            if header_end > header_start {
                put_text(
                    buffer,
                    header_start,
                    panel.y,
                    header_end - header_start,
                    &" ".repeat((header_end - header_start) as usize),
                    dim,
                );
            }
            if show_5h_col && w5_x + w5_w >= 2 {
                put_text(buffer, w5_x + w5_w - 2, panel.y, 2, "5h", dim);
            }
            if w7_x + w7_w >= 2 {
                put_text(buffer, w7_x + w7_w - 2, panel.y, 2, "7d", dim);
            }
            put_text(buffer, reset_x, panel.y, reset_w, "reset", dim);
        }
    }

    let mut hits = hits;
    if let Some(hits) = hits.as_deref_mut() {
        hits.usage_panel = panel;
    }
    if rows.is_empty() {
        let hint = if usage.accounts.hidden.is_empty() {
            "right-click to add account"
        } else {
            "right-click to add or restore"
        };
        put_text(
            buffer,
            panel.x + 1,
            panel.y + 1,
            panel.width.saturating_sub(2),
            hint,
            dim,
        );
        return Rect::new(area.x, area.y, area.width, area.height - height);
    }
    let mut y = panel.y + 1;
    for (row_idx, row) in rows.iter().enumerate() {
        let row_rect = Rect::new(panel.x, y, panel.width, 1);
        if let Some(hits) = hits.as_deref_mut() {
            hits.usage_rows.push((row_rect, row_idx));
        }
        let is_hovered = hovered_row == Some(row_idx);
        let row_bg = is_hovered.then_some(ratatui::style::Color::Rgb(14, 14, 18));
        if let Some(bg) = row_bg {
            buffer.set_style(row_rect, Style::default().bg(bg));
        }
        let icon_color = if row.is_white_icon {
            ratatui::style::Color::White
        } else {
            shade(row.icon_rgb, 1.0)
        };
        let mut icon_style = Style::default().fg(icon_color);
        if let Some(bg) = row_bg {
            icon_style = icon_style.bg(bg);
        }
        put_text(buffer, icon_x, y, 1, &row.icon, icon_style);
        if let Some((tag, rgb)) = row.tag.as_ref() {
            let mut tag_style = Style::default().fg(shade(*rgb, 1.0));
            if let Some(bg) = row_bg {
                tag_style = tag_style.bg(bg);
            }
            put_text(buffer, icon_x + 1, y, 1, tag, tag_style);
        }

        let Some(provider) = row.provider else {
            let mut status_style = dim;
            if let Some(bg) = row_bg {
                status_style = status_style.bg(bg);
            }
            let status = format!("{} · waiting…", row.provider_id);
            put_text(
                buffer,
                bar_x,
                y,
                end.saturating_sub(bar_x),
                &status,
                status_style,
            );
            y += 1;
            continue;
        };
        let age = usage.now.saturating_sub(provider.checked_at);
        // Only age greys a row so transient refresh failures do not flicker the panel.
        let stale = provider.checked_at > 0 && age > 900;

        let w7 = weekly_window(provider);
        let w5 = session_window(provider);
        let Some(primary) = w7.or(w5) else {
            let status = if provider.status.is_empty() {
                "waiting…"
            } else {
                provider.status.as_str()
            };
            let mut status_style = dim;
            if let Some(bg) = row_bg {
                status_style = status_style.bg(bg);
            }
            put_text(
                buffer,
                bar_x,
                y,
                end.saturating_sub(bar_x),
                status,
                status_style,
            );
            y += 1;
            continue;
        };

        let primary_expired = primary.resets_at.is_some_and(|r| r <= usage.now);
        let quiet = primary_expired || stale;
        let primary_used = primary.used_percent.clamp(0.0, 100.0);

        draw_bar(
            buffer,
            bar_x,
            y,
            bar_w,
            primary_used,
            row.icon_rgb,
            quiet,
            palette,
        );
        draw_pacing_tick(
            buffer, bar_x, y, bar_w, primary, usage.now, quiet, is_hovered, palette,
        );
        if let Some(scoped) = provider.scoped.first() {
            draw_scoped(
                buffer,
                ScopedAt {
                    y,
                    bar_x,
                    bar_w,
                    text_x: scoped_x,
                    text_w: scoped_w,
                },
                scoped,
                usage.now,
                stale,
                palette,
            );
        }

        // 5-hour percentage (where applicable)
        if show_5h_col {
            if let Some(s) = w5 {
                let s_expired = s.resets_at.is_some_and(|r| r <= usage.now);
                let s_quiet = s_expired || stale;
                let s_used = s.used_percent.clamp(0.0, 100.0);
                let text = if s_expired {
                    "—".to_string()
                } else {
                    format!("{s_used:.0}%")
                };
                let style = if s_quiet {
                    dim
                } else if s_used >= 90.0 {
                    Style::default().fg(palette.red)
                } else if s_used >= 70.0 {
                    Style::default().fg(palette.yellow)
                } else {
                    Style::default().fg(palette.subtext0)
                };
                put_text(
                    buffer,
                    w5_x + w5_w.saturating_sub(text.chars().count() as u16),
                    y,
                    w5_w,
                    &text,
                    style,
                );
            }
        }

        // 7-day percentage (where applicable)
        if let Some(w) = w7 {
            let w_expired = w.resets_at.is_some_and(|r| r <= usage.now);
            let w_quiet = w_expired || stale;
            let w_used = w.used_percent.clamp(0.0, 100.0);
            let text = if w_expired {
                "—".to_string()
            } else {
                format!("{w_used:.0}%")
            };
            let style = if w_quiet {
                dim
            } else {
                Style::default().fg(palette.text)
            };
            put_text(
                buffer,
                w7_x + w7_w.saturating_sub(text.chars().count() as u16),
                y,
                w7_w,
                &text,
                style,
            );
        }

        // Weekly reset countdown (or primary reset if no weekly window)
        let reset = match primary.resets_at {
            _ if stale => "stale".into(),
            Some(_) if primary_expired => "soon".into(),
            Some(r) => short_countdown(r - usage.now),
            None => "—".into(),
        };
        let reset: String = reset.chars().take(reset_w as usize).collect();
        put_text(
            buffer,
            reset_x + reset_w.saturating_sub(reset.chars().count() as u16),
            y,
            reset_w,
            &reset,
            dim,
        );
        if let Some(bg) = row_bg {
            // Re-apply subtle hover background across all cells on this row without touching fg.
            for cx in row_rect.left()..row_rect.right() {
                if let Some(cell) = buffer.cell_mut((cx, y)) {
                    cell.set_bg(bg);
                }
            }
        }
        y += 1;
    }

    Rect::new(area.x, area.y, area.width, area.height - height)
}

struct ScopedAt {
    y: u16,
    bar_x: u16,
    bar_w: u16,
    text_x: u16,
    text_w: u16,
}

/// Live 1-line pacing summary shown on the usage header when hovering an account row.
fn pacing_hover_label(provider: &Provider, now: u64, palette: &Palette) -> Option<(String, Style)> {
    let w7 = weekly_window(provider);
    if let Some(w) = w7 {
        let resets_at = w.resets_at.filter(|&r| r > now)?;
        let duration_secs = w.minutes.saturating_mul(60);
        if duration_secs == 0 {
            return None;
        }
        let remaining = resets_at - now;
        let elapsed_pct =
            ((1.0 - (remaining as f64 / duration_secs as f64)) * 100.0).clamp(0.0, 100.0);
        let used = w.used_percent.clamp(0.0, 100.0);
        let delta = used - elapsed_pct;
        let proj = if elapsed_pct >= 5.0 {
            Some(((used / elapsed_pct) * 100.0).round() as u64)
        } else {
            None
        };
        let proj_str = proj.map(|p| format!(" (~{p}%)")).unwrap_or_default();
        let (status, color) = if delta <= -5.0 {
            (format!("{}% under", (-delta).round() as i64), palette.green)
        } else if delta >= 5.0 {
            let col = if proj.is_some_and(|p| p >= 115) || delta >= 20.0 {
                palette.red
            } else {
                palette.yellow
            };
            (format!("+{}% hot", delta.round() as i64), col)
        } else {
            ("on pace".to_owned(), palette.text)
        };
        return Some((
            format!("│ {:.0}% wk · {status}{proj_str}", elapsed_pct),
            Style::default().fg(color),
        ));
    }
    if let Some(s) = session_window(provider) {
        let reset = s
            .resets_at
            .filter(|&r| r > now)
            .map(|r| short_countdown(r - now))
            .unwrap_or_else(|| "—".into());
        return Some((
            format!(
                "5h window · {:.0}% used · resets {reset}",
                s.used_percent.clamp(0.0, 100.0)
            ),
            Style::default().fg(palette.subtext0),
        ));
    }
    None
}

/// Subtle pacing marker on weekly bars: a quiet `│` showing how far through the
/// 7-day window we currently are. Bar left of the tick = on pace; past it = burning hot.
#[allow(clippy::too_many_arguments)]
fn draw_pacing_tick(
    buffer: &mut Buffer,
    bar_x: u16,
    y: u16,
    bar_w: u16,
    window: &Window,
    now: u64,
    quiet: bool,
    highlighted: bool,
    palette: &Palette,
) {
    if quiet || bar_w < 6 || window.minutes < 1440 {
        return;
    }
    let Some(resets_at) = window.resets_at.filter(|&r| r > now) else {
        return;
    };
    let duration_secs = window.minutes.saturating_mul(60);
    if duration_secs == 0 {
        return;
    }
    let remaining = resets_at - now;
    if remaining >= duration_secs {
        return;
    }
    let elapsed_frac = 1.0 - (remaining as f64 / duration_secs as f64);
    if elapsed_frac <= 0.03 || elapsed_frac >= 0.97 {
        return;
    }
    let offset = (elapsed_frac * f64::from(bar_w)).round() as u16;
    let x = bar_x + offset.min(bar_w - 1);
    let fg = if highlighted {
        palette.text
    } else {
        ratatui::style::Color::Rgb(118, 118, 122)
    };
    put_text(buffer, x, y, 1, "│", Style::default().fg(fg));
}

/// A per-model limit on its account's line: a lavender tick on the bar where its
/// usage sits, and its percentage in the same lavender. No label: the colour says it.
fn draw_scoped(
    buffer: &mut Buffer,
    at: ScopedAt,
    window: &Window,
    now: u64,
    stale: bool,
    palette: &Palette,
) {
    let expired = window.resets_at.is_some_and(|r| r <= now);
    let quiet = expired || stale;
    let used = window.used_percent.clamp(0.0, 100.0);
    // The tick keeps its lavender so it never blends into a yellow or red bar;
    // only the number warns.
    let tick = if quiet {
        palette.overlay0
    } else {
        shade(SCOPED_RGB, 1.0)
    };
    let colour = if quiet {
        palette.overlay0
    } else if used >= 90.0 {
        palette.red
    } else if used >= 70.0 {
        palette.yellow
    } else {
        tick
    };
    if at.bar_w > 0 && !expired {
        let offset = ((used / 100.0) * f64::from(at.bar_w)).round() as u16;
        let x = at.bar_x + offset.min(at.bar_w - 1);
        put_text(buffer, x, at.y, 1, "┃", Style::default().fg(tick));
    }
    let text = if expired {
        "—".to_string()
    } else {
        format!("{used:.0}%")
    };
    put_text(
        buffer,
        at.text_x + at.text_w.saturating_sub(text.chars().count() as u16),
        at.y,
        at.text_w,
        &text,
        Style::default().fg(colour),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_glyphs_follow_the_font_of_this_terminal() {
        assert_eq!(provider_glyph_for("◆", true), "\u{f5003}");
        assert_eq!(provider_glyph_for("\u{f5003}", false), "◆");
        assert_eq!(provider_glyph_for("\u{f5005}", true), "\u{f5005}");
        assert_eq!(provider_glyph_for("▸", true), "▸");
    }

    fn usage_lines(data: &str, now: u64, width: u16) -> (Vec<String>, Rect) {
        let usage = Usage {
            enabled: true,
            now,
            snapshot: serde_json::from_str(data).unwrap(),
            ..Default::default()
        };
        let palette = ClientShellConfig::from_config(&Config::default()).palette;
        let area = Rect::new(0, 0, width, 30);
        let mut buffer = Buffer::empty(area);
        let rest = render(&mut buffer, area, &usage, None, None, &palette);
        let lines = (rest.bottom()..area.height)
            .map(|y| {
                (0..width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect();
        (lines, rest)
    }

    #[test]
    fn weekly_bar_shows_pacing_tick_mid_window() {
        let now = 1_760_000_000;
        let half_week = 10080 * 60 / 2;
        let data = format!(
            r#"{{"claude":{{"checked_at":{now},"windows":[{{"minutes":10080,"used_percent":20,"resets_at":{}}}]}}}}"#,
            now + half_week
        );
        let (lines, _) = usage_lines(&data, now, 48);
        assert!(
            lines[1].contains('│'),
            "expected pacing tick on weekly bar: {:?}",
            lines[1]
        );
        // Hovering row 0 replaces the header with live pacing telemetry.
        let usage = Usage {
            enabled: true,
            now,
            snapshot: serde_json::from_str(&data).unwrap(),
            ..Default::default()
        };
        let palette = ClientShellConfig::from_config(&Config::default()).palette;
        let area = Rect::new(0, 0, 48, 30);
        let mut buffer = Buffer::empty(area);
        let rest = render(&mut buffer, area, &usage, Some(0), None, &palette);
        let header: String = (0..48)
            .map(|x| buffer[(x, rest.bottom())].symbol())
            .collect();
        assert!(
            header.contains("50% wk") && header.contains("under"),
            "expected hover pacing telemetry in header: {header:?}"
        );
    }

    #[test]
    fn compact_four_account_panel_shows_5h_7d_and_weekly_reset() {
        let now: u64 = 1_000_000;
        let data = serde_json::json!({
            "claude": {"checked_at": now, "windows": [{"minutes": 10080, "used_percent": 91.0, "resets_at": now + 61200}]},
            "claude2": {"checked_at": now, "windows": [{"minutes": 10080, "used_percent": 28.0, "resets_at": now + 4 * 86400}]},
            "codex": {"checked_at": now, "windows": [{"minutes": 10080, "used_percent": 25.0, "resets_at": now + 5 * 86400}],
                      "banked_resets": {"available_count": 3, "next_expiry": now + 30 * 86400}},
            "antigravity": {"checked_at": now, "windows": [
                {"minutes": 300, "used_percent": 43.0, "resets_at": now + 5400},
                {"minutes": 10080, "used_percent": 32.0, "resets_at": now + 6 * 86400}
            ]}
        }).to_string();
        for width in [28, 40, 48] {
            let (lines, rest) = usage_lines(&data, now, width);
            assert_eq!(rest.height, 30 - 5, "rule + 4 account lines");
            assert!(
                lines[0].contains("usage")
                    && lines[0].contains("5h")
                    && lines[0].contains("7d")
                    && lines[0].contains("reset"),
                "{}",
                lines[0]
            );
            assert!(
                lines[1].contains("1") && lines[1].contains("91%") && lines[1].contains("17h"),
                "{}",
                lines[1]
            );
            assert!(
                lines[2].contains("2") && lines[2].contains("28%") && lines[2].contains("4d"),
                "{}",
                lines[2]
            );
            assert!(
                lines[3].contains("25%") && lines[3].contains("5d"),
                "{}",
                lines[3]
            );
            assert!(
                lines[4].contains("43%") && lines[4].contains("32%") && lines[4].contains("6d"),
                "{}",
                lines[4]
            );
        }
    }

    #[test]
    fn scoped_limit_shares_its_claude_account_line_without_a_label() {
        let now: u64 = 1_000_000;
        let reset = now + 3 * 86400;
        let data = serde_json::json!({
            "claude": {"checked_at": now, "windows": [{"minutes": 10080, "used_percent": 50.0, "resets_at": reset}],
                       "scoped": [{"minutes": 10080, "used_percent": 64.0, "resets_at": reset, "label": "Scoped"}]},
            "claude2": {"checked_at": now, "windows": [{"minutes": 10080, "used_percent": 51.0, "resets_at": reset}],
                        "scoped": [{"minutes": 10080, "used_percent": 12.0, "resets_at": reset + 2 * 86400, "label": "Scoped"}]},
            "codex": {"checked_at": now, "windows": [{"minutes": 10080, "used_percent": 14.0, "resets_at": reset}]}
        })
        .to_string();
        for width in [28, 40, 48] {
            let (lines, rest) = usage_lines(&data, now, width);
            assert_eq!(rest.height, 30 - 4, "rule + 3 accounts, no extra rows");
            assert!(
                lines.iter().all(|l| !l.to_lowercase().contains("scoped")),
                "{}",
                lines.join("\n")
            );
            assert!(
                lines[1].contains("64%") && lines[1].contains("50%") && lines[1].contains("┃"),
                "{}",
                lines[1]
            );
            assert!(
                lines[2].contains("12%") && lines[2].contains("51%"),
                "{}",
                lines[2]
            );
            assert!(
                lines[3].contains("14%") && !lines[3].contains("┃"),
                "{}",
                lines[3]
            );
        }
    }

    #[test]
    fn a_failed_refresh_with_a_recent_reading_keeps_its_colour() {
        let now: u64 = 1_000_000;
        let reading = |status: &str| {
            serde_json::json!({
                "claude": {"checked_at": now - 60, "status": status,
                           "windows": [{"minutes": 10080, "used_percent": 50.0, "resets_at": now + 86400}]}
            })
            .to_string()
        };
        let colour = |data: String| {
            let usage = Usage {
                enabled: true,
                now,
                snapshot: serde_json::from_str(&data).unwrap(),
                ..Default::default()
            };
            let palette = ClientShellConfig::from_config(&Config::default()).palette;
            let area = Rect::new(0, 0, 40, 30);
            let mut buffer = Buffer::empty(area);
            render(&mut buffer, area, &usage, None, None, &palette);
            buffer[(4, 28)].fg // the Claude bar row (rule at 27, Codex at 29)
        };
        assert_eq!(colour(reading("")), colour(reading("unavailable")));
    }

    #[test]
    fn hides_5h_column_when_no_provider_reports_5h() {
        let now: u64 = 10_000;
        let data = serde_json::json!({
            "codex": {"checked_at": 0, "status": "sign in to Codex", "windows": []},
            "claude": {"checked_at": now, "windows": [
                {"minutes": 10080, "used_percent": 50.0, "resets_at": now + 100000}
            ]}
        })
        .to_string();
        let (lines, rest) = usage_lines(&data, now, 40);
        assert_eq!(rest.height, 30 - 3, "{}", lines.join("\n"));
        assert!(
            !lines[0].contains("5h") && lines[0].contains("7d"),
            "{}",
            lines[0]
        );
        assert!(lines[1].contains("50%"), "{}", lines[1]);
        assert!(lines[2].contains("sign in to Codex"), "{}", lines[2]);

        // Stale readings show "stale"
        let (lines, _) = usage_lines(&data, now + 3600, 40);
        assert!(lines[1].contains("stale"), "{}", lines[1]);
    }

    #[test]
    fn dynamic_accounts_list_supports_arbitrary_providers_and_custom_colors() {
        let now: u64 = 1_000_000;
        let data = serde_json::json!({
            "accounts": [
                {
                    "provider": "claude",
                    "tag": "w",
                    "checked_at": now,
                    "windows": [{"minutes": 10080, "used_percent": 42.0, "resets_at": now + 2 * 86400}]
                },
                {
                    "provider": "cursor",
                    "color": "#7fb5b5",
                    "checked_at": now,
                    "windows": [{"minutes": 10080, "used_percent": 19.0, "resets_at": now + 5 * 86400}]
                },
                {
                    "provider": "custom",
                    "icon": "★",
                    "color": "#e2b964",
                    "checked_at": now,
                    "windows": [
                        {"minutes": 300, "used_percent": 11.0, "resets_at": now + 3600},
                        {"minutes": 10080, "used_percent": 33.0, "resets_at": now + 6 * 86400}
                    ]
                }
            ]
        })
        .to_string();
        let (lines, rest) = usage_lines(&data, now, 48);
        assert_eq!(rest.height, 30 - 4, "rule + 3 dynamic accounts");
        assert!(lines[1].contains("◆") && lines[1].contains("w") && lines[1].contains("42%"));
        assert!(lines[2].contains("▸") && lines[2].contains("19%"));
        assert!(lines[3].contains("★") && lines[3].contains("11%") && lines[3].contains("33%"));
    }

    #[test]
    fn hidden_stale_claude_accounts_are_filtered_and_custom_deepseek_renders() {
        let now: u64 = 1_000_000;
        let data = serde_json::json!({
            "claude": {"checked_at": now - 7200, "windows": [{"minutes": 10080, "used_percent": 91.0, "resets_at": now + 3600}]},
            "claude2": {"checked_at": now - 7200, "windows": [{"minutes": 10080, "used_percent": 40.0, "resets_at": now + 3600}]},
            "codex": {"checked_at": now, "windows": [{"minutes": 10080, "used_percent": 22.0, "resets_at": now + 86400}]}
        })
        .to_string();
        let mut usage = Usage {
            enabled: true,
            now,
            snapshot: serde_json::from_str(&data).unwrap(),
            ..Default::default()
        };
        usage.accounts.hide("claude:1");
        usage.accounts.hide("claude:2");
        usage
            .accounts
            .upsert_account(None, "deepseek", None, Some("#4d6bfe"), None);

        let palette = ClientShellConfig::from_config(&Config::default()).palette;
        let area = Rect::new(0, 0, 44, 30);
        let mut buffer = Buffer::empty(area);
        let rest = render(&mut buffer, area, &usage, None, None, &palette);
        let lines: Vec<String> = (rest.bottom()..area.height)
            .map(|y| (0..44).map(|x| buffer[(x, y)].symbol()).collect())
            .collect();
        assert_eq!(
            lines.len(),
            3,
            "header + codex + custom deepseek: {lines:?}"
        );
        assert!(lines[1].contains("22%"), "codex kept: {}", lines[1]);
        assert!(
            lines[2].contains("◉") && lines[2].contains("deepseek"),
            "deepseek added: {}",
            lines[2]
        );
        assert!(
            lines
                .iter()
                .all(|l| !l.contains("91%") && !l.contains("40%"))
        );

        // Hiding the remaining rows still keeps a discoverable header + hint row.
        usage.accounts.hide("codex");
        usage.accounts.hide("deepseek");
        let mut empty_buf = Buffer::empty(area);
        let rest2 = render(&mut empty_buf, area, &usage, None, None, &palette);
        let empty_lines: Vec<String> = (rest2.bottom()..area.height)
            .map(|y| (0..44).map(|x| empty_buf[(x, y)].symbol()).collect())
            .collect();
        assert_eq!(empty_lines.len(), 2);
        assert!(empty_lines[1].contains("right-click"));
    }
}
