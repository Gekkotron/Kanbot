//! `kanbot mcp`: the tools over stdin/stdout.

use std::sync::Arc;

use rmcp::ServiceExt;

use super::handler::KanbanServer;
use super::{Core, Settings, kick};
use crate::config::Config;

/// Serve until the client closes stdin. The database is opened on first use, so a wrong
/// `KANBAN_DB` is reported by the tools rather than by a server that will not start.
pub async fn run() -> Result<(), String> {
    let config = Config::from_env().map_err(|e| e.to_string())?;
    let settings = Settings::from_env();
    let kick = kick::http(&settings.base_url);
    let core = Arc::new(Core::lazy(
        &config.db_path,
        &config.attachments_dir,
        settings,
        kick,
    ));
    let service = KanbanServer::stdio(core)
        .serve(rmcp::transport::stdio())
        .await
        .map_err(|e| format!("cannot start the MCP server: {e}"))?;
    service.waiting().await.map_err(|e| e.to_string())?;
    Ok(())
}
