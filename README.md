<div align="center">

# NUCLEON

### GUI-grade design & agent intelligence. Bare-metal Rust speed. Zero Electron.

**Inbox-zero triage · Hash-verified Orchestrator Mode · Moment-by-moment usage & all-model telemetry · Pure-black native terminal.**

*An opinionated upgrade to [Herdr](https://github.com/herdrdev/herdr) (Apache-2.0) — upstream owns the runtime, Nucleon owns the cockpit.*

<br/>

![Nucleon Pure-Black Agent Cockpit](assets/nucleon-hero.png)

</div>

```bash
curl -fsSL https://github.com/jspaterson000/nucleon/releases/latest/download/install.sh | sh
```

Works on macOS (Apple Silicon & Intel) and Linux (ARM64 & x86-64). Single native Rust binary. Runs every coding agent you already pay for — **Claude Code, Codex, Gemini / Antigravity, OpenCode, DeepSeek, Cursor**, and plain shells — locally and over SSH.

---

## Don't Trade Bare-Metal Speed for Modern Features

Developers have been moving out of the terminal into heavy Electron shells and bloated desktop GUIs just to get the features modern AI workflows demand: clean session triage, live quota tracking, multi-agent orchestration, visual clarity, and real session lifecycle management.

**You shouldn't have to give up native terminal speed, keyboard velocity, or SSH to get a world-class interface.**

Nucleon brings the full design craft and intelligence of a dedicated AI workstation directly into your native terminal — pure `#000000` obsidian aesthetics, instant 0ms navigation close to the machine, and zero browser runtime overhead.

---

## Why Upgrade from Stock Herdr (or Leave Electron Behind)?

Stock [Herdr](https://github.com/herdrdev/herdr) gives you a rock-solid, fast Rust multiplexer with SSH machines. **Nucleon transforms that foundation into a complete agent operating environment:**

| Capability | Electron / GUI Wrappers | Stock Herdr / Multiplexers | **Nucleon** |
|---|---|---|---|
| **Runtime & feel** | Heavy Chromium / Electron RAM & lag | Native Rust | **Bare-metal native Rust — instant, zero padding, full SSH** |
| **Session triage** | Basic tab/workspace lists | Workspace tree; `done` clears on focus | **`Now / Next / Later` inbox, sticky `done`, `seen`, `background`, live `testing` & Braille spinners** |
| **Session lifecycle** | Often leaves orphan child processes | Manual pane/workspace teardown | **Clean session close (kills full spawned process tree safely), pinned notes, live focus cards & merged split rows** |
| **Multi-agent orchestration** | Locked to one IDE or blind YOLO | Hooks & API primitives | **Orchestrator Mode (`⌥⇧S`) — boss/worker splits, sub-second wakeups, hash-verified approvals & hard `reserved_for_user` guards** |
| **Usage & quota intelligence** | Vendor-locked billing meters | None | **Live moment-by-moment sidebar bars with 7-day pacing ticks (`│`), scoped model caps (`┃`), & hover pace readouts** |
| **All-model telemetry** | None or single-vendor | None | **Fullscreen 24-bit Braille dashboard (`⌘U`) — stacked token velocity, hit-time forecasts, rhythm heatmaps & model rankings** |
| **Design & density** | Chrome-heavy cards & modals | Classic TUI | **Pure-black Linear/Omarchy aesthetic, 7-col Icon Dock Rail (`⌘\`), `⌥Q` Quick Ask modal, & interactive `nucleon setup`** |

*Nucleon is an independent Apache-2.0 fork of [Herdr](https://github.com/herdrdev/herdr). All upstream SSH, split layouts, copy mode, and plugin capabilities continue to work out of the box.*

---

## Everything You Moved to a GUI For — Native in Your Terminal

### Inbox-Zero Triage & Complete Session Management
- **Named Virtual Desks (`⌘1..9` / `Ctrl+1..9`, `⌥[ / ⌥]`)** — separate `Work` and `Personal` (up to 9 named desks) without closing a single background session. Switching to an empty desk hides other desks' panes behind a calm obsidian canvas and auto-assigns new sessions to the active desk.
- **`Now / Next / Later` lanes** — keep urgent and active work right in front of you while parking low-priority threads into compact 1-line `Later` rows (`⌘⇧L` / `⌘⇧U`).
- **Sticky `done` & `seen` states** — glancing at a finished agent no longer erases its green checkmark. Read the output, mark it handled (`⌘⇧D`), or let it settle cleanly into `seen` / `background`.
- **Live `testing` detection & animated Braille spinners** — know at a glance whether an agent is thinking, actively running your test suite (amber `testing`), finished (`done`), or blocked (`needs me`).
- **Pinned notes & live focus cards** — every session shows a crisp 1-line live summary (`› …`) of what it's doing right now; right-click → **Add note** to pin a persistent note (`↳ …`). Hover either line for the full wrapped card.
- **Merged split-pane sessions** — pair Claude with Codex or a test runner in a split tab; Nucleon represents the entire split as one calm sidebar row carrying every provider logo and surfacing whichever pane needs attention.
- **Real session removal & process cleanup** — closing a session actually tears down the pane's entire spawned tree (test runners, tool subshells, MCP helpers) without ever touching detached Nucleon servers or sibling sessions.
- **One-chord sweep (`⌘J`)** — jump directly to the top `needs me` or `done` session across Mac and remote Linux hosts; press `⌘J` again when caught up to **bounce straight back** to where you were working.

### Orchestrator Mode — Autonomous Approvals Without YOLO
Stop choosing between babysitting 40 routine `cargo test` prompts and running `--dangerously-skip-permissions`.

Nucleon's built-in MCP server (`contrib/nucleon-mcp`) and sub-second Unix-socket watcher let one **orchestrator** pane supervise workers across any mix of harnesses (Antigravity / Gemini, Claude Code, Codex, OpenCode):

1. **Two-step live-dialog `prompt_hash` verification** — the boss calls `read_blocker`, inspects the full dialog, and passes its SHA-256 `prompt_hash` to `respond_to_blocker`. Nucleon re-reads and re-hashes the active dialog immediately before sending a single `Enter`; if the dialog changed, approval aborts.
2. **One-time only, fail-closed** — permanent options (`Yes, and don't ask again` / `Always allow`) can never be selected. Truncated, off-screen, or ambiguous dialog boundaries fail closed (`prompt_not_fully_visible` / `prompt_start_ambiguous`) and escalate to you.
3. **Two-tier human-in-the-loop boundary** — spending money, sign-in/credentials, sending messages as you, folder/hook trust, irreversible deletes/overwrites (`rm -rf` outside safe build dirs, `git push --force`, `DROP TABLE`), and disabling safety controls are always reserved for you (`Now #1` via `⌘J`). Production releases, protected-branch pushes, and sign-off guards are also blocked for self-claimed roles — and can only be decided by a boss you explicitly assigned from the menu after it checks `impact` (`security`, `cost`, `customers`).
4. **Sub-second event wakeups** — direct Unix socket RPC (`~1ms`) and event-driven watcher notifications wake the boss in `<500ms` when any worker blocks, finishes, or errors.

### Moment-by-Moment Usage Intelligence & All-Model Telemetry (`⌘U`)
Know exactly where you stand across **every provider, account, model, and machine** — refreshed continuously in the sidebar and one keystroke away in fullscreen.

<div align="center">

![Nucleon Fullscreen All-Model Braille Telemetry](assets/nucleon-telemetry.png)

</div>

- **7-Day Pacing Ticks (`│`)** — every weekly sidebar bar marks where *right now* sits in the reset window. Bar left of `│` = under pace; bar past `│` = burning hot. Hover any usage row for an instant live readout (`│ 52% wk · 14% under`).
- **Per-Model Scoped Caps (`┃`)** — lavender tick overlays model-specific limits directly onto the account row with zero extra clutter.
- **Fullscreen 24-bit Braille Telemetry (`⌘U` or click `usage`)** — stacked provider-tinted Braille velocity curves, hit-time forecasts, timeframe-adaptive rhythm views (`24h` hourly pulse, `7d` week rhythm matrix with daily totals, `30d` daily pulse, `all` streak calendar), and ranked model usage across **Claude Code, Codex, Gemini / Antigravity, DeepSeek, OpenCode, OpenRouter, and local models**. Reads local Claude Code, Codex, and OpenCode logs automatically out of the box.

### Pure-Black Design Craft & Multi-Host Workflows
- **Obsidian colour discipline** — pure `#000000` canvas where colour belongs strictly to provider brands and actionable signals (coral = `needs me`, amber = `testing`, sage = `done`).
- **7-col Icon Dock Rail (`⌘\` / `⌘B`)** — collapse the sidebar into a crisp icon dock with brand logos, live status dots/spinners, telemetry trigger, and compact machine indicators.
- **Instant Quick Ask (`⌥Q`)** — pop open a floating sidekick modal without losing your place or spinning up another session.
- **Multi-host over SSH + sleeping cloud workers** — run local Mac and remote Linux workstations side by side, with wake-on-demand remote GPU/build hosts (`sleeping ○`) and zero-downtime `live-handoff` upgrades that keep every live pane intact.

---

## Quick Start

```bash
curl -fsSL https://github.com/jspaterson000/nucleon/releases/latest/download/install.sh | sh
```

The installer verifies the SHA-256 checksum, installs the binary, and launches the interactive pure-black `nucleon setup` wizard, which:

- detects installed CLIs (**Claude Code, Codex, Antigravity, OpenCode**) and wires status/title hooks without clobbering existing settings
- configures live quota tracking for Claude Code, Codex, Antigravity, and custom drop-ins
- installs the crisp provider logo font for Ghostty and iTerm2
- installs the `nucleon` MCP server, `SKILL.md`, and ambient sibling-pane hooks so your agents can coordinate immediately

### Start Nucleon

| Terminal | How to start |
|---|---|
| **Ghostty** | Restart Ghostty once after setup, then run `nucleon`. Add the `Cmd` keybinds below for 1-chord triage. |
| **iTerm2** | Run `nucleon`. Accept the **Nucleon** profile prompt (**Always Allow**) for logos, `Cmd`/Option shortcuts, and right-click menus. |
| **Other terminals** | Run `nucleon` directly — crisp Unicode symbols replace the custom logo font automatically. |

### Update

Nucleon notifies you when a new build lands on `main`. Update in place with:

```bash
nucleon update
```

Updates the binary, helpers, logos, MCP server, and skill while preserving your `config.toml` and `~/.config/nucleon/env`.

### Build from Source

Requires Rust and Zig 0.16.

```bash
git clone https://github.com/jspaterson000/nucleon
cd nucleon
./contrib/install.sh --from-source
```

---

## Keyboard Velocity

| Shortcut | Action |
|---|---|
| `Cmd+J` / `Alt+J` | Jump to top `needs me` / `done` session — press again to bounce back |
| `Cmd+Shift+D` / `Alt+Shift+D` | Mark focused session handled & auto-advance |
| `Cmd+Shift+L` / `Alt+Shift+L` | Move to / toggle `Later` lane |
| `Cmd+Shift+U` / `Alt+Shift+U` | Move to / toggle `Next` lane |
| `Cmd+1..9` / `Ctrl+1..9` | Switch between named Virtual Desks `1`–`9` (e.g. `Work`, `Personal`) |
| `Option+[` / `Option+]` | Cycle previous / next Virtual Desk |
| `Option+1..9` / `Alt+1..9` | Direct jump to visible sidebar slot `1`–`9` in the active desk |
| `Option+↑/↓` | Walk triaged sessions smoothly across all machines |
| `Cmd+K` / `Alt+K` | Fuzzy session navigator across all hosts |
| `Cmd+\` or `Cmd+B` | Toggle 7-col Icon Dock Rail |
| `Cmd+U` / `Alt+U` | Open fullscreen all-model Braille Telemetry (or click `usage`) |
| `Option+Q` | Open instant Quick Ask floating modal |
| `Option+Shift+P` | Open new independent pane (shell or agent) |
| `Option+Shift+S` | Split & Steer a sibling worker pane (Orchestrator Mode) |
| `Cmd+N` / `Alt+N` | Open repo / worktree / remote-host session launcher |
| `Prefix+?` (or `?` footer) | Open searchable shortcuts & commands help |

<details>
<summary>Ghostty keybindings &amp; personal environment overrides</summary>

Add to `~/.config/ghostty/config`:

```ini
macos-option-as-alt = true
keybind = super+j=esc:j
keybind = super+k=esc:k
keybind = super+n=esc:n
keybind = super+u=esc:u
keybind = super+w=esc:w
keybind = super+backslash=csi:92;3u
keybind = super+b=csi:92;3u
keybind = super+shift+d=esc:D
keybind = super+shift+l=esc:L
keybind = super+shift+u=esc:U
keybind = super+arrow_up=csi:1;3A
keybind = super+arrow_down=csi:1;3B
keybind = super+1=csi:49;5u
keybind = super+2=csi:50;5u
keybind = super+3=csi:51;5u
keybind = super+4=csi:52;5u
keybind = super+5=csi:53;5u
keybind = super+6=csi:54;5u
keybind = super+7=csi:55;5u
keybind = super+8=csi:56;5u
keybind = super+9=csi:57;5u
```

Personal overrides live in `~/.config/nucleon/env` (never overwritten by `nucleon update`):

```bash
NUCLEON_USAGE_COLORS='claude=#6db08d'   # override usage bar colours
NUCLEON_CUSTOM_ICONS=1                  # force custom icon font in another terminal
NUCLEON_KEEP_ITERM_PROFILE=1            # leave iTerm profile untouched
```

Setup helpers:

```bash
nucleon setup                 # re-open interactive setup
nucleon setup --defaults      # non-interactive defaults
nucleon setup --refresh       # refresh helpers, MCP, skill, logos & hooks; keep config
nucleon integration status    # inspect connected coding-agent hooks
```

</details>

---

## Provider-Agnostic Usage Protocol & Multi-Host

Point `NUCLEON_USAGE_COMMAND` to any executable outputting JSON, or drop `*.json` snapshots into `~/.cache/nucleon/usage.d/` (`nucleon-usage --sample cursor`).

Built-in collectors (`contrib/nucleon-usage`) automatically gather live quota windows for **Codex CLI** (`codex app-server`), **Claude Code** (chained `statusLine` hook, single or multi-account), and **Antigravity / Gemini** (`agy -p /quota`, zero turns/tokens), while `contrib/nucleon-telemetry` aggregates token history across Claude Code, Codex, Gemini, DeepSeek, and OpenCode.

For on-demand remote SSH workstations and sleeping GPU/build workers, see [`contrib/remote-workers.md`](./contrib/remote-workers.md).  
For Orchestrator Mode tools, workflows, and agent integration, see [`contrib/skills/nucleon/SKILL.md`](./contrib/skills/nucleon/SKILL.md).

<details>
<summary>Collector JSON schema &amp; environment variables</summary>

```json
{
  "accounts": [
    {
      "provider": "claude",
      "tag": "",
      "icon": "◆",
      "color": "#da7756",
      "status": "ok",
      "checked_at": 1760000000,
      "windows": [
        { "minutes": 300, "used_percent": 31.0, "resets_at": 1760010800 },
        { "minutes": 10080, "used_percent": 48.0, "resets_at": 1760400000 }
      ]
    }
  ]
}
```

- `NUCLEON_AGENT_FIRST_SIDEBAR=1` — enable the triage sidebar, icon dock rail, and machines bar.
- `NUCLEON_USAGE_COMMAND=/path/to/collector` — command producing usage snapshot JSON.
- `NUCLEON_USAGE_PROVIDERS=claude,codex,antigravity` — optional comma-separated provider allowlist.
- `NUCLEON_CUSTOM_ICONS=1` — render provider brand glyphs from `Nucleonic Icons`.
- `NUCLEON_NAME_LLM=1` — opt in to LLM session titling (default: `0`, 100% local extraction).
- `NUCLEON_SLEEPING_HOSTS=gpu-01` — labels of on-demand remote hosts rendered as `sleeping ○`.
- `NUCLEON_DEV_ROOT=dev` — folder relative to `$HOME` mirrored across remote hosts by `nucleon-launch`.
- `NUCLEON_RESTRICTED_PATHS=client-a,client-b` — block external providers from accessing sensitive paths.

</details>

---

## License & Upstream Attribution

Nucleon is an independent, Apache-2.0-licensed derivative fork of [**Herdr**](https://github.com/herdrdev/herdr) (based on `v0.9.5`). It is not affiliated with or endorsed by Herdr, Anthropic, OpenAI, Google, DeepSeek, or Cursor.

Per Apache-2.0 §4(b), modified and added files are documented in [`NOTICE`](./NOTICE). All upstream Herdr code remains copyright of the Herdr authors and contributors; see [`LICENSE`](./LICENSE) and [`SPONSORS.md`](./SPONSORS.md).
