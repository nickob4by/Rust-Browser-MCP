use serde_json::{json, Value};
use std::path::Path;
use tokio::sync::oneshot;
use wry::WebView;

use crate::core::protocol::RpcResponse;

/// Normalize and validate local file paths before passing them to Chromium CDP.
pub fn validate_upload_paths(files: &[String]) -> Result<Vec<String>, String> {
    if files.is_empty() {
        return Err("'files' must contain at least one local file path.".to_string());
    }
    let mut resolved = Vec::with_capacity(files.len());
    for raw in files {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err("File path entries cannot be empty.".to_string());
        }
        let path = Path::new(trimmed);
        if !path.exists() {
            return Err(format!("File not found: {trimmed}"));
        }
        if !path.is_file() {
            return Err(format!("Path is not a regular file: {trimmed}"));
        }
        let canon = std::fs::canonicalize(path)
            .map_err(|e| format!("Failed to resolve file path '{trimmed}': {e}"))?;
        let mut s = canon.to_string_lossy().to_string();
        // Chromium CDP DOM.setFileInputFiles expects standard Windows paths without \\?\ prefix.
        if let Some(stripped) = s.strip_prefix(r"\\?\") {
            s = stripped.to_string();
        }
        resolved.push(s);
    }
    Ok(resolved)
}

/// Recursively search a pierced CDP `DOM.getDocument` tree (children, shadowRoots,
/// and iframe `contentDocument`s) for the first `<input type="file">` node and return
/// its `backendNodeId`.
#[cfg(target_os = "windows")]
fn find_file_input_backend_node_id(node: &Value) -> Option<i64> {
    if node.get("nodeName").and_then(|v| v.as_str()).map(|s| s.eq_ignore_ascii_case("INPUT")).unwrap_or(false) {
        if let Some(attrs) = node.get("attributes").and_then(|v| v.as_array()) {
            let mut i = 0;
            while i + 1 < attrs.len() {
                if attrs[i].as_str().map(|k| k.eq_ignore_ascii_case("type")).unwrap_or(false)
                    && attrs[i + 1].as_str().map(|v| v.eq_ignore_ascii_case("file")).unwrap_or(false)
                {
                    return node.get("backendNodeId").and_then(|b| b.as_i64());
                }
                i += 2;
            }
        }
    }
    if let Some(doc) = node.get("contentDocument") {
        if let Some(found) = find_file_input_backend_node_id(doc) {
            return Some(found);
        }
    }
    if let Some(shadows) = node.get("shadowRoots").and_then(|v| v.as_array()) {
        for s in shadows {
            if let Some(found) = find_file_input_backend_node_id(s) {
                return Some(found);
            }
        }
    }
    if let Some(children) = node.get("children").and_then(|v| v.as_array()) {
        for c in children {
            if let Some(found) = find_file_input_backend_node_id(c) {
                return Some(found);
            }
        }
    }
    None
}

