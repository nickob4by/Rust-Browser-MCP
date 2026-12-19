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

/// Build a compact JS expression that locates the first matching `<input type="file">`
/// element across the main document, shadow roots, and same-origin iframes.
#[cfg(any(target_os = "windows", test))]
fn build_find_file_input_expr(selector: &str) -> String {
    let sel_json = serde_json::to_string(selector).unwrap_or_else(|_| "\"input[type=\\\"file\\\"]\"".to_string());
    format!(
        r#"(() => {{
  const sel = {sel_json};
  const search = (root, q) => {{
    try {{
      const direct = root.querySelector(q);
      if (direct) return direct;
    }} catch (_) {{}}
    const all = root.querySelectorAll ? root.querySelectorAll('*') : [];
    for (let i = 0; i < all.length; i++) {{
      const el = all[i];
      if (el.shadowRoot) {{
        const found = search(el.shadowRoot, q);
        if (found) return found;
      }}
    }}
    const frames = root.querySelectorAll ? root.querySelectorAll('iframe') : [];
    for (let i = 0; i < frames.length; i++) {{
      try {{
        if (frames[i].contentDocument) {{
          const found = search(frames[i].contentDocument, q);
          if (found) return found;
        }}
      }} catch (_) {{}}
    }}
    return null;
  }};
  return search(document, sel) || (sel !== 'input[type="file"]' ? search(document, 'input[type="file"]') : null);
}})()"#
    )
}

