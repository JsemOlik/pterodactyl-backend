use laravel::crypt::Encrypted;
use laravel::model::{BelongsTo, Faker, HasMany, IntoCreate, create, factory, model};
use laravel::time::Timestamp;

use crate::models::{Node, Server};

/// A MySQL or MariaDB server the panel makes databases on.
#[model]
pub struct DatabaseHost {
    pub id: u64,
    pub name: String,
    pub host: String,
    pub port: i32,
    /// An account that may create databases and users, and grant on them.
    pub username: String,
    #[serde(skip)]
    pub password: Encrypted<String>,
    /// Servers on this node get their databases here. None makes it a host for any node.
    pub node_id: Option<u64>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    #[belongs_to]
    pub node: BelongsTo<Option<Node>>,
    #[has_many]
    pub databases: HasMany<Database>,
}

#[factory(DatabaseHost)]
pub struct DatabaseHostFactory;

impl DatabaseHostFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<DatabaseHost> {
        create!(DatabaseHost {
            name: format!("db-{}", fake.unique().number(1..=1_000_000)),
            host: "127.0.0.1",
            port: 3306,
            username: "pterodactyl",
            password: "secret",
        })
    }
}

/// A database on a host that belongs to a server, with the one user that may use it.
#[model]
pub struct Database {
    pub id: u64,
    pub server_id: u64,
    pub database_host_id: u64,
    /// Its name on the host, `s{server_id}_{name}`.
    pub database: String,
    pub username: String,
    /// Where the user may connect from, as MySQL writes it: `%`, an address, or a pattern like `10.0.0.%`.
    pub remote: String,
    #[serde(skip)]
    pub password: Encrypted<String>,
    /// Connections the user may hold at once; none means no limit.
    pub max_connections: Option<i32>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    #[belongs_to]
    pub server: BelongsTo<Server>,
    #[belongs_to]
    pub database_host: BelongsTo<DatabaseHost>,
}

#[factory(Database)]
pub struct DatabaseFactory;

impl DatabaseFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<Database> {
        let n = fake.unique().number(1..=1_000_000);
        create!(Database {
            server: Server::factory(),
            database_host: DatabaseHost::factory(),
            database: format!("s1_db{n}"),
            username: format!("u1_{n}"),
            remote: "%",
            password: "secret",
        })
    }
}
