use serde_json::{json, Value};
use std::path::PathBuf;
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::WindowBuilder;
use tokio::sync::oneshot;
use wry::{WebContext, WebView, WebViewBuilder};

use crate::core::protocol::RpcResponse;
use crate::core::security::{
    assert_safe_http_url, normalize_address_bar_input, DomainPolicy, PolicyMode,
};

use super::rpc_server::run_rpc_server;
use super::screenshot::capture_png_response;
use super::tabs::{chrome_bar_bounds, TabManager};

const CHROME_BAR_HTML: &str = include_str!("../../assets/chrome_bar.html");
const DEFAULT_HOME_URL: &str = "https://www.google.com";

#[derive(Debug)]
pub enum BrowserEvent {
    ChromeUi(String),
    DomIpc {
        tab_id: u64,
        body: String,
    },
    TabTitleChanged {
        tab_id: u64,
        title: String,
    },
    TabPageLoad {
        tab_id: u64,
        url: String,
        finished: bool,
    },
    RpcCall {
        id: String,
        tool: String,
        args: Value,
        reply: oneshot::Sender<RpcResponse>,
    },
}

struct GuardrailState {
    takeover_active: bool,
    takeover_reason: Option<String>,
    read_only: bool,
    kill_switch: bool,
    policy: DomainPolicy,
}

impl GuardrailState {
    fn new() -> Self {
        Self {
            takeover_active: false,
            takeover_reason: None,
            read_only: false,
            kill_switch: false,
            policy: DomainPolicy::load_default(),
        }
    }
}

fn is_mutating_tool(tool: &str) -> bool {
    matches!(
        tool,
        "browser_open_tab"
            | "browser_close_tab"
            | "browser_navigate"
            | "browser_go_back"
            | "browser_go_forward"
            | "browser_reload"
            | "browser_click"
            | "browser_type"
            | "browser_fill_form"
            | "browser_select"
            | "browser_hover"
            | "browser_scroll"
            | "browser_press_key"
    )
}

pub fn run_browser(port: u16, token: String, profile_dir: PathBuf) -> Result<(), String> {
    std::fs::create_dir_all(&profile_dir)
        .map_err(|e| format!("Failed to create profile dir {}: {e}", profile_dir.display()))?;

    let event_loop = EventLoopBuilder::<BrowserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let window = WindowBuilder::new()
        .with_title("Rust Browser MCP")
        .with_inner_size(LogicalSize::new(1280.0, 860.0))
        .build(&event_loop)
        .map_err(|e| format!("Failed to create window: {e}"))?;

    let mut web_context = WebContext::new(Some(profile_dir.clone()));

    let chrome_proxy = proxy.clone();
    let chrome_webview = WebViewBuilder::with_web_context(&mut web_context)
        .with_html(CHROME_BAR_HTML)
        .with_bounds(chrome_bar_bounds(&window))
        .with_ipc_handler(move |req| {
            let _ = chrome_proxy.send_event(BrowserEvent::ChromeUi(req.into_body()));
        })
        .build_as_child(&window)
        .map_err(|e| format!("Failed to build chrome bar WebView: {e}"))?;

    let mut tab_manager = TabManager::new();
    let mut guardrails = GuardrailState::new();

    // Open initial user login tab
    let _ = tab_manager.open_tab(
        &window,
        &mut web_context,
        proxy.clone(),
        DEFAULT_HOME_URL,
        true,
        false,
    );

    // Spawn Tokio runtime for the local loopback RPC server
    let rpc_proxy = proxy.clone();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("Failed to start Tokio runtime");
        rt.block_on(async move {
            if let Err(e) = run_rpc_server(port, token, rpc_proxy).await {
                eprintln!("[rust-browser-mcp] RPC server error: {e}");
            }
        });
    });

    push_chrome_state(&chrome_webview, &tab_manager, &guardrails, port);

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                *control_flow = ControlFlow::Exit;
            }
            Event::WindowEvent {
                event: WindowEvent::Resized(_),
                ..
            } => {
                let _ = chrome_webview.set_bounds(chrome_bar_bounds(&window));
                tab_manager.resize_all(&window);
            }
            Event::UserEvent(user_event) => match user_event {
                BrowserEvent::ChromeUi(body) => {
                    handle_chrome_ui(
                        &body,
                        &window,
                        &mut web_context,
                        &proxy,
                        &mut tab_manager,
                        &mut guardrails,
                    );
                    push_chrome_state(&chrome_webview, &tab_manager, &guardrails, port);
                }
                BrowserEvent::DomIpc { tab_id, body } => {
                    tab_manager.handle_dom_ipc(tab_id, &body);
                }
                BrowserEvent::TabTitleChanged { tab_id, title } => {
                    tab_manager.on_title_changed(tab_id, title);
                    push_chrome_state(&chrome_webview, &tab_manager, &guardrails, port);
                }
                BrowserEvent::TabPageLoad {
                    tab_id,
                    url,
                    finished,
                } => {
                    tab_manager.on_page_load(tab_id, url, finished);
                    push_chrome_state(&chrome_webview, &tab_manager, &guardrails, port);
                }
                BrowserEvent::RpcCall {
                    id,
                    tool,
                    args,
                    reply,
                } => {
                    let ui_dirty = handle_rpc_tool(
                        id,
                        &tool,
                        args,
                        reply,
                        &window,
                        &mut web_context,
                        &proxy,
                        &mut tab_manager,
                        &mut guardrails,
                        port,
                    );
                    if ui_dirty {
                        push_chrome_state(&chrome_webview, &tab_manager, &guardrails, port);
                    }
                }
            },
            _ => {}
        }
    });
}

