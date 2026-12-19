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

/// Build a compact JS expression that locates the target element (preferring an `<input type="file">`,
/// its `<label>` target, or a descendant file input) across the main document, shadow roots, and
/// same-origin iframes. Stores the matched node on `window.__rbmUploadTarget` so non-file triggers
/// (buttons, menu items) can be activated via CDP `Page.setInterceptFileChooserDialog` + `Page.fileChooserOpened`.
#[cfg(any(target_os = "windows", target_os = "linux", test))]
fn build_find_file_input_expr(selector: &str) -> String {
    let sel_json =
        serde_json::to_string(selector).unwrap_or_else(|_| "\"input[type=\\\"file\\\"]\"".to_string());
    format!(
        r#"(() => {{
  const sel = {sel_json};
  const isFileInput = (el) => el && el.tagName === 'INPUT' && String(el.type || '').toLowerCase() === 'file';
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
  const matched = search(document, sel);
  if (matched) {{
    if (isFileInput(matched)) {{ window.__rbmUploadTarget = matched; return {{ found: true, isFileInput: true }}; }}
    if (matched.tagName === 'LABEL') {{
      if (isFileInput(matched.control)) {{ window.__rbmUploadTarget = matched.control; return {{ found: true, isFileInput: true }}; }}
      if (matched.htmlFor) {{
        const linked = document.getElementById(matched.htmlFor);
        if (isFileInput(linked)) {{ window.__rbmUploadTarget = linked; return {{ found: true, isFileInput: true }}; }}
      }}
    }}
    const nested = matched.querySelector ? matched.querySelector('input[type="file"]') : null;
    if (isFileInput(nested)) {{ window.__rbmUploadTarget = nested; return {{ found: true, isFileInput: true }}; }}
    window.__rbmUploadTarget = matched;
    return {{ found: true, isFileInput: false }};
  }}
  const anyFile = search(document, 'input[type="file"]');
  if (anyFile) {{ window.__rbmUploadTarget = anyFile; return {{ found: true, isFileInput: true }}; }}
  window.__rbmUploadTarget = null;
  return {{ found: false, isFileInput: false }};
}})()"#
    )
}

