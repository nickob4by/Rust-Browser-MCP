use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::{UserAttentionType, WindowBuilder};
use tokio::sync::oneshot;
use wry::{WebContext, WebView, WebViewBuilder};

use crate::core::protocol::RpcResponse;
use crate::core::security::{
    assert_safe_http_url, default_downloads_dir, normalize_address_bar_input, DomainPolicy,
    PolicyMode,
};

use super::rpc_server::run_rpc_server;
use super::screenshot::capture_png_response;
use super::tabs::{chrome_bar_bounds, DomIpcSignal, TabManager};
use super::upload::upload_files_response;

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
    DownloadCompleted {
        url: String,
        path: Option<String>,
        success: bool,
    },
    NewWindowRequested {
        source_tab_id: u64,
        url: String,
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
    takeover_tab_id: Option<u64>,
    takeover_kind: Option<String>,
    auto_login_popup: bool,
    resume_grace_until: HashMap<u64, Instant>,
    read_only: bool,
    kill_switch: bool,
    policy: DomainPolicy,
}

impl GuardrailState {
    fn new(auto_login_popup: bool) -> Self {
        Self {
            takeover_active: false,
            takeover_reason: None,
            takeover_tab_id: None,
            takeover_kind: None,
            auto_login_popup,
            resume_grace_until: HashMap::new(),
            read_only: false,
            kill_switch: false,
            policy: DomainPolicy::load_default(),
        }
    }

    fn in_resume_grace(&self, tab_id: u64) -> bool {
        self.resume_grace_until
            .get(&tab_id)
            .map(|until| Instant::now() < *until)
            .unwrap_or(false)
    }

    fn clear_takeover(&mut self, grace_tab_id: Option<u64>) {
        let tid = grace_tab_id.or(self.takeover_tab_id);
        if let Some(t) = tid {
            self.resume_grace_until
                .insert(t, Instant::now() + Duration::from_secs(10));
        }
        self.takeover_active = false;
        self.takeover_reason = None;
        self.takeover_tab_id = None;
        self.takeover_kind = None;
    }
}

fn bring_window_to_front(window: &tao::window::Window) {
    window.set_minimized(false);
    window.set_visible(true);
    window.set_always_on_top(true);
    window.set_always_on_top(false);
    window.set_focus();
    window.request_user_attention(Some(UserAttentionType::Informational));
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
            | "messenger_prepare_message"
            | "messenger_send_verified"
            | "browser_type"
            | "browser_fill_form"
            | "browser_select"
            | "browser_hover"
            | "browser_scroll"
            | "browser_press_key"
            | "browser_upload_file"
    )
}

