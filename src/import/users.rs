//! Users, their SSH keys and their account API keys.

use laravel::db::{self, Json};
use laravel::hash::PasswordHash;
use laravel::model::row;
use laravel::str::Uuid;
use laravel::time::Timestamp;

use super::{Report, Source, chunks, json, or_now};
use crate::models::{ApiKey, SshKey, User, hash_api_key_secret};

/// `key_type` of an account key; the others are application keys and the old daemon keys.
const ACCOUNT_KEY: u8 = 1;

#[derive(db::FromRow)]
struct OldUser {
    id: u64,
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
        "SELECT id, uuid, username, email, name_first, name_last, password, language, root_admin, use_totp, \
         totp_secret, totp_authenticated_at, created_at, updated_at FROM users ORDER BY id"
    )
    .select_as::<OldUser>()
    .await?;

    let mut rows = Vec::with_capacity(old.len());
    let mut with_two_factor = 0;
    for user in &old {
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
        "SELECT id, user_id, key_type, identifier, token, allowed_ips, memo, last_used_at, expires_at, created_at, \
         updated_at FROM api_keys ORDER BY id"
    )
    .select_as::<OldApiKey>()
    .await?;

    let mut rows = Vec::new();
    let mut copied = 0;
    for key in old.iter().filter(|key| key.key_type == ACCOUNT_KEY) {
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
        copied += 1;
        rows.push(row!(ApiKey {
            id: key.id,
            user_id: key.user_id,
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

    report.count("account API keys", copied);
    let application = old.iter().filter(|key| key.key_type != ACCOUNT_KEY).count();
    if application > 0 {
        report.note(format!(
            "{application} application API keys (ptla_) weren't copied: this panel doesn't take them yet. \
             Tools that use them need new keys once it does."
        ));
    }

    Ok(())
}

pub(super) fn parse_uuid(text: &str, what: impl FnOnce() -> String) -> laravel::Result<Uuid> {
    text.parse()
        .map_err(|_| laravel::Error::msg(format!("The UUID of {} isn't valid: {text}", what())))
}
