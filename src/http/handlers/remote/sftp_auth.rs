use laravel::hash;
use laravel::prelude::*;
use laravel::rate_limit::{self, Limit};
use laravel::str::Uuid;
use laravel::validation::ValidRequest;
use serde::Serialize;
use ssh_key::PublicKey;

use crate::activity::Activity;
use crate::http::server_access::ServerAccess;
use crate::models::{Node, Server, SshKey, User, fingerprint};
use crate::permissions::Permission;

#[laravel::input]
// The route's node-token guard has already checked who sent it.
#[validate(anyone)]
pub struct SftpLogin {
    #[validate(one_of("password", "public_key"))]
    r#type: Option<String>,
    /// `{username}.{server}`, where the server is its UUID or short id.
    #[validate(required)]
    username: String,
    /// The password, or the public key the client offered.
    #[validate(required)]
    password: String,
}

/// Who signed in, to which server, and what they may do there.
#[derive(Serialize)]
pub struct SftpAccess {
    user: Uuid,
    server: Uuid,
    permissions: Vec<String>,
}

fn limit() -> Limit {
    Limit::per(3, 2.minutes())
}
const REJECTED: &str = "Authorization credentials were not correct, please try again.";

/// Wings asks whether an SFTP login is good. Any 4xx answer turns the login away.
pub async fn store(
    Authenticated(node): Authenticated<Node>,
    login: ValidRequest<SftpLogin>,
) -> laravel::Result<Json<SftpAccess>> {
    // Usernames may contain dots, server ids can't.
    let Some((username, server)) = login.username.rsplit_once('.') else {
        return Err(laravel::abort_with(
            400,
            "No valid server identifier was included in the request.",
        ));
    };
    let username = username.trim().to_lowercase();
    let Some(server) = find(&node, server).await? else {
        return Err(laravel::abort_with(403, REJECTED));
    };

    let key = format!("sftp:{username}|{}", server.uuid);
    if let Err(lockout) = rate_limit::check(&key, limit()).await? {
        let seconds = lockout.retry_after().as_secs().max(1);
        return Err(laravel::abort_with(
            429,
            format!("Too many login attempts for this account, please try again in {seconds} seconds."),
        ));
    }

    let user = User::first_where(User::username.eq(&username)).await?;
    let user = if login.r#type.as_deref() == Some("public_key") {
        let offered = PublicKey::from_openssh(login.password.trim()).ok();
        let matched = match (&user, &offered) {
            (Some(user), Some(offered)) => {
                SshKey::query()
                    .filter(SshKey::user_id.eq(user.id) & SshKey::fingerprint.eq(fingerprint(offered)))
                    .exists()
                    .await?
            }
            _ => false,
        };
        match user {
            Some(user) if matched => user,
            // Wings asks once for every key the client offers, so only garbage counts against the limit.
            _ => return reject(&key, offered.is_none()).await,
        }
    } else {
        match user {
            Some(user) if hash::check(&login.password, &user.password).await => user,
            Some(user) => {
                Activity::event("auth:sftp.fail", login.request())
                    .subject(&user)
                    .property("method", "password")
                    .log()
                    .await?;
                return reject(&key, true).await;
            }
            None => {
                // Take as long as a wrong password would.
                hash::make(&login.password).await?;
                return reject(&key, true).await;
            }
        }
    };

    let access = ServerAccess { server, node, user };
    // `ServerAccess` assumes an owner or admin, which a login hasn't been checked for yet. Until subusers exist,
    // they're the only ones with access.
    let allowed = (access.user.root_admin || access.is_owner()) && access.can(Permission::FileSftp);
    if !allowed {
        Activity::event("server:sftp.denied", login.request())
            .actor(&access.user)
            .subject(&access.server)
            .log()
            .await?;
        return Err(laravel::abort_with(
            403,
            "You do not have permission to access SFTP for this server.",
        ));
    }
    if let Some(conflict) = access.conflict() {
        return Err(laravel::abort_with(409, conflict));
    }
    rate_limit::clear(&key).await?;

    Ok(Json(SftpAccess {
        user: access.user.uuid,
        server: access.server.uuid,
        permissions: access.permissions(),
    }))
}

async fn find(node: &Node, id: &str) -> laravel::Result<Option<Server>> {
    let lookup = match id.parse::<Uuid>() {
        Ok(uuid) => Server::uuid.eq(uuid),
        Err(_) => Server::short_id.eq(id.to_lowercase()),
    };

    Server::first_where(lookup & Server::node_id.eq(node.id)).await
}

async fn reject<T>(key: &str, count: bool) -> laravel::Result<T> {
    if count {
        rate_limit::hit(key, limit()).await?;
    }
    Err(laravel::abort_with(403, REJECTED))
}