pub fn run_browser(
    port: u16,
    token: String,
    profile_dir: PathBuf,
    auto_login_popup: bool,
) -> Result<(), String> {
    std::fs::create_dir_all(&profile_dir)
        .map_err(|e| format!("Failed to create profile dir {}: {e}", profile_dir.display()))?;

    let event_loop = EventLoopBuilder::<BrowserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let window = WindowBuilder::new()
        .with_title("Rust Browser MCP")
        .with_inner_size(LogicalSize::new(1280.0, 860.0))
        .build(&event_loop)
        .map_err(|e| format!("Failed to create window: {e}"))?;

    #[cfg(target_os = "linux")]
    let gtk_container = {
        use gtk::prelude::*;
        use tao::platform::unix::WindowExtUnix;
        let fixed = gtk::Fixed::new();
        let vbox = window
            .default_vbox()
            .ok_or_else(|| "Failed to access GTK default vbox for window.".to_string())?;
        vbox.pack_start(&fixed, true, true, 0);
        fixed.show_all();
        fixed
    };

    let mut web_context = WebContext::new(Some(profile_dir.clone()));

    let chrome_proxy = proxy.clone();
    let chrome_builder = WebViewBuilder::with_web_context(&mut web_context)
        .with_html(CHROME_BAR_HTML)
        .with_bounds(chrome_bar_bounds(&window))
        .with_ipc_handler(move |req| {
            let _ = chrome_proxy.send_event(BrowserEvent::ChromeUi(req.into_body()));
        });
    #[cfg(not(target_os = "linux"))]
    let chrome_webview = chrome_builder
        .build_as_child(&window)
        .map_err(|e| format!("Failed to build chrome bar WebView: {e}"))?;
    #[cfg(target_os = "linux")]
    let chrome_webview = {
        use wry::WebViewBuilderExtUnix;
        chrome_builder
            .build_gtk(&gtk_container)
            .map_err(|e| format!("Failed to build chrome bar WebView: {e}"))?
    };

    let downloads_dir = default_downloads_dir();
    let _ = std::fs::create_dir_all(&downloads_dir);
    #[cfg(not(target_os = "linux"))]
    let mut tab_manager = TabManager::new(downloads_dir);
    #[cfg(target_os = "linux")]
    let mut tab_manager = TabManager::new(downloads_dir, gtk_container.clone());
    let mut guardrails = GuardrailState::new(auto_login_popup);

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
                    match tab_manager.handle_dom_ipc(tab_id, &body) {
                        DomIpcSignal::None => {}
                        DomIpcSignal::AuthRequired { tab_id, kind, url } => {
                            if guardrails.auto_login_popup
                                && !guardrails.takeover_active
                                && !guardrails.kill_switch
                                && !guardrails.in_resume_grace(tab_id)
                            {
                                let host = url::Url::parse(&url)
                                    .ok()
                                    .and_then(|u| u.host_str().map(|s| s.to_string()))
                                    .unwrap_or_else(|| "this site".to_string());
                                let reason = match kind.as_str() {
                                    "2fa" => format!("2FA verification required on {host} — complete below"),
                                    "captcha" => format!("Human verification required on {host} — complete below"),
                                    _ => format!("Login required on {host} — sign in below"),
                                };
                                guardrails.takeover_active = true;
                                guardrails.takeover_reason = Some(reason.clone());
                                guardrails.takeover_tab_id = Some(tab_id);
                                guardrails.takeover_kind = Some(kind.clone());
                                let _ = tab_manager.switch_tab(tab_id);
                                bring_window_to_front(&window);
                                tab_manager.show_login_hud(tab_id, &kind, &reason);
                                push_chrome_state(&chrome_webview, &tab_manager, &guardrails, port);
                            }
                        }
                        DomIpcSignal::HudResume { tab_id } => {
                            guardrails.clear_takeover(Some(tab_id));
                            tab_manager.hide_all_login_huds();
                            push_chrome_state(&chrome_webview, &tab_manager, &guardrails, port);
                        }
                        DomIpcSignal::HudStop => {
                            guardrails.kill_switch = true;
                            guardrails.clear_takeover(None);
                            tab_manager.hide_all_login_huds();
                            push_chrome_state(&chrome_webview, &tab_manager, &guardrails, port);
                        }
                    }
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
                BrowserEvent::DownloadCompleted { url, path, success } => {
                    tab_manager.on_download_completed(url, path, success);
                }
                BrowserEvent::NewWindowRequested { source_tab_id, url } => {
                    if let Ok(safe_url) = assert_safe_http_url(&url) {
                        if guardrails.policy.check_url(&safe_url).is_ok() {
                            let is_ai = tab_manager.is_ai_tab(source_tab_id);
                            if tab_manager
                                .open_tab(
                                    &window,
                                    &mut web_context,
                                    proxy.clone(),
                                    safe_url.as_str(),
                                    true,
                                    is_ai,
                                )
                                .is_ok()
                            {
                                push_chrome_state(&chrome_webview, &tab_manager, &guardrails, port);
                            }
                        }
                    }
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
        "takeoverTabId": guardrails.takeover_tab_id,
        "takeoverKind": guardrails.takeover_kind,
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
            if guardrails.takeover_active {
                guardrails.clear_takeover(None);
                tab_manager.hide_all_login_huds();
            } else {
                guardrails.takeover_active = true;
                guardrails.takeover_tab_id = tab_manager.active_tab_id();
                guardrails.takeover_reason = Some("Manual Take Over active".to_string());
                if let Some(tid) = guardrails.takeover_tab_id {
                    tab_manager.show_login_hud(tid, "takeover", "Your Turn · AI Paused — click Done when ready");
                }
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
                "engine": if cfg!(target_os = "windows") {
                    "rust-webview2"
                } else if cfg!(target_os = "linux") {
                    "rust-webkitgtk"
                } else {
                    "rust-wkwebview"
                },
                "rpcPort": port,
                "killSwitch": guardrails.kill_switch,
                "takeoverActive": guardrails.takeover_active,
                "takeoverReason": guardrails.takeover_reason,
                "takeoverTabId": guardrails.takeover_tab_id,
                "takeoverKind": guardrails.takeover_kind,
                "autoLoginPopup": guardrails.auto_login_popup,
                "readOnly": guardrails.read_only,
                "policyMode": policy_mode,
                "aiTabCount": tab_manager.ai_tab_count(),
                "aiTabCap": tab_manager.ai_tab_cap(),
                "totalTabs": tab_manager.summaries().len(),
                "activeTab": active_tab,
                "downloadsDir": tab_manager.downloads_dir().display().to_string(),
                "recentDownloads": tab_manager.recent_downloads()
            }),
        ));
        return false;
    }

    if tool == "browser_request_takeover" {
        let reason = args
            .get("reason")
            .and_then(|v| v.as_str())
            .unwrap_or("Login or human input required — sign in below, then click 'Done · Resume AI'.")
            .to_string();

        let target_tab_id = if let Some(raw_url) = args.get("url").and_then(|v| v.as_str()) {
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
            match tab_manager.open_tab(window, web_context, proxy.clone(), url.as_str(), true, false) {
                Ok(tid) => Some(tid),
                Err(e) => {
                    let _ = reply.send(RpcResponse::err(id, e));
                    return false;
                }
            }
        } else {
            args.get("tabId")
                .and_then(|v| v.as_u64())
                .or_else(|| tab_manager.active_tab_id())
        };

        if let Some(tid) = target_tab_id {
            let _ = tab_manager.switch_tab(tid);
            tab_manager.show_login_hud(tid, "login", &reason);
        }
        bring_window_to_front(window);

        guardrails.takeover_active = true;
        guardrails.takeover_reason = Some(reason.clone());
        guardrails.takeover_tab_id = target_tab_id;
        guardrails.takeover_kind = Some("login".to_string());

        let _ = reply.send(RpcResponse::ok(
            id,
            json!({
                "status": "waiting_for_user",
                "takeoverActive": true,
                "tabId": target_tab_id,
                "reason": reason,
                "message": "Browser popped up to the foreground for human login. Ask the user to sign in and click 'Done · Resume AI', then check browser_status."
            }),
        ));
        return true;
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
            let same_doc_hash_only = tab_manager
                .get(tid)
                .and_then(|t| url::Url::parse(&t.url).ok())
                .map(|prev| {
                    prev.scheme() == url.scheme()
                        && prev.host_str() == url.host_str()
                        && prev.port() == url.port()
                        && prev.path() == url.path()
                        && prev.query() == url.query()
                        && prev.fragment() != url.fragment()
                })
                .unwrap_or(false);
            let load_result = if let Some(tab) = tab_manager.get_mut(tid) {
                tab.url = url.to_string();
                tab.loading = !same_doc_hash_only;
                tab.webview.load_url(url.as_str()).map_err(|e| format!("Navigation failed: {e}"))
            } else {
                Err(format!("Tab {tid} not found."))
            };
            match load_result {
                Ok(()) => {
                    let payload = json!({ "navigated": true, "tabId": tid, "url": url.as_str() });
                    if same_doc_hash_only || wait_until == "none" {
                        let _ = reply.send(RpcResponse::ok(id, payload));
                    } else {
                        match wait_until {
                            "domcontentloaded" | "selector" => {
                                tab_manager.register_dcl_waiter(tid, id, payload, reply);
                            }
                            _ => {
                                tab_manager.register_load_waiter(tid, id, payload, reply);
                            }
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
            if tab_manager.active_tab_id() != Some(tid) {
                let _ = reply.send(RpcResponse::err(
                    id,
                    format!("Tab {tid} is not active. Call browser_switch_tab first before taking a screenshot."),
                ));
                return false;
            }
            let Some(tab) = tab_manager.get(tid) else {
                let _ = reply.send(RpcResponse::err(id, format!("Tab {tid} not found.")));
                return false;
            };
            let url = tab.url.clone();
            capture_png_response(&tab.webview, id, tid, url, reply);
            false
        }
        "browser_upload_file" => {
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
            if let Ok(parsed) = url::Url::parse(&tab.url) {
                if let Err(e) = guardrails.policy.check_url(&parsed) {
                    let _ = reply.send(RpcResponse::err(id, e));
                    return false;
                }
            }
            let selector = if let Some(r) = args.get("ref").and_then(|v| v.as_str()) {
                format!("[data-rbm-ref=\"{}\"]", r.replace('"', "\\\""))
            } else {
                args.get("selector")
                    .and_then(|v| v.as_str())
                    .unwrap_or("input[type='file']")
                    .to_string()
            };
            let files: Vec<String> = args
                .get("files")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            #[cfg(not(target_os = "linux"))]
            upload_files_response(&tab.webview, id, tid, selector, files, reply);
            #[cfg(target_os = "linux")]
            upload_files_response(
                &tab.webview,
                &tab.pending_upload,
                id,
                tid,
                selector,
                files,
                reply,
            );
            false
        }
        "messenger_get_state"
        | "messenger_prepare_message"
        | "messenger_send_verified"
        | "browser_snapshot"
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
