# Pterodactyl Panel — Rust backend

The API for a rewrite of [Pterodactyl Panel](https://pterodactyl.io), built on [Laravel for Rust](https://laravel.com/rust/docs). It serves the SPA in [`pterdactyl-frontend`](https://github.com/JsemOlik/pterdactyl-frontend) and stays wire-compatible with the stock Go [Wings](https://github.com/pterodactyl/wings) daemon.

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
| `/up` | health checks | none |

The OpenAPI document for `/api/v1` is served at `/api/v1/openapi.json` and can be written to a file with `laravel p:openapi --output openapi.json`.

## Checks

```shell
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

## License

MIT
