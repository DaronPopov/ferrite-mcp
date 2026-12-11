# PASS 01 implementation qualification

The Linux x86-64 projection distribution passed Q01–Q15. Ferrite owns the
projection service and its child processes. CLI and MCP share its registry.
The managed companion reuses the upstream extraction schema, validation,
live viewer, and sandboxed renderers. Browser URLs grant access to the viewer
surface. The parent alone controls publication and shutdown through inherited
pipes.

The distribution pins [DaronPopov/projections](https://github.com/DaronPopov/projections/commit/353d233a82bb9e761317475acb39feea5afe1186)
at `353d233a82bb9e761317475acb39feea5afe1186`, based on Projections v0.4.0
at `b51f670997b375db50d1e1253d02aa03e5f72b9f`. The native binary reports
`0.4.1-dev.353d233`. The distribution includes the upstream license and
third-party notices and a BLAKE3 digest for the companion. Executable imports
are Linux system libraries (`libc`, `libgcc_s`, and `libm` for the companion).
Node is used for the asset build and the browser test harness.

## Gates

| Gate | Result | Observed result |
| --- | --- | --- |
| Q01 Existing Ferrite regression | PASS | 139 workspace tests, strict Clippy, formatting, crate boundaries, locked release build and installed shell smoke. Existing dynamic registration and list-change notification passed in the workspace suite. The prior lint diagnostics were corrected with equivalent operations. |
| Q02 Runtime singleton | PASS | Twelve concurrent startup clients observed a single daemon identity in 23.62 ms wall time. |
| Q03 Session independence | PASS | MCP client A registered and opened generation 1 after CLI authorization. Client A exited. Client B retrieved the same ID and generation and rediscovered the same named URL with the original runtime still active. |
| Q04 CLI/MCP consistency | PASS | CLI registered the second fixture. MCP retrieved and refreshed it. CLI retrieved generation 1 and Chrome rendered the matching fixture entity. |
| Q05 Live viewer update | PASS | Chrome 155 rendered the replacement entity in the upstream sandboxed iframe at the same named URL, with zero main-frame navigations. A measured publication reached visible DOM in 787.54 ms. |
| Q06 Extraction failure | PASS | After intentional exit status 1, status became failed with the extractor diagnostic. The API and open renderer retained generation 2. |
| Q07 Concurrent refresh | PASS | Two overlapping refreshes completed in 2.070 s, publishing generations 3 and 4 in series. |
| Q08 Restart recovery | PASS | After a full stop and start, both projection IDs and generations 4 and 1 recovered. |
| Q09 Abnormal termination | PASS | SIGKILL during a known active extraction exercised stale-endpoint recovery and guardian cleanup. Startup and cleanup took 45.09 ms, and the previous generation 4 remained available with stale attempt status. |
| Q10 Project isolation | PASS | Two canonical roots with the same upstream manifest ID yielded independent IDs and graph contents at generations 2 and 1. |
| Q11 Standalone installation | PASS | The isolated package ran with no standalone Projections CLI on PATH. Its fixture repository was independent of c.infer.llm. Browser automation allowed only the package's loopback origin and observed zero requests to other origins. |
| Q12 c.infer.llm projections | PASS | All four generated valid upstream documents whose normalized extraction payloads exactly matched the upstream reference. The compatibility launcher advanced the existing model-build viewer to generation 2. |
| Q13 Resource cleanup | PASS | Stop removed the socket and exited the owned viewer and daemon. An unrelated process stayed alive. |
| Q14 Local security | PASS | Viewer listened on IPv4 loopback. Browser-link control returned 403, an untokened control request returned 404, and a foreign-origin report returned 403. The rendered iframe retained `sandbox="allow-scripts"`. IPC state and socket permissions were 0700 and 0600. The runtime rejected a mismatched protocol version and required CLI approval for extraction. |
| Q15 MCP transport integrity | PASS | Sixteen replies across three MCP stdio connections parsed as JSON-RPC, including startup initiated by MCP, extraction, viewer creation and failure. Projection responses contained machine-readable structured data. |

Two focused fork route tests and all eleven upstream viewer integration tests
passed. The unmanaged stale-record test initially timed out because its
fixture created cache directories with mode 0775. The serial run passed
with a process-local `umask 077`. Ferrite's packaged runtime was tested with
the machine's ordinary umask and creates its own owner-only state.

## Reference projections

The reference run used the c.infer.llm Linux qualification authority with a
five-second lock wait and 130-second operation deadline. Each refresh time
includes the Ferrite CLI round trip, upstream definition check, extraction,
validation and publication. All generation-1 statuses were ready.
c.infer.llm supplies the definitions and Python extractors. QSA uses the
project's Apache TVM environment. The generic Ferrite package does not use TVM.

| Manifest | Ferrite projection ID for the qualification checkout | Generation | Nodes | Edges | Refresh, seconds |
| --- | --- | ---: | ---: | ---: | ---: |
| model-build | `0cb7f43866596f539f2593429d516433` | 1 | 15 | 25 | 0.6501 |
| qwen38-cuda | `5f52352464a59b2bf8515e78437d3e46` | 1 | 44 | 31 | 0.7696 |
| qsa-fusion | `f2fffeb104b823e54cbacaf993d30a8e` | 1 | 5 | 5 | 2.3700 |
| qwen38-checks | `55e95ddeb635228a7b7c35c5eaf60d13` | 1 | 24 | 30 | 0.6858 |

## Resources and coverage

| Measurement | Observed |
| --- | --- |
| Installed distribution, sum of regular file sizes | 54,815,929 bytes |
| Ferrite stripped release binary, baseline → integrated | 4,053,984 → 4,180,752 bytes |
| Projections companion with embedded assets | 46,859,632 bytes |
| Idle RSS, daemon and viewer | 4,880 KiB and 49,672 KiB |
| Idle CPU, daemon and viewer combined | 0 scheduler ticks over one second, 100 Hz accounting |
| Cold CLI startup with persisted registry | 22.58 ms, one measurement |
| Warm CLI status round trip including client launch | 1.58 ms, one measurement |
| Publication to observed visible renderer entity | 787.54 ms, one measurement |

The qualification used the installed binaries, Linux x86-64, and a system
browser. Timing samples describe these runs and include host load. The
published package build is supported through `xtask package-projections`.
The legacy Cargo install builds the shell and MCP binaries by themselves.
Projection IPC and process supervision are Linux-specific. The viewer reopens
named state on demand after a restart and may use a different loopback address.
The registry serializes requests. Trusted extractor authority and containment
limits are documented in [ARCHITECTURE.md](../../ARCHITECTURE.md).
Filesystem-driven invalidation was deferred.

The fixture and browser gate is in
[`crates/ferrite-projections/tests/installed.mjs`](../../crates/ferrite-projections/tests/installed.mjs).
Run it with absolute `FERRITE`, `PLAYWRIGHT_MODULE` and `CHROME` paths and a
finite outer deadline. The c.infer.llm reference gate is
`python3 -m qualification.projections.verify FERRITE --reference DIRECTORY`.
