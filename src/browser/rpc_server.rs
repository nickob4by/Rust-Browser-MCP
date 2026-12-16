use serde_json::{json, Value};
use std::time::Duration;
use tao::event_loop::EventLoopProxy;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

use crate::core::protocol::{RpcRequest, RpcResponse};
use crate::core::security::constant_time_eq;

use super::app::BrowserEvent;

/// Start the authenticated loopback RPC bridge on `127.0.0.1:<port>`.
pub async fn run_rpc_server(
    port: u16,
    token: String,
    proxy: EventLoopProxy<BrowserEvent>,
) -> Result<(), String> {
    let addr = format!("127.0.0.1:{port}");
    let listener = TcpListener::bind(&addr)
        .await
        .map_err(|e| format!("Failed to bind local RPC bridge on {addr}: {e}"))?;

    loop {
        let (stream, _) = listener
            .accept()
            .await
            .map_err(|e| format!("RPC accept error: {e}"))?;
        let _ = stream.set_nodelay(true);
        let token_clone = token.clone();
        let proxy_clone = proxy.clone();
        tokio::spawn(async move {
            handle_client(stream, token_clone, proxy_clone).await;
        });
    }
}

async fn handle_client(stream: TcpStream, expected_token: String, proxy: EventLoopProxy<BrowserEvent>) {
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);
    let mut line = String::new();

    loop {
        line.clear();
        let n = match reader.read_line(&mut line).await {
            Ok(0) => break,
            Ok(n) => n,
            Err(_) => break,
        };
        if n == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let response = match serde_json::from_str::<RpcRequest>(trimmed) {
            Err(e) => RpcResponse::err("", format!("Malformed RPC request: {e}")),
            Ok(req) => {
                if !constant_time_eq(&req.token, &expected_token) {
                    RpcResponse::err(req.id, "Unauthorized: invalid local RPC token.")
                } else if req.tool.starts_with("messenger_") {
                    use crate::mcp::tools::messenger;
                    if let Err(e) = messenger::validate(&req.tool, &req.args) {
                        RpcResponse::err(req.id, e)
                    } else if req.tool == "messenger_open_chat" {
                        let url = messenger::thread_url(req.args["threadId"].as_str().unwrap());
                        let nav = dispatch_single(format!("{}-nav", req.id), "browser_navigate".into(),
                            json!({"tabId":req.args["tabId"], "url":url, "waitUntil":"domcontentloaded"}), &proxy).await;
                        if nav.ok {
                            dispatch_single(req.id, "messenger_get_state".into(), req.args, &proxy).await
                        } else {
                            RpcResponse::err(req.id, nav.error.unwrap_or_default())
                        }
                    } else {
                        dispatch_single(req.id, req.tool, req.args, &proxy).await
                    }
                } else if req.tool == "browser_run_workflow" {
                    execute_workflow(req, &proxy).await
                } else if (req.tool == "browser_navigate" || req.tool == "browser_open_tab")
                    && req.args.get("waitUntil").and_then(|v| v.as_str()) == Some("selector")
                {
                    execute_nav_with_selector(req, &proxy).await
                } else {
                    dispatch_single(req.id, req.tool, req.args, &proxy).await
                }
            }
        };

        if let Ok(mut out) = serde_json::to_string(&response) {
            out.push('\n');
            if write_half.write_all(out.as_bytes()).await.is_err() {
                break;
            }
            let _ = write_half.flush().await;
        }
    }
}

async fn dispatch_single(
    id: String,
    tool: String,
    args: Value,
    proxy: &EventLoopProxy<BrowserEvent>,
) -> RpcResponse {
    let (tx, rx) = oneshot::channel();
    if proxy
        .send_event(BrowserEvent::RpcCall {
            id: id.clone(),
            tool: tool.clone(),
            args,
            reply: tx,
        })
        .is_err()
    {
        return RpcResponse::err(id, "Browser window event loop is closed.");
    }

    match tokio::time::timeout(Duration::from_secs(25), rx).await {
        Ok(Ok(resp)) => resp,
        Ok(Err(_)) => RpcResponse::err(id, "Browser dropped the tool response channel."),
        Err(_) => RpcResponse::err(id, format!("Timed out waiting for tool '{tool}' response.")),
    }
}