/// Attach local files to a file input (`<input type="file">`) or trigger button/label via WebView2
/// DevTools Protocol:
/// - Direct file inputs / labels / nested inputs: `DOM.setFileInputFiles { objectId, files }`
/// - Dynamic buttons / menu items (e.g. LinkedIn "Upload resume", Google Drive "File upload"):
///   `Page.setInterceptFileChooserDialog` + `Page.fileChooserOpened` -> `DOM.setFileInputFiles { backendNodeId, files }`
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
    use webview2_com::{
        CallDevToolsProtocolMethodCompletedHandler, DevToolsProtocolEventReceivedEventHandler,
    };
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
    let reply_probe = reply_cell.clone();
    let core_probe = core.clone();
    let selector_probe = selector.clone();
    let files_probe = validated.clone();

    let probe_handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(
        move |hr, probe_json| {
            let desc = if hr.is_ok() {
                serde_json::from_str::<Value>(&probe_json)
                    .ok()
                    .and_then(|v| v.get("result").and_then(|r| r.get("value")).cloned())
            } else {
                None
            };

            let found = desc
                .as_ref()
                .and_then(|v| v.get("found"))
                .and_then(|b| b.as_bool())
                .unwrap_or(false);
            let is_file_input = desc
                .as_ref()
                .and_then(|v| v.get("isFileInput"))
                .and_then(|b| b.as_bool())
                .unwrap_or(false);

            if found && is_file_input {
                let reply_obj = reply_probe.clone();
                let core_obj = core_probe.clone();
                let selector_obj = selector_probe.clone();
                let files_obj = files_probe.clone();

                let obj_handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(
                    move |hr_obj, obj_json| {
                        let object_id = if hr_obj.is_ok() {
                            serde_json::from_str::<Value>(&obj_json).ok().and_then(|v| {
                                v.get("result")
                                    .and_then(|r| r.get("objectId"))
                                    .and_then(|oid| oid.as_str())
                                    .map(|s| s.to_string())
                            })
                        } else {
                            None
                        };

                        let Some(oid) = object_id else {
                            if let Some((req_id, tx)) = reply_obj.borrow_mut().take() {
                                let _ = tx.send(RpcResponse::err(
                                    req_id,
                                    format!(
                                        "File input '{selector_obj}' resolved but objectId was missing."
                                    ),
                                ));
                            }
                            return Ok(());
                        };

                        let reply_set = reply_obj.clone();
                        let selector_set = selector_obj.clone();
                        let files_set = files_obj.clone();
                        let set_handler = CallDevToolsProtocolMethodCompletedHandler::create(
                            Box::new(move |hr_set, _set_json| {
                                if let Some((req_id, tx)) = reply_set.borrow_mut().take() {
                                    let resp = match hr_set {
                                        Ok(()) => RpcResponse::ok(
                                            req_id,
                                            json!({
                                                "uploaded": true,
                                                "via": "dom",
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
                            }),
                        );

                        let set_params = HSTRING::from(
                            json!({ "objectId": oid, "files": files_obj }).to_string(),
                        );
                        if let Err(e) = unsafe {
                            core_obj.CallDevToolsProtocolMethod(
                                w!("DOM.setFileInputFiles"),
                                &set_params,
                                &set_handler,
                            )
                        } {
                            if let Some((req_id, tx)) = reply_obj.borrow_mut().take() {
                                let _ = tx.send(RpcResponse::err(
                                    req_id,
                                    format!("DOM.setFileInputFiles call failed: {e}"),
                                ));
                            }
                        }
                        Ok(())
                    },
                ));

                let obj_params = HSTRING::from(
                    json!({
                        "expression": "(() => { const el = window.__rbmUploadTarget; window.__rbmUploadTarget = null; return el; })()",
                        "returnByValue": false
                    })
                    .to_string(),
                );
                if let Err(e) = unsafe {
                    core_probe.CallDevToolsProtocolMethod(
                        w!("Runtime.evaluate"),
                        &obj_params,
                        &obj_handler,
                    )
                } {
                    if let Some((req_id, tx)) = reply_probe.borrow_mut().take() {
                        let _ = tx.send(RpcResponse::err(
                            req_id,
                            format!("Runtime.evaluate objectId call failed: {e}"),
                        ));
                    }
                }
                return Ok(());
            }

            if found && !is_file_input {
                let receiver = match unsafe {
                    core_probe.GetDevToolsProtocolEventReceiver(w!("Page.fileChooserOpened"))
                } {
                    Ok(r) => r,
                    Err(e) => {
                        if let Some((req_id, tx)) = reply_probe.borrow_mut().take() {
                            let _ = tx.send(RpcResponse::err(
                                req_id,
                                format!("Failed to subscribe to Page.fileChooserOpened: {e}"),
                            ));
                        }
                        return Ok(());
                    }
                };

                let token_cell = Rc::new(RefCell::new(0i64));
                let receiver_ev = receiver.clone();
                let token_ev = token_cell.clone();
                let core_ev = core_probe.clone();
                let reply_ev = reply_probe.clone();
                let selector_ev = selector_probe.clone();
                let files_ev = files_probe.clone();

                let ev_handler = DevToolsProtocolEventReceivedEventHandler::create(Box::new(
                    move |_sender, args| {
                        let mut params_pwstr = windows_core::PWSTR::null();
                        let json_str = if let Some(a) = args {
                            if unsafe { a.ParameterObjectAsJson(&mut params_pwstr) }.is_ok()
                                && !params_pwstr.is_null()
                            {
                                let s = unsafe { params_pwstr.to_string() }.unwrap_or_default();
                                unsafe {
                                    windows::Win32::System::Com::CoTaskMemFree(Some(
                                        params_pwstr.0 as *const _,
                                    ));
                                }
                                s
                            } else {
                                String::new()
                            }
                        } else {
                            String::new()
                        };

                        let tok = *token_ev.borrow();
                        if tok != 0 {
                            let _ = unsafe { receiver_ev.remove_DevToolsProtocolEventReceived(tok) };
                        }

                        let disable_handler =
                            CallDevToolsProtocolMethodCompletedHandler::create(Box::new(
                                |_, _| Ok(()),
                            ));
                        let disable_params = HSTRING::from(r#"{"enabled":false}"#);
                        let _ = unsafe {
                            core_ev.CallDevToolsProtocolMethod(
                                w!("Page.setInterceptFileChooserDialog"),
                                &disable_params,
                                &disable_handler,
                            )
                        };

                        let backend_node_id = serde_json::from_str::<Value>(&json_str)
                            .ok()
                            .and_then(|v| v.get("backendNodeId").and_then(|n| n.as_i64()))
                            .unwrap_or(0);

                        if backend_node_id <= 0 {
                            if let Some((req_id, tx)) = reply_ev.borrow_mut().take() {
                                let _ = tx.send(RpcResponse::err(
                                    req_id,
                                    "Page.fileChooserOpened did not include a valid backendNodeId.",
                                ));
                            }
                            return Ok(());
                        }

                        let reply_set = reply_ev.clone();
                        let selector_set = selector_ev.clone();
                        let files_set = files_ev.clone();
                        let set_handler = CallDevToolsProtocolMethodCompletedHandler::create(
                            Box::new(move |hr_set, _set_json| {
                                if let Some((req_id, tx)) = reply_set.borrow_mut().take() {
                                    let resp = match hr_set {
                                        Ok(()) => RpcResponse::ok(
                                            req_id,
                                            json!({
                                                "uploaded": true,
                                                "via": "fileChooser",
                                                "tabId": tab_id,
                                                "selector": selector_set,
                                                "files": files_set
                                            }),
                                        ),
                                        Err(e) => RpcResponse::err(
                                            req_id,
                                            format!(
                                                "CDP DOM.setFileInputFiles (fileChooser) failed: {e}"
                                            ),
                                        ),
                                    };
                                    let _ = tx.send(resp);
                                }
                                Ok(())
                            }),
                        );

                        let set_params = HSTRING::from(
                            json!({ "backendNodeId": backend_node_id, "files": files_ev })
                                .to_string(),
                        );
                        if let Err(e) = unsafe {
                            core_ev.CallDevToolsProtocolMethod(
                                w!("DOM.setFileInputFiles"),
                                &set_params,
                                &set_handler,
                            )
                        } {
                            if let Some((req_id, tx)) = reply_ev.borrow_mut().take() {
                                let _ = tx.send(RpcResponse::err(
                                    req_id,
                                    format!("DOM.setFileInputFiles (fileChooser) call failed: {e}"),
                                ));
                            }
                        }
                        Ok(())
                    },
                ));

                let mut token: i64 = 0;
                if let Err(e) =
                    unsafe { receiver.add_DevToolsProtocolEventReceived(&ev_handler, &mut token) }
                {
                    if let Some((req_id, tx)) = reply_probe.borrow_mut().take() {
                        let _ = tx.send(RpcResponse::err(
                            req_id,
                            format!("Failed to attach fileChooserOpened listener: {e}"),
                        ));
                    }
                    return Ok(());
                }
                *token_cell.borrow_mut() = token;

                let core_click = core_probe.clone();
                let reply_click = reply_probe.clone();
                let receiver_fail = receiver.clone();
                let token_fail = token_cell.clone();
                let enable_handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(
                    move |hr_en, _en_json| {
                        if let Err(e) = hr_en {
                            let tok = *token_fail.borrow();
                            if tok != 0 {
                                let _ = unsafe {
                                    receiver_fail.remove_DevToolsProtocolEventReceived(tok)
                                };
                            }
                            if let Some((req_id, tx)) = reply_click.borrow_mut().take() {
                                let _ = tx.send(RpcResponse::err(
                                    req_id,
                                    format!("Page.setInterceptFileChooserDialog failed: {e}"),
                                ));
                            }
                            return Ok(());
                        }
                        let click_handler =
                            CallDevToolsProtocolMethodCompletedHandler::create(Box::new(
                                |_, _| Ok(()),
                            ));
                        let click_params = HSTRING::from(
                            json!({
                                "expression": "(() => { const el = window.__rbmUploadTarget; window.__rbmUploadTarget = null; if (el) { el.click(); return true; } return false; })()",
                                "userGesture": true,
                                "returnByValue": true
                            })
                            .to_string(),
                        );
                        let _ = unsafe {
                            core_click.CallDevToolsProtocolMethod(
                                w!("Runtime.evaluate"),
                                &click_params,
                                &click_handler,
                            )
                        };
                        Ok(())
                    },
                ));

                let enable_params = HSTRING::from(r#"{"enabled":true}"#);
                let core_after_page = core_probe.clone();
                let reply_after_page = reply_probe.clone();
                let receiver_after_page = receiver.clone();
                let page_enable_handler =
                    CallDevToolsProtocolMethodCompletedHandler::create(Box::new(
                        move |hr_pe, _pe_json| {
                            if let Err(e) = hr_pe {
                                let _ = unsafe {
                                    receiver_after_page.remove_DevToolsProtocolEventReceived(token)
                                };
                                if let Some((req_id, tx)) = reply_after_page.borrow_mut().take() {
                                    let _ = tx.send(RpcResponse::err(
                                        req_id,
                                        format!("Page.enable failed: {e}"),
                                    ));
                                }
                                return Ok(());
                            }
                            if let Err(e) = unsafe {
                                core_after_page.CallDevToolsProtocolMethod(
                                    w!("Page.setInterceptFileChooserDialog"),
                                    &enable_params,
                                    &enable_handler,
                                )
                            } {
                                let _ = unsafe {
                                    receiver_after_page.remove_DevToolsProtocolEventReceived(token)
                                };
                                if let Some((req_id, tx)) = reply_after_page.borrow_mut().take() {
                                    let _ = tx.send(RpcResponse::err(
                                        req_id,
                                        format!("Page.setInterceptFileChooserDialog call failed: {e}"),
                                    ));
                                }
                            }
                            Ok(())
                        },
                    ));
                let empty_params = HSTRING::from("{}");
                if let Err(e) = unsafe {
                    core_probe.CallDevToolsProtocolMethod(
                        w!("Page.enable"),
                        &empty_params,
                        &page_enable_handler,
                    )
                } {
                    let _ = unsafe { receiver.remove_DevToolsProtocolEventReceived(token) };
                    if let Some((req_id, tx)) = reply_probe.borrow_mut().take() {
                        let _ = tx.send(RpcResponse::err(
                            req_id,
                            format!("Page.enable call failed: {e}"),
                        ));
                    }
                }
                return Ok(());
            }

            // Fallback: lightweight DOM.getDocument(depth=0) -> DOM.querySelector -> DOM.setFileInputFiles.
            let reply_doc = reply_probe.clone();
            let core_doc = core_probe.clone();
            let selector_doc = selector_probe.clone();
            let files_doc = files_probe.clone();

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
                        .and_then(|v| {
                            v.get("root")
                                .and_then(|r| r.get("nodeId"))
                                .and_then(|n| n.as_i64())
                        })
                        .unwrap_or(0);
                    if root_id <= 0 {
                        if let Some((req_id, tx)) = reply_doc.borrow_mut().take() {
                            let _ = tx.send(RpcResponse::err(
                                req_id,
                                format!(
                                    "File input matching selector '{selector_doc}' not found (Runtime.evaluate returned no target and DOM.getDocument returned no root nodeId)."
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
                                            "File input matching selector '{selector_qs}' not found in DOM, shadow roots, or iframes. Pass the 'ref' of the upload button to trigger file-chooser interception."
                                        ),
                                    ));
                                }
                                return Ok(());
                            }

                            let reply_set = reply_qs.clone();
                            let selector_set = selector_qs.clone();
                            let files_set = files_qs.clone();
                            let set_handler = CallDevToolsProtocolMethodCompletedHandler::create(
                                Box::new(move |hr_set, _set_json| {
                                    if let Some((req_id, tx)) = reply_set.borrow_mut().take() {
                                        let resp = match hr_set {
                                            Ok(()) => RpcResponse::ok(
                                                req_id,
                                                json!({
                                                    "uploaded": true,
                                                    "via": "dom",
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
                                }),
                            );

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
                core_probe.CallDevToolsProtocolMethod(
                    w!("DOM.getDocument"),
                    &doc_params,
                    &doc_handler,
                )
            } {
                if let Some((req_id, tx)) = reply_probe.borrow_mut().take() {
                    let _ = tx.send(RpcResponse::err(
                        req_id,
                        format!("DOM.getDocument call failed: {e}"),
                    ));
                }
            }
            Ok(())
        },
    ));

    let probe_params = HSTRING::from(
        json!({
            "expression": build_find_file_input_expr(&selector),
            "returnByValue": true
        })
        .to_string(),
    );
    if let Err(e) = unsafe {
        core.CallDevToolsProtocolMethod(w!("Runtime.evaluate"), &probe_params, &probe_handler)
    } {
        if let Some((req_id, tx)) = reply_cell.borrow_mut().take() {
            let _ = tx.send(RpcResponse::err(
                req_id,
                format!("Runtime.evaluate call failed: {e}"),
            ));
        }
    }
}

#[cfg(target_os = "linux")]
pub struct PendingUpload {
    pub req_id: String,
    pub tab_id: u64,
    pub selector: String,
    pub files: Vec<String>,
    pub reply: oneshot::Sender<RpcResponse>,
}

#[cfg(target_os = "linux")]
pub type PendingUploadQueue = std::rc::Rc<std::cell::RefCell<std::collections::VecDeque<PendingUpload>>>;

#[cfg(target_os = "linux")]
pub fn new_pending_upload_queue() -> PendingUploadQueue {
    std::rc::Rc::new(std::cell::RefCell::new(std::collections::VecDeque::new()))
}

#[cfg(target_os = "linux")]
pub fn attach_file_chooser_handler(webview: &WebView, queue: PendingUploadQueue) {
    use webkit2gtk::{FileChooserRequestExt, WebViewExt};
    use wry::WebViewExtUnix;

    let wk = webview.webview();
    wk.connect_run_file_chooser(move |_wk, request| {
        let Some(pending) = queue.borrow_mut().pop_front() else {
            return false;
        };
        let refs: Vec<&str> = pending.files.iter().map(|s| s.as_str()).collect();
        request.select_files(&refs);
        let _ = pending.reply.send(RpcResponse::ok(
            pending.req_id,
            json!({
                "ok": true,
                "tabId": pending.tab_id,
                "selector": pending.selector,
                "files": pending.files,
                "method": "webkitgtk_file_chooser"
            }),
        ));
        true
    });
}

#[cfg(target_os = "linux")]
pub fn upload_files_response(
    webview: &WebView,
    queue: &PendingUploadQueue,
    id: String,
    tab_id: u64,
    selector: String,
    files: Vec<String>,
    reply: oneshot::Sender<RpcResponse>,
) {
    let resolved_files = match validate_upload_paths(&files) {
        Ok(f) => f,
        Err(e) => {
            let _ = reply.send(RpcResponse::err(id, e));
            return;
        }
    };

    let req_id_for_timeout = id.clone();
    queue.borrow_mut().push_back(PendingUpload {
        req_id: id,
        tab_id,
        selector: selector.clone(),
        files: resolved_files,
        reply,
    });

    let find_expr = build_find_file_input_expr(&selector);
    let click_script = format!(
        r#"(() => {{
  const res = {find_expr};
  const el = window.__rbmUploadTarget;
  if (res && res.found && el && typeof el.click === 'function') {{
    el.click();
    return true;
  }}
  return false;
}})();"#
    );

    if let Err(e) = webview.evaluate_script(&click_script) {
        if let Some(idx) = queue
            .borrow()
            .iter()
            .position(|p| p.req_id == req_id_for_timeout)
        {
            if let Some(pending) = queue.borrow_mut().remove(idx) {
                let _ = pending.reply.send(RpcResponse::err(
                    pending.req_id,
                    format!("Failed to trigger file input '{selector}': {e}"),
                ));
            }
        }
        return;
    }

    let queue_for_timeout = queue.clone();
    gtk::glib::timeout_add_seconds_local_once(10, move || {
        let pos = queue_for_timeout
            .borrow()
            .iter()
            .position(|p| p.req_id == req_id_for_timeout);
        if let Some(idx) = pos {
            if let Some(pending) = queue_for_timeout.borrow_mut().remove(idx) {
                let _ = pending.reply.send(RpcResponse::err(
                    pending.req_id,
                    format!(
                        "Timed out waiting for WebKitGTK file chooser on selector '{}'.",
                        pending.selector
                    ),
                ));
            }
        }
    });
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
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
        "File upload is currently supported on Windows WebView2 and Linux WebKitGTK.",
    ));
}
