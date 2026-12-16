"""
Head-to-head performance benchmark:
  1. D:\\Rust-Browser-MCP (Native Rust + WebView2 + TCP NDJSON + Rust MCP stdio)
  2. D:\\Antigravity-Chrome (Desktop Chrome + MV3 Extension + WebSocket + Node.js MCP stdio)

Both systems are tested against an identical local loopback HTTP fixture server
over their real JSON-RPC 2.0 MCP stdio pipes.
"""

import http.server
import json
import os
import shutil
import socketserver
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

RUST_EXE = Path(r"D:\Rust-Browser-MCP\target\release\rust-browser-mcp.exe")
NODE_MCP = Path(r"D:\Antigravity-Chrome\server\index.mjs")
RESULTS_JSON = Path(r"D:\Rust-Browser-MCP\docs\benchmark-results.json")

WARMUPS = 3
SAMPLES = 20
COLD_TRIALS = 5

SMALL_HTML = """<!doctype html>
<html><head><title>Bench Small</title></head>
<body>
  <header><nav><a href="#home">Home</a> <a href="#about">About</a></nav></header>
  <main>
    <h1>Benchmark Form</h1>
    <p>Deterministic local fixture page for MCP performance testing.</p>
    <form id="benchForm" onsubmit="event.preventDefault(); document.getElementById('out').textContent = document.getElementById('name').value + ':' + document.getElementById('email').value;">
      <label for="name">Name</label><input id="name" name="name" type="text" placeholder="Your name" />
      <label for="email">Email</label><input id="email" name="email" type="email" placeholder="you@example.com" />
      <label for="role">Role</label>
      <select id="role"><option value="dev">Developer</option><option value="ops">Ops</option></select>
      <button id="submitBtn" type="submit">Submit</button>
    </form>
    <div id="out">idle</div>
  </main>
</body></html>
"""

LARGE_HTML = (
    "<!doctype html><html><head><title>Bench Large</title></head><body>"
    "<aside id='noise'>"
    + "<span>noise</span>" * 10000
    + "</aside><main><h1>Large Controls Fixture</h1>"
    + "".join(
        f"<button id='btn-{i}' type='button'>Action Button {i}</button>"
        for i in range(200)
    )
    + "</main></body></html>"
)

ARTICLE_HTML = """<!doctype html>
<html><head><title>Bench Article</title></head>
<body>
  <main>
    <h1>Rust Browser MCP Performance Article</h1>
    <p>Paragraph one contains representative readable prose for extraction benchmarking.</p>
    <p>Paragraph two verifies clean whitespace normalization across multiple block elements.</p>
    <p>Paragraph three completes the deterministic local article payload.</p>
  </main>
</body></html>
"""


SLOW_PAGE_HTML = """<!doctype html>
<html><head><title>Bench Slow Subresource</title></head>
<body>
  <main>
    <h1>Instant Content Marker</h1>
    <p>This content is available immediately even while a 400ms image is still loading.</p>
    <img src="/slow-img" alt="slow" width="10" height="10" />
  </main>
</body></html>
"""


class FixtureHandler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path == "/small":
            body = SMALL_HTML.encode("utf-8")
            ctype = "text/html; charset=utf-8"
        elif self.path == "/large":
            body = LARGE_HTML.encode("utf-8")
            ctype = "text/html; charset=utf-8"
        elif self.path == "/article":
            body = ARTICLE_HTML.encode("utf-8")
            ctype = "text/html; charset=utf-8"
        elif self.path == "/slow":
            body = SLOW_PAGE_HTML.encode("utf-8")
            ctype = "text/html; charset=utf-8"
        elif self.path.startswith("/slow-img"):
            time.sleep(0.4)
            # 1x1 transparent PNG
            body = (
                b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01"
                b"\x08\x06\x00\x00\x00\x1f\x15\xc4\x89\x00\x00\x00\x0bIDATx\x9cc`\x00"
                b"\x02\x00\x00\x05\x00\x01\r\n-\xb4\x00\x00\x00\x00IEND\xaeB`\x82"
            )
            ctype = "image/png"
        else:
            body = b"<html><body>ok</body></html>"
            ctype = "text/html; charset=utf-8"
        self.send_response(200)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, format, *args):
        pass


class ThreadedTCPServer(socketserver.ThreadingMixIn, socketserver.TCPServer):
    daemon_threads = True
    allow_reuse_address = True


