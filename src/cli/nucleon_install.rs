//! Files that Nucleon installs around the binary: helpers, launcher, logo font,
//! terminal profile, `nucleon` skill, MCP wiring, ambient sibling hooks, and
//! agent integrations.
//!
//! Everything is embedded in the binary, so replacing the binary and running
//! `nucleon setup --refresh` updates the whole installation.

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::api::schema::IntegrationTarget;
use crate::integration::IntegrationStatusKind;

const HELPERS: &[(&str, &str)] = &[
    ("nucleon-usage", include_str!("../../contrib/nucleon-usage")),
    (
        "nucleon-titles",
        include_str!("../../contrib/nucleon-titles"),
    ),
    ("nucleon-name", include_str!("../../contrib/nucleon-name")),
    (
        "nucleon-telemetry",
        include_str!("../../contrib/nucleon-telemetry"),
    ),
    (
        "nucleon-launch",
        include_str!("../../contrib/nucleon-launch"),
    ),
    (
        "nucleon-metrics",
        include_str!("../../contrib/nucleon-metrics"),
    ),
    ("nucleon-mcp", include_str!("../../contrib/nucleon-mcp")),
    (
        "nucleon-pane-context",
        include_str!("../../contrib/nucleon-pane-context"),
    ),
    (
        "nucleon-stop-hook",
        include_str!("../../contrib/nucleon-stop-hook"),
    ),
];
const NUCLEON_SKILL: &str = include_str!("../../contrib/skills/nucleon/SKILL.md");
const LAUNCH_SCRIPT: &str = include_str!("../../contrib/launch.sh");
const ICON_FONT: &[u8] = include_bytes!("../../assets/fonts/NucleonicIcons-Regular.ttf");
const ICON_FONT_FILE: &str = "NucleonicIcons-Regular.ttf";
// Matches the embedded TrueType family name inside NucleonicIcons-Regular.ttf.
const GHOSTTY_MAP: &str = "font-codepoint-map = U+F5002-U+F5005=Nucleonic Icons";

/// User-level locations, resolved from one home directory so tests can use a temporary one.
pub(super) struct InstallPaths {
    home: PathBuf,
}

impl InstallPaths {
    pub(super) fn from_env() -> io::Result<Self> {
        std::env::var_os("HOME")
            .filter(|home| !home.is_empty())
            .map(|home| Self::new(PathBuf::from(home)))
            .ok_or_else(|| io::Error::other("HOME is not set"))
    }

    pub(super) fn new(home: PathBuf) -> Self {
        Self { home }
    }

    fn bin_dir(&self) -> PathBuf {
        self.home.join(".local/bin")
    }

    pub(super) fn wrapper(&self) -> PathBuf {
        self.bin_dir().join("nucleon")
    }

    fn legacy_wrapper(&self) -> PathBuf {
        self.bin_dir().join("nucleonic")
    }

    fn launch_script(&self) -> PathBuf {
        self.home.join(".local/lib/nucleon/launch.sh")
    }

    fn font_dir(&self) -> PathBuf {
        if cfg!(target_os = "macos") {
            self.home.join("Library/Fonts")
        } else {
            self.home.join(".local/share/fonts")
        }
    }

    fn iterm_support_dir(&self) -> PathBuf {
        self.home.join("Library/Application Support/iTerm2")
    }

    fn iterm_profile(&self) -> PathBuf {
        self.iterm_support_dir()
            .join("DynamicProfiles/nucleon.json")
    }

    fn legacy_iterm_profile(&self) -> PathBuf {
        self.iterm_support_dir()
            .join("DynamicProfiles/nucleonic.json")
    }

    fn ghostty_configs(&self) -> [PathBuf; 4] {
        let xdg = self.home.join(".config/ghostty");
        let mac = self
            .home
            .join("Library/Application Support/com.mitchellh.ghostty");
        [
            xdg.join("config"),
            xdg.join("config.ghostty"),
            mac.join("config"),
            mac.join("config.ghostty"),
        ]
    }
}

