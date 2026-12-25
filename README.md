# Pterodactyl Panel — Rust backend

The API for a rewrite of [Pterodactyl Panel](https://pterodactyl.io), built on [Laravel for Rust](https://laravel.com/rust/docs). It serves the SPA in [`pterodactyl-frontend`](https://github.com/JsemOlik/pterodactyl-frontend) and stays wire-compatible with the stock Go [Wings](https://github.com/pterodactyl/wings) daemon.

## Development

Requirements: Rust (see `rust-version` in `Cargo.toml`), the `laravel` CLI, Node.js (for the dev file watcher), and Docker.

```shell
docker compose -f compose.dev.yml up -d   # Postgres, Redis, Mailpit
cp .env.example .env
laravel key:generate
laravel migrate
laravel dev                               # API on http://127.0.0.1:8000 + queue worker, reloads on change
```

The SPA's dev server proxies `/api` to this server, so the browser sees one origin and the session cookie and CSRF token just work.

| Route prefix | Used by | Auth |
|---|---|---|
| `/api/v1` | the SPA | session cookie + CSRF |
| `/api/remote` | Wings | node token |
| `/api/application` | billing panels and other tools written for Pterodactyl | application key (`ptla_`) |
| `/up` | health checks | none |

The OpenAPI document for `/api/v1` is served at `/api/v1/openapi.json` and can be written to a file with `laravel p:openapi --output openapi.json`.

## Behind a proxy

Behind Caddy, nginx or Cloudflare, set `TRUSTED_PROXIES` to the proxies' addresses or networks, separated by commas. Behind several, like Cloudflare in front of Caddy, list them all. Their `X-Forwarded-For` and `X-Forwarded-Proto` headers are only believed when one of them sends them. Without it, every request seems to come from the proxy, so sign-in throttling, the activity log and API key IP limits all see the proxy's address. The panel refuses to start if an entry isn't an IP address or network.

## Moving from Pterodactyl Panel

`laravel p:import` copies a Pterodactyl Panel 1.11 or 2.x database (MySQL or MariaDB) into a freshly migrated panel. It asks for the old database's URL and the old panel's `APP_KEY`, which decrypts the node tokens, two-factor secrets, API keys, database passwords and SMTP password. The panel's name and SMTP settings come along too. Rows keep their ids and servers their UUIDs, so Wings connects as before once this panel takes the old one's URL. Nothing is changed on the old database, and a failed import copies nothing.

```shell
laravel migrate
laravel p:import --from mysql://pterodactyl:password@127.0.0.1:3306/panel
```

What doesn't carry over is listed when it finishes: recovery codes (only their hashes were kept), panel settings and tags on nodes.

## Users

Admins manage accounts under Admin → Users. A user made without a password is emailed a link to choose one. Setting a new password signs the user out everywhere. Admins can turn off a user's two-factor authentication when they've lost their device and recovery codes. Admins can't remove their own admin access, set their own password there, or delete themselves, and a user who owns servers can't be deleted until those are deleted or given away.

Root admins can impersonate a user from their page there: the session is signed in as that user, so it can see and do exactly what they can, until the admin stops. What's done meanwhile is logged as the user, with the admin's username in the entry's `impersonated_by`, except for what goes straight to Wings, like console commands. The user sees in their own account activity when an admin started and stopped. Changing how the user signs in, adding or removing their keys, making application keys and accepting invites aren't allowed meanwhile. The session ends if the admin loses root access or changes their password.

## Invite links

Whoever may add users to a server can also make a link that gives access to it, for 1 to 1,000 people and from a minute up to a year. Someone without an account makes one there, which is the only way to sign up without an admin or an email invitation. The address is only shown once: `server_invites` keeps a hash of it. A link gives what it was made with as far as its maker still has it when someone joins, and stops working when its maker loses access.

## Admin roles

Root admins can give staff parts of the admin area with roles, under Admin → Roles. A role sets None, Read or Manage for each area (users, servers, nodes and allocations, locations, eggs and tags, mounts, database hosts, settings), and can let its users open every server as its owner can. Someone with several roles gets everything those roles allow, and changes apply on their next request. Roles, application keys and making someone an admin stay with root admins, and staff who manage users can't change or delete root admins or other staff. `/api/application` keys keep working as before.

## Settings

Admins rename the panel, upload its logo and choose its SMTP server under Admin → Settings. The logo is kept on the default storage disk and served from `/api/v1/branding/{file}`, named after its contents so browsers cache it for good. Its type is read from its contents, and SVGs with scripts or event handlers are refused, besides being served with a sandboxing CSP. Saved settings live in the `settings` table (the SMTP password encrypted with `APP_KEY`), apply to every process at once, and win over `.env`, which stays in charge of anything never saved. The SMTP settings can only be changed while `MAIL_MAILER=smtp`. A test email goes to the admin who asks for it.

Under Security, admins choose who must have two-factor authentication: nobody, administrators (root admins and staff with admin roles) or everyone. Anyone who must have it but hasn't set it up only reaches `/api/v1/account` and signing out. Everything else answers 403 with an `X-Two-Factor-Required` header, for API keys too, and `/api/application` answers with the old panel's `TwoFactorAuthRequiredException`. A passkey alone doesn't count, since the password would still sign the user in without a second factor. SFTP logins aren't affected.

Under Integrations, admins save a CurseForge API key, which is checked with CurseForge first and kept encrypted.

## Resource history

The scheduler records what every running server uses each minute, asking each node once. Minutes are kept for 48 hours and 15-minute averages for 31 days, which is what the 1h to 30d graphs show. Without the scheduler running (`schedule:work`, or `schedule:run` from cron) they stay empty.

Each node's total is recorded at the same time, in `node_stats`, for the graphs on its page in the admin area. Wings only reports its servers, so what else runs on the machine isn't in there.

## Automatic backups

A schedule's backup task can keep a number of backups. When Wings reports a new one as finished, a queue worker deletes the oldest ones that task made until that many are left. Locked backups, ones made by hand and ones another task made stay. A failed backup deletes nothing. At the server's own backup limit the oldest unlocked backups make room as before, the task's own ones first.

## Modpacks

Servers with the `eula` feature can run modpacks from Modrinth, CurseForge (needs the API key) and Feed the Beast. Packs come with start scripts and installers of their own, all different, and none of them are used. The panel works out what a version is made of (its files, Minecraft version, loader and Java version) and writes one kind of install script for all of them, which Wings runs like any egg's.

- The script runs in `eclipse-temurin:<java>-jdk`, and the server then in `ghcr.io/pterodactyl/yolks:java_<java>`. Nodes download both the first time.
- Everything is downloaded and checked in `.modpack-install` first, so a failure leaves the server as it was. The output is in `modpack-install.log` on the server. Wings always reports an install as successful, so the script writes `.modpack` at the end, which is how the panel knows.
- The world stays, unless whoever installs the pack asks to delete everything. That only happens the first time: reinstalling later installs the pack again and keeps the world.
- Files made for players only are left out. On CurseForge, a pack's server files are used when they have the mods in them. Mods whose author only allows downloads from CurseForge itself are listed for the user to add by hand.
- Taking the pack off gives back the egg's startup command, image and install script. So does changing the egg.

## Alert emails

The scheduler's check every minute also looks for trouble, and a queue worker sends the emails. Each user picks theirs under Account; everything but the one about [updates](#updates) is on to begin with.

- **A server stopped or restarted by itself:** to its owner, at most once an hour. Wings doesn't report crashes, so the panel goes by servers that went down with nothing in the activity log that explains it. That's known two minutes later, since Wings sends its log once a minute. Someone typing `/stop` in the game looks the same as a crash.
- **A server used 90% of its disk limit:** to its owner, and again only after it went below 80%.
- **A backup failed:** to the server's owner, including scheduled ones that couldn't start.
- **A node hasn't answered for three minutes, or is back:** to root admins. Nodes in maintenance are left out.

## Crashes

For Minecraft servers (eggs with the `eula` feature), the panel says in plain words why the server crashed, on its page and in the email about it. It reads the newest crash report, or `logs/latest.log` and the last lines of the console when there's none, and looks for problems it knows, like a wrong Java version, too little memory, a missing mod or a port that's in use. They're listed in `src/crashes/causes.rs`. It shows crashes of the last 24 hours to anyone who can read the server's files.

A log that just ends says nothing by itself. It's only called a memory problem when the panel knows that nobody stopped the server, which is when it sends the email.

## Searching files

Wings has no search, so the panel walks a server's folders itself, a few at a time. A search stops at 20 seconds, 200 matches, 3,000 folders or 1,000 files read, and says so. Looking inside files takes settings and other text files up to 1 MiB, and leaves out folders only software writes to, like `libraries` and `playerdata`. Those searches are in the activity log.

## Players

Minecraft servers (eggs with the `eula` feature) have a page to kick, ban, op and whitelist players, for anyone with `control.console`. The panel types the game's own commands into the console, so the server has to be running. The lists are read from the game's files (`whitelist.json`, `ops.json`, `banned-players.json`), so bans kept by a plugin don't show. Who's online comes from the server list ping, which names at most 12 players.

The page also has a history of who played, when and for how long, from the names in the ping the [resource history](#resource-history) sends every minute. Someone who's missing for up to three minutes is still on the same visit, or up to 15 when more players are online than the server names. It's kept for a year in `player_sessions`, and deleted with the server.

## Lag

Minecraft servers have a page that measures the TPS and says what's likely to slow the server down: its CPU limit, a busy node, full memory, one slow world, or a large view or simulation distance. The game only tells its own console, so the panel types its command there and reads the answer: `tps` on Paper, Purpur and Spigot, `forge tps`, `neoforge tps`, and `tick query` on others, which needs Minecraft 1.20.3. Folia can't be measured.

Recording the TPS over time does the same every five minutes while someone plays, and is off until someone turns it on for the server, since it leaves lines in the console. The moments the game itself wrote about (`Can't keep up!`) come from `logs/latest.log` and always show.

## Worlds

Minecraft servers (eggs with the `eula` feature) have a page for their worlds: folders in the server's root with a `level.dat`, each with its `_nether` and `_the_end` folders if it has them. `level-name` in `server.properties` says which one the server runs, so switching to another world, or having the server make a new one, only changes that file. Everything that changes a world needs the server stopped, since it writes its world and settings back when it stops.

Importing unpacks a `.zip` or `.tar.gz` from the server's root into a hidden folder, finds the one world in it and moves it into place, so nothing else in the archive can touch the server's files. Exporting packs a world into an archive in the root. Both run in the background, one at a time for each server, and `/worlds` says how they're going. If the panel is stopped in the middle, a `.world-import-…` folder can stay behind; it may have the archive in it.

## Plugins and mods

Minecraft servers have a page that searches Modrinth, Hangar, SpigotMC (through Spiget) and, once an admin adds a key, CurseForge, and installs what's found into `plugins` or `mods`. The panel reads the server's software and Minecraft version from its files. Wings does the downloading, and only from the sites' own download hosts. What the panel installed is kept in `server_addons`, so it can offer updates.

The page shows for eggs with the `eula` feature. Add `minecraft_addons` to the features of an egg without it, like a Velocity or BungeeCord proxy's, to turn it on there.

## Updates

Every day at 06:00 UTC the scheduler looks for newer versions of the plugins, mods and modpacks the panel installed, for the software and Minecraft version each server's files say it runs. What it finds is kept in `server_addons` and `server_modpacks`, so `/api/v1/updates` answers without asking any site; users can also check a server right away. Betas are only offered to whoever runs one, and modpack versions only for the pack's current version of Minecraft. Jars put there by hand aren't tracked. Anyone who turns it on under Account gets one email a day when there's something new.

## The old application API

`/api/application` answers as Pterodactyl Panel's did, in its `{"object": ..., "attributes": ...}` format with `include`, filters, sorting and pagination, so billing panels and scripts written for it keep working. Its keys start with `ptla_` and reach each kind of resource as far as their scopes allow; a root admin's account key reaches all of it. `tests/application_fixtures.rs` replays the old panel's recorded responses against this one. Every endpoint is there: users, locations, nodes, allocations, servers and their databases can be read, created, changed and deleted, and servers suspended and reinstalled. Admins create and revoke application keys under Admin → Application keys, and `p:import` brings over the old panel's.

## Checks

```shell
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test   # with TEST_DATABASE_* pointing at a MySQL or MariaDB server for the database and import tests
```

## License

MIT
