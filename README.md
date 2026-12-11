# ferrite-mcp

> **Copyright Daron Popov. All rights reserved.**  
> This source is viewable for reference only.  
> No license is granted for use, copying, modification, redistribution, sublicensing, or commercial use without prior written permission.

`ferrite-mcp` is a local stdio MCP server plus shell runtime. It is aimed at coding agents that need direct access to the machine they are running on: files, builds, git, background jobs, hardware/EDA tools, profiling, and project-specific automation.

It is not a cloud service and not a language-model wrapper. The core design is:

- `shell-mcp`: MCP server and tool surface
- `shell-bin`: `ferrite` CLI entrypoint
- `ferrite-projections`: persistent projection registry and managed GH.io viewer
- `shell-runtime`, `shell-parser`, `shell-lexer`, `shell-core`, `shell-hooks`, `shell-tui`: local shell/runtime support

## Persistent projections

The Linux projection distribution includes Ferrite, a pinned native GH.io
Projections component with embedded browser assets, and its license notices.
Keep the files together and put that directory on PATH. The viewer uses a
system browser. Extraction runs in a Git checkout and uses system Git and
the project's own extractor and toolchain.

```sh
ferrite runtime start
ferrite projections register /path/to/project manifest-id --authorize
ferrite projections refresh PROJECTION_ID
ferrite projections show PROJECTION_ID
```

Copy the stable ID from registration and open the JSON response's `url` in a
browser. Registration without `--authorize` discovers definitions without
granting execution. Review the project before authorizing its extractor. A
change to a manifest or declared extractor source requires authorization again.

| Command | Result |
| --- | --- |
| `ferrite runtime start\|status\|stop` | Start, query or stop the user runtime. |
| `ferrite canvas` | Discover the viewer's root page. |
| `ferrite projections register ROOT [MANIFEST] [--authorize]` | Register one manifest by upstream ID or discover all compatible manifests under the root. |
| `ferrite projections list` | Return registered metadata. |
| `ferrite projections get ID` | Return metadata and the last successful upstream graph. |
| `ferrite projections status ID` | Return metadata, generation and attempt status. |
| `ferrite projections refresh ID` | Execute an authorized extractor and publish the next successful generation. Inspect `status` and `diagnostic` in the result. |
| `ferrite projections show ID` | Open or reuse the named viewer and return its URL. |
| `ferrite projections remove ID` | Unregister the projection and discard its graph. |

With `ferrite --mcp`, the corresponding tools are `projection_register`
(`root`, optional `manifest`), `projection_list` (no arguments), and
`projection_get`, `projection_status`, `projection_refresh`,
`projection_show`, and `projection_remove` (each takes `id`). Results
include `structuredContent.projection`. Use the CLI to grant extractor
authorization. Disconnecting MCP leaves the runtime and browser viewer active.

### Reactive updates and shared canvas

`ferrite projections watch ID` enables project-local dependency watching.
Use `unwatch` to disable it, and `refresh-async` to queue a manual attempt.
`history ID`, `generation ID GENERATION`, `pin ID GENERATION`, and
`compare ID FROM TO` inspect retained generations. For example:

```sh
ferrite projections query PROJECTION_ID '{"action":"outgoing","entity":"stable-entity-id"}'
ferrite projections events
ferrite projections canvas-state PROJECTION_ID
ferrite projections canvas-edit PROJECTION_ID 0 '{"action":"select","entities":["stable-entity-id"]}'
```

Pass the returned epoch and sequence to `events EPOCH AFTER` to continue
reading. Use the current canvas revision when editing. The corresponding
MCP tools are `projection_watch`, `projection_history`,
`projection_generation`, `projection_compare`, `projection_query`,
`projection_events`, `projection_canvas_state` and
`projection_canvas_edit`. The existing refresh tool accepts `wait: false`.
A graph whose normalized payload is unchanged keeps its structural generation.

### Build a projection distribution

Build-time requirements include Git, Rust and Node.js 26.12.1 or newer.
From the Ferrite checkout, build the pinned upstream assets and package
into a new directory.

```sh
git clone --branch ferrite-managed-viewer https://github.com/DaronPopov/projections.git ../projections-src
git -C ../projections-src checkout --detach 53dbc50462ca8a62bae929ca22c6091a79541e0d
(cd ../projections-src && npm ci && npm run tools -- build packages/host/inspector)
cargo run --locked -p xtask -- package-projections ../projections-src target/ferrite-dist
export PATH="$PWD/target/ferrite-dist:$PATH"
```

To package a companion already built from that clean checkout, pass
`--prepared-viewer` to xtask. The package checks the reported revision.

