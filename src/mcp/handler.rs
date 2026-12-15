//! The rmcp server handler: lists the 16 tools and runs them through [`Core::call`].
//!
//! Tools are dispatched by hand rather than with rmcp's macros: the contract is the exact
//! tool definitions of `tools.json` (strict `additionalProperties:false` schemas, verbatim
//! descriptions) and the envelope in the reply text.

use std::sync::Arc;

use axum::http::request::Parts;
use rmcp::ErrorData as McpError;
use rmcp::ServerHandler;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
    ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
};
use rmcp::service::{RequestContext, RoleServer};
use serde_json::{Value, json};

use super::Core;
use super::args;
use super::trim::Activity;
use crate::api::{ACTOR_HEADER, valid_actor};

/// The actor of `/mcp` calls that send no `X-Kanban-Actor` header.
pub const HTTP_ACTOR: &str = "agent:mcp-http";
/// The server name clients see (and the `mcp__<name>__` prefix of the tools).
pub const SERVER_NAME: &str = "agent-kanban";

/// Where the default actor of a call comes from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ActorFrom {
    /// The process environment (`KANBAN_ACTOR`): stdio.
    Settings,
    /// The `X-Kanban-Actor` header of the request: `/mcp`.
    Header,
}

#[derive(Clone)]
pub struct KanbanServer {
    core: Arc<Core>,
    actor_from: ActorFrom,
    /// Told about every request, so the stdio server can trim its code pages when idle.
    activity: Option<Arc<Activity>>,
}

impl KanbanServer {
    /// The stdio flavour: changes are made by `Core`'s `KANBAN_ACTOR`.
    pub fn stdio(core: Arc<Core>) -> Self {
        KanbanServer {
            core,
            actor_from: ActorFrom::Settings,
            activity: None,
        }
    }

    /// Report every request to `activity` (see [`super::trim`]).
    pub fn with_activity(mut self, activity: Arc<Activity>) -> Self {
        self.activity = Some(activity);
        self
    }

    fn touch(&self) {
        if let Some(a) = &self.activity {
            a.touch();
        }
    }

    /// The `/mcp` flavour: changes are made by the `X-Kanban-Actor` header, else
    /// [`HTTP_ACTOR`].
    pub fn http(core: Arc<Core>) -> Self {
        KanbanServer {
            core,
            actor_from: ActorFrom::Header,
            activity: None,
        }
    }

    fn actor(&self, context: &RequestContext<RoleServer>) -> Result<String, String> {
        if self.actor_from == ActorFrom::Settings {
            return Ok(self.core.settings.actor.clone());
        }
        let header = context
            .extensions
            .get::<Parts>()
            .and_then(|p| p.headers.get(ACTOR_HEADER))
            .map(|v| String::from_utf8_lossy(v.as_bytes()).trim().to_string())
            .filter(|h| !h.is_empty());
        match header {
            None => Ok(HTTP_ACTOR.to_string()),
            Some(name) if valid_actor(&name) => Ok(name),
            Some(_) => {
                Err("X-Kanban-Actor: 1-64 chars of letters, digits, . : @ ( ) - _ or space".into())
            }
        }
    }
}

/// The reply to a call: the envelope as indented JSON text, and as structured content.
pub fn reply(envelope: Value) -> CallToolResult {
    let text = serde_json::to_string_pretty(&envelope).unwrap_or_else(|_| envelope.to_string());
    let mut result = CallToolResult::success(vec![ContentBlock::text(text)]);
    result.structured_content = Some(envelope);
    result
}

/// `tools/list`: every definition, in listing order.
pub fn tools() -> Vec<Tool> {
    args::definitions()
        .iter()
        .map(|d| {
            let mut tool = Tool::new(
                d.name.clone(),
                d.description.clone(),
                d.input_schema.clone(),
            );
            tool.output_schema = Some(d.output_schema.clone());
            tool
        })
        .collect()
}

impl ServerHandler for KanbanServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(SERVER_NAME, env!("CARGO_PKG_VERSION")))
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        self.touch();
        Ok(ListToolsResult::with_all_items(tools()))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        self.touch();
        let name = request.name.to_string();
        if args::find(&name).is_none() {
            return Err(McpError::invalid_params(
                format!("unknown tool: {name}"),
                None,
            ));
        }
        let envelope = match self.actor(&context) {
            Err(msg) => json!({"ok": false, "error": msg}),
            Ok(actor) => {
                let core = Arc::clone(&self.core);
                tokio::task::spawn_blocking(move || core.call(&actor, &name, request.arguments))
                    .await
                    .map_err(|e| McpError::internal_error(format!("tool failed: {e}"), None))?
            }
        };
        Ok(reply(envelope).into())
    }
}
