//! Settings → Integrations (MCP). Owned by `local-mcp`.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::contracts::{
    AppError, AppResult, MCP_SERVER_NAME, MCP_STDIO_FLAG, McpConfig, McpTestResult,
};

use super::tools::REQUIRED_TOOLS;

const SELF_TEST_TIMEOUT: Duration = Duration::from_secs(10);
const SELF_TEST_PROTOCOL_VERSION: &str = "2025-11-25";
const SELF_TEST_CLIENT_NAME: &str = "ai-notetaker-self-test";
const STDERR_TAIL_MAX_CHARS: usize = 500;
const STDERR_READ_LIMIT_BYTES: usize = 16 * 1024;
const TRANSLOCATION_MARKER: &str = "/AppTranslocation/";

/// Builds `McpConfig` from a resolved executable path.
pub(crate) fn build_mcp_config(exe_path: &Path) -> AppResult<McpConfig> {
    let binary_path = exe_path.to_string_lossy().into_owned();
    if binary_path.contains(TRANSLOCATION_MARKER) {
        return Err(AppError::InvalidInput(
            "Move AI Notetaker to Applications first. This copy runs from a temporary location, so its path will change.".into(),
        ));
    }

    let config = json!({
        "mcpServers": {
            MCP_SERVER_NAME: {
                "command": binary_path,
                "args": [MCP_STDIO_FLAG],
            }
        }
    });
    let config_json = serde_json::to_string_pretty(&config)
        .map_err(|err| AppError::InvalidInput(format!("Could not format MCP config: {err}")))?;

    Ok(McpConfig {
        binary_path,
        config_json,
    })
}

/// This executable's path, and the config an MCP client needs to start it.
#[tauri::command(async)]
pub fn mcp_config() -> AppResult<McpConfig> {
    let exe = std::env::current_exe().map_err(|err| {
        AppError::InvalidInput(format!(
            "Could not locate the AI Notetaker executable: {err}"
        ))
    })?;
    let canonical = std::fs::canonicalize(&exe).unwrap_or(exe);
    build_mcp_config(&canonical)
}

/// Starts `--mcp-stdio`, completes a real `initialize` and `tools/list` exchange, and stops
/// it. A failure is reported in the result, not as an error.
#[tauri::command]
pub async fn test_mcp_server() -> AppResult<McpTestResult> {
    let result = tokio::task::spawn_blocking(move || {
        let exe = match std::env::current_exe() {
            Ok(exe) => std::fs::canonicalize(&exe).unwrap_or(exe),
            Err(err) => {
                return failed_result(
                    0,
                    None,
                    None,
                    None,
                    Vec::new(),
                    format!("Could not locate the AI Notetaker executable: {err}"),
                );
            }
        };
        run_self_test_command(&exe, &[MCP_STDIO_FLAG], SELF_TEST_TIMEOUT)
    })
    .await
    .unwrap_or_else(|err| {
        failed_result(
            0,
            None,
            None,
            None,
            Vec::new(),
            format!("MCP self-test task failed: {err}"),
        )
    });

    Ok(result)
}

/// Kills and reaps the child process on every exit path.
struct ChildGuard {
    child: Child,
}

impl ChildGuard {
    fn new(child: Child) -> Self {
        Self { child }
    }

    fn kill_and_reap(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        self.kill_and_reap();
    }
}

