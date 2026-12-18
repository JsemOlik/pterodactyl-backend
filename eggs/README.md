# Managed PostgreSQL 17

Run the panel migration before deploying the matching frontend. Import
`managed-postgres-17.json` through Admin → Eggs, then create a new server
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
Only grant file, SFTP, backup restore and startup privileges to trusted
operators. They can change the startup script or access the database files.
Stop PostgreSQL before taking a filesystem backup for a consistent snapshot.
