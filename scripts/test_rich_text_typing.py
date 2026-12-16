"""
Controlled test suite for Messenger/Lexical rich-text typing, reconciliation verification,
plain contenteditable, rejected edits, password masking, and standard inputs.

Zero live messages are ever sent. Uses a local loopback HTTP fixture server only.
"""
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

FIXTURE_HTML = r"""<!doctype html>
<html>
<head>
<meta charset="utf-8" />
<title>Rich-Text Typing Fixture</title>
<style>
  body { font: 14px/1.4 system-ui, sans-serif; padding: 16px; }
  [contenteditable="true"] { border: 1px solid #888; min-height: 60px; padding: 8px; margin-bottom: 12px; white-space: pre-wrap; }
  [contenteditable="true"] p { margin: 0; }
</style>
</head>
<body>
  <main>
    <h1>Rich-Text Typing Controls</h1>

    <button id="outside-btn" type="button">Blur Focus Target</button>
    <div id="metrics">enter=0 submits=0</div>

    <!-- 1. Lexical-like state-managed editor: reverts raw textContent mutations, commits paste/beforeinput -->
    <div id="lexical-editor" contenteditable="true" role="textbox" aria-label="Lexical Composer">
      <p><br></p>
    </div>

    <!-- 2. Plain contenteditable (no JS paste handler -> exercises execCommand fallback) -->
    <div id="plain-editor" contenteditable="true" role="textbox" aria-label="Plain Editable"></div>

    <!-- 3. Rejecting editor (reverts ALL edits on RAF -> must report failure & block submit) -->
    <div id="rejecting-editor" contenteditable="true" role="textbox" aria-label="Rejecting Editor"></div>
    <button id="form-submit" type="button">Form Submit</button>

    <!-- 4. Standard controls -->
    <input id="std-input" type="text" placeholder="Name" />
    <input id="std-password" type="password" placeholder="Secret" />
    <textarea id="std-textarea" rows="4"></textarea>
  </main>

<script>
  let enterCount = 0;
  let formSubmitCount = 0;
  function updateMetrics() {
    document.getElementById("metrics").textContent = `enter=${enterCount} submits=${formSubmitCount}`;
  }

  document.getElementById("form-submit").addEventListener("click", () => {
    formSubmitCount += 1;
    updateMetrics();
  });

  // Track any Enter keydown on editors
  for (const id of ["lexical-editor", "plain-editor", "rejecting-editor"]) {
    document.getElementById(id).addEventListener("keydown", (e) => {
      if (e.key === "Enter") {
        enterCount += 1;
        updateMetrics();
      }
    });
  }

  // --- 1. Lexical-style state-managed editor ---
  const lexicalEl = document.getElementById("lexical-editor");
  let lexicalModel = "";
  let renderingLexical = false;

  function renderLexical() {
    renderingLexical = true;
    lexicalEl.innerHTML = "";
    if (lexicalModel.length === 0) {
      const p = document.createElement("p");
      p.appendChild(document.createElement("br"));
      lexicalEl.appendChild(p);
    } else {
      const lines = lexicalModel.split("\n");
      for (const line of lines) {
        const p = document.createElement("p");
        if (line.length === 0) {
          p.appendChild(document.createElement("br"));
        } else {
          const span = document.createElement("span");
          span.setAttribute("data-lexical-text", "true");
          span.textContent = line;
          p.appendChild(span);
        }
        lexicalEl.appendChild(p);
      }
    }
    renderingLexical = false;
  }

  // Revert unauthorized direct DOM mutations (like el.textContent = ...) on next frame!
  const lexicalObserver = new MutationObserver(() => {
    if (renderingLexical) return;
    requestAnimationFrame(() => renderLexical());
  });
  lexicalObserver.observe(lexicalEl, { childList: true, subtree: true, characterData: true });

  lexicalEl.addEventListener("paste", (e) => {
    const pasted = (e.clipboardData && e.clipboardData.getData("text/plain")) || "";
    e.preventDefault();
    const sel = window.getSelection();
    const isCollapsed = sel && sel.rangeCount > 0 && sel.getRangeAt(0).collapsed;
    if (isCollapsed) {
      lexicalModel = lexicalModel + pasted;
    } else {
      lexicalModel = pasted;
    }
    renderLexical();
  });

  lexicalEl.addEventListener("beforeinput", (e) => {
    if (e.inputType === "deleteContentBackward" || e.inputType === "deleteByCut") {
      e.preventDefault();
      lexicalModel = "";
      renderLexical();
    }
  });

  // --- 3. Rejecting editor (always reconciles back to empty) ---
  const rejectingEl = document.getElementById("rejecting-editor");
  let clearingReject = false;
  const rejectObserver = new MutationObserver(() => {
    if (clearingReject) return;
    requestAnimationFrame(() => {
      clearingReject = true;
      rejectingEl.innerHTML = "";
      clearingReject = false;
    });
  });
  rejectObserver.observe(rejectingEl, { childList: true, subtree: true, characterData: true });
</script>
</body>
</html>
""".encode("utf-8")


class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(FIXTURE_HTML)))
        self.end_headers()
        self.wfile.write(FIXTURE_HTML)

    def log_message(self, *args):
        pass


class ThreadedServer(socketserver.ThreadingMixIn, socketserver.TCPServer):
    daemon_threads = True


