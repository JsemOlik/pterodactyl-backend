//! Users, their SSH keys and their API keys.

use std::collections::HashSet;

use laravel::db::{self, Json};
use laravel::hash::PasswordHash;
use laravel::model::row;
use laravel::str::Uuid;
use laravel::time::Timestamp;

use super::{Report, Source, chunks, json, or_now};
use crate::models::{Access, ApiKey, KeyKind, Scopes, SshKey, User, hash_api_key_secret};

/// `key_type` of an account key (ptlc_) and of an application key (ptla_). The others were Wings' own.
const ACCOUNT_KEY: u8 = 1;
const APPLICATION_KEY: u8 = 2;
/// The bits of an application key's `r_*` columns.
const READ: u8 = 1;
const WRITE: u8 = 2;

#[derive(db::FromRow)]
struct OldUser {
    id: u64,
    external_id: Option<String>,
    uuid: String,
    username: String,
    email: String,
    name_first: Option<String>,
    name_last: Option<String>,
    password: String,
    language: String,
    root_admin: bool,
    use_totp: bool,
    totp_secret: Option<String>,
    totp_authenticated_at: Option<Timestamp>,
    created_at: Option<Timestamp>,
    updated_at: Option<Timestamp>,
}

#[derive(db::FromRow)]
struct OldSshKey {
    id: u64,
    user_id: u64,
    name: String,
    fingerprint: String,
    public_key: String,
    created_at: Option<Timestamp>,
    updated_at: Option<Timestamp>,
}

#[derive(db::FromRow)]
struct OldApiKey {
    id: u64,
    user_id: u64,
    key_type: u8,
    identifier: Option<String>,
    r_servers: u8,
    r_nodes: u8,
    r_allocations: u8,
    r_users: u8,
    r_locations: u8,
    r_eggs: u8,
    r_database_hosts: u8,
    r_server_databases: u8,
    token: String,
    allowed_ips: Option<String>,
    memo: Option<String>,
    last_used_at: Option<Timestamp>,
    expires_at: Option<Timestamp>,
    created_at: Option<Timestamp>,
    updated_at: Option<Timestamp>,
}

pub async fn import(source: &Source, report: &mut Report) -> laravel::Result<()> {
    users(source, report).await?;
    ssh_keys(source, report).await?;
    api_keys(source, report).await
}

async fn users(source: &Source, report: &mut Report) -> laravel::Result<()> {
    let old = db::query!(
        source.connection,
        "SELECT id, external_id, uuid, username, email, name_first, name_last, password, language, root_admin, use_totp, \
         totp_secret, totp_authenticated_at, created_at, updated_at FROM users ORDER BY id"
    )
    .select_as::<OldUser>()
    .await?;

    let mut rows = Vec::with_capacity(old.len());
    let mut with_two_factor = 0;
    // 1.x let two users share an external ID; here it names one user, so the first keeps it.
    let mut external_ids = HashSet::new();
    let mut shared_external_ids = 0;
    for user in &old {
        let external_id = user
            .external_id
            .as_deref()
            .map(str::trim)
            .filter(|external_id| !external_id.is_empty())
            .map(str::to_owned);
        let external_id = match external_id {
            Some(external_id) if !external_ids.insert(external_id.clone()) => {
                shared_external_ids += 1;
                None
            }
            external_id => external_id,
        };
        let name = [user.name_first.as_deref(), user.name_last.as_deref()]
            .into_iter()
            .flatten()
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        let totp_secret = match (&user.totp_secret, user.use_totp) {
            (Some(secret), true) => {
                source.decrypt(secret, || format!("two-factor secret of user {}", user.username))?
            }
            _ => None,
        };
        with_two_factor += usize::from(totp_secret.is_some());
        rows.push(row!(User {
            id: user.id,
            external_id: external_id,
            uuid: parse_uuid(&user.uuid, || format!("user {}", user.username))?,
            username: user.username.to_lowercase(),
            email: user.email.to_lowercase(),
            name: if name.is_empty() { user.username.clone() } else { name },
            // Bcrypt hashes carry over, so everyone keeps their password.
            password: PasswordHash::from(user.password.as_str()),
            root_admin: user.root_admin,
            language: user.language.trim().to_owned(),
            totp_enabled_at: totp_secret
                .is_some()
                .then(|| or_now(user.totp_authenticated_at.or(user.updated_at))),
            totp_secret: totp_secret,
            created_at: or_now(user.created_at),
            updated_at: or_now(user.updated_at),
        }));
    }
    for chunk in chunks(rows) {
        User::insert(chunk).await?;
    }

    report.count("users", old.len());
    if shared_external_ids > 0 {
        report.note(format!(
            "{shared_external_ids} users shared an external ID with an earlier user, so theirs was cleared: here an \
             external ID names one user."
        ));
    }
    if with_two_factor > 0 {
        report.note(format!(
            "{with_two_factor} users have two-factor authentication. Their authenticator apps keep working, but \
             their recovery codes don't carry over: the old panel kept only their hashes. They can make new ones \
             in their account settings."
        ));
    }

    Ok(())
}

