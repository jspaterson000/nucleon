---
name: nucleon
description: >-
  Inspect, coordinate with, and steer sibling panes and multi-harness workers inside
  Nucleon (Antigravity, Codex, OpenCode/DeepSeek, Claude Code). Use whenever another
  pane is open beside you, when asked to check/review/steer a sibling session, or
  when orchestrating parallel workers across harnesses.
---

# Nucleon Multi-Harness & Sibling Pane Coordination

When running inside a Nucleon terminal pane (`$HERDR_PANE_ID`), you can see and
coordinate directly with sibling panes in your tab and with other live sessions
across harnesses (Antigravity, Codex, OpenCode / DeepSeek, Claude Code, shells).

## 1. Preferred Interface: `nucleon` MCP Tools

Use the `nucleon` MCP server tools directly whenever available:

| Tool | Purpose |
| :--- | :--- |
| `list_siblings` | List every pane in your current tab (highlights split origin & peer target). |
| `list_sessions` | List active sessions across tabs/workspaces with live status and titles. |
| `read_pane` | Read the live terminal buffer of a sibling or worker pane (`lines`, `pane_id`). |
| `send_to_pane` | Send text/prompt to another pane (`enter: true` submits). |
| `wait_for_pane` | Wait until a pane finishes working (`idle`, `blocked`, `exited`, or pattern). |
| `respond_to_blocker` | Inspect or answer an interactive approval/question prompt in another pane. |
| `spawn_harness` | Open a new split or tab running a chosen harness (`codex`, `agy`, `opencode`, `deepseek`, `claude`, `shell`). |
| `orch_roster` | Check available harnesses, active orchestrators, and workspace privacy policy. |
| `orch_set_role` | Mark a pane as `orchestrator`, `worker`, or clear its role. |
| `orch_spawn_worker` | Spawn a visible worker pane for a sub-task (writes long briefs cleanly to `~/.local/state/nucleon/orch/`). |
| `orch_wait_workers` | Wait for one or more workers to finish, block, or exit. |
| `orch_report_result` | (Worker) Write your structured summary and notify your orchestrator pane. |
| `orch_close_worker` | Close a completed worker pane cleanly. |

## 2. Sibling Pane Workflow (Split-Screen Pair)

1. If you see a sibling pane in your context (or `$NUCLEON_PEER_TARGET` / `$HERDR_SPLIT_ORIGIN_PANE_ID` is set), call `list_siblings` or `read_pane` to inspect its current state before acting.
2. Give concise, high-signal instructions via `send_to_pane` (never flood another pane while it is mid-turn unless interrupting intentionally).
3. Use `wait_for_pane` instead of busy-polling in loops.
4. If a sibling pane blocks on a destructive or sensitive approval, surface it to the user rather than blindly auto-approving.

## 3. Multi-Harness Orchestrator Workflow

1. Call `orch_roster` first to see installed harnesses and any restricted-path privacy rules for the current workspace.
2. Spawn focused, non-overlapping workers with `orch_spawn_worker` (give each worker a clear `task`, `brief`, and `harness`).
3. Wait with `orch_wait_workers`, read their results (or `read_pane`), verify/integrate changes in your own workspace, and close finished workers with `orch_close_worker`.
4. If you are a worker (`$NUCLEON_ORCH_ROLE=worker`, `$NUCLEON_ORCH_PARENT=<pane>`), complete your scoped task and call `orch_report_result` when done.

## 4. CLI Fallback (When MCP Is Unavailable)

If MCP tools are not loaded in your current session, use the Nucleon CLI directly:

```bash
nucleon pane siblings --json
nucleon agent read <pane_id> --lines 120
nucleon agent steer <pane_id> "<instruction>"
```

## 5. Safety & Privacy

- Always respect workspace privacy policies (`~/.config/nucleon/policy.json` / `NUCLEON_RESTRICTED_PATHS`): never send restricted workspace code or context to external providers blocked by policy.
- Never kill the Nucleon server (`server stop`) from inside an agent pane.