fn push_chrome_state(
    chrome_webview: &WebView,
    tab_manager: &TabManager,
    guardrails: &GuardrailState,
    port: u16,
) {
    let payload = json!({
        "tabs": tab_manager.summaries(),
        "activeUrl": tab_manager.active_url(),
        "takeoverActive": guardrails.takeover_active,
        "readOnly": guardrails.read_only,
        "killSwitch": guardrails.kill_switch,
        "port": port,
    });
    if let Ok(serialized) = serde_json::to_string(&payload) {
        let script = format!(
            "window.__updateChromeState && window.__updateChromeState({serialized});"
        );
        let _ = chrome_webview.evaluate_script(&script);
    }
}

fn handle_chrome_ui(
    body: &str,
    window: &tao::window::Window,
    web_context: &mut WebContext,
    proxy: &tao::event_loop::EventLoopProxy<BrowserEvent>,
    tab_manager: &mut TabManager,
    guardrails: &mut GuardrailState,
) {
    let Ok(msg) = serde_json::from_str::<Value>(body) else {
        return;
    };
    let action = msg.get("action").and_then(|v| v.as_str()).unwrap_or("");

    match action {
        "new_tab" => {
            let _ = tab_manager.open_tab(
                window,
                web_context,
                proxy.clone(),
                DEFAULT_HOME_URL,
                true,
                false,
            );
        }
        "switch_tab" => {
            if let Some(tid) = msg.get("tabId").and_then(|v| v.as_u64()) {
                let _ = tab_manager.switch_tab(tid);
            }
        }
        "close_tab" => {
            if let Some(tid) = msg.get("tabId").and_then(|v| v.as_u64()) {
                if let Ok(empty) = tab_manager.close_tab(tid) {
                    if empty {
                        let _ = tab_manager.open_tab(
                            window,
                            web_context,
                            proxy.clone(),
                            DEFAULT_HOME_URL,
                            true,
                            false,
                        );
                    }
                }
            }
        }
        "navigate" => {
            if let Some(raw) = msg.get("url").and_then(|v| v.as_str()) {
                if let Ok(url) = normalize_address_bar_input(raw) {
                    if let Some(active_id) = tab_manager.active_tab_id() {
                        if let Some(tab) = tab_manager.get_mut(active_id) {
                            tab.url = url.to_string();
                            let _ = tab.webview.load_url(url.as_str());
                        }
                    }
                }
            }
        }
        "go_back" => {
            if let Some(id) = tab_manager.active_tab_id() {
                if let Some(tab) = tab_manager.get(id) {
                    let _ = tab.webview.evaluate_script("history.back();");
                }
            }
        }
        "go_forward" => {
            if let Some(id) = tab_manager.active_tab_id() {
                if let Some(tab) = tab_manager.get(id) {
                    let _ = tab.webview.evaluate_script("history.forward();");
                }
            }
        }
        "reload" => {
            if let Some(id) = tab_manager.active_tab_id() {
                if let Some(tab) = tab_manager.get(id) {
                    let _ = tab.webview.evaluate_script("location.reload();");
                }
            }
        }
        "toggle_takeover" => {
            guardrails.takeover_active = !guardrails.takeover_active;
            if !guardrails.takeover_active {
                guardrails.takeover_reason = None;
            }
        }
        "toggle_readonly" => {
            guardrails.read_only = !guardrails.read_only;
        }
        "toggle_kill_switch" => {
            guardrails.kill_switch = !guardrails.kill_switch;
        }
        _ => {}
    }
}

