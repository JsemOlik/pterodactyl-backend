# Managed PostgreSQL 17

Run the panel migration before deploying the matching frontend. Open
Admin → Eggs → Browse catalog and import Managed PostgreSQL 17. Create a new server
with a dedicated allocation and installation scripts enabled. Wings needs
`postgres:17-alpine` for installation and
`ghcr.io/pterodactyl/yolks:postgres_17` at runtime. No Wings changes are required.

The egg uses the `managed_postgres` feature and the database kind. Changing
the kind of an existing server does not convert its data or provision a login.
Keep the panel application key safe. It protects the generated password.

The server creates the database and login named `app` on first boot and
stores data in `/home/container/postgres_db`. Stop it to rotate credentials.
The next start applies the current panel password before accepting TCP connections.

Use a protected network or a TLS tunnel. The egg does not configure TLS.
Database servers disable client files, SFTP, console commands, startup edits
and external databases. Grant backup access only to trusted operators.
A restore can replace the startup script and database files.
Stop PostgreSQL before taking a filesystem backup for a consistent snapshot.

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
