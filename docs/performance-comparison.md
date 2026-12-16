# Performance Comparison: `Rust-Browser-MCP` vs `Antigravity-Chrome` Extension

Measured on Windows against an identical local loopback HTTP fixture server (`127.0.0.1`) over each system's real JSON-RPC 2.0 MCP stdio pipe (`3 warmups + 20 timed calls` per DOM/RPC scenario, `3 warmups + 10 timed calls` for screenshot and standard workflow, `2 warmups + 8 timed calls` for the 400 ms slow-image early-read workflow, `5 trials` for cold start).

Raw JSON data: [benchmark-results.json](file:///D:/Rust-Browser-MCP/docs/benchmark-results.json)
Reproducible runner: [bench_compare.py](file:///D:/Rust-Browser-MCP/scripts/bench_compare.py)

---

## 1. Startup, Memory & Context Footprint

| Metric | `Rust-Browser-MCP` | `Antigravity-Chrome` Ext | Winner |
|---|---:|---:|---|
| **MCP Stdio Cold Start** (`initialize` + `tools/list`) | **37.70 ms** | 138.49 ms | **Rust (3.67× faster)** |
| **MCP Stdio Process RAM** | **11.1 MB** | 60.3 MB (Node.js) | **Rust (81.6% less RAM)** |
| **Browser Process Tree RAM** | **489.3 MB** (8 procs, WebView2) | 1,523.5 MB (23 procs, Chrome)* | **Rust (67.9% less RAM)** |
| **Install Footprint** | **1.67 MB** `.exe` + 165 KB DLL | Chrome + MV3 Ext + Node.js | **Rust (single binary)** |
| **`tools/list` Schema Payload** | **12,345 bytes** (22 core tools) | 28,733 bytes (38 tools) | **Rust (57.0% smaller)** |

*\*Note: Desktop Chrome RAM reflects an active Chrome browser session; Rust Browser RAM reflects a fresh isolated WebView2 profile with 2 tabs.*

---

## 2. End-to-End MCP Tool & Workflow Latency (Median & P95)

| Scenario | `Rust-Browser-MCP` Median (P95) | `Antigravity-Chrome` Median (P95) | Speedup |
|---|---:|---:|---|
| `browser_status` | **0.25 ms** (0.38 ms) | 3.80 ms (6.10 ms) | **Rust 15.2× faster** |
| `browser_list_tabs` | **0.20 ms** (0.24 ms) | 11.74 ms (15.43 ms) | **Rust 58.7× faster** |
| `snapshot_small` (`compact`, `main`) | **0.61 ms** (0.80 ms) | 14.51 ms (17.66 ms) | **Rust 23.8× faster** |
| `read_page_small` (`main`) | **0.49 ms** (0.59 ms) | 10.21 ms (12.57 ms) | **Rust 20.8× faster** |
| `fill_form` (2 inputs + submit) | **3.70 ms** (6.84 ms) | 14.24 ms (21.66 ms) | **Rust 3.85× faster** |
| `snapshot_large_10k` (200 buttons + 10k noise) | **2.20 ms** (3.84 ms) | 16.70 ms (28.38 ms) | **Rust 7.59× faster** |
| `browser_screenshot` | **90.69 ms** (117.11 ms) | Permission-blocked | **Rust (works natively)** |
| `workflow_nav_read` (`navigate` → `read_page`) | **19.04 ms** (22.36 ms) | 65.35 ms (71.41 ms) | **Rust 3.43× faster** |
| `workflow_dom_batch_3` (`fill_form` → `wait_for` → `read_page`) | **1.70 ms** (2.86 ms) | 27.50 ms (39.55 ms) | **Rust 16.2× faster** |
| `workflow_slow_early` (400 ms image, `waitUntil: "selector"`) | **28.72 ms** (39.15 ms) | 54.38 ms (66.40 ms) | **Rust 1.89× faster** |

---

## 3. Response Payload Size (Bytes / Est. Tokens)

| Scenario | `Rust-Browser-MCP` Bytes (~Tokens) | `Antigravity-Chrome` Bytes (~Tokens) | Difference |
|---|---:|---:|---|
| `browser_status` | **435 B** (~109) | 915 B (~229) | **Rust 52.5% smaller** |
| `read_page_small` | **346 B** (~87) | 401 B (~100) | **Rust 13.7% smaller** |
| `snapshot_small` | **366 B** (~92) | 373 B (~93) | **Rust 1.9% smaller** |
| `fill_form` | **321 B** (~80) | 330 B (~83) | **Rust 2.7% smaller** |
| `snapshot_large_10k` | **8,006 B** (~2,002) | 9,128 B (~2,282) | **Rust 12.3% smaller** |
| `workflow_nav_read` | **658 B** (~165) | 877 B (~219) | **Rust 25.0% smaller** |
| `workflow_dom_batch_3` | **436 B** (~109) | 665 B (~166) | **Rust 34.4% smaller** |
| `workflow_slow_early` | **486 B** (~122) | 711 B (~178) | **Rust 31.6% smaller** |

---

## 4. Optimization Progression on `Rust-Browser-MCP`

| Metric | Initial Build | After Pass 1 (Load Event + Compact) | After Pass 2 (Zero Thread Spawns + Keep-Alive TCP + DOM Batching + Early Read) |
|---|---:|---:|---:|
| `browser_status` | 1.30 ms | 1.50 ms | **0.25 ms** (5.2× faster) |
| `browser_list_tabs` | 0.85 ms | 1.19 ms | **0.20 ms** (4.3× faster) |
| `read_page_small` | 1.37 ms | 1.48 ms | **0.49 ms** (2.8× faster) |
| `snapshot_small` | 1.39 ms (`735 B`) | 1.38 ms (`366 B`) | **0.61 ms** (`366 B`) |
| `snapshot_large_10k` | 3.69 ms (`21,846 B`) | 3.19 ms (`8,006 B`) | **2.20 ms** (`8,006 B`) |
| `workflow_nav_read` | 610.78 ms | 20.28 ms | **19.04 ms** (32.1× faster) |
| `workflow_dom_batch_3` | — | — | **1.70 ms** (1 IPC hop for 3 steps) |
| `workflow_slow_early` (400 ms img) | ~420 ms | ~420 ms | **28.72 ms** (14.6× faster than full load) |
