//! Client-local persistent usage account preferences: hiding stale accounts,
//! overriding display tags/colours/icons, and adding custom accounts.
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_TEMP_FILE: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug)]
pub(super) struct ProviderPreset {
    pub(super) id: &'static str,
    pub(super) label: &'static str,
    pub(super) icon: &'static str,
    pub(super) color_hex: &'static str,
}

pub(super) const PROVIDER_PRESETS: &[ProviderPreset] = &[
    ProviderPreset {
        id: "deepseek",
        label: "DeepSeek",
        icon: "◉",
        color_hex: "#4d6bfe",
    },
    ProviderPreset {
        id: "near",
        label: "NEAR AI",
        icon: "◈",
        color_hex: "#7fb5b5",
    },
    ProviderPreset {
        id: "codex",
        label: "Codex",
        icon: "◇",
        color_hex: "#c4c4c2",
    },
    ProviderPreset {
        id: "antigravity",
        label: "Antigravity",
        icon: "✦",
        color_hex: "#5c9eff",
    },
    ProviderPreset {
        id: "claude",
        label: "Claude",
        icon: "◆",
        color_hex: "#da7756",
    },
    ProviderPreset {
        id: "opencode",
        label: "OpenCode",
        icon: "◈",
        color_hex: "#cfcfcf",
    },
    ProviderPreset {
        id: "cursor",
        label: "Cursor",
        icon: "▸",
        color_hex: "#7fb5b5",
    },
];

pub(super) fn preset_for(provider: &str) -> Option<&'static ProviderPreset> {
    let norm = normalize_provider(provider);
    PROVIDER_PRESETS.iter().find(|preset| preset.id == norm)
}

pub(super) fn normalize_provider(provider: &str) -> String {
    match provider.trim().to_ascii_lowercase().as_str() {
        "anthropic" | "claude-code" => "claude".to_owned(),
        "openai" | "openai-codex" => "codex".to_owned(),
        "agy" | "antigravity-cli" | "gemini" => "antigravity".to_owned(),
        "dsh" | "deepseek-cli" | "deepseek-tui" | "deepcode" => "deepseek".to_owned(),
        "near-ai" | "near-lab" | "nearai" => "near".to_owned(),
        other => other.to_owned(),
    }
}

pub(super) fn normalize_tag(tag: Option<&str>) -> Option<String> {
    let trimmed = tag?.trim();
    let ch = trimmed.chars().next()?;
    Some(ch.to_string())
}

pub(super) fn canonical_account_key(provider: &str, tag: Option<&str>) -> String {
    let base = normalize_provider(provider);
    match normalize_tag(tag) {
        Some(tag) => format!("{base}:{}", tag.to_ascii_lowercase()),
        None => base,
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct UsageAccountOverride {
    pub(super) key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) tag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) icon: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct CustomUsageAccount {
    pub(super) provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) tag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) icon: Option<String>,
}

impl CustomUsageAccount {
    pub(super) fn key(&self) -> String {
        canonical_account_key(&self.provider, self.tag.as_deref())
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct UsageAccountsConfig {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) hidden: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) overrides: Vec<UsageAccountOverride>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) custom: Vec<CustomUsageAccount>,
}

impl UsageAccountsConfig {
    pub(super) fn is_hidden(&self, key: &str, provider: &str) -> bool {
        let norm_key = key.trim().to_ascii_lowercase();
        let norm_provider = normalize_provider(provider);
        self.hidden.iter().any(|entry| {
            let entry = entry.trim().to_ascii_lowercase();
            entry == norm_key || entry == norm_provider
        })
    }

    pub(super) fn override_for(&self, key: &str) -> Option<&UsageAccountOverride> {
        let norm_key = key.trim().to_ascii_lowercase();
        self.overrides
            .iter()
            .find(|ov| ov.key.trim().to_ascii_lowercase() == norm_key)
    }