/// One finished step, for the setup summary.
pub(super) struct StepReport {
    pub(super) name: &'static str,
    pub(super) outcome: Result<String, String>,
}

impl StepReport {
    fn new(name: &'static str, outcome: io::Result<String>) -> Self {
        Self {
            name,
            outcome: outcome.map_err(|err| err.to_string()),
        }
    }

    pub(super) fn text(&self) -> String {
        match &self.outcome {
            Ok(text) => text.clone(),
            Err(err) => format!("not done: {err}"),
        }
    }
}

fn write_atomic(path: &Path, content: &[u8], mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("path has no parent directory"))?;
    std::fs::create_dir_all(parent)?;
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = parent.join(format!(".{name}.{}.tmp", std::process::id()));
    let result = std::fs::write(&tmp, content)
        .and_then(|()| std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(mode)))
        .and_then(|()| std::fs::rename(&tmp, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

const LEGACY_HELPER_SHIMS: &[(&str, &str)] = &[
    ("nucleonic-usage", "nucleon-usage"),
    ("nucleonic-titles", "nucleon-titles"),
    ("nucleonic-name", "nucleon-name"),
    ("nucleonic-telemetry", "nucleon-telemetry"),
    ("nucleonic-launch", "nucleon-launch"),
    ("nucleonic-metrics", "nucleon-metrics"),
];

fn is_installed_legacy_helper(content: &str) -> bool {
    if content.contains("generated by `nucleon setup`")
        || content.contains("generated by `nucleonic setup`")
    {
        return true;
    }
    let head: String = content.chars().take(400).collect();
    head.starts_with("#!/usr/bin/env python3") && head.contains("Nucleonic")
}

/// Replace any old `nucleonic-*` helper that we previously installed with a thin
/// shim to its new `nucleon-*` name. Files we did not install are left untouched.
fn migrate_legacy_helpers(paths: &InstallPaths) -> io::Result<()> {
    let bin_dir = paths.bin_dir();
    for (legacy_name, target_name) in LEGACY_HELPER_SHIMS {
        let legacy_path = bin_dir.join(legacy_name);
        let Ok(current) = std::fs::read_to_string(&legacy_path) else {
            continue;
        };
        if !is_installed_legacy_helper(&current) {
            continue;
        }
        let shim = format!(
            "#!/bin/sh\n# Nucleon compatibility shim (generated by `nucleon setup`).\nexec \"$HOME/.local/bin/{target_name}\" \"$@\"\n"
        );
        if current != shim {
            write_atomic(&legacy_path, shim.as_bytes(), 0o755)?;
        }
    }
    Ok(())
}

fn install_helpers(paths: &InstallPaths) -> io::Result<String> {
    for (name, content) in HELPERS {
        write_atomic(&paths.bin_dir().join(name), content.as_bytes(), 0o755)?;
    }
    migrate_legacy_helpers(paths)?;
    write_atomic(&paths.launch_script(), LAUNCH_SCRIPT.as_bytes(), 0o644)?;
    Ok(format!(
        "{} in {}",
        HELPERS.len(),
        paths.bin_dir().display()
    ))
}

fn install_skill(paths: &InstallPaths) -> io::Result<String> {
    let mut targets = vec![paths.home.join(".agents/skills/nucleon/SKILL.md")];
    for (root, rel) in [
        (".claude", ".claude/skills/nucleon/SKILL.md"),
        (".codex", ".codex/skills/nucleon/SKILL.md"),
        (".gemini", ".gemini/config/skills/nucleon/SKILL.md"),
    ] {
        if paths.home.join(root).is_dir() {
            targets.push(paths.home.join(rel));
        }
    }
    for path in &targets {
        write_atomic(path, NUCLEON_SKILL.as_bytes(), 0o644)?;
    }
    Ok(format!("nucleon skill in {} location(s)", targets.len()))
}

fn wire_harness_mcp_and_hooks(paths: &InstallPaths) -> io::Result<String> {
    let mcp = paths.bin_dir().join("nucleon-mcp");
    if !mcp.is_file() {
        return Ok("skipped (nucleon-mcp missing)".into());
    }
    let output = Command::new("python3")
        .arg(&mcp)
        .args(["--install-all", "--home"])
        .arg(&paths.home)
        .stdin(Stdio::null())
        .output()?;
    if output.status.success() {
        let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        Ok(if text.is_empty() {
            "MCP & ambient sibling hooks wired".into()
        } else {
            text
        })
    } else {
        let err = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        Err(io::Error::other(if err.is_empty() {
            "nucleon-mcp --install-all failed".into()
        } else {
            err
        }))
    }
}

fn install_font(paths: &InstallPaths) -> io::Result<String> {
    let path = paths.font_dir().join(ICON_FONT_FILE);
    if std::fs::read(&path).is_ok_and(|current| current == ICON_FONT) {
        return Ok("logo font already installed".into());
    }
    write_atomic(&path, ICON_FONT, 0o644)?;
    if !cfg!(target_os = "macos") {
        let _ = Command::new("fc-cache")
            .arg(paths.font_dir())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    Ok("logo font installed".into())
}

/// Script for `~/.local/bin/nucleon`. `settings` holds the `export` lines chosen in setup.
pub(super) fn render_wrapper(settings: &str, quoted_binary: &str) -> String {
    format!(
        "#!/bin/sh\n\
         # Nucleon launcher (generated by `nucleon setup`).\n\
         # Put personal settings in ~/.config/nucleon/env. Updates keep that file.\n\
         {settings}\
         if [ -r \"$HOME/.local/lib/nucleon/launch.sh\" ]; then\n  \
         . \"$HOME/.local/lib/nucleon/launch.sh\"\n\
         fi\n\
         exec {quoted_binary} \"$@\"\n"
    )
}

/// Install a thin compatibility shim at `~/.local/bin/nucleonic` forwarding to `nucleon`,
/// without clobbering a user-written custom script.
pub(super) fn install_compat_shim(paths: &InstallPaths) -> io::Result<()> {
    let legacy = paths.legacy_wrapper();
    let shim = "#!/bin/sh\n# Nucleon compatibility shim (generated by `nucleon setup`).\nexec \"$HOME/.local/bin/nucleon\" \"$@\"\n";
    if let Ok(current) = std::fs::read_to_string(&legacy) {
        if !current.contains("generated by `nucleon")
            && !current.contains("generated by `nucleonic")
        {
            return Ok(());
        }
    }
    write_atomic(&legacy, shim.as_bytes(), 0o755)
}

/// Move a launcher from before `launch.sh` or from legacy `nucleonic` to `nucleon`,
/// keeping its `export` settings.
fn migrate_wrapper(paths: &InstallPaths) -> io::Result<()> {
    let path = paths.wrapper();
    let legacy = paths.legacy_wrapper();
    let source = if path.is_file() {
        path.clone()
    } else if legacy.is_file() {
        legacy
    } else {
        return Ok(());
    };
    let Ok(current) = std::fs::read_to_string(&source) else {
        return Ok(());
    };
    let is_generated = current.contains("generated by `nucleon setup`")
        || current.contains("generated by `nucleonic setup`");
    if !is_generated {
        return Ok(());
    }
    if source == path && current.contains("nucleon/launch.sh") {
        let _ = install_compat_shim(paths);
        return Ok(());
    }
    let settings: String = current
        .lines()
        .filter(|line| line.starts_with("export "))
        .map(|line| format!("{}\n", line.replace("NUCLEONIC_", "NUCLEON_")))
        .collect();
    let Some(binary) = current
        .lines()
        .find_map(|line| line.strip_prefix("exec ")?.strip_suffix(" \"$@\""))
    else {
        return Ok(());
    };
    write_atomic(&path, render_wrapper(&settings, binary).as_bytes(), 0o755)?;
    let _ = install_compat_shim(paths);
    Ok(())
}

/// iTerm key bindings that send Command shortcuts as the Alt sequences Nucleon listens for.
fn iterm_keyboard_map() -> serde_json::Value {
    const COMMAND: u32 = 0x10_0000;
    const SHIFT: u32 = 0x2_0000;
    const OPTION: u32 = 0x8_0000;
    const NUMPAD: u32 = 0x20_0000;
    const SEND_ESCAPE_SEQUENCE: u32 = 10;
    let mut map = serde_json::Map::new();
    let mut bind = |key: u32, modifiers: u32, text: &str| {
        map.insert(
            format!("0x{key:x}-0x{modifiers:x}"),
            serde_json::json!({ "Action": SEND_ESCAPE_SEQUENCE, "Text": text }),
        );
    };
    for key in "nwkju123456789".chars() {
        bind(key as u32, COMMAND, &key.to_string());
    }
    for key in "DLU".chars() {
        bind(key as u32, COMMAND | SHIFT, &key.to_string());
    }
    bind('\\' as u32, COMMAND, "[92;3u");
    bind('b' as u32, COMMAND, "[92;3u");
    bind(0xf700, COMMAND | NUMPAD, "[1;3A");
    bind(0xf701, COMMAND | NUMPAD, "[1;3B");
    bind(0xf700, OPTION | NUMPAD, "[1;3A");
    bind(0xf701, OPTION | NUMPAD, "[1;3B");
    bind('\\' as u32, OPTION, "[92;3u");
    bind(0x0d, OPTION, "[13;3u");
    bind(0x0d, OPTION | SHIFT, "[13;4u");
    bind(0x1b, OPTION, "[27;3u");
    serde_json::Value::Object(map)
}

fn iterm_profile_json(wrapper: &Path, shell: &str, parent_guid: Option<&str>) -> serde_json::Value {
    let fonts = serde_json::json!({
        "version": 1,
        "entries": [{ "start": 0xF5002, "count": 4, "fontName": "NucleonicIcons-Regular" }],
    })
    .to_string();
    let mut profile = serde_json::json!({
        "Name": "Nucleon",
        "Guid": "nucleon-profile",
        "Custom Command": "Yes",
        "Command": format!("{shell} -lic '{}'", wrapper.display()),
        "Special Font Config": fonts,
        "Option Key Sends": 2,
        "Keyboard Map": iterm_keyboard_map(),
    });
    if let Some(guid) = parent_guid {
        profile["Dynamic Profile Parent GUID"] = guid.into();
    }
    serde_json::json!({ "Profiles": [profile] })
}

fn iterm_default_profile_guid() -> Option<String> {
    let output = Command::new("defaults")
        .args(["read", "com.googlecode.iterm2", "Default Bookmark Guid"])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let guid = String::from_utf8(output.stdout).ok()?.trim().to_owned();
    (output.status.success()
        && !guid.is_empty()
        && guid != "nucleon-profile"
        && guid != "nucleonic-profile")
        .then_some(guid)
}

/// Let iTerm pass right-clicks to applications that use the mouse, unless the user already chose.
fn pass_right_clicks_to_apps() {
    const DOMAIN: &str = "com.googlecode.iterm2";
    const KEY: &str = "ReportRightClick";
    let run = |args: &[&str]| {
        Command::new("defaults")
            .args(args)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    };
    if !run(&["read", DOMAIN, KEY]) && !run(&["write", DOMAIN, KEY, "-bool", "true"]) {
        tracing::warn!("could not turn on right-click reporting in iTerm");
    }
}

/// Add a separate iTerm profile. The user's own profiles do not change.
fn install_iterm_profile(paths: &InstallPaths, parent_guid: Option<&str>) -> io::Result<String> {
    let path = paths.iterm_profile();
    let existing: Option<serde_json::Value> = std::fs::read(&path)
        .or_else(|_| std::fs::read(paths.legacy_iterm_profile()))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    let parent = existing
        .as_ref()
        .and_then(|json| json["Profiles"][0]["Dynamic Profile Parent GUID"].as_str())
        .or(parent_guid);
    let shell = std::env::var("SHELL")
        .ok()
        .filter(|shell| shell.ends_with("/zsh") || shell.ends_with("/bash"))
        .unwrap_or_else(|| "/bin/zsh".into());
    let profile = iterm_profile_json(&paths.wrapper(), &shell, parent);
    if existing.as_ref() != Some(&profile) || !path.is_file() {
        let text = serde_json::to_string_pretty(&profile).map_err(io::Error::other)?;
        write_atomic(&path, text.as_bytes(), 0o644)?;
    }
    Ok("run nucleon, choose Always Allow, then start it again for logos and shortcuts".into())
}

fn map_ghostty_font(paths: &InstallPaths, backup: impl Fn(&Path) -> PathBuf) -> io::Result<String> {
    let configs = paths.ghostty_configs();
    let texts: Vec<(&PathBuf, String)> = configs
        .iter()
        .filter_map(|path| Some((path, std::fs::read_to_string(path).ok()?)))
        .collect();
    if texts.iter().any(|(_, text)| {
        text.lines().any(|line| {
            line.trim_start().starts_with("font-codepoint-map") && line.contains("U+F5002")
        })
    }) {
        return Ok("Ghostty already maps the logos".into());
    }
    let (path, mut text) = match texts.into_iter().next() {
        Some((path, text)) => {
            std::fs::copy(path, backup(path))?;
            (path.clone(), text)
        }
        None => (configs[0].clone(), String::new()),
    };
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str("\n# Provider logos for Nucleon\n");
    text.push_str(GHOSTTY_MAP);
    text.push('\n');
    let target = std::fs::canonicalize(&path).unwrap_or(path);
    write_atomic(&target, text.as_bytes(), 0o644)?;
    Ok("logos added to the Ghostty config (restart Ghostty)".into())
}

fn agent_targets(
    claude: bool,
    codex: bool,
    antigravity: bool,
    opencode: bool,
) -> Vec<(&'static str, IntegrationTarget)> {
    [
        (claude, "claude", IntegrationTarget::Claude),
        (codex, "codex", IntegrationTarget::Codex),
        (
            antigravity,
            "antigravity",
            IntegrationTarget::AntigravityCli,
        ),
        (opencode, "opencode", IntegrationTarget::Opencode),
    ]
    .into_iter()
    .filter_map(|(found, name, target)| found.then_some((name, target)))
    .collect()
}

/// Install every part around the binary. One failed step does not stop the others.
pub(super) fn install_all(
    paths: &InstallPaths,
    detected: (bool, bool, bool, bool),
    ghostty_installed: bool,
    backup: impl Fn(&Path) -> PathBuf,
) -> Vec<StepReport> {
    let mut steps = vec![
        StepReport::new("helpers", install_helpers(paths)),
        StepReport::new("skill", install_skill(paths)),
        StepReport::new("harnesses", wire_harness_mcp_and_hooks(paths)),
        StepReport::new("logos", install_font(paths)),
    ];
    if paths.iterm_support_dir().is_dir() {
        let guid = iterm_default_profile_guid();
        pass_right_clicks_to_apps();
        steps.push(StepReport::new(
            "iTerm",
            install_iterm_profile(paths, guid.as_deref()),
        ));
    }
    if ghostty_installed {
        steps.push(StepReport::new("Ghostty", map_ghostty_font(paths, backup)));
    }
    let (claude, codex, antigravity, opencode) = detected;
    for (name, target) in agent_targets(claude, codex, antigravity, opencode) {
        steps.push(StepReport::new(
            name,
            crate::integration::install_target(target)
                .map(|_| "session titles connected".to_owned()),
        ));
    }
    steps
}

/// Bring an existing installation up to date with this binary. Does not touch config.toml.
pub(super) fn refresh(paths: &InstallPaths) -> Vec<StepReport> {
    let mut steps = vec![
        StepReport::new("helpers", install_helpers(paths)),
        StepReport::new("skill", install_skill(paths)),
        StepReport::new("harnesses", wire_harness_mcp_and_hooks(paths)),
        StepReport::new("logos", install_font(paths)),
        StepReport::new(
            "launcher",
            migrate_wrapper(paths).map(|()| "up to date".to_owned()),
        ),
    ];
    if paths.iterm_profile().is_file() || paths.legacy_iterm_profile().is_file() {
        steps.push(StepReport::new("iTerm", install_iterm_profile(paths, None)));
    }
    for status in crate::integration::installed_integration_statuses() {
        if status.state == IntegrationStatusKind::Outdated {
            steps.push(StepReport::new(
                "integration",
                crate::integration::install_target(status.target).map(|_| {
                    format!(
                        "{} updated",
                        crate::integration::integration_target_label(status.target)
                    )
                }),
            ));
        }
    }
    steps
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_home(name: &str) -> InstallPaths {
        let home =
            std::env::temp_dir().join(format!("nucleon-install-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        InstallPaths::new(home)
    }

    #[test]
    fn helpers_skill_and_font_install_from_the_binary() {
        use std::os::unix::fs::PermissionsExt;
        let paths = temp_home("helpers");
        install_helpers(&paths).unwrap();
        install_skill(&paths).unwrap();
        install_font(&paths).unwrap();
        for (name, content) in HELPERS {
            let path = paths.bin_dir().join(name);
            assert_eq!(std::fs::read_to_string(&path).unwrap(), *content);
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o755);
        }
        assert!(paths.launch_script().is_file());
        assert_eq!(
            std::fs::read_to_string(paths.home.join(".agents/skills/nucleon/SKILL.md")).unwrap(),
            NUCLEON_SKILL
        );
        assert_eq!(
            std::fs::read(paths.font_dir().join(ICON_FONT_FILE)).unwrap(),
            ICON_FONT
        );
        let _ = std::fs::remove_dir_all(&paths.home);
    }

    #[test]
    fn legacy_nucleonic_helpers_become_shims_while_custom_files_stay_untouched() {
        use std::os::unix::fs::PermissionsExt;
        let paths = temp_home("legacy-helpers");
        std::fs::create_dir_all(paths.bin_dir()).unwrap();

        // Simulate old helpers installed by `nucleonic setup`
        std::fs::write(
            paths.bin_dir().join("nucleonic-launch"),
            "#!/usr/bin/env python3\n\"\"\"Nucleonic multi-host session launcher popup.\"\"\"\n",
        )
        .unwrap();
        std::fs::write(
            paths.bin_dir().join("nucleonic-telemetry"),
            "#!/usr/bin/env python3\n\"\"\"Nucleonic Telemetry: calm dashboard.\"\"\"\n",
        )
        .unwrap();
        // Simulate a user-written custom script we did NOT install
        let custom = "#!/bin/sh\necho my custom helper\n";
        std::fs::write(paths.bin_dir().join("nucleonic-usage"), custom).unwrap();

        install_helpers(&paths).unwrap();

        let launch_shim =
            std::fs::read_to_string(paths.bin_dir().join("nucleonic-launch")).unwrap();
        assert!(launch_shim.contains("exec \"$HOME/.local/bin/nucleon-launch\" \"$@\""));
        assert_eq!(
            std::fs::metadata(paths.bin_dir().join("nucleonic-launch"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o755
        );

        let telem_shim =
            std::fs::read_to_string(paths.bin_dir().join("nucleonic-telemetry")).unwrap();
        assert!(telem_shim.contains("exec \"$HOME/.local/bin/nucleon-telemetry\" \"$@\""));

        // Custom file untouched!
        assert_eq!(
            std::fs::read_to_string(paths.bin_dir().join("nucleonic-usage")).unwrap(),
            custom
        );

        // Missing legacy helper is not created unnecessarily!
        assert!(!paths.bin_dir().join("nucleonic-metrics").exists());

        // Idempotent on second run
        install_helpers(&paths).unwrap();
        assert_eq!(
            std::fs::read_to_string(paths.bin_dir().join("nucleonic-launch")).unwrap(),
            launch_shim
        );
        let _ = std::fs::remove_dir_all(&paths.home);
    }

    #[test]
    fn old_nucleonic_launcher_migrates_to_nucleon_with_compat_shim() {
        let paths = temp_home("wrapper");
        std::fs::create_dir_all(paths.bin_dir()).unwrap();
        std::fs::write(
            paths.legacy_wrapper(),
            "#!/bin/sh\n# Nucleonic launcher wrapper (generated by `nucleonic setup`)\nexport NUCLEONIC_AGENT_FIRST_SIDEBAR=1\nif true; then\n  export X=1\nfi\nexec '/a b/herdr' \"$@\"\n",
        )
        .unwrap();
        migrate_wrapper(&paths).unwrap();
        let text = std::fs::read_to_string(paths.wrapper()).unwrap();
        assert!(text.contains("export NUCLEON_AGENT_FIRST_SIDEBAR=1\n"));
        assert!(text.contains("nucleon/launch.sh"));
        assert!(text.contains("exec '/a b/herdr' \"$@\"\n"));
        let shim = std::fs::read_to_string(paths.legacy_wrapper()).unwrap();
        assert!(shim.contains("exec \"$HOME/.local/bin/nucleon\" \"$@\""));
        migrate_wrapper(&paths).unwrap();
        assert_eq!(std::fs::read_to_string(paths.wrapper()).unwrap(), text);

        // A launcher the user wrote is left alone.
        std::fs::write(paths.wrapper(), "#!/bin/sh\nexec mine \"$@\"\n").unwrap();
        migrate_wrapper(&paths).unwrap();
        assert!(!std::fs::read_to_string(paths.wrapper())
            .unwrap()
            .contains("launch.sh"));
        let _ = std::fs::remove_dir_all(&paths.home);
    }

    #[test]
    fn iterm_profile_is_separate_and_keeps_its_parent() {
        let paths = temp_home("iterm");
        install_iterm_profile(&paths, Some("first")).unwrap();
        install_iterm_profile(&paths, Some("second")).unwrap();
        let json: serde_json::Value =
            serde_json::from_slice(&std::fs::read(paths.iterm_profile()).unwrap()).unwrap();
        let profile = &json["Profiles"][0];
        assert_eq!(profile["Name"], "Nucleon");
        assert_eq!(profile["Dynamic Profile Parent GUID"], "first");
        assert_eq!(profile["Keyboard Map"]["0x6e-0x100000"]["Text"], "n");
        assert_eq!(profile["Keyboard Map"]["0xf700-0x280000"]["Text"], "[1;3A");
        let fonts: serde_json::Value =
            serde_json::from_str(profile["Special Font Config"].as_str().unwrap()).unwrap();
        assert_eq!(fonts["entries"][0]["start"], 0xF5002);
        let _ = std::fs::remove_dir_all(&paths.home);
    }

    #[test]
    fn ghostty_mapping_is_added_once_with_a_backup() {
        let paths = temp_home("ghostty");
        let config = paths.ghostty_configs()[0].clone();
        std::fs::create_dir_all(config.parent().unwrap()).unwrap();
        std::fs::write(&config, "font-size = 13").unwrap();
        let backup = |path: &Path| path.with_extension("bak");
        map_ghostty_font(&paths, backup).unwrap();
        let text = std::fs::read_to_string(&config).unwrap();
        assert!(text.starts_with("font-size = 13\n"));
        assert_eq!(text.matches(GHOSTTY_MAP).count(), 1);
        assert_eq!(
            std::fs::read_to_string(config.with_extension("bak")).unwrap(),
            "font-size = 13"
        );
        map_ghostty_font(&paths, backup).unwrap();
        assert_eq!(std::fs::read_to_string(&config).unwrap(), text);
        let _ = std::fs::remove_dir_all(&paths.home);
    }
}
