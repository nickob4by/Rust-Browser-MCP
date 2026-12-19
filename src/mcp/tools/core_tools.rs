use serde_json::{json, Value};

use crate::core::security::assert_safe_http_url;

pub(super) fn tool_def(
    name: &str,
    description: &str,
    properties: Value,
    required: &[&str],
    read_only: bool,
) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": {
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false
        },
        "annotations": {
            "readOnlyHint": read_only,
            "destructiveHint": !read_only,
            "openWorldHint": true
        }
    })
}

/// Core 22 browser MCP tool definitions (Phase 1).
pub fn core_tool_definitions() -> Vec<Value> {
    let tab_id = json!({ "type": "integer", "minimum": 1, "description": "Optional target tab ID (defaults to active tab)." });
    let css = json!({ "type": "string", "minLength": 1, "maxLength": 512 });
    let el_ref = json!({ "type": "string", "minLength": 1, "maxLength": 32, "description": "Element ref from browser_snapshot (e.g. 'e1')." });

    vec![
        tool_def(
            "browser_status",
            "Check Rust Browser MCP connection status, active tab, tab count, takeover/paused state, read-only mode, and kill switch.",
            json!({}),
            &[],
            true,
        ),
        tool_def(
            "browser_request_takeover",
            "Pop the browser window to the foreground, focus or open the login tab, and pause AI automation so the user can manually sign in, complete 2FA, or solve a CAPTCHA, then click 'Done · Resume AI'.",
            json!({
                "tabId": tab_id,
                "url": { "type": "string", "description": "Optional http(s) login URL to open in a focused tab." },
                "reason": { "type": "string", "maxLength": 300, "description": "Short explanation shown in the floating HUD." }
            }),
            &[],
            false,
        ),
        tool_def(
            "browser_list_tabs",
            "List all open browser tabs (tabId, title, url, active, isAiTab, loading).",
            json!({}),
            &[],
            true,
        ),
        tool_def(
            "browser_open_tab",
            "Open a new http(s) tab in the persistent browser profile.",
            json!({
                "url": { "type": "string", "description": "Target http:// or https:// URL." },
                "active": { "type": "boolean", "description": "Focus the newly opened tab (default: true)." },
                "waitUntil": { "type": "string", "enum": ["complete", "domcontentloaded", "selector", "none"], "description": "Readiness mode (default: complete)." },
                "readySelector": css,
                "readyTimeoutMs": { "type": "integer", "minimum": 100, "maximum": 15000 },
                "waitForLoad": { "type": "boolean", "description": "Legacy flag; prefer waitUntil." }
            }),
            &["url"],
            false,
        ),
        tool_def(
            "browser_switch_tab",
            "Switch the active browser tab by tabId.",
            json!({ "tabId": tab_id }),
            &["tabId"],
            false,
        ),
        tool_def(
            "browser_close_tab",
            "Close a browser tab by tabId (defaults to active tab).",
            json!({ "tabId": tab_id }),
            &[],
            false,
        ),
        tool_def(
            "browser_navigate",
            "Navigate the active or specified tab to an http:// or https:// URL.",
            json!({
                "url": { "type": "string", "description": "Target http:// or https:// URL." },
                "tabId": tab_id,
                "waitUntil": { "type": "string", "enum": ["complete", "domcontentloaded", "selector", "none"], "description": "Readiness mode (default: complete)." },
                "readySelector": css,
                "readyTimeoutMs": { "type": "integer", "minimum": 100, "maximum": 15000 },
                "waitForLoad": { "type": "boolean", "description": "Legacy flag; prefer waitUntil." }
            }),
            &["url"],
            false,
        ),
        tool_def(
            "browser_go_back",
            "Navigate back in tab history.",
            json!({ "tabId": tab_id }),
            &[],
            false,
        ),
        tool_def(
            "browser_go_forward",
            "Navigate forward in tab history.",
            json!({ "tabId": tab_id }),
            &[],
            false,
        ),
        tool_def(
            "browser_reload",
            "Reload the active or specified tab.",
            json!({ "tabId": tab_id }),
            &[],
            false,
        ),
        tool_def(
            "browser_snapshot",
            "Capture a compact, token-efficient list of visible interactive elements with stable ref IDs (e.g. e1, e2). Pass compact: true and an optional container selector (like 'main' or 'form') to save tokens.",
            json!({
                "tabId": tab_id,
                "compact": { "type": "boolean", "description": "Return minimal fields to save tokens (default: true)." },
                "selector": css,
                "maxElements": { "type": "integer", "minimum": 10, "maximum": 500 }
            }),
            &[],
            true,
        ),
        tool_def(
            "browser_read_page",
            "Extract clean readable text from the page or a scoped CSS container.",
            json!({
                "tabId": tab_id,
                "selector": css,
                "maxChars": { "type": "integer", "minimum": 200, "maximum": 60000 }
            }),
            &[],
            true,
        ),
        tool_def(
            "browser_screenshot",
            "Capture a PNG screenshot of the visible tab viewport.",
            json!({ "tabId": tab_id }),
            &[],
            true,
        ),
        tool_def(
            "browser_upload_file",
            "Upload one or more local files into an <input type='file'> element via CDP DOM.setFileInputFiles (bypasses the OS file dialog).",
            json!({
                "tabId": tab_id,
                "ref": el_ref,
                "selector": css,
                "files": {
                    "type": "array",
                    "minItems": 1,
                    "maxItems": 20,
                    "items": { "type": "string", "minLength": 1, "maxLength": 1024 },
                    "description": "Absolute local file paths to attach to the file input."
                }
            }),
            &["files"],
            false,
        ),
        tool_def(
            "browser_click",
            "Click (or double-click) an interactive element by snapshot ref or CSS selector. Set autoSnapshot: true to return an updated compact snapshot (auto-scoped to any open listbox/dialog) in the same round-trip.",
            json!({
                "tabId": tab_id,
                "ref": el_ref,
                "selector": css,
                "doubleClick": { "type": "boolean", "description": "Dispatch a double-click (dblclick) event (default: false)." },
                "autoSnapshot": { "type": "boolean", "description": "Return a compact snapshot after the action (auto-scoped to open listbox/dialog)." },
                "snapshotScope": { "type": "string", "maxLength": 512, "description": "Optional CSS scope selector for autoSnapshot." },
                "snapshotMaxElements": { "type": "integer", "minimum": 10, "maximum": 500 }
            }),
            &[],
            false,
        ),
        tool_def(
            "browser_type",
            "Type text into an input, textarea, or contenteditable element by ref or CSS selector. Set autoSnapshot: true to return an updated compact snapshot in the same round-trip.",
            json!({
                "tabId": tab_id,
                "ref": el_ref,
                "selector": css,
                "text": { "type": "string", "maxLength": 20000 },
                "clear": { "type": "boolean", "description": "Clear existing value first (default: true)." },
                "submit": { "type": "boolean", "description": "Press Enter / submit form after typing (default: false)." },
                "autoSnapshot": { "type": "boolean", "description": "Return a compact snapshot after the action (auto-scoped to open listbox/dialog)." },
                "snapshotScope": { "type": "string", "maxLength": 512, "description": "Optional CSS scope selector for autoSnapshot." },
                "snapshotMaxElements": { "type": "integer", "minimum": 10, "maximum": 500 }
            }),
            &["text"],
            false,
        ),
        tool_def(
            "browser_fill_form",
            "Fill multiple form fields and optionally click a submit button in a single call.",
            json!({
                "tabId": tab_id,
                "fields": {
                    "type": "array",
                    "minItems": 1,
                    "maxItems": 30,
                    "items": {
                        "type": "object",
                        "properties": {
                            "ref": el_ref,
                            "selector": css,
                            "value": { "type": "string", "maxLength": 10000 },
                            "clear": { "type": "boolean" }
                        },
                        "required": ["value"]
                    }
                },
                "submitRef": el_ref,
                "submitSelector": css
            }),
            &["fields"],
            false,
        ),
        tool_def(
            "browser_select",
            "Select an option in a <select> dropdown by value or visible label. Set autoSnapshot: true to return an updated compact snapshot in the same round-trip.",
            json!({
                "tabId": tab_id,
                "ref": el_ref,
                "selector": css,
                "value": { "type": "string" },
                "label": { "type": "string" },
                "autoSnapshot": { "type": "boolean", "description": "Return a compact snapshot after the action (auto-scoped to open listbox/dialog)." },
                "snapshotScope": { "type": "string", "maxLength": 512, "description": "Optional CSS scope selector for autoSnapshot." },
                "snapshotMaxElements": { "type": "integer", "minimum": 10, "maximum": 500 }
            }),
            &[],
            false,
        ),
        tool_def(
            "browser_hover",
            "Hover over an element by ref or CSS selector.",
            json!({
                "tabId": tab_id,
                "ref": el_ref,
                "selector": css
            }),
            &[],
            false,
        ),
        tool_def(
            "browser_scroll",
            "Scroll the page or a scrollable container.",
            json!({
                "tabId": tab_id,
                "selector": css,
                "direction": { "type": "string", "enum": ["up", "down"] },
                "deltaX": { "type": "integer", "minimum": -5000, "maximum": 5000 },
                "deltaY": { "type": "integer", "minimum": -5000, "maximum": 5000 }
            }),
            &[],
            false,
        ),
        tool_def(
            "browser_press_key",
            "Dispatch a keyboard key event (e.g. Enter, Escape, Tab, ArrowDown).",
            json!({
                "tabId": tab_id,
                "ref": el_ref,
                "selector": css,
                "key": { "type": "string", "minLength": 1, "maxLength": 32 },
                "ctrlKey": { "type": "boolean" },
                "shiftKey": { "type": "boolean" },
                "altKey": { "type": "boolean" },
                "metaKey": { "type": "boolean" }
            }),
            &["key"],
            false,
        ),
        tool_def(
            "browser_wait_for",
            "Wait for a CSS selector, visible text, or fixed delayMs.",
            json!({
                "tabId": tab_id,
                "selector": css,
                "text": { "type": "string", "maxLength": 200 },
                "delayMs": { "type": "integer", "minimum": 50, "maximum": 10000 },
                "timeoutMs": { "type": "integer", "minimum": 100, "maximum": 20000 }
            }),
            &[],
            true,
        ),
        tool_def(
            "browser_run_workflow",
            "Execute 1 to 15 chained browser steps in a single round-trip to save tokens (e.g. open_tab -> wait_for -> fill_form -> read_page).",
            json!({
                "tabId": tab_id,
                "compactOutput": { "type": "boolean", "description": "Keep only final/read results to save tokens (default: true)." },
                "closeTabOnDone": { "type": "boolean", "description": "Auto-close AI tab opened by this workflow (default: false)." },
                "steps": {
                    "type": "array",
                    "minItems": 1,
                    "maxItems": 15,
                    "items": {
                        "type": "object",
                        "properties": {
                            "action": { "type": "string" }
                        },
                        "required": ["action"]
                    }
                }
            }),
            &["steps"],
            false,
        ),
    ]
}