pub(crate) fn run_self_test_command(
    program: &Path,
    args: &[&str],
    timeout: Duration,
) -> McpTestResult {
    let started = Instant::now();
    let mut child = match Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(err) => {
            return failed_result(
                elapsed_ms(started),
                None,
                None,
                None,
                Vec::new(),
                format!("Could not start MCP server process: {err}"),
            );
        }
    };

    let stdin = match child.stdin.take() {
        Some(stdin) => stdin,
        None => {
            let mut guard = ChildGuard::new(child);
            guard.kill_and_reap();
            return failed_result(
                elapsed_ms(started),
                None,
                None,
                None,
                Vec::new(),
                "MCP server stdin pipe was not available.".into(),
            );
        }
    };
    let stdout = match child.stdout.take() {
        Some(stdout) => stdout,
        None => {
            let mut guard = ChildGuard::new(child);
            guard.kill_and_reap();
            return failed_result(
                elapsed_ms(started),
                None,
                None,
                None,
                Vec::new(),
                "MCP server stdout pipe was not available.".into(),
            );
        }
    };
    let stderr_handle = child
        .stderr
        .take()
        .map(|stderr| thread::spawn(move || read_stderr_tail(stderr)));

    let mut guard = ChildGuard::new(child);
    let mut result = run_self_test_io(BufReader::new(stdout), stdin, started, timeout);

    // Always kill and reap before collecting stderr so the stderr reader reaches EOF.
    guard.kill_and_reap();

    if !result.ok
        && let Some(handle) = stderr_handle
        && let Ok(stderr_tail) = handle.join()
        && !stderr_tail.is_empty()
    {
        let base = result.message.take().unwrap_or_default();
        result.message = Some(if base.is_empty() {
            format!("Server stderr: {stderr_tail}")
        } else {
            format!("{base} (stderr: {stderr_tail})")
        });
    }

    result
}

fn read_stderr_tail(mut stderr: impl Read) -> String {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        match stderr.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.len() > STDERR_READ_LIMIT_BYTES {
                    let drop_count = buf.len() - STDERR_READ_LIMIT_BYTES;
                    buf.drain(..drop_count);
                }
            }
            Err(_) => break,
        }
    }
    let text = String::from_utf8_lossy(&buf);
    tail_chars(text.trim(), STDERR_TAIL_MAX_CHARS)
}

fn tail_chars(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_owned();
    }
    text.chars().skip(count - max_chars).collect()
}

fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

fn failed_result(
    elapsed_ms: u64,
    protocol_version: Option<String>,
    server_name: Option<String>,
    server_version: Option<String>,
    tools: Vec<String>,
    message: String,
) -> McpTestResult {
    McpTestResult {
        ok: false,
        protocol_version,
        server_name,
        server_version,
        tools,
        elapsed_ms,
        message: Some(message),
    }
}

