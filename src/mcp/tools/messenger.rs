use super::core_tools::tool_def;
use serde_json::{json, Value};

pub fn thread_url(id: &str) -> String {
    if cfg!(feature = "local-fixture") {
        format!("http://127.0.0.1:18786/t/{id}/")
    } else {
        format!("https://www.messenger.com/t/{id}/")
    }
}

pub fn definitions() -> Vec<Value> {
    let mut props = json!({
        "tabId":{"type":"integer","minimum":1},
        "threadId":{"type":"string","pattern":"^[0-9]{1,32}$"},
        "recipient":{"type":"string","minLength":1},
        "sender":{"type":"string","description":"Exact visible account name before Settings, help and more."},
        "timeoutMs":{"type":"integer","minimum":100,"maximum":18000}
    });
    let mut keys = vec!["tabId", "threadId", "recipient", "sender"];
    let mut tools=vec![
        tool_def("messenger_open_chat","Navigate a dedicated tab to a verified thread and wait for the matching account, recipient and visible composer.",props.clone(),&keys,false),
        tool_def("messenger_get_state","Read compact conversation readiness without message bodies.",props.clone(),&keys,true)
    ];
    props["text"] = json!({"type":"string","minLength":1});
    keys.push("text");
    tools.push(tool_def(
        "messenger_prepare_message",
        "Prepare an approved draft in an empty verified composer. Never submits.",
        props.clone(),
        &keys,
        false,
    ));
    props["approved"] = json!({"type":"boolean","const":true});
    props["pendingToken"] = json!({"type":"string","minLength":1});
    keys.extend(["approved", "pendingToken"]);
    tools.push(tool_def("messenger_send_verified","Only after exact user approval and verified tracker Pending. Submit prepared text once. Reconcile any uncertainty manually. Never retry.",props,&keys,false));
    tools
}

pub fn validate(tool: &str, a: &Value) -> Result<(), String> {
    let id = a["threadId"].as_str().unwrap_or("");
    if id.is_empty()
        || id.len() > 32
        || !id.bytes().all(|b| b.is_ascii_digit())
        || a["tabId"].as_u64().unwrap_or(0) == 0
        || a.get("timeoutMs")
            .is_some_and(|x| !matches!(x.as_u64(), Some(100..=18000)))
    {
        return Err("Invalid threadId, tabId or timeoutMs".into());
    }
    let mut required = vec!["sender", "recipient"];
    if matches!(
        tool,
        "messenger_prepare_message" | "messenger_send_verified"
    ) {
        required.push("text");
    }
    if tool == "messenger_send_verified" {
        required.push("pendingToken");
        if a["approved"] != true {
            return Err("Exact approval required".into());
        }
    }
    if required
        .iter()
        .any(|k| a[*k].as_str().unwrap_or("").trim().is_empty())
    {
        return Err("Missing sender, recipient, message or pending token".into());
    }
    Ok(())
}
#[test]
fn approval_required() {
    let mut a = json!({"tabId":1,"threadId":"123","recipient":"R","sender":"A","text":"Hi","pendingToken":"t"});
    assert!(validate("messenger_send_verified", &a).is_err());
    a["approved"] = json!(true);
    assert!(validate("messenger_send_verified", &a).is_ok());
    a["threadId"] = json!("123/other");
    assert!(validate("messenger_open_chat", &a).is_err());
}