/// Strictly validate tool inputs before sending them to the browser process.
pub fn validate_core_tool(name: &str, args: &Value) -> Result<(), String> {
    if !args.is_object() {
        return Err("Tool arguments must be a JSON object.".to_string());
    }

    match name {
        "browser_open_tab" | "browser_navigate" => {
            let url = args
                .get("url")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "url must be a non-empty string.".to_string())?;
            assert_safe_http_url(url)?;
        }
        "browser_request_takeover" => {
            if let Some(url) = args.get("url").and_then(|v| v.as_str()) {
                assert_safe_http_url(url)?;
            }
        }
        "browser_switch_tab" => {
            if args.get("tabId").and_then(|v| v.as_u64()).is_none() {
                return Err("tabId (positive integer) is required.".to_string());
            }
        }
        "browser_click" | "browser_hover" => {
            if args.get("ref").is_none() && args.get("selector").is_none() {
                return Err("Either 'ref' or 'selector' is required.".to_string());
            }
        }
        "browser_upload_file" => {
            let files = args
                .get("files")
                .and_then(|v| v.as_array())
                .ok_or_else(|| "'files' array of local file paths is required.".to_string())?;
            if files.is_empty() || files.len() > 20 {
                return Err("'files' must contain between 1 and 20 file paths.".to_string());
            }
            for f in files {
                if f.as_str().map(|s| s.trim().is_empty()).unwrap_or(true) {
                    return Err("Each entry in 'files' must be a non-empty string path.".to_string());
                }
            }
        }
        "browser_type" => {
            if args.get("ref").is_none() && args.get("selector").is_none() {
                return Err("Either 'ref' or 'selector' is required.".to_string());
            }
            if args.get("text").and_then(|v| v.as_str()).is_none() {
                return Err("'text' string is required.".to_string());
            }
        }
        "browser_fill_form" => {
            let fields = args
                .get("fields")
                .and_then(|v| v.as_array())
                .ok_or_else(|| "'fields' array is required.".to_string())?;
            if fields.is_empty() || fields.len() > 30 {
                return Err("'fields' must contain 1 to 30 entries.".to_string());
            }
        }
        "browser_select" => {
            if args.get("ref").is_none() && args.get("selector").is_none() {
                return Err("Either 'ref' or 'selector' is required.".to_string());
            }
            if args.get("value").is_none() && args.get("label").is_none() {
                return Err("Either 'value' or 'label' is required.".to_string());
            }
        }
        "browser_press_key" => {
            let key = args
                .get("key")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if key.is_empty() {
                return Err("'key' must be a non-empty string.".to_string());
            }
        }
        "browser_run_workflow" => {
            let steps = args
                .get("steps")
                .and_then(|v| v.as_array())
                .ok_or_else(|| "'steps' array is required.".to_string())?;
            if steps.is_empty() || steps.len() > 15 {
                return Err("'steps' must contain between 1 and 15 steps.".to_string());
            }
            for (idx, step) in steps.iter().enumerate() {
                let action = step
                    .get("action")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| format!("Step {idx} is missing 'action'."))?;
                if action.trim_start_matches("browser_").starts_with("messenger_") {
                    return Err("Messenger actions must run separately.".into());
                }
                if action == "run_workflow" || action == "browser_run_workflow" {
                    return Err("Nested workflows are not permitted.".to_string());
                }
                if (action == "open_tab" || action == "browser_open_tab" || action == "navigate" || action == "browser_navigate")
                    && step.get("url").and_then(|v| v.as_str()).is_some()
                {
                    assert_safe_http_url(step.get("url").unwrap().as_str().unwrap())?;
                }
            }
        }
        _ => {}
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_core_tool_arguments() {
        assert!(validate_core_tool("browser_open_tab", &json!({ "url": "https://example.com" })).is_ok());
        assert!(validate_core_tool("browser_open_tab", &json!({ "url": "javascript:alert(1)" })).is_err());
        assert!(validate_core_tool("browser_request_takeover", &json!({ "url": "https://facebook.com/login" })).is_ok());
        assert!(validate_core_tool("browser_request_takeover", &json!({ "url": "file:///etc/passwd" })).is_err());
        assert!(validate_core_tool("browser_click", &json!({})).is_err());
        assert!(validate_core_tool("browser_click", &json!({ "ref": "e1" })).is_ok());
        assert!(validate_core_tool("browser_run_workflow", &json!({ "steps": [] })).is_err());
        assert!(validate_core_tool(
            "browser_run_workflow",
            &json!({ "steps": [{ "action": "run_workflow" }] })
        )
        .is_err());
    }
}