/// Runs the real `initialize` -> `notifications/initialized` -> `tools/list` exchange
/// over any line-delimited reader and writer.
pub(crate) fn run_self_test_io<R, W>(
    reader: R,
    mut writer: W,
    started: Instant,
    timeout: Duration,
) -> McpTestResult
where
    R: BufRead + Send + 'static,
    W: Write,
{
    let deadline = started + timeout;
    let (tx, rx) = mpsc::channel::<std::io::Result<String>>();

    thread::spawn(move || {
        let mut reader = reader;
        loop {
            let mut line = String::new();
            match reader.read_line(&mut line) {
                Ok(0) => break,
                Ok(_) => {
                    if tx.send(Ok(line)).is_err() {
                        break;
                    }
                }
                Err(err) => {
                    let _ = tx.send(Err(err));
                    break;
                }
            }
        }
    });

    let init_req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": SELF_TEST_PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": {
                "name": SELF_TEST_CLIENT_NAME,
                "version": env!("CARGO_PKG_VERSION"),
            }
        }
    });
    if let Err(err) = write_json_line(&mut writer, &init_req) {
        return failed_result(
            elapsed_ms(started),
            None,
            None,
            None,
            Vec::new(),
            format!("Failed to send initialize request: {err}"),
        );
    }

    let init_resp = match read_response_for_id(&rx, 1, deadline) {
        Ok(resp) => resp,
        Err(msg) => {
            return failed_result(elapsed_ms(started), None, None, None, Vec::new(), msg);
        }
    };

    if let Some(error) = init_resp.get("error") {
        return failed_result(
            elapsed_ms(started),
            None,
            None,
            None,
            Vec::new(),
            format!("MCP initialize failed: {error}"),
        );
    }

    let init_result = match init_resp.get("result") {
        Some(res) => res,
        None => {
            return failed_result(
                elapsed_ms(started),
                None,
                None,
                None,
                Vec::new(),
                "MCP initialize reply did not include a result.".into(),
            );
        }
    };

    let protocol_version = init_result
        .get("protocolVersion")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let server_name = init_result
        .get("serverInfo")
        .and_then(|info| info.get("name"))
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let server_version = init_result
        .get("serverInfo")
        .and_then(|info| info.get("version"))
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);

    let initialized_notif = json!({
        "jsonrpc": "2.0",
        "method": "notifications/initialized"
    });
    if let Err(err) = write_json_line(&mut writer, &initialized_notif) {
        return failed_result(
            elapsed_ms(started),
            protocol_version,
            server_name,
            server_version,
            Vec::new(),
            format!("Failed to send initialized notification: {err}"),
        );
    }

    let list_req = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/list",
        "params": {}
    });
    if let Err(err) = write_json_line(&mut writer, &list_req) {
        return failed_result(
            elapsed_ms(started),
            protocol_version,
            server_name,
            server_version,
            Vec::new(),
            format!("Failed to send tools/list request: {err}"),
        );
    }

    let list_resp = match read_response_for_id(&rx, 2, deadline) {
        Ok(resp) => resp,
        Err(msg) => {
            return failed_result(
                elapsed_ms(started),
                protocol_version,
                server_name,
                server_version,
                Vec::new(),
                msg,
            );
        }
    };

    if let Some(error) = list_resp.get("error") {
        return failed_result(
            elapsed_ms(started),
            protocol_version,
            server_name,
            server_version,
            Vec::new(),
            format!("MCP tools/list failed: {error}"),
        );
    }

    let tools: Vec<String> = list_resp
        .get("result")
        .and_then(|res| res.get("tools"))
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    item.get("name")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned)
                })
                .collect()
        })
        .unwrap_or_default();

    let missing: Vec<&str> = REQUIRED_TOOLS
        .iter()
        .copied()
        .filter(|required| !tools.iter().any(|name| name == required))
        .collect();

    if !missing.is_empty() {
        return failed_result(
            elapsed_ms(started),
            protocol_version,
            server_name,
            server_version,
            tools,
            format!("Server did not list required tools: {}", missing.join(", ")),
        );
    }

    McpTestResult {
        ok: true,
        protocol_version,
        server_name,
        server_version,
        tools,
        elapsed_ms: elapsed_ms(started),
        message: None,
    }
}

fn write_json_line(writer: &mut impl Write, value: &Value) -> std::io::Result<()> {
    serde_json::to_writer(&mut *writer, value)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    writer.write_all(b"\n")?;
    writer.flush()
}

fn read_response_for_id(
    rx: &mpsc::Receiver<std::io::Result<String>>,
    expected_id: u64,
    deadline: Instant,
) -> Result<Value, String> {
    loop {
        let now = Instant::now();
        if now >= deadline {
            return Err("Timed out waiting for MCP server response.".into());
        }
        let remaining = deadline.saturating_duration_since(now);
        match rx.recv_timeout(remaining) {
            Ok(Ok(line)) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let parsed: Value = serde_json::from_str(trimmed)
                    .map_err(|err| format!("MCP server returned invalid JSON: {err}"))?;
                if parsed.get("id").and_then(Value::as_u64) == Some(expected_id) {
                    return Ok(parsed);
                }
                // Ignore unrelated notifications until the matching response arrives.
            }
            Ok(Err(err)) => {
                return Err(format!("Failed reading MCP server output: {err}"));
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                return Err("Timed out waiting for MCP server response.".into());
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err("MCP server exited before answering.".into());
            }
        }
    }
}
