use laravel::pagination::Paginator;
use laravel::prelude::*;

use crate::activity::Subject;
use crate::http::handlers::account::activity::ActivityResource;
use crate::http::server_access::ServerAccess;
use crate::models::{ActivityLog, ActivityLogSubject, Server};
use crate::openapi::Page;
use crate::permissions::Permission;

#[laravel::query]
pub struct ServerActivityFilters {
    #[default = 25]
    #[validate(min_value(1), max_value(100))]
    per_page: u64,
    /// Only entries with exactly this event, like `server:power.start`.
    #[validate(max_length(255))]
    event: Option<String>,
}

/// What's been done on the server, from the panel and from Wings (SFTP, console), newest first.
#[utoipa::path(
    get,
    path = "/api/v1/servers/{server}/activity", operation_id = "listMyServerActivity",
    tag = "servers",
    params(
        ("server" = String, Path, description = "The server's UUID or short id"),
        ("page" = Option<u64>, Query, description = "Page number, from 1"),
        ("per_page" = Option<u64>, Query, description = "Entries per page, 1 to 100 (default 25)"),
        ("event" = Option<String>, Query, description = "Only entries with exactly this event"),
    ),
    responses((status = 200, body = Page<ActivityResource>), (status = 403), (status = 404))
)]
pub async fn index(
    access: ServerAccess,
    Query(filters): Query<ServerActivityFilters>,
) -> laravel::Result<Json<Paginator<ActivityResource>>> {
    access.authorize(Permission::ActivityRead)?;

    let mut query = ActivityLog::query().filter(ActivityLog::subjects.exists_where(
        ActivityLogSubject::subject_type.eq(Server::TYPE) & ActivityLogSubject::subject_id.eq(access.server.id),
    ));
    if let Some(event) = &filters.event {
        query = query.filter(ActivityLog::event.eq(event));
    }
    let entries = query
        .with(ActivityLog::actor)
        .order_by(ActivityLog::created_at.desc())
        .order_by(ActivityLog::id.desc())
        .paginate(filters.per_page)
        .await?
        .map(ActivityResource::from);

    Ok(Json(entries))
}