Node.js, the Rust toolchain, c.infer.llm, and a global Projections CLI are
build or project dependencies only. The projection runtime currently targets
Linux. See [architecture and limits](ARCHITECTURE.md#persistent-projections).

## Current State

The current system is a generic MCP server.

- No `fercuda` attachment remains.
- The deleted `ferrite-notify` crate is no longer part of the workspace.
- Request handling is selectively parallelized:
  - read-only MCP tool calls can run concurrently
  - stateful or conflicting operations remain serialized
  - stdout response emission stays single-owner and ordered by completion
- Shared server state is split internally:
  - `cwd` behind an `RwLock`
  - `config` behind an `RwLock`
  - session `notes` behind a separate `Mutex`

That means the server can overlap safe inspection/probe calls without allowing races in git, filesystem mutation, job control, or hardware control paths.

## Workspace

Current workspace members:

- `crates/shell-core`
- `crates/shell-lexer`
- `crates/shell-parser`
- `crates/shell-runtime`
- `crates/shell-hooks`
- `crates/shell-tui`
- `crates/shell-mcp`
- `crates/shell-bin`
- `crates/xtask`

The crate boundaries are part of the design, not just folder organization. See
[ARCHITECTURE.md](ARCHITECTURE.md) and run `./scripts/check-boundaries.sh`
before moving functionality between layers.

For agent configuration, copy or reference [PROMPT.md](PROMPT.md) in Codex,
Claude Code, or other MCP-capable coding agents so they consistently use the
Ferrite toolset and editing model.

## Build And Verification

Use the Cargo xtask entrypoint for the full local check suite:

```sh
cargo run -p xtask -- check-all
```

Available checks:

- `check-main`: boundary checks, root workspace `cargo check`, and `shell-mcp`
  tests
- `check-macos`: root workspace checks for installed macOS Rust targets

The main Ferrite workspace is intended to build on Linux and macOS.

## Main Capabilities

The MCP surface is broad, but the tool families are straightforward:

- Filesystem and code inspection: `read_file`, `list_dir`, `glob`, `grep_code`, `read_context`, `changed_since`
- Command execution: `exec`, `build_check`, `task_run`, `launch`, `tty_exec`
- Background jobs and orchestration: `bg_spawn`, `bg_status`, `bg_wait`, `bg_tail`, `bg_list`, `bg_kill`, `pipeline_run`, `pipeline_status`, `pipeline_cancel`
- System and profiling: `process_tree`, `port_list`, `journal_query`, `gpu_info`, `gpu_live`, `cpu_info`, `perf_stat`, `flamegraph`, `ncu_profile`, `compute_sanitizer`, `ptx_inspect`
- Git and project automation: `git_status`, `git_diff`, `git_log`, `git_checkpoint`, `git_commit`, `gh_clone`, `gh_sync`, `gh_status`, `project_new`, `project_context`, `orient`
- FPGA / EDA: `verilog_lint`, `verilog_sim`, `xsim_elab`, `cocotb_run`, `vivado_tcl`, `synth_report`, `fpga_program`, `fpga_boards`, `board_status`, `waveform_query`, `rtl_regression_run`, `rtl_regression_report`, `fpga_triage`, `fpga_artifacts`
- Session / workspace utilities: `shell_state`, `set_cwd`, `note`, `symbol_index`, `find_symbol`, `control_reconcile`, `health`

## Concurrency Model

The server does not blindly run everything in parallel.

- `ParallelRead`: safe read-only requests may execute on worker threads.
- `SerializedState`: requests that mutate shared server/process state stay globally serialized.
- `SerializedResource`: requests that target a repo, file path, job, pipeline, or hardware endpoint are serialized per resource key.

Examples:

- `read_file`, `grep_code`, `health`, `process_tree`, `cargo_tree`: parallel-safe
- `set_cwd`, `note`, `config_ux`, `ux_wizard`: serialized global state
- `git_status`, `git_commit`, `move_file`, `bg_kill`, `fpga_program`: serialized by repo/path/job/hardware target

This is the core rule set the server uses today. It is intentionally conservative around mutation.

## Install

```sh
curl -fsSL https://raw.githubusercontent.com/DaronPopov/ferrite-mcp/main/install.sh | sh
```

The installer builds `ferrite` from source and registers it with supported MCP clients when their config files are present.

Manual registration example:

**Claude Code** `~/.claude.json`

```json
{
  "mcpServers": {
    "ferrite": {
      "type": "stdio",
      "command": "/home/you/.cargo/bin/ferrite",
      "args": ["--mcp"],
      "env": {}
    }
  }
}
```

**OpenAI Codex** `~/.codex/config.toml`

```toml
[mcp_servers.ferrite]
command = "/home/you/.cargo/bin/ferrite"
args = ["--mcp"]
```

## Config

Primary config file:

```text
~/.config/ferrite/config.toml
```

Common settings:

- `terminal.mode`: observer windows on command execution
- `terminal.emulator`: terminal backend selection
- `paths.vivado`: Vivado binary directory override
- `git.auto_checkpoint`: automatic pre-tool checkpoints
- `git.strict`: fail mutating calls when checkpointing fails
- `git.before_write`
- `git.before_build`
- `git.before_deploy`
- `git.add_mode`

## Runtime Health And Recycling

Optional environment variables on the `ferrite --mcp` process:

- `FERRITE_MCP_MAX_CALLS`
- `FERRITE_MCP_MAX_UPTIME_SECS`
- `FERRITE_MCP_MAX_RSS_MB`

When configured, the server exits cleanly after a response once a threshold is exceeded so the client can start a fresh process.

Use the `health` tool to inspect:

- uptime
- tool call count
- RSS
- note buffer size
- background job buffer pressure

## CLI

The main entrypoint is:

```sh
ferrite
```

Important modes:

- `ferrite --mcp`
- `ferrite -c <cmd>`
- `ferrite config list`
- `ferrite config get <key>`
- `ferrite config set <key> <value>`
- `ferrite install`
- `ferrite uninstall`
- `ferrite status`