async fn execute_nav_with_selector(req: RpcRequest, proxy: &EventLoopProxy<BrowserEvent>) -> RpcResponse {
    let Some(ready_sel) = req.args.get("readySelector").and_then(|v| v.as_str()).map(|s| s.to_string()) else {
        return RpcResponse::err(req.id, "readySelector is required when waitUntil is 'selector'.");
    };
    let timeout_ms = req
        .args
        .get("readyTimeoutMs")
        .and_then(|v| v.as_u64())
        .unwrap_or(5000);

    let nav_resp = dispatch_single(req.id.clone(), req.tool.clone(), req.args.clone(), proxy).await;
    if !nav_resp.ok {
        return nav_resp;
    }
    let nav_val = nav_resp.result.unwrap_or(Value::Null);
    let tab_id = nav_val
        .get("tabId")
        .and_then(|v| v.as_u64())
        .or_else(|| req.args.get("tabId").and_then(|v| v.as_u64()));

    let mut wait_args = json!({ "selector": ready_sel, "timeoutMs": timeout_ms });
    if let Some(tid) = tab_id {
        wait_args["tabId"] = json!(tid);
    }
    let wait_resp = dispatch_single(
        format!("{}-ready", req.id),
        "browser_wait_for".to_string(),
        wait_args,
        proxy,
    )
    .await;
    if !wait_resp.ok {
        return RpcResponse::err(
            req.id,
            wait_resp
                .error
                .unwrap_or_else(|| "readySelector timed out.".to_string()),
        );
    }
    RpcResponse::ok(req.id, nav_val)
}

fn is_batchable_dom_action(action: &str) -> bool {
    let bare = action.strip_prefix("browser_").unwrap_or(action);
    matches!(
        bare,
        "snapshot"
            | "read_page"
            | "click"
            | "type"
            | "fill_form"
            | "select"
            | "hover"
            | "scroll"
            | "press_key"
            | "wait_for"
    )
}

