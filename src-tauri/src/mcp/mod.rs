//! The local MCP server: `ai-notetaker --mcp-stdio`. Owned by `local-mcp`.
//!
//! An MCP client on this Mac starts it as a short-lived child process. It opens the app's
//! database read-only (`Store::open_read_only`) and touches nothing else: no network, no
//! Keychain, no vault files, no EventKit, no audio. Upcoming events come from the calendar
//! cache the app writes. Logs go to stderr; stdout carries only JSON-RPC.
//!
//! The public signatures below are the contract.

pub mod commands;

// Wave 0 skeleton: local-mcp builds the server on rmcp and removes this line.
use rmcp as _;

/// Serves MCP on stdin and stdout until the client closes stdin. Returns the exit code.
pub fn run_stdio() -> i32 {
    eprintln!("ai-notetaker: the MCP server is not built yet (local-mcp).");
    1
}
