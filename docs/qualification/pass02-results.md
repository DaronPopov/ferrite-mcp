# PASS 02 qualification

**Incomplete.** The Linux x86-64 distribution qualifies automatic watched
publication, bounded history and queries, and shared browser selection and
agent-authored annotations. Structural updates still replace the upstream
renderer iframe. Browser-authored annotation editing and a visible operation
activity feed remain outstanding. PASS 03 has not begun.

## Scope and update path

The installed companion reports 0.4.1-dev.53dbc50 and corresponds to
[the pinned managed-viewer revision](https://github.com/DaronPopov/projections/commit/53dbc50462ca8a62bae929ca22c6091a79541e0d).
The host was Ubuntu 26.04.1 LTS, Linux 7.0.0-38-generic, Intel Core i7-11700
with 16 logical CPUs, and Chrome 155.0.8059.79. Tests used isolated runtime
namespaces. c.infer.llm ran serially under its existing qualification authority.

Before modification, a correlated PASS 01 fixture trace measured the following
offsets on one Node monotonic clock. A second trace used the updated
package. Each run includes automation overhead.

| Boundary | PASS 01 offset (ms) | PASS 02 offset (ms) |
| --- | ---: | ---: |
| Refresh requested | 0.26 | 0.24 |
| Registry generation observed | 537.64 | 522.10 |
| Refresh reply received | 539.28 | 523.54 |
| Long-poll state received | 544.41 | 528.64 |
| Saved document and renderer listing responses | 564.01–564.70 | 549.11–549.84 |
| Replacement iframe navigation observed | 586.08 | 570.70 |
| Replacement entity observed visible | 1,304.48 | 1,303.68 |

The baseline publication-to-visible interval was **766.84 ms**, about 7 ms
of which preceded receipt of the changed viewer state. The largest
observed interval was 718.40 ms after iframe navigation. This does not
isolate layout, initialization, paint or Playwright sampling. Admission,
worker startup, definition validation, extraction, graph validation,
and the two durable writes were not individually timed in this baseline.

The updated distribution observed **762.05 ms** for the same structural
fixture, with another run at 782.62 ms. Existing long polls wake on state
change. Selection and annotation operations reuse the current document and
renderer. The deliberate supersession fixture reached its final visible
entity 2,289.92 ms after the source burst began, including the remainder
of the active slow attempt.

## Performance goals

| Goal | Result | Evidence |
| --- | --- | --- |
| P01 Warm CLI status | PASS | 100 samples after 5 warmups. Median 1.30 ms, p95 1.48 ms, maximum 1.88 ms. |
| P02 Queries during extraction | PASS | 100 entity queries during one active slow extraction. Median 1.38 ms, p95 1.74 ms, maximum 2.07 ms. |
| P03 Event to invalidation | NOT RUN | Invalidation was exercised. The latency was not sampled independently of debounce and scheduling. |
| P04 Publication to visible | FAIL | Observed structural updates took 762.05 and 782.62 ms. The four reference graphs do not have qualified browser latency percentiles. |
| P05 Interactive propagation | FAIL | Agent focus took 8.35 ms in one sample, and browser selection to MCP took 402.44 ms in one sample. A p95 for selection and annotation was not established. |
| P06 Unrelated update suppression | PASS | An unrelated file write left extraction attempts unchanged. |
| P07 Identical graph suppression | PASS | A repeat output advanced the attempt counter and retained structural generation 2. |
| P08 Idle CPU and requests | PASS | Zero scheduler ticks over 60 seconds for daemon and companion. Three browser long polls. |
| P09 Resource bounds | PASS | Four retained graphs per projection, one pin, 256 journal events and eight annotations per projection. Tests exercised history eviction, replay gaps and burst coalescence. Worker admission caps eight queued requests and one active extraction. |
| P10 Extraction regression | NOT RUN | The following samples time complete refresh requests through the installed CLI. They do not isolate extractor execution. |

| Reference manifest | Entities / edges | PASS 01 median / p95 / max (s) | PASS 02 median / p95 / max (s) |
| --- | ---: | ---: | ---: |
| model-build | 15 / 25 | 0.5189 / 0.5194 / 0.5194 | 0.5219 / 0.5227 / 0.5227 |
| qwen38-cuda | 44 / 31 | 0.5198 / 0.5401 / 0.5401 | 0.5226 / 0.5426 / 0.5426 |
| qsa-fusion | 5 / 5 | 1.1418 / 1.1474 / 1.1474 | 1.1433 / 1.1470 / 1.1470 |
| qwen38-checks | 24 / 30 | 0.5191 / 0.5196 / 0.5196 | 0.5220 / 0.5417 / 0.5417 |

Ten warm refresh samples per manifest per version, after one initial
extraction. All four normalized PASS 02 payloads matched the upstream
reference exactly. The isolated watched CUDA fixture reached ready
generation 2 in 0.673 s, kept the same viewer URL, and reported its added
kernel and launch relationship. The diagnostic source was not compiled.

The distribution measured **54,877,649 bytes**. The Ferrite binary was
**4,180,752 → 4,451,912 bytes**. Viewer-active RSS was 5,144 KiB for the
daemon and 49,300 KiB for the companion. Over the 60-second idle sample,
RSS was 5,028 → 5,028 KiB and 42,976 → 42,936 KiB respectively, with no
journal growth. Retained graph documents have a 384 MiB capacity bound
plus in-flight publication and scratch. Occupied graph bytes were not
measured.

## PASS 01 regression

| Gate | Result | Evidence |
| --- | --- | --- |
| Q01 | PASS | 139 workspace tests, strict Clippy, formatting, boundary checks and installed build. |
| Q02 | PASS | Twelve clients found one runtime. |
| Q03 | PASS | MCP disconnect and reconnect preserved project ID, graph generation and named URL. |
| Q04 | PASS | CLI, MCP and the browser agreed on the published graph. |
| Q05 | PASS | Visible graph replacement with zero main-frame navigations. |
| Q06 | PASS | The failing extractor left generation 2 readable and visible. |
| Q07 | PASS | Concurrent refreshes completed in about 2.09 s, both returning structural generation 3 under the new identity rule. |
| Q08 | PASS | Both IDs and generations 3 and 1 recovered after stop and start. |
| Q09 | PASS | Crash during extraction recovered the registry and drained the owned extractor in 45.10 ms. |
| Q10 | PASS | Identical manifest IDs in separate roots had independent graph content. |
| Q11 | PASS | Standalone isolated install with no global Projections CLI and no browser requests outside the loopback origin. |
| Q12 | PASS | All four reference payloads matched upstream. |
| Q13 | PASS | Viewer and daemon exited and the socket was removed. The unrelated fixture process remained alive. |
| Q14 | PASS | Loopback, origin, browser control rejection, socket mode, renderer sandbox and approval checks. |
| Q15 | PASS | 16 parsed JSON-RPC replies across startup, viewer creation, failure and reconnect. |

## PASS 02 functional gates

| Gate | Result | Evidence |
| --- | --- | --- |
| R01 | PASS | Q01–Q15 above. |
| R02 | PASS | Active slow extraction overlapped graph queries, status calls and a canvas write. |
| R03 | PASS | External source writes led to automatic extraction and the visible final entity. |
| R04 | PASS | Unrelated write left attempts unchanged. |
| R05 | PASS | 100 writes led to one follow-up attempt and the final graph. |
| R06 | PASS | Changed source during an active attempt was published next. The superseded attempt did not advance the generation. |
| R07 | PASS | Changing extractor source revoked approval before a new execution. The idle-change case was exercised. |
| R08 | PASS | An identical payload advanced attempts and preserved structural generation. |
| R09 | PASS | The held long poll updated the existing page. The idle page requested state three times in 60 seconds. |
| R10 | PASS | Retained history included 1, 5, 6 and 7 with generation 1 pinned. The comparison detected a modified relationship. |
| R11 | PASS | Entity, incoming, outgoing, neighborhood and directed path assertions passed. |
| R12 | PASS | Actual renderer keyboard selection of alpha was retrieved through MCP at canvas revision 4. |
| R13 | PASS | MCP focus selected anchor and the agent annotation visibly changed without an extraction. |
| R14 | PASS | Reconnected MCP client retrieved the same graph and canvas revisions. |
| R15 | PASS | History, canvas revision 265 and watching recovered after restart. |
| R16 | PASS | An agent edit based on the revision before a browser selection conflicted. Two overlapping native edits also yielded one success and one conflict. |
| R17 | PASS | A new browser page loaded the current annotation snapshot from the same named URL. |
| R18 | PASS | A client behind the 256-event window received an explicit gap and empty replay. |
| R19 | PASS | Control rejected the browser token, foreign Origin reports returned 403, and the renderer retained its opaque-origin sandbox. IPC and CLI approval checks remained in effect. |
| R20 | PASS | Crash during extraction and explicit stop with a later active extractor and viewer passed. Stop and owned cleanup took 39.04 ms. |
| R21 | PASS | Four exact normalized graph comparisons and one isolated watched CUDA fixture. |
| R22 | PASS | Isolated package exercised automatically updated graphs, history and selection/focus in both directions. |
| R23 | PASS | 60 seconds idle with zero CPU ticks, zero journal growth and stable RSS. |
| R24 | PASS | JSON-RPC remained valid across concurrent clients, automatic work and canvas interactions. |
| R25 | FAIL | A representative tool emitted bounded start and completion metadata without the supplied sensitive argument. The viewer does not display that activity. |

The first browser selection test raced the preceding report. The passing
run waited for the page to report its current selection before sending a
real key event. Full approval-race coverage during queued and active
extractors, injected inotify overflow, filesystem-event latency percentiles,
viewport continuity across structural replacement, browser-authored annotation
editing and other platforms remain unqualified.