async fn ssh_keys(source: &Source, report: &mut Report) -> laravel::Result<()> {
    let old = db::query!(
        source.connection,
        "SELECT id, user_id, name, fingerprint, public_key, created_at, updated_at FROM user_ssh_keys \
         WHERE deleted_at IS NULL ORDER BY id"
    )
    .select_as::<OldSshKey>()
    .await?;

    let rows: Vec<_> = old
        .iter()
        .map(|key| {
            row!(SshKey {
                id: key.id,
                user_id: key.user_id,
                name: key.name.clone(),
                fingerprint: key.fingerprint.clone(),
                public_key: key.public_key.clone(),
                created_at: or_now(key.created_at),
                updated_at: or_now(key.updated_at),
            })
        })
        .collect();
    for chunk in chunks(rows) {
        SshKey::insert(chunk).await?;
    }
    report.count("SSH keys", old.len());

    Ok(())
}

async fn api_keys(source: &Source, report: &mut Report) -> laravel::Result<()> {
    let old = db::query!(
        source.connection,
        "SELECT id, user_id, key_type, identifier, r_servers, r_nodes, r_allocations, r_users, r_locations, r_eggs, \
         r_database_hosts, r_server_databases, token, allowed_ips, memo, last_used_at, expires_at, created_at, \
         updated_at FROM api_keys ORDER BY id"
    )
    .select_as::<OldApiKey>()
    .await?;

    let mut rows = Vec::new();
    let (mut account, mut application) = (0, 0);
    for key in &old {
        let kind = match key.key_type {
            ACCOUNT_KEY => KeyKind::Account,
            APPLICATION_KEY => KeyKind::Application,
            _ => continue,
        };
        let Some(identifier) = key.identifier.clone() else {
            continue;
        };
        let what = || format!("API key {identifier}");
        let Some(secret) = source.decrypt(&key.token, what)? else {
            continue;
        };
        let allowed_ips: Vec<String> = match key.allowed_ips.as_deref() {
            Some(text) if !text.trim().is_empty() => json::<Option<Vec<String>>>(text, what)?.unwrap_or_default(),
            _ => Vec::new(),
        };
        match kind {
            KeyKind::Account => account += 1,
            KeyKind::Application => application += 1,
        }
        rows.push(row!(ApiKey {
            id: key.id,
            user_id: key.user_id,
            kind: kind,
            scopes: Json(scopes(key)),
            token_hash: hash_api_key_secret(&secret),
            identifier: identifier.clone(),
            description: key.memo.clone().unwrap_or_default(),
            allowed_ips: Json(allowed_ips),
            last_used_at: key.last_used_at,
            expires_at: key.expires_at,
            created_at: or_now(key.created_at),
            updated_at: or_now(key.updated_at),
        }));
    }
    for chunk in chunks(rows) {
        ApiKey::insert(chunk).await?;
    }

    report.count("account API keys", account);
    report.count("application API keys", application);

    Ok(())
}

fn scopes(key: &OldApiKey) -> Scopes {
    let access = |bits: u8| {
        if bits & WRITE != 0 {
            Access::Write
        } else if bits & READ != 0 {
            Access::Read
        } else {
            Access::None
        }
    };

    Scopes {
        servers: access(key.r_servers),
        nodes: access(key.r_nodes),
        allocations: access(key.r_allocations),
        users: access(key.r_users),
        locations: access(key.r_locations),
        eggs: access(key.r_eggs),
        database_hosts: access(key.r_database_hosts),
        server_databases: access(key.r_server_databases),
    }
}

pub(super) fn parse_uuid(text: &str, what: impl FnOnce() -> String) -> laravel::Result<Uuid> {
    text.parse()
        .map_err(|_| laravel::Error::msg(format!("The UUID of {} isn't valid: {text}", what())))
}
