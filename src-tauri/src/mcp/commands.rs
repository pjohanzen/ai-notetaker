//! Settings → Integrations (MCP). Owned by `local-mcp`.

use crate::contracts::{AppError, AppResult, McpConfig, McpTestResult};

fn pending(what: &str) -> AppError {
    AppError::NotImplemented(format!("{what} (local-mcp)"))
}

/// This executable's path, and the config an MCP client needs to start it.
#[tauri::command(async)]
pub fn mcp_config() -> AppResult<McpConfig> {
    Err(pending("mcp_config"))
}

/// Starts `--mcp-stdio`, completes a real `initialize` and `tools/list` exchange, and stops
/// it. A failure is reported in the result, not as an error.
#[tauri::command]
pub async fn test_mcp_server() -> AppResult<McpTestResult> {
    Err(pending("test_mcp_server"))
}
