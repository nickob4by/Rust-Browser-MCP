# AI Agent Automated Setup Guide — Rust Browser MCP

This document is written for AI coding agents (Antigravity, Claude, OpenCode, Codex, Cursor, etc.) to automatically install, build, configure, and verify **Rust Browser MCP** on the user's machine.

## 1. Prerequisites Check

### Windows
Verify Rust and Microsoft Edge WebView2 Runtime are installed:

```powershell
rustc --version
cargo --version
Get-ItemProperty "HKLM:\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}" -ErrorAction SilentlyContinue | Select-Object pv
```

- If `rustc`/`cargo` is missing, instruct the user to install Rust via `https://rustup.rs/` (or `winget install Rustlang.Rustup`).
- WebView2 Runtime is pre-installed on Windows 10/11. If missing, install the Evergreen WebView2 Runtime from Microsoft.

### Arch Linux (Wayland & X11)
Install the GTK3 + WebKitGTK 4.1 system dependencies required by `tao` and `wry`:

```bash
sudo pacman -S --needed base-devel pkgconf gtk3 webkit2gtk-4.1 libsoup3
```

If `rustc`/`cargo` is missing, install Rust via `sudo pacman -S --needed rustup` (then `rustup default stable`) or `https://rustup.rs/`.

> On Linux, `Rust-Browser-MCP` embeds its tabs inside a `gtk::Fixed` container (`build_gtk`), so it runs natively on both **Wayland** (Hyprland, Sway, GNOME, KDE) and **X11**. Sessions persist in `~/.local/share/RustBrowserMCP/profile`, and the local RPC token in `~/.rust-browser-mcp/token` is created with `0600` permissions.

## 2. Clone, Test, and Build

Clone the repository into a clean local directory (e.g., `$env:USERPROFILE\Rust-Browser-MCP` or `D:\Rust-Browser-MCP`):

```powershell
git clone https://github.com/nickob4by/Rust-Browser-MCP.git "$env:USERPROFILE\Rust-Browser-MCP"
Set-Location "$env:USERPROFILE\Rust-Browser-MCP"
cargo test
cargo build --release
```

Verify both files exist in `target\release\`:
- `rust-browser-mcp.exe`
- `WebView2Loader.dll` (copied automatically by `build.rs`)

## 3. Smoke-Test the MCP Stdio Server

Run this non-destructive smoke test to confirm the binary speaks JSON-RPC 2.0 MCP cleanly and advertises all 22 core tools:

```powershell
$exe = (Resolve-Path ".\target\release\rust-browser-mcp.exe").Path
@(
  '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}',
  '{"jsonrpc":"2.0","id":2,"method":"tools/list"}',
  '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"browser_status","arguments":{}}}'
) | & $exe --mcp-stdio
```

Expected output:
1. `id: 1` returns `serverInfo.name: "rust-browser-mcp"`.
2. `id: 2` returns `tools` array with 22 core `browser_*` tools.
3. `id: 3` returns `browser_status` JSON (`connected: false` until the GUI browser is launched, or `connected: true` if already open).

## 4. Register the MCP Server in Your Client Config

Use forward slashes for the absolute path to `rust-browser-mcp.exe` (replace `<INSTALL_DIR>` with the actual clone path):

```json
{
  "mcpServers": {
    "rust-browser-mcp": {
      "command": "<INSTALL_DIR>/target/release/rust-browser-mcp.exe",
      "args": ["--mcp-stdio"]
    }
  }
}
```

Optional environment variables:
- `RUST_BROWSER_MCP_PORT`: Override the local loopback RPC port (default `18790`).
- `RUST_BROWSER_MCP_TOKEN`: Override the auto-generated 256-bit local auth token (default `~/.rust-browser-mcp/token`).

## 5. Final Handoff to the User

After configuring the MCP server and confirming the smoke test passed, give the user:
1. The exact command to launch the browser:
   ```powershell
   <INSTALL_DIR>\target\release\rust-browser-mcp.exe
   ```
2. A reminder that they can open a tab and log in to their sites (Facebook, Gmail, GitHub, etc.) — sessions persist automatically in `%LOCALAPPDATA%\RustBrowserMCP\profile`.
3. A reminder to restart/reload their AI client if required so it picks up the new `rust-browser-mcp` MCP server, then verify live connectivity by calling `browser_status` and `browser_list_tabs`.

## 6. Extending with Custom Toolpacks

Agents can add domain-specific tools cleanly without touching the core browser engine:
1. Create a new module under `src/mcp/tools/<your_pack>.rs` defining tool schemas and input validators.
2. Register the module in `src/mcp/tools/mod.rs` inside `ToolRegistry::default_registry()`.
3. Add corresponding handlers in `src/browser/app.rs` (or `assets/dom_bridge.js` for structured DOM actions).
4. Run `cargo test` and `cargo build --release`.
