//! Records what happened, by whom, from where, and to what, for the activity feeds.

use std::net::{IpAddr, Ipv4Addr};

use laravel::http::Request;
use laravel::model::create;
use serde::Serialize;
use serde_json::{Map, Value};

use crate::impersonation::Impersonation;
use crate::models::{ActivityLog, ActivityLogSubject, Backup, Database, Schedule, Server, Task, User};

/// A record an activity entry can be about.
pub trait Subject {
    const TYPE: &'static str;

    fn subject_id(&self) -> u64;
}

impl Subject for User {
    const TYPE: &'static str = "user";

    fn subject_id(&self) -> u64 {
        self.id
    }
}

impl Subject for Server {
    const TYPE: &'static str = "server";

    fn subject_id(&self) -> u64 {
        self.id
    }
}

impl Subject for Schedule {
    const TYPE: &'static str = "schedule";

    fn subject_id(&self) -> u64 {
        self.id
    }
}

impl Subject for Database {
    const TYPE: &'static str = "database";

    fn subject_id(&self) -> u64 {
        self.id
    }
}

impl Subject for Task {
    const TYPE: &'static str = "task";

    fn subject_id(&self) -> u64 {
        self.id
    }
}

impl Subject for Backup {
    const TYPE: &'static str = "backup";

    fn subject_id(&self) -> u64 {
        self.id
    }
}

#[must_use = "an activity is only recorded once `log` is awaited"]
pub struct Activity {
    event: &'static str,
    ip: IpAddr,
    actor_id: Option<u64>,
    properties: Map<String, Value>,
    subjects: Vec<(&'static str, u64)>,
    impersonation: Option<Impersonation>,
}

impl Activity {
    /// Starts an entry for `event`, from the IP address of `request`.
    pub fn event(event: &'static str, request: &Request) -> Self {
        Self {
            event,
            ip: request.ip(),
            actor_id: None,
            properties: Map::new(),
            subjects: Vec::new(),
            impersonation: Impersonation::current(request),
        }
    }

    /// Starts an entry for something the panel did by itself, like a schedule's run. It has no actor, and comes
    /// from the panel's own address, as in the PHP panel.
    pub fn system(event: &'static str) -> Self {
        Self {
            event,
            ip: IpAddr::V4(Ipv4Addr::LOCALHOST),
            actor_id: None,
            properties: Map::new(),
            subjects: Vec::new(),
            impersonation: None,
        }
    }

    /// Who did it. When an admin is impersonating them, the entry names the admin too.
    pub fn actor(mut self, user: &User) -> Self {
        self.actor_id = Some(user.id);
        match self.impersonation.take() {
            Some(impersonation) if impersonation.user_id == user.id => {
                self.property("impersonated_by", impersonation.admin_username)
            }
            _ => self,
        }
    }

    pub fn subject<S: Subject>(mut self, subject: &S) -> Self {
        self.subjects.push((S::TYPE, subject.subject_id()));
        self
    }

    pub fn property(mut self, key: &str, value: impl Serialize) -> Self {
        self.properties
            .insert(key.to_owned(), serde_json::to_value(value).unwrap_or(Value::Null));
        self
    }

    pub async fn log(self) -> laravel::Result<ActivityLog> {
        let entry = create!(ActivityLog {
            event: self.event,
            ip: self.ip,
            actor_id: self.actor_id,
            properties: Value::Object(self.properties),
        })
        .await?;

        for (subject_type, subject_id) in self.subjects {
            create!(ActivityLogSubject {
                activity_log_id: entry.id,
                subject_type,
                subject_id
            })
            .await?;
        }

        Ok(entry)
    }
}
