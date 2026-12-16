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

/// Attach local files to a file input (`<input type="file">`) via WebView2 DevTools Protocol
/// (`DOM.getDocument` -> `DOM.querySelector` -> `DOM.setFileInputFiles`), bypassing the OS dialog.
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
            let root_id = serde_json::from_str::<Value>(&result_json)
                .ok()
                .and_then(|v| v.pointer("/root/nodeId").and_then(|n| n.as_i64()))
                .unwrap_or(0);
            if root_id <= 0 {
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
                    if let Err(e) = hr2 {
                        if let Some((req_id, tx)) = reply_step2.borrow_mut().take() {
                            let _ = tx.send(RpcResponse::err(
                                req_id,
                                format!("CDP DOM.querySelector failed: {e}"),
                            ));
                        }
                        return Ok(());
                    }
                    let node_id = serde_json::from_str::<Value>(&qs_json)
                        .ok()
                        .and_then(|v| v.get("nodeId").and_then(|n| n.as_i64()))
                        .unwrap_or(0);
                    if node_id <= 0 {
                        if let Some((req_id, tx)) = reply_step2.borrow_mut().take() {
                            let _ = tx.send(RpcResponse::err(
                                req_id,
                                format!(
                                    "File input matching selector '{selector_step2}' not found in DOM."
                                ),
                            ));
                        }
                        return Ok(());
                    }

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

                    let set_params = json!({
                        "nodeId": node_id,
                        "files": files_step2
                    })
                    .to_string();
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

    let doc_params = HSTRING::from(r#"{"depth":1,"pierce":true}"#);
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