    pub(super) fn hide(&mut self, key: &str) {
        let norm = key.trim().to_ascii_lowercase();
        if norm.is_empty() {
            return;
        }
        // If it was a user-added custom account, remove it cleanly rather than cluttering hidden.
        let before = self.custom.len();
        self.custom.retain(|acc| acc.key() != norm);
        self.overrides
            .retain(|ov| ov.key.trim().to_ascii_lowercase() != norm);
        if self.custom.len() == before
            && !self
                .hidden
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(&norm))
        {
            self.hidden.push(norm);
        }
    }

    pub(super) fn unhide(&mut self, key: &str) -> bool {
        let norm = key.trim().to_ascii_lowercase();
        let before = self.hidden.len();
        self.hidden
            .retain(|existing| !existing.eq_ignore_ascii_case(&norm));
        self.hidden.len() != before
    }

    pub(super) fn unhide_all(&mut self) -> bool {
        if self.hidden.is_empty() {
            return false;
        }
        self.hidden.clear();
        true
    }

    pub(super) fn upsert_account(
        &mut self,
        original_key: Option<&str>,
        provider: &str,
        tag: Option<&str>,
        color: Option<&str>,
        icon: Option<&str>,
    ) {
        let provider = normalize_provider(provider);
        if provider.is_empty() {
            return;
        }
        let tag = normalize_tag(tag);
        let color = color
            .map(str::trim)
            .filter(|c| is_valid_hex_color(c))
            .map(str::to_owned);
        let icon = icon
            .map(str::trim)
            .filter(|i| !i.is_empty())
            .map(str::to_owned);

        let new_key = canonical_account_key(&provider, tag.as_deref());
        self.unhide(&new_key);
        self.unhide(&provider);

        if let Some(orig) = original_key {
            let orig_norm = orig.trim().to_ascii_lowercase();
            if let Some(custom) = self.custom.iter_mut().find(|acc| acc.key() == orig_norm) {
                custom.provider = provider;
                custom.tag = tag;
                custom.color = color;
                custom.icon = icon;
                return;
            }
            let entry = UsageAccountOverride {
                key: orig_norm.clone(),
                provider: Some(provider),
                tag,
                color,
                icon,
            };
            if let Some(existing) = self
                .overrides
                .iter_mut()
                .find(|ov| ov.key.trim().to_ascii_lowercase() == orig_norm)
            {
                *existing = entry;
            } else {
                self.overrides.push(entry);
            }
            return;
        }

        // Adding a new account: update existing custom row if same key, else append.
        if let Some(existing) = self.custom.iter_mut().find(|acc| acc.key() == new_key) {
            existing.color = color;
            existing.icon = icon;
        } else {
            self.custom.push(CustomUsageAccount {
                provider,
                tag,
                color,
                icon,
            });
        }
    }
}

pub(super) fn is_valid_hex_color(raw: &str) -> bool {
    let Some(hex) = raw.trim().strip_prefix('#') else {
        return false;
    };
    hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(super) fn default_config_path() -> Option<PathBuf> {
    for key in [
        "NUCLEON_USAGE_ACCOUNTS_PATH",
        "NUCLEONIC_USAGE_ACCOUNTS_PATH",
    ] {
        if let Some(path) = std::env::var_os(key) {
            let path = PathBuf::from(path);
            if !path.as_os_str().is_empty() {
                return Some(path);
            }
        }
    }
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join(".config/nucleon/usage-accounts.json"))
}

fn legacy_config_path() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join(".config/nucleonic/usage-accounts.json"))
}

pub(super) fn load_default() -> UsageAccountsConfig {
    if cfg!(test)
        && std::env::var_os("NUCLEON_USAGE_ACCOUNTS_PATH").is_none()
        && std::env::var_os("NUCLEONIC_USAGE_ACCOUNTS_PATH").is_none()
    {
        return UsageAccountsConfig::default();
    }
    default_config_path()
        .and_then(|path| load_from(&path))
        .or_else(|| legacy_config_path().and_then(|path| load_from(&path)))
        .unwrap_or_default()
}

pub(super) fn save_default(config: &UsageAccountsConfig) -> Result<(), String> {
    if cfg!(test)
        && std::env::var_os("NUCLEON_USAGE_ACCOUNTS_PATH").is_none()
        && std::env::var_os("NUCLEONIC_USAGE_ACCOUNTS_PATH").is_none()
    {
        return Ok(());
    }
    let Some(path) = default_config_path() else {
        return Err("HOME is not set".to_owned());
    };
    save_to(&path, config)
}

pub(super) fn load_from(path: &Path) -> Option<UsageAccountsConfig> {
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

pub(super) fn save_to(path: &Path, config: &UsageAccountsConfig) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("invalid usage accounts path: {}", path.display()))?;
    std::fs::create_dir_all(parent)
        .map_err(|err| format!("failed to create usage accounts directory: {err}"))?;
    let bytes = serde_json::to_vec_pretty(config)
        .map_err(|err| format!("failed to encode usage accounts config: {err}"))?;
    let seq = NEXT_TEMP_FILE.fetch_add(1, Ordering::Relaxed);
    let mut tmp_name = path
        .file_name()
        .ok_or_else(|| format!("invalid usage accounts path: {}", path.display()))?
        .to_os_string();
    tmp_name.push(format!(".tmp-{}-{seq}", std::process::id()));
    let tmp_path = parent.join(tmp_name);
    std::fs::write(&tmp_path, bytes)
        .map_err(|err| format!("failed to write usage accounts config: {err}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp_path, path).map_err(|err| {
        let _ = std::fs::remove_file(&tmp_path);
        format!("failed to replace usage accounts config: {err}")
    })
}

