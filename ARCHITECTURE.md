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

`ferrite-projections` owns local discovery, the Linux request loop, extraction
scheduling, inotify subscriptions, the event journal, retained graph artifacts,
shared canvas state and the managed viewer. `shell-bin` hosts the service and
client entry points. `shell-mcp` reuses the client and its existing authorization
and framing. There is one registry writer.

The distribution bundles the [managed Projections fork](https://github.com/DaronPopov/projections/commit/53dbc50462ca8a62bae929ca22c6091a79541e0d)
at `53dbc50462ca8a62bae929ca22c6091a79541e0d`. The package records its
revision, checksum and upstream notices. The executable version is checked
during packaging. Browser access binds to IPv4 loopback. The browser URL
carries the read and scoped reporting capability. The parent controls
publication, focus and shutdown over inherited pipes. The upstream
opaque-origin renderer iframe remains in use.

### Admission and extraction

The namespace defaults to `$XDG_STATE_HOME/ferrite/projections` or
`$HOME/.local/state/ferrite/projections`. An absolute
`FERRITE_PROJECTION_STATE` selects another namespace. The private directory,
mode-0600 Unix socket and kernel ownership lock retain the PASS 01 contract.
Protocol version 1 uses one bounded JSON request and response per connection.
The listener and extraction completion pipe wake the owner with Linux
`poll`. Request reads and response writes each have a 100 ms deadline after
admission. The owner serves lightweight operations while one worker supervises
the active extractor. Up to eight extraction requests can wait. Manual
refresh retains its completion response, and async refresh returns at
admission. The owner consumes worker completions before deciding whether to
publish. Stop cancels extraction through the existing liveness pipe and waits
for the guardian to drain its descendants.

Inotify uses upstream's separator-sensitive glob semantics for project-local
`relevance` and also observes the manifest and declared extractor sources.
The watcher walks directories during setup and when a subtree first appears,
with caps of 4,096 directories and 100,000 scanned entries per setup walk.
A 100 ms debounce is capped at 500 ms from the first unprocessed event.
The queue admits at most one automatic follow-up per projection. Invalidation
marks the active attempt stale, and completion cannot publish a result after
that transition. Changed approval inputs revoke authorization and retain the
last successful graph. Coverage loss marks affected graphs stale and suspends
automatic execution until a watch is re-enabled. Parent-relative relevance
patterns require manual refresh. Watch configuration is persisted.

### Generations and observation

The attempt counter advances separately from structural generation. The
worker consumes the existing upstream definition check and extraction
validator. Ferrite compares BLAKE3 digests of the normalized extraction
payload before assigning a structural generation. Publication syncs the full
validated upstream document before committing the registry pointer.
Identical payloads update attempt metadata without rewriting the graph or
reopening the viewer. Four structural generations per projection include at
most one pinned generation. With at most 24 projections of up to 4 MiB
each, retained graph bytes cannot exceed 384 MiB, plus an active publication
and worker scratch. History, bounded diffs and generation-specific queries use
upstream stable entity and relationship IDs.

The runtime journal retains 256 events under a fresh random epoch on restart.
Sequence numbers order events within the epoch. Clients page up to 64
events and must retrieve a fresh snapshot on a gap. The journal observes
registry transitions. MCP execution metadata uses nonblocking best-effort
admission and contains a local operation ID, tool name, result, duration,
optional projection ID and a dropped counter. It does not include raw
tool arguments or results.

### Shared canvas

Canvas revisions are independent from structural generations. A revision
check guards edits to focus, selections and eight short annotations per
projection. Author labels are descriptive. A removed graph target makes an
annotation unresolved. Canvas changes use the existing viewer long poll and
selection controller, so they do not rerun the extractor, rewrite a graph
file or reopen a document. Ferrite samples browser-originated selection via
the parent pipe when a client reads or edits the canvas. A user can then open
the same named graph from a new MCP connection. Structural changes still open
a fresh upstream document and can recreate the iframe. Browser-authored
annotation edits and a visible activity feed remain outstanding.

See the [PASS 02 qualification](docs/qualification/pass02-results.md) for
observed behavior and open acceptance gates. The
[PASS 01 qualification](docs/qualification/pass01-results.md) records the
previous installed baseline.
