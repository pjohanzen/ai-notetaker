//! `rmcp::ServerHandler` implementation and stdio entry point for `ai-notetaker --mcp-stdio`.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
    ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig,
};
use rmcp::service::{RequestContext, RoleServer};
use rmcp::{ErrorData as McpError, ServerHandler, ServiceExt};

use crate::contracts::{AppError, AppResult, MCP_SERVER_NAME};
use crate::storage::{self, Store};

use super::tools;

const SERVER_TITLE: &str = "AI Notetaker";
const SERVER_INSTRUCTIONS: &str = "Read-only access to the meetings on this Mac. Local-Only meetings are hidden unless the user allows them in Settings.";

/// Local read-only MCP server backed by AI Notetaker's SQLite database.
#[derive(Clone)]
pub(crate) struct McpServer {
    db_path: Result<PathBuf, String>,
    store: Arc<Mutex<Option<Arc<Store>>>>,
    clock: Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>,
}

impl McpServer {
    pub(crate) fn from_path_result(db_path: AppResult<PathBuf>) -> Self {
        Self::with_clock(db_path, Arc::new(Utc::now))
    }

    pub(crate) fn with_clock(
        db_path: AppResult<PathBuf>,
        clock: Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>,
    ) -> Self {
        let initial_store = match &db_path {
            Ok(path) => match Store::open_read_only(path) {
                Ok(store) => Some(Arc::new(store)),
                Err(err) => {
                    eprintln!("ai-notetaker mcp: database not ready on startup: {err}");
                    None
                }
            },
            Err(err) => {
                eprintln!("ai-notetaker mcp: database path unavailable: {err}");
                None
            }
        };

        Self {
            db_path: db_path.map_err(|e| e.to_string()),
            store: Arc::new(Mutex::new(initial_store)),
            clock,
        }
    }

    fn get_or_open_store(&self) -> AppResult<Arc<Store>> {
        let mut guard = self
            .store
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(store) = guard.as_ref() {
            return Ok(store.clone());
        }
        let path = self
            .db_path
            .as_ref()
            .map_err(|msg| AppError::Storage(msg.clone()))?;
        let store = Arc::new(Store::open_read_only(path)?);
        *guard = Some(store.clone());
        Ok(store)
    }
}

impl ServerHandler for McpServer {
    fn get_info(&self) -> ServerConfig {
        let capabilities = ServerCapabilities::builder().enable_tools().build();
        let server_info = Implementation::new(MCP_SERVER_NAME, env!("CARGO_PKG_VERSION"))
            .with_title(SERVER_TITLE);
        ServerConfig::new(capabilities)
            .with_server_info(server_info)
            .with_instructions(SERVER_INSTRUCTIONS)
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        Ok(ListToolsResult::with_all_items(tools::tool_definitions()))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let name = request.name.as_ref();
        if !tools::REQUIRED_TOOLS.contains(&name) {
            return Err(McpError::invalid_params(
                format!("Unknown tool: {name}"),
                None,
            ));
        }

        let store = match self.get_or_open_store() {
            Ok(store) => store,
            Err(err) => {
                return Ok(CallToolResponse::Complete(CallToolResult::error(vec![
                    ContentBlock::text(err.to_string()),
                ])));
            }
        };

        let now = (self.clock)();
        match tools::dispatch_tool(&store, name, request.arguments.as_ref(), now) {
            Some(result) => Ok(CallToolResponse::Complete(result)),
            None => Err(McpError::invalid_params(
                format!("Unknown tool: {name}"),
                None,
            )),
        }
    }
}

/// Serves MCP over stdin and stdout on a lightweight current-thread Tokio runtime.
pub(crate) fn run_stdio() -> i32 {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(err) => {
            eprintln!("ai-notetaker mcp: failed to start runtime: {err}");
            return 1;
        }
    };

    let handler = McpServer::from_path_result(storage::default_db_path());

    runtime.block_on(async move {
        match handler.serve(rmcp::transport::stdio()).await {
            Ok(service) => match service.waiting().await {
                Ok(_) => 0,
                Err(err) => {
                    eprintln!("ai-notetaker mcp: service task failed: {err}");
                    1
                }
            },
            Err(err) => {
                eprintln!("ai-notetaker mcp: failed to serve stdio: {err}");
                1
            }
        }
    })
}
