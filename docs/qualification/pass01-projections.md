# PASS 01 Projections source audit and baseline

**Incomplete.** This report records the source audit, the Ferrite baseline and independent upstream compatibility checks. The managed runtime, package, CLI and MCP operations and reference migration have yet to be implemented.

## Revisions and checkouts

| Repository | Revision audited | Local checkout |
| --- | --- | --- |
| [Ferrite-MCP](https://github.com/DaronPopov/ferrite-mcp) | `c7afeb3aba51a609572fe11cc09fcf43632ef023`, remote `main` at start | `/home/daron/ferrite-mcp` |
| [c.infer.llm](https://github.com/DaronPopov/c.infer.llm) | `60056deb1402f50c8cd2125319015a2e3112e591`, remote `main` at start | `/home/daron/c.infer.llm` |
| [GH.io Projections](https://github.com/githubnext/projections) | `v0.4.0`, peeled commit `b51f670997b375db50d1e1253d02aa03e5f72b9f`; upstream `main` was `bb122b797793ebe7d1fe6d45316bec3a3b6dedae` | `/home/daron/projections` |

The reference README names v0.4.0 and the popup resolves `projections` from PATH. The local binary reports `projections 0.4.0`. The tag identifies the source audited here. The executable version string does not establish build provenance.

The existing c.infer.llm checkout at `/home/daron/c.infer.os` was eight local commits ahead at `374d35f70c2f40d77976e3aa6d02692bfb426f4d`, with changes to README.md and qualification/qwen38/fusion/run.py and untracked qualification/projections/live.py and qualification/projections/register-ferrite.py. The existing Ferrite checkout under `/home/daron/subqagent` was one unrelated commit ahead at `ab7994f959cd024a740b713e70e12cb4ffefc2e1`. The existing Ferrite checkout under `/home/daron/mcptoolset` matched the remote baseline. The audit used separate clean clones and preserved these checkouts.

## Upstream execution path

The pinned workspace builds a native Rust CLI with Cargo, Axum and Tokio. Its TypeScript browser host and renderer bundles build with npm workspaces. The pinned package specifies Node 26.12.1 or newer for source builds. The native CLI build requires Rust 1.89 or newer according to its package manifest. Distribution builds include the browser assets, WebAssembly comparators, extractor SDK support and optional extractor helpers. The installed CLI materializes embedded Inspector assets on startup. The tested document viewer served them with a PATH containing only system command directories. A system browser is the presentation host. The reference extractors need Python, and QSA needs its project-specific TVM interpreter. [Upstream CLI manifest](https://github.com/githubnext/projections/blob/b51f670997b375db50d1e1253d02aa03e5f72b9f/packages/cli/Cargo.toml), [asset loader](https://github.com/githubnext/projections/blob/b51f670997b375db50d1e1253d02aa03e5f72b9f/packages/cli/src/assets.rs), [build script](https://github.com/githubnext/projections/blob/b51f670997b375db50d1e1253d02aa03e5f72b9f/packages/cli/build.rs).

Each reference manifest identifies a projection and graph renderer and declares extractor argv, source files, file access and relevance patterns. The runner resolves the project root before invoking the reviewed argv in the project working directory. It sends a protocol version 0 JSON request on stdin with the projection definition, repository placement and capabilities. The extractor SDK emits entities and relationships on stdout. The runner clears the process environment, adds required SDK entries and selected environment names, and bounds execution and output. The artifact layer normalizes and validates the extraction and records its digest, definition and provenance in a `projections.extraction` document. This is the representation to retain for both MCP retrieval and viewer publication. [Definition schema](https://github.com/githubnext/projections/blob/b51f670997b375db50d1e1253d02aa03e5f72b9f/packages/schemas/src/typebox/definition.ts), [runner](https://github.com/githubnext/projections/blob/b51f670997b375db50d1e1253d02aa03e5f72b9f/packages/cli/src/runtime/extract.rs), [artifact validation](https://github.com/githubnext/projections/blob/b51f670997b375db50d1e1253d02aa03e5f72b9f/packages/cli/src/artifact/extraction.rs).

The popup presently calls `view show`. Upstream's command can start a detached viewer with a 15-minute idle timeout and discovers it through a record keyed by repository root and project prefix. The record stores the PID, URL and trust setting. Discovery checks process liveness and queries the authenticated viewer URL. The foreground entry point handles shutdown signals, closes the viewer and its service, and removes its registry record. The browser page polls named state and mounts the actual renderer through an iframe with `sandbox="allow-scripts"`, opaque origin, CSP and a per-frame channel nonce. The offline saved-document service validates and loads an artifact, and its refresh operation reopens the artifact and changes named state. Upstream's viewer record, extraction caches and in-process named state serve different purposes from Ferrite's required durable resource registry. [Viewer startup](https://github.com/githubnext/projections/blob/b51f670997b375db50d1e1253d02aa03e5f72b9f/packages/cli/src/commands/view_process.rs), [saved documents](https://github.com/githubnext/projections/blob/b51f670997b375db50d1e1253d02aa03e5f72b9f/packages/cli/src/view/documents.rs), [renderer sandbox](https://github.com/githubnext/projections/blob/b51f670997b375db50d1e1253d02aa03e5f72b9f/packages/host/core/src/frame.ts).

## Integration decision

1. Direct library integration. The engine and extractor SDK are Rust crates, but the supported release surface for the complete service, viewer and extractor supervisor is the CLI binary. Linking the engine alone would leave Ferrite responsible for duplicating the service and viewer protocol.
2. Bundled foreground viewer. The offline saved-document flow is the smallest reusable boundary. The stock route table authenticates paths using a shared bearer token. That token is also in the browser URL and admits `/control/show`, `/control/stop` and `/control/tool/NAME`. A stock foreground viewer exposed directly to the browser would therefore give the browser the control capability alongside its read capability. The detached `view show` bootstrap also leaves lifecycle ownership with upstream. [Upstream route table](https://github.com/githubnext/projections/blob/b51f670997b375db50d1e1253d02aa03e5f72b9f/packages/cli/src/view/routes.rs).
3. Minimal adaptation. The selected design is a bundled, pinned foreground upstream component with a dedicated managed mode that separates browser reads and scoped viewer events from authenticated parent controls. Preserve the existing document validation, refresh, renderer and sandbox. Ferrite should own extractor authorization, cancellation, generation publication and the child lifetime. The upstream process runner controls worker execution internally, so caller termination alone requires separate qualification for descendant cleanup. No adaptation fork was created and no dependency was bundled in this change.

Upstream is MIT. Its distribution includes an upstream license and generated third-party notices exposed by `projections licenses`. Retain both as part of any Ferrite distribution and verify the notices against the exact packaged binary. No third-party code or assets are redistributed by this audit. [License](https://github.com/githubnext/projections/blob/b51f670997b375db50d1e1253d02aa03e5f72b9f/LICENSE), [notice inputs](https://github.com/githubnext/projections/blob/b51f670997b375db50d1e1253d02aa03e5f72b9f/notices/README.md).

## Qualification

| Gate | Status | Evidence |
| --- | --- | --- |
| Q01 Existing Ferrite regression | FAIL | 139 workspace tests passed, including dynamic tool list-change notification, scheduling and job tests. Boundary check, locked release build, `ferrite -c`, and MCP initialize and tools/list passed. Strict Clippy on Rust 1.99.1 reported five baseline diagnostics for sort order, divisibility and checked division. |
| Q02 Runtime singleton | NOT RUN | Ferrite projection runtime unavailable. |
| Q03 Session independence | NOT RUN | Ferrite projection tools unavailable. |
| Q04 CLI/MCP consistency | NOT RUN | Ferrite projection operations unavailable. |
| Q05 Live viewer update | NOT RUN | Diagnostic only. The upstream named viewer's HTTP state changed from model-build to qwen38-cuda after replacing the saved document and calling upstream refresh at the same URL. No browser rendering evidence. |
| Q06 Extraction failure | NOT RUN | Ferrite generation publication unavailable. |
| Q07 Concurrent refresh | NOT RUN | Ferrite refresh unavailable. |
| Q08 Restart recovery | NOT RUN | Ferrite persistent registry unavailable. |
| Q09 Abnormal termination | NOT RUN | Ferrite ownership and recovery unavailable. |
| Q10 Project isolation | NOT RUN | Ferrite projection registration unavailable. |
| Q11 Standalone installation | NOT RUN | Ferrite projection distribution unavailable. |
| Q12 Existing c.infer.llm projections | NOT RUN | All four passed through the upstream CLI as reference evidence. Ferrite execution and generation comparison remain pending. |
| Q13 Resource cleanup | NOT RUN | Upstream diagnostic stopped its owned viewer and removed its isolated temporary directory. Ferrite lifecycle unavailable. |
| Q14 Local security | NOT RUN | Upstream diagnostic verified loopback URL, page CSP and 404 for an untokened state request. Ferrite IPC and controls unavailable. |
| Q15 MCP transport integrity | NOT RUN | Baseline release binary emitted parseable JSON lines for initialize and tools/list. Projection-specific transport unavailable. |

Reference extraction ran serially under the c.infer.llm Linux qualification authority with 5-second lock waits and 30-second operation deadlines. It used `projections show --trust --no-cache --json --output` against reviewed manifests at the pinned reference checkout, followed by `projections validate` for every artifact. Times cover the upstream command and its startup. This workflow reads source projections and does not qualify native inference or model accuracy.

| Project root | Manifest ID | Entities | Relationships | Wall seconds |
| --- | --- | ---: | ---: | ---: |
| compiler | model-build | 15 | 25 | 0.39 |
| models | qwen38-cuda | 44 | 31 | 0.39 |
| models | qsa-fusion | 5 | 5 | 1.50 |
| qualification | qwen38-checks | 24 | 30 | 0.38 |

All four exits were zero and all four documents passed upstream validation. Ferrite generation IDs are unavailable. Baseline stripped Ferrite release binary size was 4,053,984 bytes. Installed distribution size, integrated binary size, idle memory and CPU, cold and warm latency, Ferrite extraction latency and publication-to-browser latency were unmeasured.