/// Best-effort cleanup of stale auto-generated Claude cache files when a user
/// explicitly removes an account via the right-click menu. Never touches
/// credentials or user-written `usage.d/*.json` drop-ins (those are hidden
/// non-destructively via `usage-accounts.json`).
pub(super) fn remove_stale_cache_files(key: &str) {
    if cfg!(test) {
        return;
    }
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return;
    };
    let norm = key.trim().to_ascii_lowercase();
    let (provider, tag) = match norm.split_once(':') {
        Some((p, t)) => (p, Some(t)),
        None => (norm.as_str(), None),
    };
    let herdr_cache = home.join(".cache/herdr");
    let nucleon_cache = home.join(".cache/nucleon");
    let legacy_cache = home.join(".cache/nucleonic");

    if provider == "claude" {
        match tag {
            Some("2") => {
                let _ = std::fs::remove_file(herdr_cache.join("usage-claude2.json"));
                let _ = std::fs::remove_file(herdr_cache.join("usage-claude2-api.json"));
                let _ = std::fs::remove_file(nucleon_cache.join("usage-claude-2.json"));
                let _ = std::fs::remove_file(legacy_cache.join("usage-claude-2.json"));
            }
            Some("1") | None => {
                let _ = std::fs::remove_file(herdr_cache.join("usage-claude.json"));
                let _ = std::fs::remove_file(herdr_cache.join("usage-claude-api.json"));
                let _ = std::fs::remove_file(nucleon_cache.join("usage-claude.json"));
                let _ = std::fs::remove_file(nucleon_cache.join("usage-claude-1.json"));
                let _ = std::fs::remove_file(legacy_cache.join("usage-claude.json"));
                let _ = std::fs::remove_file(legacy_cache.join("usage-claude-1.json"));
            }
            Some(other)
                if !other.is_empty() && other.chars().all(|c| c.is_ascii_alphanumeric()) =>
            {
                let _ =
                    std::fs::remove_file(nucleon_cache.join(format!("usage-claude-{other}.json")));
                let _ =
                    std::fs::remove_file(legacy_cache.join(format!("usage-claude-{other}.json")));
            }
            Some(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hide_and_unhide_filter_accounts_cleanly() {
        let mut cfg = UsageAccountsConfig::default();
        cfg.hide("claude:1");
        cfg.hide("claude:2");
        assert!(cfg.is_hidden("claude:1", "claude"));
        assert!(cfg.is_hidden("claude:2", "claude"));
        assert!(!cfg.is_hidden("codex", "codex"));

        assert!(cfg.unhide("claude:1"));
        assert!(!cfg.is_hidden("claude:1", "claude"));
        assert!(cfg.is_hidden("claude:2", "claude"));
        assert!(cfg.unhide_all());
        assert!(cfg.hidden.is_empty());
    }

    #[test]
    fn add_edit_and_remove_custom_account_round_trips() {
        let mut cfg = UsageAccountsConfig::default();
        // Uppercase tag "F" must match case-insensitively on edit and remove while keeping display case.
        cfg.upsert_account(None, "deepseek", Some("F"), Some("#4d6bfe"), None);
        assert_eq!(cfg.custom.len(), 1);
        assert_eq!(cfg.custom[0].tag.as_deref(), Some("F"));
        assert_eq!(cfg.custom[0].key(), "deepseek:f");

        cfg.upsert_account(
            Some("deepseek:F"),
            "deepseek",
            Some("P"),
            Some("#3366ff"),
            Some("◉"),
        );
        assert_eq!(cfg.custom.len(), 1);
        assert_eq!(cfg.custom[0].tag.as_deref(), Some("P"));
        assert_eq!(cfg.custom[0].key(), "deepseek:p");
        assert_eq!(cfg.custom[0].color.as_deref(), Some("#3366ff"));

        cfg.hide("deepseek:P");
        assert!(cfg.custom.is_empty());
        assert!(
            cfg.hidden.is_empty(),
            "removing a custom account deletes it instead of hiding"
        );
    }

    #[test]
    fn save_and_load_round_trip() {
        let path = std::env::temp_dir().join(format!(
            "nucleon-usage-accounts-test-{}.json",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let mut cfg = UsageAccountsConfig::default();
        cfg.hide("claude:1");
        cfg.upsert_account(None, "deepseek", None, Some("#4d6bfe"), None);
        save_to(&path, &cfg).expect("save");
        let loaded = load_from(&path).expect("load");
        assert_eq!(loaded, cfg);
        let _ = std::fs::remove_file(&path);
    }
}
