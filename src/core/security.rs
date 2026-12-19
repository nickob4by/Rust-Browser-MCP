use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use url::Url;

pub const DEFAULT_RPC_PORT: u16 = 18790;

/// Validate that a URL is strictly http:// or https://.
/// Rejects javascript:, file:, data:, chrome:, edge:, about:, blob:, vbscript:, etc.
pub fn assert_safe_http_url(raw_url: &str) -> Result<Url, String> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return Err("URL must be a non-empty string.".to_string());
    }
    let parsed = Url::parse(trimmed).map_err(|e| format!("Invalid URL \"{trimmed}\": {e}"))?;
    match parsed.scheme() {
        "http" | "https" => Ok(parsed),
        other => Err(format!(
            "Blocked disallowed URL protocol \"{other}:\". Only http:// and https:// are permitted."
        )),
    }
}

/// Normalize a user-typed address bar input into a safe http(s) URL.
/// Unlike agent tool calls (which must always pass an explicit http(s) URL),
/// the human address bar can accept bare domains like `facebook.com`.
pub fn normalize_address_bar_input(raw: &str) -> Result<Url, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Empty address.".to_string());
    }
    if trimmed.contains("://") {
        return assert_safe_http_url(trimmed);
    }
    if trimmed.contains(':') && !trimmed.contains('/') && !trimmed.contains('.') {
        // Reject bare schemes like `javascript:alert(1)` or `file:foo`
        return assert_safe_http_url(trimmed);
    }
    if trimmed.contains(' ') || !trimmed.contains('.') {
        // Treat as a web search query
        let encoded: String = url::form_urlencoded::byte_serialize(trimmed.as_bytes()).collect();
        return assert_safe_http_url(&format!("https://duckduckgo.com/?q={encoded}"));
    }
    assert_safe_http_url(&format!("https://{trimmed}"))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum PolicyMode {
    Denylist,
    Allowlist,
}

impl Default for PolicyMode {
    fn default() -> Self {
        Self::Denylist
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DomainPolicy {
    #[serde(default)]
    pub mode: PolicyMode,
    #[serde(default)]
    pub domains: Vec<String>,
}

impl DomainPolicy {
    pub fn load_default() -> Self {
        let path = config_dir().join("policy.json");
        if let Ok(raw) = fs::read_to_string(&path) {
            if let Ok(policy) = serde_json::from_str::<DomainPolicy>(&raw) {
                return policy;
            }
        }
        Self::default()
    }

    /// Check if `url` is allowed by the current domain policy.
    pub fn check_url(&self, url: &Url) -> Result<(), String> {
        let host = url.host_str().unwrap_or("").to_ascii_lowercase();
        if host.is_empty() {
            return Err("URL is missing a valid host.".to_string());
        }
        let matches = self.domains.iter().any(|rule| domain_matches(&host, rule));
        match self.mode {
            PolicyMode::Denylist => {
                if matches {
                    Err(format!("Blocked by domain denylist: {host}"))
                } else {
                    Ok(())
                }
            }
            PolicyMode::Allowlist => {
                if matches {
                    Ok(())
                } else {
                    Err(format!("Blocked by domain allowlist: {host} is not allowed"))
                }
            }
        }
    }
}

fn domain_matches(host: &str, rule: &str) -> bool {
    let cleaned = rule.trim().trim_start_matches("*.").to_ascii_lowercase();
    if cleaned.is_empty() {
        return false;
    }
    host == cleaned || host.ends_with(&format!(".{cleaned}"))
}

pub fn config_dir() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".rust-browser-mcp")
}

pub fn default_profile_dir() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(config_dir)
        .join("RustBrowserMCP")
        .join("profile")
}

