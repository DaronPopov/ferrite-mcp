# Ferrite Architecture Boundaries

This project is a local code-agent runtime. Maintainability depends on keeping
the runtime layers explicit: lower crates must not know about higher crates,
agent protocols, UI, or product-specific tooling.

## Dependency Direction

Allowed crate flow:

```text
shell-bin
  -> shell-mcp
  -> shell-tui
  -> shell-runtime
  -> shell-parser
  -> shell-lexer
  -> shell-hooks
  -> shell-core
```

The practical dependency rules are stricter than the drawing:

- `shell-core`: foundational types only. No filesystem/process/network/UI/MCP.
- `shell-lexer`: tokenization only. Depends on `shell-core`.
- `shell-parser`: AST construction only. Depends on `shell-core`, `shell-lexer`.
- `shell-hooks`: extension contracts only. Depends on `shell-core`.
- `shell-runtime`: shell execution and builtins. Depends on `shell-core`,
  `shell-parser`, `shell-hooks`.
- `shell-tui`: terminal interaction, prompt, completion, history. Depends on
  `shell-core`, `shell-hooks`.
- `shell-mcp`: MCP protocol, tool registry, authorization, persistence, job
  control, and machine integration tools. It may depend on `shell-core`, but it
  must not leak MCP concepts into lower crates.
- `shell-bin`: composition and CLI entrypoints only.

## No Feature Leakage

Feature leakage means a lower or general-purpose crate starts importing concerns
from a higher or narrower layer. Examples:

- Parser code invoking MCP tools or reading user config.
- Runtime builtins depending on UI widgets.
- `shell-core` gaining process execution, filesystem walking, or serde-heavy
  protocol shapes.
- Tool-specific hardware/Git/CUDA behavior leaking into generic filesystem or
  text-edit primitives.
- UI crates depending directly on MCP tool implementation modules instead of a
  typed application/service boundary.

When a feature needs data across a boundary, introduce a small trait or data
type at the lower layer and implement it in the higher layer. Do not import the
higher layer downward.

## MCP Tool Module Boundaries

Inside `shell-mcp`, tools are grouped by operational domain:

- `tools/fs`: filesystem, code search, symbols, deterministic mutations.
- `tools/process`: foreground, background, PTY, pipeline execution.
- `tools/git`: git, GitHub, checkpoint guard, project creation.
- `tools/sys`: host, network, environment, binary inspection.
- `tools/session`: workspace/session/project/remote utilities.
- `tools/hw`: CUDA, FPGA, EDA, hardware-specific operations.
- `tools/meta`: health, dynamic config, permissions, control-plane UX.
- `tools/perf`: profiling, benchmark history, debug/perf tools.

Shared logic should live in a clearly named neutral module only when at least two
domains genuinely need it. Do not put domain-specific behavior into neutral
helpers just to avoid a parameter.

## Enforcement

Run:

```sh
./scripts/check-boundaries.sh
```

The script checks the current crate dependency boundary rules and rejects obvious
upward dependencies.

## Persistent projections

`ferrite-projections` owns discovery, the local protocol, the durable registry
and Linux child supervision. `shell-bin` dispatches commands and hosts the
detached runtime entry point. `shell-mcp` uses the same client API, passes
native tools through the existing authorization and scheduler, and owns
stdio message framing. None of the shell parser or execution crates depend on
projection state.

The installation bundles GH.io Projections v0.4.0 from the
[`ferrite-managed-viewer` fork revision](https://github.com/DaronPopov/projections/commit/353d233a82bb9e761317475acb39feea5afe1186)
based on upstream `b51f670997b375db50d1e1253d02aa03e5f72b9f`. The xtask verifies
the checkout revision and writes the companion's BLAKE3 digest and upstream
license notices. Ferrite verifies the companion's bytes before launching it.
The companion links the original validation and renderer code and embeds the
Inspector assets. Its browser surface binds to IPv4 loopback. Browser URLs
carry a viewer read capability, and privileged operations travel through
inherited pipes. Browser reports require the viewer origin. Rendering retains
the upstream opaque-origin iframe. Ferrite treats viewer URLs as local access
links and does not persist them.

The state namespace defaults to `$XDG_STATE_HOME/ferrite/projections` or
`$HOME/.local/state/ferrite/projections`. An absolute
`FERRITE_PROJECTION_STATE` selects another namespace. Its directory is
owner-only and the Unix socket is mode 0600. A kernel file lock elects the
runtime and protects endpoint recovery. The default namespace must fit the
Linux Unix-socket pathname limit. Protocol version 1 uses one bounded JSON
request and response per connection. A runtime has one active request and a
bounded kernel admission queue. Refresh requests serialize. Extraction
work is limited to 35 seconds plus child cleanup; a stop waits behind active
work. The guardian uses an inherited liveness pipe and a Linux subreaper to
drain its descendants after parent loss. Its authority lock prevents recovery
from removing an active worker's scratch directory.

Identity is derived from the canonical project root and upstream manifest ID.
The registry persists definition metadata, approval fingerprint, last attempt
state, last success time and a generation pointer. A graph is an upstream
extraction document capped at 4 MiB. Ferrite writes and syncs the graph before
atomically replacing the registry pointer. Failure preserves the last success.
Restart marks abandoned attempts stale and reclaims unreferenced generation
files. Current limits are 24 projections and 256 KiB of registry metadata.
The viewer opens named projections on demand after restart. Its loopback
address can change when the service restarts.

Registration supports JSON file extractors with the built-in graph renderer in
`.github/projections` and `.projections`. Authorization fingerprints the
manifest and its declared source files. Before execution Ferrite checks the
definition resolved by upstream against the approved definition. This is
authorization for trusted project code, including its dependencies and
repository configuration. It does not sandbox trusted extractors or isolate
them from the owning user's filesystem or network. Ferrite passes a fixed
PATH, HOME and per-run cache paths to the companion. It stores no model or
MCP session data. Filesystem invalidation and non-Linux qualification are
outside this pass.

The [implementation qualification](docs/qualification/pass01-results.md)
records the installed product evidence. The [baseline source audit](docs/qualification/pass01-projections.md)
records the initial integration decision and compatibility measurements.
