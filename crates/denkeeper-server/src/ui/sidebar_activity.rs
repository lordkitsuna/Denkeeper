//! [`SidebarActivity`]: the running commands at the foot of the sidebar
//! (D219), where Sonarr's sidebar shows its commands' progress messages
//! (`frontend/src/Components/Page/Sidebar/Messages`). `GET
//! /system/activity` sends the block alone, for the live refresh.

use askama::Template;
use axum::Extension;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use denkeeper_db::commands::{self, CommandActivity};
use denkeeper_db::sqlx::PgPool;

use crate::ui::page_frame;
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

/// The most running commands the block lists.
const SHOWN: i64 = 5;

/// What the block shows: nothing at all when idle.
#[derive(Debug, Clone)]
pub struct SidebarActivity {
    /// System > Tasks, which the block links to.
    pub tasks_url: String,
    pub running: Vec<ActivityRow>,
    /// Commands waiting to start, housekeeping left out.
    pub queued: i64,
}

#[derive(Debug, Clone)]
pub struct ActivityRow {
    /// `Episode Search`, as System > Tasks names it.
    pub name: String,
    /// The command's message; empty when it has none.
    pub message: String,
}

impl SidebarActivity {
    #[must_use]
    pub fn new(url_base: &str, activity: &CommandActivity) -> Self {
        Self {
            tasks_url: format!("{url_base}/system/tasks"),
            running: activity
                .running
                .iter()
                .map(|command| ActivityRow {
                    name: denkeeper_api::split_camel_case(&command.name),
                    message: command.message.clone().unwrap_or_default(),
                })
                .collect(),
            queued: activity.queued,
        }
    }

    #[must_use]
    pub fn is_idle(&self) -> bool {
        self.running.is_empty() && self.queued == 0
    }
}

/// Whether a request under the viewer check renders the sidebar, and so
/// needs [`read`]: not the event stream or the posters, which a page
/// asks for many of.
#[must_use]
pub fn wanted_for(path: &str) -> bool {
    path != "/events" && !path.starts_with("/MediaCover/")
}

/// The queue's activity for the sidebar; idle (and logged) when reading it
/// fails, so a page never fails over its sidebar.
pub async fn read(pool: &PgPool) -> CommandActivity {
    match commands::command_activity(pool, SHOWN).await {
        Ok(activity) => activity,
        Err(error) => {
            tracing::warn!(%error, "reading the running commands for the sidebar failed");
            CommandActivity::default()
        }
    }
}

#[derive(Template)]
#[template(path = "sidebar_activity_block.html")]
struct ActivityBlock {
    activity: SidebarActivity,
}

/// `GET /system/activity`: the block alone, as of now; the script swaps
/// it in when `/events` announces `commands`.
pub async fn fragment(State(ui): State<UiState>, Extension(viewer): Extension<Viewer>) -> Response {
    let block = ActivityBlock {
        activity: SidebarActivity::new(&ui.url_base, &viewer.activity),
    };
    page_frame::render(&block, StatusCode::OK)
}