pub fn default_downloads_dir() -> PathBuf {
    if let Ok(env_dir) = std::env::var("RUST_BROWSER_MCP_DOWNLOADS_DIR") {
        let trimmed = env_dir.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    config_dir().join("downloads")
}

pub fn resolve_rpc_port(cli_override: Option<u16>) -> u16 {
    if let Some(p) = cli_override {
        return p;
    }
    std::env::var("RUST_BROWSER_MCP_PORT")
        .ok()
        .and_then(|v| v.trim().parse::<u16>().ok())
        .unwrap_or(DEFAULT_RPC_PORT)
}

/// Resolve or generate a 256-bit hex token for authenticating local RPC calls.
pub fn resolve_or_create_token() -> Result<(String, String), String> {
    if let Ok(env_token) = std::env::var("RUST_BROWSER_MCP_TOKEN") {
        let trimmed = env_token.trim().to_string();
        if !trimmed.is_empty() {
            if trimmed.len() < 16 {
                return Err("RUST_BROWSER_MCP_TOKEN must be at least 16 characters.".to_string());
            }
            return Ok((trimmed, "env:RUST_BROWSER_MCP_TOKEN".to_string()));
        }
    }

    let dir = config_dir();
    let token_path = dir.join("token");
    if let Ok(existing) = fs::read_to_string(&token_path) {
        let trimmed = existing.trim().to_string();
        if trimmed.len() >= 32 {
            return Ok((trimmed, token_path.display().to_string()));
        }
    }

    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes).map_err(|e| format!("Failed to generate token: {e}"))?;
    let mut hex = String::with_capacity(64);
    for b in bytes {
        hex.push_str(&format!("{b:02x}"));
    }

    fs::create_dir_all(&dir).map_err(|e| format!("Failed to create config dir: {e}"))?;
    fs::write(&token_path, format!("{hex}\n"))
        .map_err(|e| format!("Failed to write token file: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&token_path, fs::Permissions::from_mode(0o600));
    }

    Ok((hex, token_path.display().to_string()))
}

/// Constant-time string equality check for auth tokens.
pub fn constant_time_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in ab.iter().zip(bb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_http_and_https_only() {
        assert!(assert_safe_http_url("https://www.facebook.com").is_ok());
        assert!(assert_safe_http_url("http://127.0.0.1:8080/test").is_ok());
        assert!(assert_safe_http_url("javascript:alert(1)").is_err());
        assert!(assert_safe_http_url("file:///C:/Windows/win.ini").is_err());
        assert!(assert_safe_http_url("data:text/html,<h1>hi</h1>").is_err());
        assert!(assert_safe_http_url("chrome://settings").is_err());
        assert!(assert_safe_http_url("edge://settings").is_err());
        assert!(assert_safe_http_url("about:blank").is_err());
        assert!(assert_safe_http_url("").is_err());
    }

    #[test]
    fn domain_policy_denylist_and_allowlist() {
        let deny = DomainPolicy {
            mode: PolicyMode::Denylist,
            domains: vec!["bank.example.com".to_string(), "*.evil.test".to_string()],
        };
        assert!(deny
            .check_url(&Url::parse("https://bank.example.com/pay").unwrap())
            .is_err());
        assert!(deny
            .check_url(&Url::parse("https://sub.bank.example.com").unwrap())
            .is_err());
        assert!(deny
            .check_url(&Url::parse("https://a.evil.test").unwrap())
            .is_err());
        assert!(deny
            .check_url(&Url::parse("https://facebook.com").unwrap())
            .is_ok());

        let allow = DomainPolicy {
            mode: PolicyMode::Allowlist,
            domains: vec!["facebook.com".to_string()],
        };
        assert!(allow
            .check_url(&Url::parse("https://m.facebook.com/home").unwrap())
            .is_ok());
        assert!(allow
            .check_url(&Url::parse("https://google.com").unwrap())
            .is_err());
    }

    #[test]
    fn constant_time_token_compare() {
        assert!(constant_time_eq("abcdef123456", "abcdef123456"));
        assert!(!constant_time_eq("abcdef123456", "abcdef123457"));
        assert!(!constant_time_eq("short", "longer"));
    }
}
