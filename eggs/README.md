# Managed database eggs

Open Admin → Eggs → Browse catalog and filter by Managed. Import a template
and create a new server with a dedicated allocation and installation scripts
enabled. No Wings changes or additional migrations are needed for MariaDB or Redis.

| Template | Login | Database | Data under /home/container | Runtime image |
| --- | --- | --- | --- | --- |
| PostgreSQL 17 | app | app | postgres_db | `ghcr.io/pterodactyl/yolks:postgres_17` |
| MariaDB 11.8 | app | app | mysql | `ghcr.io/ptero-eggs/yolks:mariadb_11.8` |
| Redis 7 | default | 0 | appendonlydir and dump.rdb | `ghcr.io/pterodactyl/yolks:redis_7` |

PostgreSQL installs with `postgres:17-alpine`. MariaDB and Redis use
`ghcr.io/pterodactyl/installers:alpine`. Changing an egg's kind does not
convert existing data or provision a login. Keep the application key safe.
It protects the generated passwords.

Stop the server to rotate credentials. The next start applies the current
panel password before accepting TCP connections. MariaDB starts a private
socket-only bootstrap instance, then launches the authenticated server
on the allocation. Its app login has privileges only on the app database.
Redis uses a single logical database and an append-only file synced every
second. Its ACL restricts administrative and dangerous commands.

Use a protected network or TLS tunnel. The eggs do not configure TLS.
Database servers disable client files, SFTP, console commands, startup edits
and external databases. Grant backup access only to trusted operators.
A restore can replace the startup script and database files.
Stop the database before taking a filesystem backup for a consistent snapshot.

## Adding workloads

For another engine that provisions one login at startup, add a
`DatabaseEngine` variant and an entry in `src/workloads.rs`. Use a unique
feature in the egg JSON. Register the file under a stable `managed:` ID in
`src/catalog.rs`. Consume the declared password environment variable
at boot and apply the login before announcing readiness. Check that the old
password fails after a restart and that data persists. The logo alone never
enables credential injection.

For a new server kind, add an `EggKind` variant and define its capabilities
and engine selection in `src/workloads.rs`. Check the permission mapping for
new actions, including scheduled tasks and Wings tokens. Test denied requests
with an owner account as well as a subuser.

Regenerate the frontend client and register the engine or kind in
`src/kinds`. Existing tabs are selected by their capability and the user's
permissions. A new logo needs a matching `EggIcon` variant and asset.