/// Attach local files to a file input (`<input type="file">`) via WebView2 DevTools Protocol
/// (`Runtime.evaluate` objectId -> `DOM.setFileInputFiles`, with lightweight `DOM.getDocument(depth=0)`
/// + `DOM.querySelector` fallback), bypassing the OS file dialog and avoiding oversized pierced DOM dumps.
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
    let reply_eval = reply_cell.clone();
    let core_eval = core.clone();
    let selector_eval = selector.clone();
    let files_eval = validated.clone();

    let eval_handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(
        move |hr, eval_json| {
            let object_id = if hr.is_ok() {
                serde_json::from_str::<Value>(&eval_json)
                    .ok()
                    .and_then(|v| {
                        v.get("result")
                            .and_then(|r| r.get("objectId"))
                            .and_then(|oid| oid.as_str())
                            .map(|s| s.to_string())
                    })
            } else {
                None
            };

            if let Some(oid) = object_id {
                let reply_set = reply_eval.clone();
                let selector_set = selector_eval.clone();
                let files_set = files_eval.clone();
                let set_handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(
                    move |hr_set, _set_json| {
                        if let Some((req_id, tx)) = reply_set.borrow_mut().take() {
                            let resp = match hr_set {
                                Ok(()) => RpcResponse::ok(
                                    req_id,
                                    json!({
                                        "uploaded": true,
                                        "tabId": tab_id,
                                        "selector": selector_set,
                                        "files": files_set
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
                let set_params = HSTRING::from(json!({ "objectId": oid, "files": files_eval }).to_string());
                if let Err(e) = unsafe {
                    core_eval.CallDevToolsProtocolMethod(
                        w!("DOM.setFileInputFiles"),
                        &set_params,
                        &set_handler,
                    )
                } {
                    if let Some((req_id, tx)) = reply_eval.borrow_mut().take() {
                        let _ = tx.send(RpcResponse::err(
                            req_id,
                            format!("DOM.setFileInputFiles call failed: {e}"),
                        ));
                    }
                }
                return Ok(());
            }

            // Fallback: lightweight DOM.getDocument(depth=0) -> DOM.querySelector -> DOM.setFileInputFiles.
            let reply_doc = reply_eval.clone();
            let core_doc = core_eval.clone();
            let selector_doc = selector_eval.clone();
            let files_doc = files_eval.clone();

            let doc_handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(
                move |hr_doc, doc_json| {
                    if let Err(e) = hr_doc {
                        if let Some((req_id, tx)) = reply_doc.borrow_mut().take() {
                            let _ = tx.send(RpcResponse::err(
                                req_id,
                                format!("CDP DOM.getDocument failed: {e}"),
                            ));
                        }
                        return Ok(());
                    }
                    let root_id = serde_json::from_str::<Value>(&doc_json)
                        .ok()
                        .and_then(|v| v.get("root").and_then(|r| r.get("nodeId")).and_then(|n| n.as_i64()))
                        .unwrap_or(0);
                    if root_id <= 0 {
                        if let Some((req_id, tx)) = reply_doc.borrow_mut().take() {
                            let _ = tx.send(RpcResponse::err(
                                req_id,
                                format!(
                                    "File input matching selector '{selector_doc}' not found (Runtime.evaluate returned no objectId and DOM.getDocument returned no root nodeId)."
                                ),
                            ));
                        }
                        return Ok(());
                    }

                    let reply_qs = reply_doc.clone();
                    let core_qs = core_doc.clone();
                    let selector_qs = selector_doc.clone();
                    let files_qs = files_doc.clone();

                    let qs_handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(
                        move |hr_qs, qs_json| {
                            let node_id = if hr_qs.is_ok() {
                                serde_json::from_str::<Value>(&qs_json)
                                    .ok()
                                    .and_then(|v| v.get("nodeId").and_then(|n| n.as_i64()))
                                    .unwrap_or(0)
                            } else {
                                0
                            };
                            if node_id <= 0 {
                                if let Some((req_id, tx)) = reply_qs.borrow_mut().take() {
                                    let _ = tx.send(RpcResponse::err(
                                        req_id,
                                        format!(
                                            "File input matching selector '{selector_qs}' not found in DOM, shadow roots, or iframes."
                                        ),
                                    ));
                                }
                                return Ok(());
                            }

                            let reply_set = reply_qs.clone();
                            let selector_set = selector_qs.clone();
                            let files_set = files_qs.clone();
                            let set_handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(
                                move |hr_set, _set_json| {
                                    if let Some((req_id, tx)) = reply_set.borrow_mut().take() {
                                        let resp = match hr_set {
                                            Ok(()) => RpcResponse::ok(
                                                req_id,
                                                json!({
                                                    "uploaded": true,
                                                    "tabId": tab_id,
                                                    "selector": selector_set,
                                                    "files": files_set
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

                            let set_params = HSTRING::from(
                                json!({ "nodeId": node_id, "files": files_qs }).to_string(),
                            );
                            if let Err(e) = unsafe {
                                core_qs.CallDevToolsProtocolMethod(
                                    w!("DOM.setFileInputFiles"),
                                    &set_params,
                                    &set_handler,
                                )
                            } {
                                if let Some((req_id, tx)) = reply_qs.borrow_mut().take() {
                                    let _ = tx.send(RpcResponse::err(
                                        req_id,
                                        format!("DOM.setFileInputFiles call failed: {e}"),
                                    ));
                                }
                            }
                            Ok(())
                        },
                    ));

                    let qs_params = HSTRING::from(
                        json!({ "nodeId": root_id, "selector": selector_doc }).to_string(),
                    );
                    if let Err(e) = unsafe {
                        core_doc.CallDevToolsProtocolMethod(
                            w!("DOM.querySelector"),
                            &qs_params,
                            &qs_handler,
                        )
                    } {
                        if let Some((req_id, tx)) = reply_doc.borrow_mut().take() {
                            let _ = tx.send(RpcResponse::err(
                                req_id,
                                format!("DOM.querySelector call failed: {e}"),
                            ));
                        }
                    }
                    Ok(())
                },
            ));

            let doc_params = HSTRING::from(r#"{"depth":0}"#);
            if let Err(e) = unsafe {
                core_eval.CallDevToolsProtocolMethod(w!("DOM.getDocument"), &doc_params, &doc_handler)
            } {
                if let Some((req_id, tx)) = reply_eval.borrow_mut().take() {
                    let _ = tx.send(RpcResponse::err(
                        req_id,
                        format!("DOM.getDocument call failed: {e}"),
                    ));
                }
            }
            Ok(())
        },
    ));

    let eval_params = HSTRING::from(
        json!({
            "expression": build_find_file_input_expr(&selector),
            "returnByValue": false
        })
        .to_string(),
    );
    if let Err(e) = unsafe {
        core.CallDevToolsProtocolMethod(w!("Runtime.evaluate"), &eval_params, &eval_handler)
    } {
        if let Some((req_id, tx)) = reply_cell.borrow_mut().take() {
            let _ = tx.send(RpcResponse::err(
                req_id,
                format!("Runtime.evaluate call failed: {e}"),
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