def main():
    httpd = ThreadedServer(("127.0.0.1", 0), Handler)
    port = httpd.server_address[1]
    threading.Thread(target=httpd.serve_forever, daemon=True).start()

    tmp_profile = tempfile.mkdtemp(prefix="rbm_richtext_")
    gui = subprocess.Popen(
        [str(RUST_EXE), "--port", "18797", "--profile", tmp_profile, "--no-auto-login-popup"],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    mcp = subprocess.Popen(
        [str(RUST_EXE), "--mcp-stdio", "--port", "18797"],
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

        err, opened = tool("browser_open_tab", {"url": f"http://127.0.0.1:{port}/fixture"})
        assert not err, opened
        tid = opened["tabId"]

        # 1a. Lexical-style multiline + emoji + blank lines (clear=True, submit=False)
        draft1 = "Test 😊\n\nSecond paragraph\n\nThird line"
        err, res = tool("browser_type", {
            "tabId": tid, "selector": "#lexical-editor", "text": draft1, "clear": True, "submit": False
        })
        assert not err, f"Lexical clear+type failed: {res}"
        assert res["typed"] is True and res["verified"] is True and res["valueLength"] == len(draft1.encode("utf-16-le")) // 2, res

        # Blur focus to verify draft survives focus change
        err, _ = tool("browser_click", {"tabId": tid, "selector": "#outside-btn"})
        assert not err
        err, read = tool("browser_read_page", {"tabId": tid, "selector": "#lexical-editor"})
        assert not err and read["text"] == draft1, f"Expected {draft1!r}, got {read!r}"
        print("PASS [1/7]: Lexical multiline + Unicode emoji + blank lines survived reconciliation and focus blur.")

        # 1b. Lexical append (clear=False)
        extra = "\n\nFourth paragraph ✅"
        err, res = tool("browser_type", {
            "tabId": tid, "selector": "#lexical-editor", "text": extra, "clear": False, "submit": False
        })
        assert not err, f"Lexical append failed: {res}"
        err, read = tool("browser_read_page", {"tabId": tid, "selector": "#lexical-editor"})
        assert not err and read["text"] == draft1 + extra, f"Append mismatch: {read!r}"
        print("PASS [2/7]: Lexical append (clear=False) preserved existing paragraphs and appended cleanly.")

        # 1c. Lexical clear to empty
        err, res = tool("browser_type", {
            "tabId": tid, "selector": "#lexical-editor", "text": "", "clear": True, "submit": False
        })
        assert not err and res["valueLength"] == 0, f"Lexical clear failed: {res}"
        print("PASS [3/7]: Lexical clear (text='') emptied composer and verified 0 length.")

        # 2. Plain contenteditable (no paste listener -> execCommand fallback)
        plain_draft = "Plain A 🚀\n\nPlain B"
        err, res = tool("browser_type", {
            "tabId": tid, "selector": "#plain-editor", "text": plain_draft, "clear": True, "submit": False
        })
        assert not err and res["verified"] is True, f"Plain editable failed: {res}"
        err, res = tool("browser_type", {
            "tabId": tid, "selector": "#plain-editor", "text": " + Plain C", "clear": False, "submit": False
        })
        assert not err and res["verified"] is True, f"Plain editable append failed: {res}"
        err, read = tool("browser_read_page", {"tabId": tid, "selector": "#plain-editor"})
        assert not err and read["text"] == plain_draft + " + Plain C", f"Plain read mismatch: {read!r}"
        print("PASS [4/7]: Plain contenteditable multiline + append persisted via native editing engine.")

        # 3. Rejecting editor MUST return isError=True and NEVER dispatch Enter or click submit
        err, res = tool("browser_type", {
            "tabId": tid, "selector": "#rejecting-editor", "text": "Should fail", "clear": True, "submit": True
        })
        assert err is True and "did not persist" in res.get("text", ""), f"Expected rejection error, got: {res}"

        err, res = tool("browser_fill_form", {
            "tabId": tid,
            "fields": [{"selector": "#rejecting-editor", "value": "Should also fail"}],
            "submitSelector": "#form-submit"
        })
        assert err is True and "did not persist" in res.get("text", ""), f"Expected fill_form error, got: {res}"

        err, metrics = tool("browser_read_page", {"tabId": tid, "selector": "#metrics"})
        assert not err and metrics["text"] == "enter=0 submits=0", f"Unexpected Enter/submit side effect: {metrics}"
        print("PASS [5/7]: Rejected edits returned clear errors and blocked both Enter and form submission.")

        # 4. Standard input, multiline textarea, and password masking
        err, res = tool("browser_fill_form", {
            "tabId": tid,
            "fields": [
                {"selector": "#std-input", "value": "Alice"},
                {"selector": "#std-password", "value": "SuperSecret123!"},
                {"selector": "#std-textarea", "value": "Row 1\n\nRow 2 🎉"}
            ]
        })
        assert not err and res["filledCount"] == 3, f"Standard fill_form failed: {res}"
        assert res["fields"][1]["masked"] is True, f"Password not masked: {res}"
        assert "SuperSecret123!" not in json.dumps(res), "Password leaked in response!"
        print("PASS [6/7]: Standard input, multiline textarea, and password masking all passed.")

        # 5. Snapshot still masks password value
        err, snap = tool("browser_snapshot", {"tabId": tid, "compact": True, "selector": "main"})
        assert not err and "SuperSecret123!" not in json.dumps(snap) and "[masked len=15]" in snap["tree"], snap
        print("PASS [7/7]: browser_snapshot preserved password masking ([masked len=15]).")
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