/// Execute up to 15 chained core steps in a single round-trip without blocking the GUI thread.
/// Automatically collapses contiguous same-tab DOM steps into a single in-page IPC batch.
async fn execute_workflow(req: RpcRequest, proxy: &EventLoopProxy<BrowserEvent>) -> RpcResponse {
    let Some(steps) = req.args.get("steps").and_then(|v| v.as_array()) else {
        return RpcResponse::err(req.id, "workflow requires a non-empty 'steps' array.");
    };
    if steps.is_empty() || steps.len() > 15 {
        return RpcResponse::err(req.id, "workflow 'steps' must contain between 1 and 15 steps.");
    }

    let compact_output = req
        .args
        .get("compactOutput")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let close_tab_on_done = req
        .args
        .get("closeTabOnDone")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let mut current_tab_id = req.args.get("tabId").and_then(|v| v.as_u64());
    let mut created_ai_tab_id: Option<u64> = None;

    let mut results = Vec::with_capacity(steps.len());
    let mut idx = 0usize;

    while idx < steps.len() {
        let step = &steps[idx];
        let Some(action) = step.get("action").and_then(|v| v.as_str()) else {
            return RpcResponse::err(req.id, format!("Step {idx} is missing 'action'."));
        };

        // Check if we can batch 2+ contiguous DOM steps on the same tab into 1 IPC round-trip
        if is_batchable_dom_action(action) {
            let step_tab = step.get("tabId").and_then(|v| v.as_u64()).or(current_tab_id);
            let mut end = idx + 1;
            while end < steps.len() {
                let next_action = steps[end].get("action").and_then(|v| v.as_str()).unwrap_or("");
                let next_tab = steps[end].get("tabId").and_then(|v| v.as_u64()).or(current_tab_id);
                if is_batchable_dom_action(next_action) && next_tab == step_tab {
                    end += 1;
                } else {
                    break;
                }
            }

            if end - idx >= 2 {
                let batch_slice: Vec<Value> = steps[idx..end].to_vec();
                let mut batch_args = json!({
                    "steps": batch_slice,
                    "compactOutput": compact_output
                });
                if let Some(tid) = step_tab {
                    batch_args["tabId"] = json!(tid);
                }
                let resp = dispatch_single(
                    format!("{}-b{idx}", req.id),
                    "browser_dom_batch".to_string(),
                    batch_args,
                    proxy,
                )
                .await;
                if !resp.ok {
                    return RpcResponse::ok(
                        req.id,
                        json!({
                            "completed": false,
                            "failedStep": idx,
                            "action": action,
                            "error": resp.error.unwrap_or_else(|| "DOM batch failed".to_string()),
                            "tabId": current_tab_id,
                            "steps": results
                        }),
                    );
                }
                if let Some(batch_steps) = resp
                    .result
                    .as_ref()
                    .and_then(|r| r.get("steps"))
                    .and_then(|v| v.as_array())
                {
                    for (offset, item) in batch_steps.iter().enumerate() {
                        let mut entry = item.clone();
                        if let Some(obj) = entry.as_object_mut() {
                            obj.insert("step".to_string(), json!(idx + offset));
                        }
                        results.push(entry);
                    }
                }
                idx = end;
                continue;
            }
        }

        let tool_name = if action.starts_with("browser_") {
            action.to_string()
        } else {
            format!("browser_{action}")
        };

        let mut step_args = step.clone();
        if let Some(obj) = step_args.as_object_mut() {
            obj.remove("action");
            if !obj.contains_key("tabId") {
                if let Some(tid) = current_tab_id {
                    if tool_name != "browser_open_tab" && tool_name != "browser_list_tabs" {
                        obj.insert("tabId".to_string(), json!(tid));
                    }
                }
            }
        }

        let step_id = format!("{}-s{idx}", req.id);
        let resp = if (tool_name == "browser_navigate" || tool_name == "browser_open_tab")
            && step_args.get("waitUntil").and_then(|v| v.as_str()) == Some("selector")
        {
            execute_nav_with_selector(
                RpcRequest {
                    token: String::new(),
                    id: step_id,
                    tool: tool_name.clone(),
                    args: step_args,
                },
                proxy,
            )
            .await
        } else {
            dispatch_single(step_id, tool_name.clone(), step_args, proxy).await
        };

        if !resp.ok {
            return RpcResponse::ok(
                req.id,
                json!({
                    "completed": false,
                    "failedStep": idx,
                    "action": action,
                    "error": resp.error.unwrap_or_else(|| "Step failed".to_string()),
                    "tabId": current_tab_id,
                    "steps": results
                }),
            );
        }

        let step_val = resp.result.unwrap_or(Value::Null);
        if tool_name == "browser_open_tab" {
            if let Some(new_tid) = step_val.get("tabId").and_then(|v| v.as_u64()) {
                current_tab_id = Some(new_tid);
                created_ai_tab_id = Some(new_tid);
            }
        }

        if tool_name == "browser_reload" {
            tokio::time::sleep(Duration::from_millis(150)).await;
        }

        if compact_output {
            if idx + 1 == steps.len() || tool_name == "browser_snapshot" || tool_name == "browser_read_page" {
                results.push(json!({ "step": idx, "action": action, "result": step_val }));
            } else {
                results.push(json!({ "step": idx, "action": action, "ok": true }));
            }
        } else {
            results.push(json!({ "step": idx, "action": action, "result": step_val }));
        }

        idx += 1;
    }

    if close_tab_on_done {
        if let Some(tid) = created_ai_tab_id {
            let _ = dispatch_single(
                format!("{}-close", req.id),
                "browser_close_tab".to_string(),
                json!({ "tabId": tid }),
                proxy,
            )
            .await;
        }
    }

    RpcResponse::ok(
        req.id,
        json!({
            "completed": true,
            "tabId": current_tab_id,
            "stepCount": steps.len(),
            "steps": results
        }),
    )
}
