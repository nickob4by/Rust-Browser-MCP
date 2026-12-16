use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Request sent from `--mcp-stdio` proxy to the running GUI browser's local RPC bridge.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RpcRequest {
    pub token: String,
    pub id: String,
    pub tool: String,
    #[serde(default)]
    pub args: Value,
}

/// Response returned by the GUI browser's local RPC bridge.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RpcResponse {
    pub id: String,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl RpcResponse {
    pub fn ok(id: impl Into<String>, result: Value) -> Self {
        Self {
            id: id.into(),
            ok: true,
            result: Some(result),
            error: None,
        }
    }

    pub fn err(id: impl Into<String>, error: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            ok: false,
            result: None,
            error: Some(error.into()),
        }
    }
}
