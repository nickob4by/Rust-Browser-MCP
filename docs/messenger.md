# Messenger tools and benchmark

## Operating the tools

Build the regular release and restart the browser and MCP client when convenient. The browser embeds its bridge at compile time. Keep the GUI and stdio worker on matching versions. The optional Python 3 launcher keeps the host pipe open across worker exits. Point the MCP host at Python with arguments `-B` and the absolute path to `scripts/stdio_host.py`. It runs the release binary in this checkout. Direct `--mcp-stdio` remains supported. A closed parent transport requires a fresh MCP session.

Use a dedicated tab. All four tools require tabId, a numeric threadId **string**, the exact recipient name and the visible sender label before " Settings, help and more". The current selectors target English Messenger desktop business chats. A different layout, account name or page link can block verification.

1. Call `messenger_open_chat` with a verified Messenger thread. It navigates and waits for a visible editor, matching profile link, account and recipient. Use `messenger_get_state` to recheck without navigating. Optional timeoutMs controls the DOM wait (100 to 18000 ms). Inspect visible history and resolve conflicts before proceeding.
2. After approval, pass the exact text in `text` to `messenger_prepare_message`. It refuses existing drafts and verifies rendered text. Check for new replies, approval changes and competing activity before proceeding.
3. Record and verify a unique Pending event in the tracker. Call `messenger_send_verified` separately with the same arguments, `approved=true` and the corresponding `pendingToken`. These are caller attestations. The browser does not independently authorize the user or query SQLite. The bridge compares the prepared conversation, visible history, editor and text again before one click.
4. Only a fresh outgoing row with sender, time and matching content yields `sent`. Reconcile any unknown outcome in Messenger. Never automatically retry. The in-page token set resets on navigation. Keep the tracker as the durable authority.

### Optional lead tracker

For the existing local lead-management tracker, run `python scripts/lead_preflight.py URL1 URL2` with canonical Facebook URLs. The helper uses one read-only transaction and returns full private histories. Keep output local. Resolve conflicts and review all holds, activity and pending events. Use the individual URL again before a send and retain the existing approval gate and transaction checks.

The cache uses verified numeric aliases in the existing database. Only add a thread alias after checking the profile link and unique identity. Use tracker.py apply with the latest revision. Record confirmed Sent event details beginning with `Messenger thread THREAD_ID confirmed Message sent by You at TIME` using actual values. The helper returns a Messenger URL only when both the resolved event and alias agree. Conflicting threads block lookup. No private records belong in the repository.

## Local comparison on Windows

Baseline 8912384 versus the working tree, 20 measured cycles per build after one warm-up, separate temporary profiles, same WebView2 fixture and persistent MCP client. Each cycle navigates to a new numeric thread. The fixture exposes the editor after 36 ms and acknowledges a simulated click after another 36 ms. Both paths verify draft and result. The baseline uses nine generic calls and the candidate uses three dedicated calls. The tracker and launcher timings are separate.

| Metric | Baseline median | Candidate median | Baseline p95 | Candidate p95 |
|---|---:|---:|---:|---:|
| Chat ready | 141.94 ms | 57.63 ms | 175.95 ms | 74.49 ms |
| Open through simulated confirmation | 340.66 ms | 200.81 ms | 370.74 ms | 217.06 ms |
| Reused worker status | 0.52 ms | 0.55 ms | 0.77 ms | 0.79 ms |
| Fresh worker status including startup and exit | 53.63 ms | 53.09 ms | 73.18 ms | 59.34 ms |

Median simulated cycle time fell 41%. The worker already supported connection reuse. The large startup difference is between launching a process per call and keeping it alive. The Python supervisor is tested separately for recovery. These numbers exclude live Facebook latency, human approval, model decisions and database writes. No live messages were sent.

The three-lead SQLite check took 1771.22 ms with individual check/show/find commands and 135.48 ms with the batch helper (10 measured runs per approach, median, same returned tracker records). This measures the local Python subprocess and database costs together.

### Reproduce

Use separate clean build directories so the test build never replaces your production browser. From the candidate checkout, supply the baseline executable built at 8912384 with its adjacent WebView2Loader.dll. Keep ports 18786 and 18787 free.

```powershell
cargo test --locked
cargo build --release --locked
python -B scripts/test_stdio_host.py
python scripts/test_rich_text_typing.py
cargo build --release --locked --features local-fixture --target-dir target/fixture-build
python scripts/benchmark_messenger.py <baseline-exe> target/fixture-build/release/rust-browser-mcp.exe --runs 20
python scripts/benchmark_preflight.py <url1> <url2> <url3> --runs 10
```

Replace angle-bracket placeholders with quoted paths or URLs. The fixture feature directs the dedicated tools to loopback and disables their real Messenger origin. Keep it out of normal builds. Raw timings are written to `target/messenger-results.json`. The warm-up checks wrong account, wrong recipient, changed text, missing approval and repeated submission.
