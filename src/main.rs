#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod browser;
mod core;
mod mcp;

use std::path::PathBuf;

use crate::core::security::{default_profile_dir, resolve_or_create_token, resolve_rpc_port};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();

    let mut mcp_stdio = false;
    let mut print_token = false;
    let mut auto_login_popup = true;
    let mut port_override: Option<u16> = None;
    let mut profile_override: Option<PathBuf> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--mcp-stdio" => mcp_stdio = true,
            "--print-token" => print_token = true,
            "--no-auto-login-popup" => auto_login_popup = false,
            "--port" => {
                if let Some(val) = args.get(i + 1) {
                    match val.parse::<u16>() {
                        Ok(p) => port_override = Some(p),
                        Err(_) => {
                            eprintln!("Invalid --port value: {val}");
                            std::process::exit(2);
                        }
                    }
                    i += 1;
                }
            }
            "--profile" => {
                if let Some(val) = args.get(i + 1) {
                    profile_override = Some(PathBuf::from(val));
                    i += 1;
                }
            }
            "-h" | "--help" => {
                println!(
                    "Rust Browser MCP v{}\n\nUsage:\n  rust-browser-mcp [OPTIONS]\n\nOptions:\n  --mcp-stdio            Run as a JSON-RPC 2.0 MCP server over stdin/stdout\n  --port <PORT>          Local loopback RPC port (default: 18790)\n  --profile <PATH>       Persistent WebView2 profile directory\n  --no-auto-login-popup  Disable automatic window pop-up on login/2FA screens\n  --print-token          Print local RPC token and exit\n  -h, --help             Show this help",
                    env!("CARGO_PKG_VERSION")
                );
                return;
            }
            other => {
                eprintln!("Unknown argument: {other}");
                std::process::exit(2);
            }
        }
        i += 1;
    }

    let (token, source) = match resolve_or_create_token() {
        Ok(t) => t,
        Err(e) => {
            eprintln!("Token error: {e}");
            std::process::exit(1);
        }
    };

    if print_token {
        println!("Token source: {source}");
        println!("Token: {token}");
        return;
    }

    let port = resolve_rpc_port(port_override);

    if mcp_stdio {
        if let Err(e) = mcp::stdio::run_mcp_stdio(port, token) {
            eprintln!("[rust-browser-mcp] stdio server failed: {e}");
            std::process::exit(1);
        }
    } else {
        let profile_dir = profile_override.unwrap_or_else(default_profile_dir);
        if let Err(e) = browser::app::run_browser(port, token, profile_dir, auto_login_popup) {
            eprintln!("[rust-browser-mcp] browser failed: {e}");
            std::process::exit(1);
        }
    }
}
