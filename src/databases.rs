//! Making server databases on MySQL and MariaDB hosts: a database, one user that may use it, and its grants.
//! Ported from the PHP panel's `DatabaseHostGateway` and database actions.

use laravel::config::database::ConnectionConfig;
use laravel::db::{self, AssertSqlSafe, Connection};
use laravel::model::{create, update};
use laravel::prelude::*;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};

use crate::models::{Database, DatabaseHost, Server};

/// The longest database name MySQL allows in this scheme.
pub const MAX_NAME_LENGTH: usize = 48;
/// The privileges a server's user gets on its own database.
const PRIVILEGES: &str = "SELECT, INSERT, UPDATE, DELETE, CREATE, DROP, ALTER, REFERENCES, INDEX, LOCK TABLES, \
    CREATE ROUTINE, ALTER ROUTINE, EXECUTE, CREATE TEMPORARY TABLES, CREATE VIEW, SHOW VIEW, EVENT, TRIGGER";

/// The database's name on the host: the server's prefix, then as much of `name` as fits.
pub fn database_name(server: &Server, name: &str) -> String {
    let prefix = format!("s{}_", server.id);
    let room = MAX_NAME_LENGTH.saturating_sub(prefix.len());

    format!("{prefix}{}", name.chars().take(room).collect::<String>())
}

/// Whether `name` is letters, digits, dashes and underscores, as the PHP panel's `alpha_dash`.
pub fn is_valid_name(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Whether `remote` is something MySQL takes as the host part of an account: `%`, an address, a pattern or a
/// hostname. The PHP panel's rule.
pub fn is_valid_remote(remote: &str) -> bool {
    !remote.is_empty()
        && remote.len() <= 191
        && remote
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '/' | '.' | '%' | ':'))
}

/// How the panel signs in to a host as its admin account.
pub struct Credentials<'a> {
    pub host: &'a str,
    pub port: i32,
    pub username: &'a str,
    pub password: &'a str,
}

impl<'a> From<&'a DatabaseHost> for Credentials<'a> {
    fn from(host: &'a DatabaseHost) -> Self {
        Self {
            host: &host.host,
            port: host.port,
            username: &host.username,
            password: &host.password,
        }
    }
}

/// A connection to a host. It's opened for the call and closed after.
pub fn connect(credentials: Credentials<'_>) -> laravel::Result<Connection> {
    let url = format!(
        "mysql://{}:{}@{}:{}/",
        utf8_percent_encode(credentials.username, NON_ALPHANUMERIC),
        utf8_percent_encode(credentials.password, NON_ALPHANUMERIC),
        credentials.host,
        credentials.port,
    );

    db::manager().connect(
        ConnectionConfig::new(url)
            .max_connections(1)
            .acquire_timeout(5.seconds()),
    )
}

/// Checks that the panel can sign in to a host, before it's saved.
pub async fn check(credentials: Credentials<'_>) -> laravel::Result<()> {
    let connection = connect(credentials)?;
    connection.query(AssertSqlSafe("SELECT 1")).statement().await?;

    Ok(())
}

/// Makes a database for the server on the host, and its user.
pub async fn create(
    server: &Server,
    host: &DatabaseHost,
    database: String,
    remote: String,
) -> laravel::Result<(Database, String)> {
    let password = new_password();
    let row = create!(Database {
        server_id: server.id,
        database_host_id: host.id,
        database,
        username: format!("u{}_{}", server.id, laravel::str::random(10)),
        remote,
        password: &password,
    })
    .await?;

    let gateway = Gateway::new(host)?;
    if let Err(error) = gateway.provision(&row, &password).await {
        // Whatever the host got before it failed is removed with the row.
        gateway.deprovision(&row).await.ok();
        Database::query().filter(Database::id.eq(row.id)).delete().await?;
        return Err(error);
    }

    Ok((row, password))
}

/// Gives the database's user a new password, and returns it.
pub async fn rotate_password(database: &mut Database) -> laravel::Result<String> {
    let host = DatabaseHost::find_or_fail(database.database_host_id).await?;
    let gateway = Gateway::new(&host)?;
    let password = new_password();

    // MySQL has no portable way to change a password across versions, so the user is made again, as in PHP.
    gateway.drop_user(database).await?;
    gateway.create_user(database, &password).await?;
    gateway.grant(database).await?;
    gateway.flush().await?;
    update!(database { password: &password }).await?;

    Ok(password)
}

/// Drops the database and its user from the host, and deletes the row.
pub async fn delete(database: Database) -> laravel::Result<()> {
    let host = DatabaseHost::find_or_fail(database.database_host_id).await?;
    Gateway::new(&host)?.deprovision(&database).await?;
    Database::query().filter(Database::id.eq(database.id)).delete().await?;

    Ok(())
}

