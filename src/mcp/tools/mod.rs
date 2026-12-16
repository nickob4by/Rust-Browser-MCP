pub mod core_tools;

use serde_json::Value;

/// Extensible registry of MCP tools.
/// Add future toolpacks (e.g. `pub mod facebook;`) and append them in `all_tools()`.
pub struct ToolRegistry {
    tools: Vec<Value>,
}

impl ToolRegistry {
    pub fn default_registry() -> Self {
        Self {
            tools: core_tools::core_tool_definitions(),
        }
    }

    pub fn list(&self) -> &[Value] {
        &self.tools
    }

    pub fn contains(&self, name: &str) -> bool {
        self.tools
            .iter()
            .any(|t| t.get("name").and_then(|v| v.as_str()) == Some(name))
    }

    pub fn validate(&self, name: &str, args: &Value) -> Result<(), String> {
        if !self.contains(name) {
            return Err(format!("Unknown tool: '{name}'"));
        }
        core_tools::validate_core_tool(name, args)
    }
}