fn resolve_wait_until(args: &Value) -> &str {
    if let Some(w) = args.get("waitUntil").and_then(|v| v.as_str()) {
        return w;
    }
    if args.get("waitForLoad").and_then(|v| v.as_bool()) == Some(false) {
        return "none";
    }
    "complete"
}

#[allow(clippy::too_many_arguments)]
fn handle_rpc_tool(
    id: String,
    tool: &str,
    args: Value,
    reply: oneshot::Sender<RpcResponse>,
    window: &tao::window::Window,
    web_context: &mut WebContext,
    proxy: &tao::event_loop::EventLoopProxy<BrowserEvent>,
    tab_manager: &mut TabManager,
    guardrails: &mut GuardrailState,
    port: u16,
) -> bool {
    // Always allow status & takeover queries
    if tool == "browser_status" {
        let active_tab = tab_manager
            .active_tab_id()
            .and_then(|tid| tab_manager.get(tid))
            .map(|t| {
                json!({
                    "tabId": t.id,
                    "title": t.title,
                    "url": t.url,
                    "isAiTab": t.is_ai_tab
                })
            });
        let policy_mode = match guardrails.policy.mode {
            PolicyMode::Denylist => "denylist",
            PolicyMode::Allowlist => "allowlist",
        };
        let _ = reply.send(RpcResponse::ok(
            id,
            json!({
                "connected": true,
                "engine": "rust-webview2",
                "rpcPort": port,
                "killSwitch": guardrails.kill_switch,
                "takeoverActive": guardrails.takeover_active,
                "takeoverReason": guardrails.takeover_reason,
                "readOnly": guardrails.read_only,
                "policyMode": policy_mode,
                "aiTabCount": tab_manager.ai_tab_count(),
                "aiTabCap": tab_manager.ai_tab_cap(),
                "totalTabs": tab_manager.summaries().len(),
                "activeTab": active_tab
            }),
        ));
        return false;
    }

    if tool == "browser_request_takeover" {
        let reason = args
            .get("reason")
            .and_then(|v| v.as_str())
            .unwrap_or("Human input required (login, 2FA, or CAPTCHA).")
            .to_string();
        if !guardrails.takeover_active {
            guardrails.takeover_active = true;
            guardrails.takeover_reason = Some(reason.clone());
            let _ = reply.send(RpcResponse::ok(
                id,
                json!({
                    "status": "waiting_for_user",
                    "takeoverActive": true,
                    "reason": reason,
                    "message": "AI paused. Ask the user to complete their action in Rust Browser MCP and click 'Resume AI'."
                }),
            ));
            return true;
        } else {
            let _ = reply.send(RpcResponse::ok(
                id,
                json!({
                    "status": "waiting_for_user",
                    "takeoverActive": true,
                    "reason": guardrails.takeover_reason
                }),
            ));
            return false;
        }
    }

    // Enforce safety guardrails
    if guardrails.kill_switch {
        let _ = reply.send(RpcResponse::err(
            id,
            "Blocked: Stop AI kill switch is active in Rust Browser MCP.",
        ));
        return false;
    }
    if guardrails.takeover_active {
        let _ = reply.send(RpcResponse::err(
            id,
            "Paused: Take Over mode is active. Wait for the user to click 'Resume AI'.",
        ));
        return false;
    }
    if guardrails.read_only && is_mutating_tool(tool) {
        let _ = reply.send(RpcResponse::err(
            id,
            format!("Blocked: Read-Only mode is enabled (rejected '{tool}')."),
        ));
        return false;
    }

    let requested_tab_id = args.get("tabId").and_then(|v| v.as_u64());

    match tool {
        "browser_list_tabs" => {
            let _ = reply.send(RpcResponse::ok(id, json!({ "tabs": tab_manager.summaries() })));
            false
        }
        "browser_open_tab" => {
            let raw_url = args.get("url").and_then(|v| v.as_str()).unwrap_or("");
            let url = match assert_safe_http_url(raw_url) {
                Ok(u) => u,
                Err(e) => {
                    let _ = reply.send(RpcResponse::err(id, e));
                    return false;
                }
            };
            if let Err(e) = guardrails.policy.check_url(&url) {
                let _ = reply.send(RpcResponse::err(id, e));
                return false;
            }
            let make_active = args.get("active").and_then(|v| v.as_bool()).unwrap_or(true);
            let wait_until = resolve_wait_until(&args);
            match tab_manager.open_tab(
                window,
                web_context,
                proxy.clone(),
                url.as_str(),
                make_active,
                true,
            ) {
                Ok(tab_id) => {
                    let payload = json!({ "tabId": tab_id, "url": url.as_str(), "active": make_active });
                    match wait_until {
                        "none" => {
                            let _ = reply.send(RpcResponse::ok(id, payload));
                        }
                        "domcontentloaded" | "selector" => {
                            tab_manager.register_dcl_waiter(tab_id, id, payload, reply);
                        }
                        _ => {
                            tab_manager.register_load_waiter(tab_id, id, payload, reply);
                        }
                    }
                    true
                }
                Err(e) => {
                    let _ = reply.send(RpcResponse::err(id, e));
                    false
                }
            }
        }
        "browser_switch_tab" => {
            let Some(tid) = requested_tab_id else {
                let _ = reply.send(RpcResponse::err(id, "tabId is required."));
                return false;
            };
            match tab_manager.switch_tab(tid) {
                Ok(()) => {
                    let _ = reply.send(RpcResponse::ok(id, json!({ "switched": true, "tabId": tid })));
                    true
                }
                Err(e) => {
                    let _ = reply.send(RpcResponse::err(id, e));
                    false
                }
            }
        }
        "browser_close_tab" => {
            let tid = match tab_manager.resolve_tab_id(requested_tab_id) {
                Ok(t) => t,
                Err(e) => {
                    let _ = reply.send(RpcResponse::err(id, e));
                    return false;
                }
            };
            match tab_manager.close_tab(tid) {
                Ok(empty) => {
                    if empty {
                        let _ = tab_manager.open_tab(
                            window,
                            web_context,
                            proxy.clone(),
                            DEFAULT_HOME_URL,
                            true,
                            false,
                        );
                    }
                    let _ = reply.send(RpcResponse::ok(id, json!({ "closed": true, "tabId": tid })));
                    true
                }
                Err(e) => {
                    let _ = reply.send(RpcResponse::err(id, e));
                    false
                }
            }
        }
        "browser_navigate" => {
            let raw_url = args.get("url").and_then(|v| v.as_str()).unwrap_or("");
            let url = match assert_safe_http_url(raw_url) {
                Ok(u) => u,
                Err(e) => {
                    let _ = reply.send(RpcResponse::err(id, e));
                    return false;
                }
            };
            if let Err(e) = guardrails.policy.check_url(&url) {
                let _ = reply.send(RpcResponse::err(id, e));
                return false;
            }
            let tid = match tab_manager.resolve_tab_id(requested_tab_id) {
                Ok(t) => t,
                Err(e) => {
                    let _ = reply.send(RpcResponse::err(id, e));
                    return false;
                }
            };
            let wait_until = resolve_wait_until(&args);
            let load_result = if let Some(tab) = tab_manager.get_mut(tid) {
                tab.url = url.to_string();
                tab.loading = true;
                tab.webview.load_url(url.as_str()).map_err(|e| format!("Navigation failed: {e}"))
            } else {
                Err(format!("Tab {tid} not found."))
            };
            match load_result {
                Ok(()) => {
                    let payload = json!({ "navigated": true, "tabId": tid, "url": url.as_str() });
                    match wait_until {
                        "none" => {
                            let _ = reply.send(RpcResponse::ok(id, payload));
                        }
                        "domcontentloaded" | "selector" => {
                            tab_manager.register_dcl_waiter(tid, id, payload, reply);
                        }
                        _ => {
                            tab_manager.register_load_waiter(tid, id, payload, reply);
                        }
                    }
                    true
                }
                Err(e) => {
                    let _ = reply.send(RpcResponse::err(id, e));
                    false
                }
            }
        }
        "browser_go_back" | "browser_go_forward" | "browser_reload" => {
            let tid = match tab_manager.resolve_tab_id(requested_tab_id) {
                Ok(t) => t,
                Err(e) => {
                    let _ = reply.send(RpcResponse::err(id, e));
                    return false;
                }
            };
            let js = match tool {
                "browser_go_back" => "history.back();",
                "browser_go_forward" => "history.forward();",
                _ => "location.reload();",
            };
            if let Some(tab) = tab_manager.get(tid) {
                let _ = tab.webview.evaluate_script(js);
                let _ = reply.send(RpcResponse::ok(id, json!({ "ok": true, "tabId": tid })));
            }
            false
        }
        "browser_screenshot" => {
            let tid = match tab_manager.resolve_tab_id(requested_tab_id) {
                Ok(t) => t,
                Err(e) => {
                    let _ = reply.send(RpcResponse::err(id, e));
                    return false;
                }
            };
            let Some(tab) = tab_manager.get(tid) else {
                let _ = reply.send(RpcResponse::err(id, format!("Tab {tid} not found.")));
                return false;
            };
            let url = tab.url.clone();
            capture_png_response(&tab.webview, id, tid, url, reply);
            false
        }
        "browser_snapshot"
        | "browser_read_page"
        | "browser_click"
        | "browser_type"
        | "browser_fill_form"
        | "browser_select"
        | "browser_hover"
        | "browser_scroll"
        | "browser_press_key"
        | "browser_wait_for"
        | "browser_dom_batch" => {
            let tid = match tab_manager.resolve_tab_id(requested_tab_id) {
                Ok(t) => t,
                Err(e) => {
                    let _ = reply.send(RpcResponse::err(id, e));
                    return false;
                }
            };
            if let Some(tab) = tab_manager.get(tid) {
                if let Ok(parsed) = url::Url::parse(&tab.url) {
                    if let Err(e) = guardrails.policy.check_url(&parsed) {
                        let _ = reply.send(RpcResponse::err(id, e));
                        return false;
                    }
                }
            }
            let dom_action = if tool == "browser_dom_batch" {
                "batch"
            } else {
                tool.strip_prefix("browser_").unwrap_or(tool)
            };
            tab_manager.dispatch_dom_action(tid, id, dom_action, &args, reply);
            false
        }
        other => {
            let _ = reply.send(RpcResponse::err(id, format!("Unknown tool: {other}")));
            false
        }
    }
}