/// The administrative statements, on one host.
struct Gateway {
    connection: Connection,
}

impl Gateway {
    fn new(host: &DatabaseHost) -> laravel::Result<Self> {
        Ok(Self {
            connection: connect(host.into())?,
        })
    }

    async fn provision(&self, database: &Database, password: &str) -> laravel::Result<()> {
        self.run(format!("CREATE DATABASE IF NOT EXISTS {}", quote(&database.database)))
            .await?;
        self.create_user(database, password).await?;
        self.grant(database).await?;
        self.flush().await
    }

    async fn deprovision(&self, database: &Database) -> laravel::Result<()> {
        self.run(format!("DROP DATABASE IF EXISTS {}", quote(&database.database)))
            .await?;
        self.drop_user(database).await?;
        self.flush().await
    }

    async fn create_user(&self, database: &Database, password: &str) -> laravel::Result<()> {
        let mut statement = format!("CREATE USER {} IDENTIFIED BY {}", account(database), string(password));
        if let Some(max) = database.max_connections.filter(|max| *max > 0) {
            statement.push_str(&format!(" WITH MAX_USER_CONNECTIONS {max}"));
        }

        self.run(statement).await
    }

    async fn drop_user(&self, database: &Database) -> laravel::Result<()> {
        self.run(format!("DROP USER IF EXISTS {}", account(database))).await
    }

    async fn grant(&self, database: &Database) -> laravel::Result<()> {
        let name = if self.grants_use_wildcards().await? {
            escape_wildcards(&database.database)
        } else {
            database.database.clone()
        };

        self.run(format!(
            "GRANT {PRIVILEGES} ON {}.* TO {}",
            quote(&name),
            account(database)
        ))
        .await
    }

    async fn flush(&self) -> laravel::Result<()> {
        self.run("FLUSH PRIVILEGES".to_owned()).await
    }

    /// Whether the host reads `_` and `%` in a database-level grant as wildcards. MariaDB, and MySQL before 8.0.16,
    /// have no `partial_revokes` and always do; otherwise only while it's off.
    async fn grants_use_wildcards(&self) -> laravel::Result<bool> {
        let row = self
            .connection
            .query(AssertSqlSafe("SHOW GLOBAL VARIABLES LIKE 'partial\\_revokes'"))
            .select_one()
            .await?;
        let on = match row {
            Some(row) => row.try_get::<String>(1)?.eq_ignore_ascii_case("ON"),
            None => false,
        };

        Ok(!on)
    }

    async fn run(&self, statement: String) -> laravel::Result<()> {
        // Names and accounts are quoted with `quote`, and the password with `string`.
        self.connection.query(AssertSqlSafe(statement)).statement().await?;

        Ok(())
    }
}

/// A MySQL identifier in backticks. The framework's quoting splits on dots, which remotes like `10.0.0.%` contain.
fn quote(identifier: &str) -> String {
    format!("`{}`", identifier.replace('`', "``"))
}

/// A MySQL string literal. Passwords are letters and digits, so there's never a backslash to escape, whatever the
/// host's `sql_mode`; quotes are doubled anyway.
fn string(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// A new password for a database user: letters and digits, which every client and connection string takes as is.
fn new_password() -> String {
    laravel::str::random(24)
}

/// The user's account, like `` `u1_abc`@`%` ``.
fn account(database: &Database) -> String {
    format!("{}@{}", quote(&database.username), quote(&database.remote))
}

/// `_` and `%` escaped, so a grant on `s1_db` isn't a grant on `s1Xdb` too.
fn escape_wildcards(name: &str) -> String {
    name.replace('\\', "\\\\").replace('_', "\\_").replace('%', "\\%")
}

/// The error for a host that couldn't be reached or refused a statement.
pub fn error(host: &DatabaseHost, error: laravel::Error) -> laravel::Error {
    tracing::warn!(host = host.id, %error, "a database host statement failed");
    laravel::abort_with(502, format!("The database host {} couldn't do that.", host.name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_names_and_remotes() {
        assert!(is_valid_name("world_data-1"));
        assert!(!is_valid_name("world data"));
        assert!(!is_valid_name("a`b"));
        assert!(is_valid_remote("%"));
        assert!(is_valid_remote("10.0.0.%"));
        assert!(is_valid_remote("192.168.1.0/255.255.255.0"));
        assert!(!is_valid_remote("a b"));
        assert!(!is_valid_remote("x'@'%"));
    }

    #[test]
    fn quotes_and_escapes() {
        assert_eq!(quote("s1_a`b"), "`s1_a``b`");
        assert_eq!(escape_wildcards("s1_a%"), "s1\\_a\\%");
    }
}