def start_fixture_server():
    httpd = ThreadedTCPServer(("127.0.0.1", 0), FixtureHandler)
    port = httpd.server_address[1]
    t = threading.Thread(target=httpd.serve_forever, daemon=True)
    t.start()
    return httpd, port


def percentile_stats(samples):
    s = sorted(samples)
    n = len(s)
    med = s[(n - 1) // 2]
    p95 = s[min(n - 1, max(0, int(0.95 * n) - 1))]
    avg = sum(s) / n
    return {
        "medianMs": round(med, 2),
        "p95Ms": round(p95, 2),
        "meanMs": round(avg, 2),
        "minMs": round(s[0], 2),
        "maxMs": round(s[-1], 2),
    }


class McpClient:
    def __init__(self, cmd, env=None):
        self.proc = subprocess.Popen(
            cmd,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            encoding="utf-8",
            bufsize=1,
            env=env,
        )
        self._id = 0

    def request(self, method, params=None):
        self._id += 1
        req = {"jsonrpc": "2.0", "id": self._id, "method": method}
        if params is not None:
            req["params"] = params
        line = json.dumps(req) + "\n"
        t0 = time.perf_counter()
        self.proc.stdin.write(line)
        self.proc.stdin.flush()
        raw = self.proc.stdout.readline()
        elapsed_ms = (time.perf_counter() - t0) * 1000.0
        if not raw:
            err = self.proc.stderr.read()
            raise RuntimeError(f"MCP process exited unexpectedly. stderr={err}")
        return json.loads(raw), elapsed_ms, len(raw.encode("utf-8"))

    def call_tool(self, name, arguments=None):
        resp, ms, raw_bytes = self.request(
            "tools/call", {"name": name, "arguments": arguments or {}}
        )
        if "error" in resp:
            raise RuntimeError(f"JSON-RPC error calling {name}: {resp['error']}")
        result = resp.get("result", {})
        if result.get("isError"):
            txt = result.get("content", [{}])[0].get("text", "unknown error")
            raise RuntimeError(f"Tool {name} returned isError=true: {txt}")
        return result, ms, raw_bytes

    def close(self):
        try:
            self.proc.stdin.close()
        except Exception:
            pass
        try:
            self.proc.terminate()
            self.proc.wait(timeout=3)
        except Exception:
            try:
                self.proc.kill()
            except Exception:
                pass


def parse_tool_json(result):
    for item in result.get("content", []):
        if item.get("type") == "text":
            try:
                return json.loads(item["text"])
            except Exception:
                return {"text": item["text"]}
    return {}


def bench_cold_start(cmd, env=None):
    times = []
    tools_list_bytes = 0
    tool_count = 0
    for _ in range(COLD_TRIALS):
        t0 = time.perf_counter()
        client = McpClient(cmd, env=env)
        try:
            client.request("initialize", {"protocolVersion": "2025-03-26"})
            resp, _, raw_bytes = client.request("tools/list")
            elapsed = (time.perf_counter() - t0) * 1000.0
            times.append(elapsed)
            tools_list_bytes = raw_bytes
            tool_count = len(resp.get("result", {}).get("tools", []))
        finally:
            client.close()
    return {
        "coldStart": percentile_stats(times),
        "toolsListBytes": tools_list_bytes,
        "toolCount": tool_count,
    }


def get_process_tree_ram_mb(root_pid):
    ps = (
        f"$pids = @({root_pid}); "
        "$all = Get-CimInstance Win32_Process; "
        "$changed = $true; "
        "while ($changed) { "
        "  $changed = $false; "
        "  foreach ($p in $all) { "
        "    if ($pids -contains $p.ParentProcessId -and -not ($pids -contains $p.ProcessId)) { "
        "      $pids += $p.ProcessId; $changed = $true "
        "    } "
        "  } "
        "}; "
        "$procs = @($all | Where-Object { $pids -contains $_.ProcessId }); "
        "$sum = ($procs | Measure-Object -Property WorkingSetSize -Sum).Sum; "
        "Write-Output ([math]::Round($sum / 1MB, 1)); "
        "Write-Output $procs.Count"
    )
    out = subprocess.check_output(
        ["powershell", "-NoProfile", "-Command", ps], text=True
    ).strip().splitlines()
    return float(out[0]), int(out[1])


def get_process_name_ram_mb(name_pattern):
    ps = (
        f"$procs = @(Get-Process -Name '{name_pattern}' -ErrorAction SilentlyContinue); "
        "if ($procs.Count -gt 0) { "
        "  $sum = ($procs | Measure-Object -Property WorkingSet64 -Sum).Sum; "
        "  Write-Output ([math]::Round($sum / 1MB, 1)); "
        "  Write-Output $procs.Count "
        "} else { Write-Output '0'; Write-Output '0' }"
    )
    out = subprocess.check_output(
        ["powershell", "-NoProfile", "-Command", ps], text=True
    ).strip().splitlines()
    return float(out[0]), int(out[1])


def run_tool_suite(client, fixture_port, is_rust):
    base = f"http://127.0.0.1:{fixture_port}"
    results = {}

    def measure(label, fn):
        samples = []
        last_bytes = 0
        try:
            for i in range(WARMUPS + SAMPLES):
                _, ms, raw_bytes = fn()
                if i >= WARMUPS:
                    samples.append(ms)
                    last_bytes = raw_bytes
            stats = percentile_stats(samples)
            stats["responseBytes"] = last_bytes
            stats["estTokens"] = max(1, round(last_bytes / 4))
            results[label] = stats
            print(f"  {label:24s} median={stats['medianMs']:7.2f} ms  p95={stats['p95Ms']:7.2f} ms  bytes={last_bytes}")
        except Exception as e:
            results[label] = {"error": str(e)}
            print(f"  {label:24s} ERROR ({e})")

    # Open dedicated test tab
    open_res, _, _ = client.call_tool("browser_open_tab", {"url": f"{base}/small", "active": True})
    open_data = parse_tool_json(open_res)
    tab_id = open_data.get("tabId") or open_data.get("tab", {}).get("tabId") or open_data.get("id")
    if not tab_id:
        raise RuntimeError(f"Could not extract tabId from browser_open_tab: {open_data}")
    time.sleep(1.0)

    try:
        measure("browser_status", lambda: client.call_tool("browser_status", {}))
        measure("browser_list_tabs", lambda: client.call_tool("browser_list_tabs", {}))
        measure(
            "snapshot_small",
            lambda: client.call_tool(
                "browser_snapshot", {"tabId": tab_id, "compact": True, "selector": "main"}
            ),
        )
        measure(
            "read_page_small",
            lambda: client.call_tool("browser_read_page", {"tabId": tab_id, "selector": "main"}),
        )
        measure(
            "fill_form",
            lambda: client.call_tool(
                "browser_fill_form",
                {
                    "tabId": tab_id,
                    "fields": [
                        {"selector": "#name", "value": "Alice"},
                        {"selector": "#email", "value": "alice@example.com"},
                    ],
                    "submitSelector": "#submitBtn",
                },
            ),
        )

        # Navigate to large DOM (200 controls + 10,000 distractor spans)
        client.call_tool("browser_navigate", {"tabId": tab_id, "url": f"{base}/large"})
        time.sleep(0.8)
        measure(
            "snapshot_large_10k",
            lambda: client.call_tool(
                "browser_snapshot",
                {"tabId": tab_id, "compact": True, "selector": "main", "maxElements": 250},
            ),
        )

        # Screenshot (5 warmups + 10 samples to keep runtime snappy)
        shot_samples = []
        shot_bytes = 0
        try:
            for i in range(3 + 10):
                _, ms, raw_bytes = client.call_tool("browser_screenshot", {"tabId": tab_id})
                if i >= 3:
                    shot_samples.append(ms)
                    shot_bytes = raw_bytes
            shot_stats = percentile_stats(shot_samples)
            shot_stats["responseBytes"] = shot_bytes
            results["browser_screenshot"] = shot_stats
            print(f"  {'browser_screenshot':24s} median={shot_stats['medianMs']:7.2f} ms  p95={shot_stats['p95Ms']:7.2f} ms  bytes={shot_bytes}")
        except Exception as e:
            results["browser_screenshot"] = {"error": str(e)}
            print(f"  {'browser_screenshot':24s} SKIPPED ({e})")

        # Workflow: navigate -> read_page in 1 MCP turn (3 warmups + 10 samples)
        wf_samples = []
        wf_bytes = 0
        if is_rust:
            wf_args = {
                "tabId": tab_id,
                "compactOutput": True,
                "steps": [
                    {"action": "navigate", "url": f"{base}/article"},
                    {"action": "read_page", "selector": "main"},
                ],
            }
        else:
            wf_args = {
                "tabId": tab_id,
                "compactOutput": True,
                "steps": [
                    {"action": "navigate", "params": {"url": f"{base}/article"}},
                    {"action": "read_page", "params": {"selector": "main"}},
                ],
            }
        try:
            for i in range(3 + 10):
                _, ms, raw_bytes = client.call_tool("browser_run_workflow", wf_args)
                if i >= 3:
                    wf_samples.append(ms)
                    wf_bytes = raw_bytes
            wf_stats = percentile_stats(wf_samples)
            wf_stats["responseBytes"] = wf_bytes
            wf_stats["estTokens"] = max(1, round(wf_bytes / 4))
            results["workflow_nav_read"] = wf_stats
            print(f"  {'workflow_nav_read':24s} median={wf_stats['medianMs']:7.2f} ms  p95={wf_stats['p95Ms']:7.2f} ms  bytes={wf_bytes}")
        except Exception as e:
            results["workflow_nav_read"] = {"error": str(e)}
            print(f"  {'workflow_nav_read':24s} ERROR ({e})")

        # Workflow 2: 3 contiguous same-tab DOM steps (fill_form -> wait_for -> read_page)
        client.call_tool("browser_navigate", {"tabId": tab_id, "url": f"{base}/small"})
        time.sleep(0.3)
        if is_rust:
            dom_wf_args = {
                "tabId": tab_id,
                "compactOutput": True,
                "steps": [
                    {
                        "action": "fill_form",
                        "fields": [
                            {"selector": "#name", "value": "Bob"},
                            {"selector": "#email", "value": "bob@example.com"},
                        ],
                        "submitSelector": "#submitBtn",
                    },
                    {"action": "wait_for", "selector": "#out", "text": "Bob:bob@example.com"},
                    {"action": "read_page", "selector": "#out"},
                ],
            }
        else:
            dom_wf_args = {
                "tabId": tab_id,
                "compactOutput": True,
                "steps": [
                    {
                        "action": "fill_form",
                        "params": {
                            "fields": [
                                {"selector": "#name", "value": "Bob"},
                                {"selector": "#email", "value": "bob@example.com"},
                            ],
                            "submitSelector": "#submitBtn",
                        },
                    },
                    {"action": "wait_for", "params": {"selector": "#out", "text": "Bob:bob@example.com"}},
                    {"action": "read_page", "params": {"selector": "#out"}},
                ],
            }
        measure("workflow_dom_batch_3", lambda: client.call_tool("browser_run_workflow", dom_wf_args))

        # Workflow 3: 400ms slow image page with early-read waitUntil=selector
        early_samples = []
        early_bytes = 0
        if is_rust:
            early_args = {
                "tabId": tab_id,
                "compactOutput": True,
                "steps": [
                    {
                        "action": "navigate",
                        "url": f"{base}/slow",
                        "waitUntil": "selector",
                        "readySelector": "main h1",
                    },
                    {"action": "read_page", "selector": "main"},
                ],
            }
        else:
            early_args = {
                "tabId": tab_id,
                "compactOutput": True,
                "steps": [
                    {
                        "action": "navigate",
                        "params": {
                            "url": f"{base}/slow",
                            "waitUntil": "selector",
                            "readySelector": "main h1",
                        },
                    },
                    {"action": "read_page", "params": {"selector": "main"}},
                ],
            }
        try:
            for i in range(2 + 8):
                _, ms, raw_bytes = client.call_tool("browser_run_workflow", early_args)
                if i >= 2:
                    early_samples.append(ms)
                    early_bytes = raw_bytes
            early_stats = percentile_stats(early_samples)
            early_stats["responseBytes"] = early_bytes
            early_stats["estTokens"] = max(1, round(early_bytes / 4))
            results["workflow_slow_early"] = early_stats
            print(f"  {'workflow_slow_early':24s} median={early_stats['medianMs']:7.2f} ms  p95={early_stats['p95Ms']:7.2f} ms  bytes={early_bytes}")
        except Exception as e:
            results["workflow_slow_early"] = {"error": str(e)}
            print(f"  {'workflow_slow_early':24s} ERROR ({e})")
    finally:
        try:
            client.call_tool("browser_close_tab", {"tabId": tab_id})
        except Exception:
            pass

    return results


def main():
    httpd, fixture_port = start_fixture_server()
    print(f"Fixture server listening on http://127.0.0.1:{fixture_port}")

    report = {
        "timestamp": time.strftime("%Y-%m-%dT%H:%M:%S"),
        "warmups": WARMUPS,
        "samples": SAMPLES,
    }

    # 1. Cold start comparison
    print("\n[1/3] Measuring MCP stdio cold start (5 trials each)...")
    rust_cold = bench_cold_start([str(RUST_EXE), "--mcp-stdio", "--port", "18799"])
    node_cold = bench_cold_start(["node", str(NODE_MCP)])
    print(f"  Rust MCP cold start: median={rust_cold['coldStart']['medianMs']} ms, tools={rust_cold['toolCount']}, schemaBytes={rust_cold['toolsListBytes']}")
    print(f"  Node MCP cold start: median={node_cold['coldStart']['medianMs']} ms, tools={node_cold['toolCount']}, schemaBytes={node_cold['toolsListBytes']}")

    # 2. Rust-Browser-MCP end-to-end
    print("\n[2/3] Benchmarking Rust-Browser-MCP (isolated profile, port 18799)...")
    tmp_profile = tempfile.mkdtemp(prefix="rbm_bench_")
    rust_gui = subprocess.Popen(
        [str(RUST_EXE), "--port", "18799", "--profile", tmp_profile],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    rust_client = McpClient([str(RUST_EXE), "--mcp-stdio", "--port", "18799"])
    try:
        rust_client.request("initialize", {"protocolVersion": "2025-03-26"})
        # Wait for GUI RPC bridge to come up
        connected = False
        for _ in range(40):
            res, _, _ = rust_client.call_tool("browser_status", {})
            if parse_tool_json(res).get("connected") is True:
                connected = True
                break
            time.sleep(0.25)
        if not connected:
            raise RuntimeError("Rust Browser MCP GUI did not become ready in time.")

        rust_tools = run_tool_suite(rust_client, fixture_port, is_rust=True)
        rust_ram_mb, rust_proc_count = get_process_tree_ram_mb(rust_gui.pid)
        rust_mcp_ram_mb, _ = get_process_tree_ram_mb(rust_client.proc.pid)
        report["rustBrowserMcp"] = {
            **rust_cold,
            "binarySizeMb": round(RUST_EXE.stat().st_size / (1024 * 1024), 2),
            "browserTreeRamMb": rust_ram_mb,
            "browserProcessCount": rust_proc_count,
            "mcpStdioRamMb": rust_mcp_ram_mb,
            "tools": rust_tools,
        }
        print(f"  Rust Browser RAM: {rust_ram_mb} MB ({rust_proc_count} procs) + MCP stdio {rust_mcp_ram_mb} MB")
    finally:
        rust_client.close()
        rust_gui.terminate()
        try:
            rust_gui.wait(timeout=5)
        except Exception:
            rust_gui.kill()
        shutil.rmtree(tmp_profile, ignore_errors=True)

    # 3. Antigravity-Chrome Extension end-to-end
    print("\n[3/3] Benchmarking Antigravity-Chrome Extension (hub 127.0.0.1:18765)...")
    chrome_client = McpClient(["node", str(NODE_MCP)])
    try:
        chrome_client.request("initialize", {"protocolVersion": "2025-03-26"})
        st_res, _, _ = chrome_client.call_tool("browser_status", {})
        st = parse_tool_json(st_res)
        if not st.get("connected"):
            raise RuntimeError(f"Antigravity-Chrome extension is not connected: {st}")

        chrome_tools = run_tool_suite(chrome_client, fixture_port, is_rust=False)
        chrome_ram_mb, chrome_proc_count = get_process_name_ram_mb("chrome")
        node_mcp_ram_mb, _ = get_process_tree_ram_mb(chrome_client.proc.pid)
        report["chromeExtension"] = {
            **node_cold,
            "chromeTotalRamMb": chrome_ram_mb,
            "chromeProcessCount": chrome_proc_count,
            "mcpStdioRamMb": node_mcp_ram_mb,
            "tools": chrome_tools,
        }
        print(f"  Chrome RAM: {chrome_ram_mb} MB ({chrome_proc_count} procs) + Node MCP {node_mcp_ram_mb} MB")
    finally:
        chrome_client.close()

    httpd.shutdown()

    RESULTS_JSON.parent.mkdir(parents=True, exist_ok=True)
    RESULTS_JSON.write_text(json.dumps(report, indent=2), encoding="utf-8")
    print(f"\nSaved raw results to {RESULTS_JSON}")


if __name__ == "__main__":
    main()
