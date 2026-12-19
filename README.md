# Rust Browser MCP

See [Messenger tools and local performance comparison](docs/messenger.md) for the four conversation tools, optional persistent launcher, tracker integration and reproducible WebView2 benchmark.

A lightweight, native desktop web browser built in Rust (`tao` + `wry` / Microsoft Edge WebView2) with a built-in **Model Context Protocol (MCP)** server for local AI agents (Antigravity, OpenCode, Codex, Claude).

- **Real Chromium Engine (WebView2)** — Full modern web compatibility (Facebook, Gmail, GitHub, SPAs, OAuth logins) in a **1.67 MB** native binary with zero Node.js or Chrome extension dependencies.
- **Smart Login Pop-Up** — Automatically detects login, 2FA, and CAPTCHA screens, pops the browser window to the foreground on that tab with a floating **Done · Resume AI** banner, pauses AI while you sign in, and resumes seamlessly once you're done.
- **Persistent Login Tabs** — Log in once inside a browser tab and stay logged in across restarts (`%LOCALAPPDATA%\RustBrowserMCP\profile`).
- **22 Core MCP Tools + Extensible Toolpack Registry** — Tabs, navigation (`waitUntil: "complete" | "domcontentloaded" | "selector"`), compact scoped snapshots (`[ref=e1]`), page reading, form filling, native PNG screenshots, and multi-step `browser_run_workflow` with automatic intra-page DOM batching.
- **Built-In Safety Guardrails** — Strict `http(s)` URL validation, zero arbitrary JS `eval`, password value masking, **Take Over / Resume AI**, **Read-Only** mode, domain denylist/allowlist (`~/.rust-browser-mcp/policy.json`), and an instant **Stop AI** kill switch.

## Setup with an AI Agent (Copy & Paste)

Paste this prompt into your AI coding agent (Antigravity, Claude Code, OpenCode, Codex, etc.) to automatically clone, build, configure, and smoke-test **Rust Browser MCP**:

```text
Follow https://github.com/nickob4by/Rust-Browser-MCP/blob/main/AI_SETUP.md to install, build, configure, and test Rust Browser MCP on this computer. Run `cargo test`, `cargo build --release`, and the `--mcp-stdio` smoke test, then register `rust-browser-mcp` in my MCP config and give me the command to launch the browser.
```

> **Note:** If you forked this repo or changed the repository URL, replace the URL in the prompt above with your own repo link.

## Performance Highlights (vs Chrome MV3 Extension)

Measured head-to-head on Windows against identical loopback HTTP fixtures over real MCP stdio pipes ([full benchmark report](docs/performance-comparison.md)):

| Scenario | `Rust-Browser-MCP` | Chrome MV3 Extension | Speedup / Savings |
|---|---:|---:|---|
| **MCP Cold Start** | **37.70 ms** | 138.49 ms | **3.67× faster** |
| **MCP Stdio RAM** | **11.1 MB** | 60.3 MB (Node.js) | **81.6% less RAM** |
| `browser_list_tabs` | **0.20 ms** | 11.74 ms | **58.7× faster** |
| `snapshot_small` (`compact`) | **0.61 ms** | 14.51 ms | **23.8× faster** |
| `read_page_small` | **0.49 ms** | 10.21 ms | **20.8× faster** |
| `workflow_dom_batch_3` (3 DOM steps) | **1.70 ms** | 27.50 ms | **16.2× faster** |
| `workflow_nav_read` | **19.04 ms** | 65.35 ms | **3.43× faster** |
| `workflow_slow_early` (400 ms img, `waitUntil: "selector"`) | **28.72 ms** | 54.38 ms | **1.89× faster** |

## Manual Quick Start

### 1. Build

**Windows:**
```powershell
git clone https://github.com/nickob4by/Rust-Browser-MCP.git
cd Rust-Browser-MCP
cargo test
cargo build --release
```

**Arch Linux (Wayland & X11):**
```bash
sudo pacman -S --needed base-devel pkgconf gtk3 webkit2gtk-4.1 libsoup3
git clone https://github.com/nickob4by/Rust-Browser-MCP.git
cd Rust-Browser-MCP
cargo test
cargo build --release
```

### 2. Launch the Browser

**Windows:**
```powershell
.\target\release\rust-browser-mcp.exe
```

**Linux:**
```bash
./target/release/rust-browser-mcp
```

Open a tab and sign in to Facebook or any other sites you want your agents to work with. Sessions persist in `%LOCALAPPDATA%\RustBrowserMCP\profile` (Windows) or `~/.local/share/RustBrowserMCP/profile` (Linux).

### 3. Connect Your AI Agent (MCP Stdio Config)

```json
{
  "mcpServers": {
    "rust-browser-mcp": {
      "command": "/path/to/Rust-Browser-MCP/target/release/rust-browser-mcp",
      "args": ["--mcp-stdio"]
    }
  }
}
```
*(On Windows, use `rust-browser-mcp.exe`, e.g., `"D:/Rust-Browser-MCP/target/release/rust-browser-mcp.exe"`.)*

## CLI Options

- `rust-browser-mcp` — Launch the desktop browser + local loopback RPC bridge (`127.0.0.1:18790`).
- `rust-browser-mcp --mcp-stdio` — Run as a JSON-RPC 2.0 MCP server over `stdin`/`stdout`.
- `--port <PORT>` — Override the local RPC bridge port (or set `RUST_BROWSER_MCP_PORT`).
- `--profile <PATH>` — Override the persistent WebView2 user profile directory.
- `--no-auto-login-popup` — Disable automatic window pop-up when a login/2FA/CAPTCHA screen is detected.
- `--print-token` — Print the local 256-bit RPC auth token path/value.

## Adding Custom Toolpacks

`Rust-Browser-MCP` ships with 22 core browser primitives in `src/mcp/tools/core_tools.rs` and an extensible `ToolRegistry` in `src/mcp/tools/mod.rs`. Your agents can add domain-specific toolpacks (e.g. social media, CRM, or internal dashboards) as separate modules without modifying the core browser shell.

## License

MIT
