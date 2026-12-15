use std::net::IpAddr;

use laravel::auth::Authenticated;
use laravel::pagination::Paginator;
use laravel::prelude::*;
use laravel::str::Uuid;
use laravel::time::Timestamp;
use serde::Serialize;
use utoipa::ToSchema;

use crate::activity::Subject;
use crate::models::{ActivityLog, ActivityLogSubject, User};
use crate::openapi::Page;

#[derive(Serialize, ToSchema)]
pub struct ActivityActor {
    pub uuid: Uuid,
    pub username: String,
}

#[derive(Serialize, ToSchema)]
pub struct ActivityResource {
    pub id: u64,
    #[schema(value_type = Option<String>, format = Uuid)]
    pub batch: Option<Uuid>,
    /// A dotted event name, like `user:account.email-changed`. The SPA turns it into a sentence.
    pub event: String,
    #[schema(value_type = String)]
    pub ip: IpAddr,
    pub description: Option<String>,
    #[schema(value_type = Object)]
    pub properties: serde_json::Value,
    /// Who did it. `null` for the system, or for a user who has since been deleted.
    pub actor: Option<ActivityActor>,
    #[schema(value_type = String, format = DateTime)]
    pub created_at: Timestamp,
}

impl From<ActivityLog> for ActivityResource {
    fn from(entry: ActivityLog) -> Self {
        let actor = (*entry.actor).as_ref().map(|user| ActivityActor {
            uuid: user.uuid,
            username: user.username.clone(),
        });

        Self {
            id: entry.id,
            batch: entry.batch,
            event: entry.event,
            ip: entry.ip,
            description: entry.description,
            properties: entry.properties,
            actor,
            created_at: entry.created_at,
        }
    }
}

#[laravel::query]
pub struct ActivityFilters {
    #[default = 25]
    #[validate(min_value(1), max_value(100))]
    per_page: u64,
}

/// The account's activity: sign-ins, security changes, and keys, newest first.
#[utoipa::path(
    get,
    path = "/api/v1/account/activity", operation_id = "listAccountActivity",
    tag = "account",
    params(
        ("page" = Option<u64>, Query, description = "Page number, from 1"),
        ("per_page" = Option<u64>, Query, description = "Entries per page, 1 to 100 (default 25)"),
    ),
    responses((status = 200, body = Page<ActivityResource>))
)]
pub async fn index(
    Authenticated(user): Authenticated<User>,
    Query(filters): Query<ActivityFilters>,
) -> laravel::Result<Json<Paginator<ActivityResource>>> {
    let entries =
        ActivityLog::query()
            .filter(ActivityLog::subjects.exists_where(
                ActivityLogSubject::subject_type.eq(User::TYPE) & ActivityLogSubject::subject_id.eq(user.id),
            ))
            .with(ActivityLog::actor)
            .order_by(ActivityLog::id.desc())
            .paginate(filters.per_page)
            .await?
            .map(ActivityResource::from);

    Ok(Json(entries))
}
