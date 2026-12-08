//! A throwaway board with the tools served to an in-process rmcp client.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use rmcp::ServiceExt;
use rmcp::model::{CallToolRequestParams, CallToolResult};
use rmcp::service::{RoleClient, RunningService};
use serde_json::{Value, json};
use tempfile::TempDir;

use super::handler::KanbanServer;
use super::{Core, Settings};
use crate::store::projects::{self, NewProject};
use crate::store::task_ops::{self, NewTask};
use crate::store::{DefaultProject, OpenMode, Store};

pub struct Fixture {
    pub _dir: TempDir,
    pub store: Store,
    pub kicks: Arc<AtomicUsize>,
    client: RunningService<RoleClient, ()>,
}

pub fn settings() -> Settings {
    Settings {
        actor: "claude".into(),
        project_id: None,
        human_only: None,
        base_url: "http://board.test".into(),
        default_project_id: "default".into(),
    }
}

impl Fixture {
    /// Projects `proj` and `other` on top of the default one.
    pub async fn new() -> Self {
        Self::with(|_| {}).await
    }

    pub async fn with(tweak: impl FnOnce(&mut Settings)) -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = Store::open_with(
            &dir.path().join("tasks.db"),
            OpenMode::Create,
            &DefaultProject::default(),
        )
        .expect("open store");
        store
            .write(|tx| {
                projects::create(tx, &NewProject::new("proj", "Proj"))?;
                projects::create(tx, &NewProject::new("other", "Other"))?;
                Ok(())
            })
            .expect("projects");
        let mut s = settings();
        tweak(&mut s);
        let kicks = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&kicks);
        let core = Arc::new(Core::new(
            store.clone(),
            &dir.path().join("attachments"),
            s,
            Arc::new(move || {
                counter.fetch_add(1, Ordering::SeqCst);
            }),
        ));
        let (client_io, server_io) = tokio::io::duplex(1 << 20);
        tokio::spawn(async move {
            if let Ok(running) = KanbanServer::stdio(core).serve(server_io).await {
                let _ = running.waiting().await;
            }
        });
        let client = ().serve(client_io).await.expect("client connects");
        Fixture {
            _dir: dir,
            store,
            kicks,
            client,
        }
    }

    /// Call a tool and return the whole reply.
    pub async fn raw(&self, name: &str, args: Value) -> CallToolResult {
        let mut params = CallToolRequestParams::new(name.to_string());
        params.arguments = args.as_object().cloned();
        self.client.call_tool(params).await.expect("tool call")
    }

    /// Call a tool and return its envelope, parsed from the reply text.
    pub async fn call(&self, name: &str, args: Value) -> Value {
        let result = self.raw(name, args).await;
        let text = result.content[0]
            .as_text()
            .expect("text content")
            .text
            .clone();
        serde_json::from_str(&text).expect("the reply text is JSON")
    }

    pub fn tools(&self) -> &RunningService<RoleClient, ()> {
        &self.client
    }

    /// Insert a card straight into the store.
    pub fn card(&self, title: &str, project: &str, status: &str) -> String {
        self.store
            .write(|tx| {
                let mut n = NewTask::new(title, project);
                n.status = status.into();
                task_ops::create(tx, &n, "seed")
            })
            .expect("card")
    }

    pub fn history(&self, id: &str) -> Vec<Value> {
        let rows = self
            .store
            .read(|c| crate::store::history::for_task(c, id, None))
            .expect("history");
        rows.iter()
            .map(|r| json!({"actor": r.actor, "action": r.action, "comment": r.comment}))
            .collect()
    }
}
