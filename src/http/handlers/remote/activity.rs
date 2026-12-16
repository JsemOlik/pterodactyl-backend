use std::collections::HashMap;
use std::net::IpAddr;

use laravel::http::NoContent;
use laravel::model::create;
use laravel::prelude::*;
use laravel::str::Uuid;
use laravel::time::Timestamp;
use serde_json::Value;

use crate::activity::Subject;
use crate::models::{ActivityLog, ActivityLogSubject, Node, Server, User};

#[laravel::input]
pub struct WingsEvent {
    user: Option<Uuid>,
    #[validate(required)]
    server: Uuid,
    #[validate(required, max_length(255))]
    event: String,
    metadata: Option<Value>,
    ip: Option<String>,
    #[validate(required)]
    timestamp: String,
}

#[laravel::input]
// The route's node-token guard has already checked who sent it.
#[validate(anyone)]
pub struct WingsActivity {
    #[validate(bail, required, max_items(1000))]
    data: Vec<WingsEvent>,
}

/// Wings sends what happened on its servers that the panel didn't see, like SFTP and console commands. Only
/// `server:` events about servers on the calling node are kept.
pub async fn store(
    Authenticated(node): Authenticated<Node>,
    Valid(activity): Valid<WingsActivity>,
) -> laravel::Result<NoContent> {
    let servers: HashMap<Uuid, Server> = Server::query()
        .filter(Server::node_id.eq(node.id) & Server::uuid.is_in(activity.data.iter().map(|event| event.server)))
        .get()
        .await?
        .into_iter()
        .map(|server| (server.uuid, server))
        .collect();
    let users: HashMap<Uuid, u64> = User::query()
        .filter(User::uuid.is_in(activity.data.iter().filter_map(|event| event.user)))
        .get()
        .await?
        .into_iter()
        .map(|user| (user.uuid, user.id))
        .collect();

    for event in activity.data {
        let Some(server) = servers.get(&event.server) else {
            continue;
        };
        if !event.event.starts_with("server:") {
            continue;
        }
        let mut properties = match event.metadata {
            Some(Value::Object(metadata)) => metadata,
            _ => Default::default(),
        };
        let created_at = event.timestamp.parse::<Timestamp>().unwrap_or_else(|_| {
            tracing::warn!(
                timestamp = event.timestamp,
                "Wings sent an activity timestamp that couldn't be read"
            );
            properties.insert("original_timestamp".to_owned(), Value::String(event.timestamp.clone()));
            Timestamp::now()
        });

        let entry = create!(ActivityLog {
            event: event.event,
            ip: event
                .ip
                .and_then(|ip| ip.parse::<IpAddr>().ok())
                .unwrap_or(IpAddr::from([127, 0, 0, 1])),
            actor_id: event.user.and_then(|user| users.get(&user).copied()),
            properties: Value::Object(properties),
            created_at,
        })
        .await?;
        create!(ActivityLogSubject {
            activity_log_id: entry.id,
            subject_type: Server::TYPE,
            subject_id: server.id,
        })
        .await?;
    }

    Ok(NoContent)
}