/// Attach local files to a file input (`<input type="file">`) via WebView2 DevTools Protocol
/// (`DOM.getDocument` -> `DOM.querySelector` / pierced iframe & shadow-DOM fallback -> `DOM.setFileInputFiles`),
/// bypassing the OS file dialog.
#[cfg(target_os = "windows")]
pub fn upload_files_response(
    webview: &WebView,
    id: String,
    tab_id: u64,
    selector: String,
    files: Vec<String>,
    reply: oneshot::Sender<RpcResponse>,
) {
    use std::cell::RefCell;
    use std::rc::Rc;
    use webview2_com::CallDevToolsProtocolMethodCompletedHandler;
    use windows_core::{w, HSTRING};
    use wry::WebViewExtWindows;

    let validated = match validate_upload_paths(&files) {
        Ok(v) => v,
        Err(e) => {
            let _ = reply.send(RpcResponse::err(id, e));
            return;
        }
    };

    let controller = webview.controller();
    let core = match unsafe { controller.CoreWebView2() } {
        Ok(c) => c,
        Err(e) => {
            let _ = reply.send(RpcResponse::err(
                id,
                format!("Failed to access CoreWebView2: {e}"),
            ));
            return;
        }
    };

    let reply_cell = Rc::new(RefCell::new(Some((id, reply))));
    let reply_step1 = reply_cell.clone();
    let core_step1 = core.clone();
    let selector_step1 = selector.clone();

    let doc_handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(
        move |hr, result_json| {
            if let Err(e) = hr {
                if let Some((req_id, tx)) = reply_step1.borrow_mut().take() {
                    let _ = tx.send(RpcResponse::err(
                        req_id,
                        format!("CDP DOM.getDocument failed: {e}"),
                    ));
                }
                return Ok(());
            }
            let parsed_doc = serde_json::from_str::<Value>(&result_json).ok();
            let root_node = parsed_doc.as_ref().and_then(|v| v.get("root"));
            let root_id = root_node
                .and_then(|r| r.get("nodeId").and_then(|n| n.as_i64()))
                .unwrap_or(0);
            let pierced_backend_id = root_node.and_then(find_file_input_backend_node_id);

            if root_id <= 0 && pierced_backend_id.is_none() {
                if let Some((req_id, tx)) = reply_step1.borrow_mut().take() {
                    let _ = tx.send(RpcResponse::err(
                        req_id,
                        "CDP DOM.getDocument returned no root nodeId.",
                    ));
                }
                return Ok(());
            }

            let reply_step2 = reply_step1.clone();
            let core_step2 = core_step1.clone();
            let selector_step2 = selector_step1.clone();
            let files_step2 = validated.clone();

            let qs_handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(
                move |hr2, qs_json| {
                    let node_id = if hr2.is_ok() {
                        serde_json::from_str::<Value>(&qs_json)
                            .ok()
                            .and_then(|v| v.get("nodeId").and_then(|n| n.as_i64()))
                            .unwrap_or(0)
                    } else {
                        0
                    };

                    let set_params = if node_id > 0 {
                        json!({ "nodeId": node_id, "files": files_step2 }).to_string()
                    } else if let Some(bid) = pierced_backend_id {
                        json!({ "backendNodeId": bid, "files": files_step2 }).to_string()
                    } else {
                        if let Some((req_id, tx)) = reply_step2.borrow_mut().take() {
                            let _ = tx.send(RpcResponse::err(
                                req_id,
                                format!(
                                    "File input matching selector '{selector_step2}' not found in DOM, shadow roots, or iframes."
                                ),
                            ));
                        }
                        return Ok(());
                    };

                    let reply_step3 = reply_step2.clone();
                    let selector_step3 = selector_step2.clone();
                    let files_step3 = files_step2.clone();

                    let set_handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(
                        move |hr3, _set_json| {
                            if let Some((req_id, tx)) = reply_step3.borrow_mut().take() {
                                let resp = match hr3 {
                                    Ok(()) => RpcResponse::ok(
                                        req_id,
                                        json!({
                                            "uploaded": true,
                                            "tabId": tab_id,
                                            "selector": selector_step3,
                                            "files": files_step3
                                        }),
                                    ),
                                    Err(e) => RpcResponse::err(
                                        req_id,
                                        format!("CDP DOM.setFileInputFiles failed: {e}"),
                                    ),
                                };
                                let _ = tx.send(resp);
                            }
                            Ok(())
                        },
                    ));

                    let set_params_h = HSTRING::from(set_params);
                    if let Err(e) = unsafe {
                        core_step2.CallDevToolsProtocolMethod(
                            w!("DOM.setFileInputFiles"),
                            &set_params_h,
                            &set_handler,
                        )
                    } {
                        if let Some((req_id, tx)) = reply_step2.borrow_mut().take() {
                            let _ = tx.send(RpcResponse::err(
                                req_id,
                                format!("DOM.setFileInputFiles call failed: {e}"),
                            ));
                        }
                    }
                    Ok(())
                },
            ));

            let qs_params = json!({
                "nodeId": root_id,
                "selector": selector_step1
            })
            .to_string();
            let qs_params_h = HSTRING::from(qs_params);
            if let Err(e) = unsafe {
                core_step1.CallDevToolsProtocolMethod(
                    w!("DOM.querySelector"),
                    &qs_params_h,
                    &qs_handler,
                )
            } {
                if let Some((req_id, tx)) = reply_step1.borrow_mut().take() {
                    let _ = tx.send(RpcResponse::err(
                        req_id,
                        format!("DOM.querySelector call failed: {e}"),
                    ));
                }
            }
            Ok(())
        },
    ));

    let doc_params = HSTRING::from(r#"{"depth":-1,"pierce":true}"#);
    if let Err(e) = unsafe {
        core.CallDevToolsProtocolMethod(w!("DOM.getDocument"), &doc_params, &doc_handler)
    } {
        if let Some((req_id, tx)) = reply_cell.borrow_mut().take() {
            let _ = tx.send(RpcResponse::err(
                req_id,
                format!("DOM.getDocument call failed: {e}"),
            ));
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub fn upload_files_response(
    _webview: &WebView,
    id: String,
    _tab_id: u64,
    _selector: String,
    _files: Vec<String>,
    reply: oneshot::Sender<RpcResponse>,
) {
    let _ = reply.send(RpcResponse::err(
        id,
        "File upload is currently supported on Windows WebView2.",
    ));
}
