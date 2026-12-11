//! `GET /openapi.json`: the OpenAPI document, generated from the handlers' annotations.

use axum::Json;
use utoipa::OpenApi;

use super::{
    agents, attachments, autopilot, board, connect, phone_access, projects, review,
    review_followup, review_usage, settings, settings_review, sources, stats, system,
    system_update, task_extras, tasks, usage, worker_log,
};

#[derive(OpenApi)]
#[openapi(
    info(title = "Kanban", description = "The Kanbot board API"),
    paths(
        board::get_board,
        board::post_snapshot,
        board::kick,
        agents::get_agents,
        usage::get_usage,
        projects::list_projects,
        projects::create_project,
        projects::update_project,
        projects::archive_project,
        connect::connect_project,
        tasks::get_task,
        tasks::get_history,
        worker_log::get_worker_log,
        tasks::create_task,
        tasks::update_task,
        tasks::move_task,
        tasks::assign_task,
        tasks::archive_task,
        review::review_task,
        review::recheck_blocked,
        review_followup::file_followup,
        review_usage::add_review_usage,
        tasks::add_comment,
        tasks::edit_comment,
        task_extras::add_link,
        task_extras::set_blockers,
        task_extras::put_agent_status,
        task_extras::delete_agent_status,
        attachments::add_attachment,
        attachments::get_attachment,
        attachments::delete_attachment,
        settings::get_settings,
        settings::patch_settings,
        settings_review::get_review_settings,
        settings_review::patch_review_settings,
        settings::automation_status,
        settings::automation_pause,
        autopilot::status,
        autopilot::run,
        autopilot::start_task,
        sources::plan_candidates,
        sources::list_md_files,
        sources::get_source,
        sources::delete_source,
        sources::plan_new,
        sources::plan_local,
        stats::get_stats,
        system::claude_auth_status,
        system::claude_auth_login,
        system::pick_folder,
        system::pick_file,
        system_update::update_status,
        system_update::start_update,
        phone_access::get_phone_access,
        phone_access::patch_phone_access,
        phone_access::rotate_phone_access,
        phone_access::get_qr,
    )
)]
struct ApiDoc;

pub async fn document() -> Json<utoipa::openapi::OpenApi> {
    let mut doc = ApiDoc::openapi();
    doc.info.version = env!("CARGO_PKG_VERSION").to_string();
    Json(doc)
}
