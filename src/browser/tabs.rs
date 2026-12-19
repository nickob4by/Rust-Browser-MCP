use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use tao::dpi::{LogicalPosition, LogicalSize};
use tao::event_loop::EventLoopProxy;
use tao::window::Window;
use tokio::sync::oneshot;
use wry::{PageLoadEvent, Rect, WebContext, WebView, WebViewBuilder};

use crate::core::protocol::RpcResponse;

use super::app::BrowserEvent;

pub const CHROME_BAR_HEIGHT: f64 = 76.0;
pub const DEFAULT_AI_TAB_CAP: usize = 2;
#[cfg(feature = "local-fixture")]
const DOM_BRIDGE_JS: &str = concat!("const RBM_CHAT_ORIGIN = 'http://127.0.0.1:18786';\n",include_str!("../../assets/dom_bridge.js"));
#[cfg(not(feature = "local-fixture"))]
const DOM_BRIDGE_JS: &str = concat!("const RBM_CHAT_ORIGIN = 'https://www.messenger.com';\n",include_str!("../../assets/dom_bridge.js"));

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadRecord {
    pub url: String,
    pub path: Option<String>,
    pub success: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TabSummary {
    pub tab_id: u64,
    pub title: String,
    pub url: String,
    pub active: bool,
    pub is_ai_tab: bool,
    pub loading: bool,
}

pub struct TabEntry {
    pub id: u64,
    pub webview: WebView,
    pub url: String,
    pub title: String,
    pub is_ai_tab: bool,
    pub loading: bool,
    #[cfg(target_os = "linux")]
    pub pending_upload: super::upload::PendingUploadQueue,
}

pub enum DomIpcSignal {
    None,
    AuthRequired {
        tab_id: u64,
        kind: String,
        url: String,
    },
    HudResume {
        tab_id: u64,
    },
    HudStop,
}

struct LoadWaiter {
    id: String,
    payload: Value,
    reply: oneshot::Sender<RpcResponse>,
}

pub struct TabManager {
    tabs: Vec<TabEntry>,
    next_id: u64,
    active_tab_id: Option<u64>,
    ai_tab_cap: usize,
    downloads_dir: PathBuf,
    recent_downloads: Vec<DownloadRecord>,
    pending_dom: HashMap<String, oneshot::Sender<RpcResponse>>,
    pending_load: HashMap<u64, Vec<LoadWaiter>>,
    pending_dcl: HashMap<u64, Vec<LoadWaiter>>,
    #[cfg(target_os = "linux")]
    gtk_container: gtk::Fixed,
}

impl TabManager {
    #[cfg(not(target_os = "linux"))]
    pub fn new(downloads_dir: PathBuf) -> Self {
        Self {
            tabs: Vec::new(),
            next_id: 1,
            active_tab_id: None,
            ai_tab_cap: DEFAULT_AI_TAB_CAP,
            downloads_dir,
            recent_downloads: Vec::new(),
            pending_dom: HashMap::new(),
            pending_load: HashMap::new(),
            pending_dcl: HashMap::new(),
        }
    }

    #[cfg(target_os = "linux")]
    pub fn new(downloads_dir: PathBuf, gtk_container: gtk::Fixed) -> Self {
        Self {
            tabs: Vec::new(),
            next_id: 1,
            active_tab_id: None,
            ai_tab_cap: DEFAULT_AI_TAB_CAP,
            downloads_dir,
            recent_downloads: Vec::new(),
            pending_dom: HashMap::new(),
            pending_load: HashMap::new(),
            pending_dcl: HashMap::new(),
            gtk_container,
        }
    }

    pub fn downloads_dir(&self) -> &Path {
        &self.downloads_dir
    }

    pub fn recent_downloads(&self) -> &[DownloadRecord] {
        &self.recent_downloads
    }

    pub fn on_download_completed(&mut self, url: String, path: Option<String>, success: bool) {
        self.recent_downloads.push(DownloadRecord { url, path, success });
        if self.recent_downloads.len() > 20 {
            let excess = self.recent_downloads.len() - 20;
            self.recent_downloads.drain(0..excess);
        }
    }

    pub fn open_tab(
        &mut self,
        window: &Window,
        web_context: &mut WebContext,
        proxy: EventLoopProxy<BrowserEvent>,
        url: &str,
        make_active: bool,
        is_ai_tab: bool,
    ) -> Result<u64, String> {
        // Enforce AI tab cap by closing the oldest inactive AI tab first
        if is_ai_tab {
            let ai_ids: Vec<u64> = self
                .tabs
                .iter()
                .filter(|t| t.is_ai_tab)
                .map(|t| t.id)
                .collect();
            if ai_ids.len() >= self.ai_tab_cap {
                let oldest_inactive = ai_ids
                    .iter()
                    .copied()
                    .find(|id| Some(*id) != self.active_tab_id);
                if let Some(evict_id) = oldest_inactive.or_else(|| ai_ids.first().copied()) {
                    let _ = self.close_tab(evict_id);
                }
            }
        }

        let tab_id = self.next_id;
        self.next_id += 1;

        let bounds = content_bounds(window);
        let ipc_proxy = proxy.clone();
        let title_proxy = proxy.clone();
        let load_proxy = proxy.clone();
        let dl_done_proxy = proxy.clone();
        let new_win_proxy = proxy.clone();
        let dl_dir = self.downloads_dir.clone();

        let builder = WebViewBuilder::with_web_context(web_context)
            .with_url(url)
            .with_bounds(bounds)
            .with_visible(make_active || self.active_tab_id.is_none())
            .with_initialization_script(DOM_BRIDGE_JS)
            .with_devtools(true)
            .with_download_started_handler(move |_url, destination| {
                let file_name = destination
                    .file_name()
                    .map(|n| n.to_os_string())
                    .unwrap_or_else(|| std::ffi::OsString::from("download.bin"));
                let _ = std::fs::create_dir_all(&dl_dir);
                *destination = dl_dir.join(file_name);
                true
            })
            .with_download_completed_handler(move |url, filepath, success| {
                let _ = dl_done_proxy.send_event(BrowserEvent::DownloadCompleted {
                    url,
                    path: filepath.map(|p| p.display().to_string()),
                    success,
                });
            })
            .with_document_title_changed_handler(move |title| {
                let _ = title_proxy.send_event(BrowserEvent::TabTitleChanged { tab_id, title });
            })
            .with_on_page_load_handler(move |event, loaded_url| {
                let finished = matches!(event, PageLoadEvent::Finished);
                let _ = load_proxy.send_event(BrowserEvent::TabPageLoad {
                    tab_id,
                    url: loaded_url,
                    finished,
                });
            })
            .with_ipc_handler(move |req| {
                let body = req.into_body();
                let _ = ipc_proxy.send_event(BrowserEvent::DomIpc { tab_id, body });
            })
            .with_new_window_req_handler(move |url| {
                let _ = new_win_proxy.send_event(BrowserEvent::NewWindowRequested {
                    source_tab_id: tab_id,
                    url,
                });
                false
            });

        #[cfg(not(target_os = "linux"))]
        let webview = builder
            .build_as_child(window)
            .map_err(|e| format!("Failed to create tab WebView: {e}"))?;

        #[cfg(target_os = "linux")]
        let (webview, pending_upload) = {
            use wry::WebViewBuilderExtUnix;
            let webview = builder
                .build_gtk(&self.gtk_container)
                .map_err(|e| format!("Failed to create tab WebView: {e}"))?;
            let queue = super::upload::new_pending_upload_queue();
            super::upload::attach_file_chooser_handler(&webview, queue.clone());
            (webview, queue)
        };

        let entry = TabEntry {
            id: tab_id,
            webview,
            url: url.to_string(),
            title: url.to_string(),
            is_ai_tab,
            loading: true,
            #[cfg(target_os = "linux")]
            pending_upload,
        };
        self.tabs.push(entry);

        if make_active || self.active_tab_id.is_none() {
            self.switch_tab(tab_id)?;
        }

        Ok(tab_id)
    }

    pub fn switch_tab(&mut self, tab_id: u64) -> Result<(), String> {
        if !self.tabs.iter().any(|t| t.id == tab_id) {
            return Err(format!("Tab {tab_id} not found."));
        }
        self.active_tab_id = Some(tab_id);
        for tab in &self.tabs {
            let _ = tab.webview.set_visible(tab.id == tab_id);
        }
        Ok(())
    }

    pub fn close_tab(&mut self, tab_id: u64) -> Result<bool, String> {
        let Some(pos) = self.tabs.iter().position(|t| t.id == tab_id) else {
            return Err(format!("Tab {tab_id} not found."));
        };
        self.tabs.remove(pos);
        self.pending_load.remove(&tab_id);
        self.pending_dcl.remove(&tab_id);

        if self.active_tab_id == Some(tab_id) {
            self.active_tab_id = self
                .tabs
                .get(pos.saturating_sub(1))
                .or_else(|| self.tabs.first())
                .map(|t| t.id);
            if let Some(new_active) = self.active_tab_id {
                let _ = self.switch_tab(new_active);
            }
        }
        Ok(self.tabs.is_empty())
    }

    pub fn resize_all(&self, window: &Window) {
        let bounds = content_bounds(window);
        for tab in &self.tabs {
            let _ = tab.webview.set_bounds(bounds);
        }
    }

    pub fn active_tab_id(&self) -> Option<u64> {
        self.active_tab_id
    }

    pub fn is_ai_tab(&self, tab_id: u64) -> bool {
        self.tabs
            .iter()
            .find(|t| t.id == tab_id)
            .map(|t| t.is_ai_tab)
            .unwrap_or(false)
    }

    pub fn resolve_tab_id(&self, requested: Option<u64>) -> Result<u64, String> {
        match requested {
            Some(id) => {
                if self.tabs.iter().any(|t| t.id == id) {
                    Ok(id)
                } else {
                    Err(format!("Tab {id} not found."))
                }
            }
            None => self
                .active_tab_id
                .ok_or_else(|| "No active tab is open.".to_string()),
        }
    }

    pub fn get(&self, tab_id: u64) -> Option<&TabEntry> {
        self.tabs.iter().find(|t| t.id == tab_id)
    }

    pub fn get_mut(&mut self, tab_id: u64) -> Option<&mut TabEntry> {
        self.tabs.iter_mut().find(|t| t.id == tab_id)
    }

    pub fn active_url(&self) -> String {
        self.active_tab_id
            .and_then(|id| self.get(id))
            .map(|t| t.url.clone())
            .unwrap_or_default()
    }

    pub fn summaries(&self) -> Vec<TabSummary> {
        self.tabs
            .iter()
            .map(|t| TabSummary {
                tab_id: t.id,
                title: t.title.clone(),
                url: t.url.clone(),
                active: self.active_tab_id == Some(t.id),
                is_ai_tab: t.is_ai_tab,
                loading: t.loading,
            })
            .collect()
    }

    pub fn ai_tab_count(&self) -> usize {
        self.tabs.iter().filter(|t| t.is_ai_tab).count()
    }

    pub fn ai_tab_cap(&self) -> usize {
        self.ai_tab_cap
    }

    pub fn on_title_changed(&mut self, tab_id: u64, title: String) {
        if let Some(tab) = self.get_mut(tab_id) {
            if !title.trim().is_empty() {
                tab.title = title;
            }
        }
    }

    pub fn on_page_load(&mut self, tab_id: u64, url: String, finished: bool) {
        if let Some(tab) = self.get_mut(tab_id) {
            if !url.is_empty() {
                tab.url = url;
            }
            tab.loading = !finished;
        }
        if finished {
            if let Some(waiters) = self.pending_load.remove(&tab_id) {
                for w in waiters {
                    let _ = w.reply.send(RpcResponse::ok(w.id, w.payload));
                }
            }
        }
    }

    pub fn register_load_waiter(
        &mut self,
        tab_id: u64,
        id: String,
        payload: Value,
        reply: oneshot::Sender<RpcResponse>,
    ) {
        self.pending_load
            .entry(tab_id)
            .or_default()
            .push(LoadWaiter { id, payload, reply });
    }

    pub fn register_dcl_waiter(
        &mut self,
        tab_id: u64,
        id: String,
        payload: Value,
        reply: oneshot::Sender<RpcResponse>,
    ) {
        self.pending_dcl
            .entry(tab_id)
            .or_default()
            .push(LoadWaiter { id, payload, reply });
    }

    pub fn dispatch_dom_action(
        &mut self,
        tab_id: u64,
        request_id: String,
        action: &str,
        args: &Value,
        reply: oneshot::Sender<RpcResponse>,
    ) {
        let Some(pos) = self.tabs.iter().position(|t| t.id == tab_id) else {
            let _ = reply.send(RpcResponse::err(request_id, format!("Tab {tab_id} not found.")));
            return;
        };

        let req_id_json = serde_json::to_string(&request_id).unwrap_or_else(|_| "\"\"".to_string());
        let action_json = serde_json::to_string(action).unwrap_or_else(|_| "\"\"".to_string());
        let args_json = serde_json::to_string(args).unwrap_or_else(|_| "{}".to_string());
        let script = format!(
            "window.__rustBrowserMcp && window.__rustBrowserMcp.dispatch({req_id_json}, {action_json}, {args_json});"
        );

        self.pending_dom.insert(request_id.clone(), reply);
        if let Err(e) = self.tabs[pos].webview.evaluate_script(&script) {
            if let Some(tx) = self.pending_dom.remove(&request_id) {
                let _ = tx.send(RpcResponse::err(request_id, format!("Failed to dispatch DOM action: {e}")));
            }
        }
    }

    pub fn show_login_hud(&self, tab_id: u64, kind: &str, reason: &str) {
        if let Some(tab) = self.get(tab_id) {
            let payload = serde_json::json!({ "kind": kind, "reason": reason });
            if let Ok(json_str) = serde_json::to_string(&payload) {
                let script = format!(
                    "window.__rustBrowserMcp && window.__rustBrowserMcp.showLoginHud({json_str});"
                );
                let _ = tab.webview.evaluate_script(&script);
            }
        }
    }

    pub fn hide_all_login_huds(&self) {
        for tab in &self.tabs {
            let _ = tab.webview.evaluate_script(
                "window.__rustBrowserMcp && window.__rustBrowserMcp.hideLoginHud();",
            );
        }
    }

    pub fn handle_dom_ipc(&mut self, tab_id: u64, body: &str) -> DomIpcSignal {
        let Ok(msg) = serde_json::from_str::<Value>(body) else {
            return DomIpcSignal::None;
        };
        let msg_type = msg.get("type").and_then(|v| v.as_str()).unwrap_or("");
        if msg_type == "dom_ready" {
            if let Some(waiters) = self.pending_dcl.remove(&tab_id) {
                for w in waiters {
                    let _ = w.reply.send(RpcResponse::ok(w.id, w.payload));
                }
            }
            return DomIpcSignal::None;
        }
        if msg_type == "auth_required" {
            let kind = msg
                .get("kind")
                .and_then(|v| v.as_str())
                .unwrap_or("login")
                .to_string();
            let url = msg
                .get("url")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            return DomIpcSignal::AuthRequired { tab_id, kind, url };
        }
        if msg_type == "hud_resume" {
            return DomIpcSignal::HudResume { tab_id };
        }
        if msg_type == "hud_stop" {
            return DomIpcSignal::HudStop;
        }
        if msg_type != "dom_result" {
            return DomIpcSignal::None;
        }
        let Some(req_id) = msg.get("requestId").and_then(|v| v.as_str()) else {
            return DomIpcSignal::None;
        };
        if let Some(tx) = self.pending_dom.remove(req_id) {
            let ok = msg.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
            if ok {
                let res = msg.get("result").cloned().unwrap_or(Value::Null);
                let _ = tx.send(RpcResponse::ok(req_id, res));
            } else {
                let err = msg
                    .get("error")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Unknown DOM error")
                    .to_string();
                let _ = tx.send(RpcResponse::err(req_id, err));
            }
        }
        DomIpcSignal::None
    }
}

pub fn content_bounds(window: &Window) -> Rect {
    let scale = window.scale_factor();
    let logical = window.inner_size().to_logical::<f64>(scale);
    let height = (logical.height - CHROME_BAR_HEIGHT).max(1.0);
    Rect {
        position: LogicalPosition::new(0.0, CHROME_BAR_HEIGHT).into(),
        size: LogicalSize::new(logical.width.max(1.0), height).into(),
    }
}

pub fn chrome_bar_bounds(window: &Window) -> Rect {
    let scale = window.scale_factor();
    let logical = window.inner_size().to_logical::<f64>(scale);
    Rect {
        position: LogicalPosition::new(0.0, 0.0).into(),
        size: LogicalSize::new(logical.width.max(1.0), CHROME_BAR_HEIGHT).into(),
    }
}
