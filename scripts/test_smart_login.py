"""Live smoke test for Smart Login Pop-Up & Auto-Takeover."""
import http.server
import json
import shutil
import socketserver
import subprocess
import tempfile
import threading
import time
from pathlib import Path

RUST_EXE = Path(r"D:\Rust-Browser-MCP\target\release\rust-browser-mcp.exe")

ARTICLE_HTML = b"<!doctype html><html><body><main><h1>Normal Article</h1><p>No password here.</p></main></body></html>"
LOGIN_HTML = b"""<!doctype html><html><head><title>Sign In</title></head><body>
  <main>
    <h1>Sign in to Demo</h1>
    <form>
      <input type="email" name="email" placeholder="Email" />
      <input type="password" name="password" placeholder="Password" />
      <button type="submit">Log In</button>
    </form>
  </main>
</body></html>"""


class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        body = LOGIN_HTML if self.path == "/login" else ARTICLE_HTML
        self.send_response(200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args):
        pass


class ThreadedServer(socketserver.ThreadingMixIn, socketserver.TCPServer):
    daemon_threads = True


def main():
    httpd = ThreadedServer(("127.0.0.1", 0), Handler)
    port = httpd.server_address[1]
    threading.Thread(target=httpd.serve_forever, daemon=True).start()

    tmp_profile = tempfile.mkdtemp(prefix="rbm_login_test_")
    gui = subprocess.Popen(
        [str(RUST_EXE), "--port", "18798", "--profile", tmp_profile],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    mcp = subprocess.Popen(
        [str(RUST_EXE), "--mcp-stdio", "--port", "18798"],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        encoding="utf-8",
        bufsize=1,
    )

    req_id = 0

    def call(method, params=None):
        nonlocal req_id
        req_id += 1
        msg = {"jsonrpc": "2.0", "id": req_id, "method": method}
        if params is not None:
            msg["params"] = params
        mcp.stdin.write(json.dumps(msg) + "\n")
        mcp.stdin.flush()
        return json.loads(mcp.stdout.readline())

    def tool(name, args=None):
        resp = call("tools/call", {"name": name, "arguments": args or {}})
        res = resp["result"]
        txt = res["content"][0]["text"]
        try:
            data = json.loads(txt)
        except Exception:
            data = {"text": txt}
        return res.get("isError", False), data

    try:
        call("initialize", {"protocolVersion": "2025-03-26"})
        for _ in range(40):
            _, st = tool("browser_status")
            if st.get("connected"):
                break
            time.sleep(0.25)
        assert st.get("connected") is True, f"Not connected: {st}"
        assert st.get("autoLoginPopup") is True, f"autoLoginPopup not enabled: {st}"

        # 1. Normal article -> must NOT trigger takeover
        err, opened = tool("browser_open_tab", {"url": f"http://127.0.0.1:{port}/article"})
        assert not err, opened
        tid = opened["tabId"]
        time.sleep(0.7)
        _, st = tool("browser_status")
        assert st.get("takeoverActive") is False, f"False positive on /article: {st}"
        print("PASS [1/3]: Normal page did not trigger false positive.")

        # 2. Login page -> MUST auto-detect and activate takeover
        err, _ = tool("browser_navigate", {"tabId": tid, "url": f"http://127.0.0.1:{port}/login"})
        assert not err
        detected = False
        for _ in range(20):
            _, st = tool("browser_status")
            if st.get("takeoverActive") is True:
                detected = True
                break
            time.sleep(0.1)
        assert detected, f"Login page did not trigger auto-takeover: {st}"
        assert st.get("takeoverKind") == "login", f"Unexpected takeoverKind: {st}"
        assert st.get("takeoverTabId") == tid, f"Unexpected takeoverTabId: {st}"
        print(f"PASS [2/3]: Login page auto-triggered takeover (reason: {st.get('takeoverReason')}).")

        # 3. Subsequent mutating tool MUST be paused while takeover is active
        err, blocked = tool("browser_click", {"tabId": tid, "selector": "button"})
        assert err is True, f"Expected click to be paused during takeover, got: {blocked}"
        assert "Take Over" in blocked.get("text", ""), f"Unexpected error text: {blocked}"
        print("PASS [3/3]: Mutating tool cleanly paused while login takeover is active.")
    finally:
        mcp.terminate()
        gui.terminate()
        try:
            gui.wait(timeout=4)
        except Exception:
            gui.kill()
        httpd.shutdown()
        shutil.rmtree(tmp_profile, ignore_errors=True)


if __name__ == "__main__":
    main()
