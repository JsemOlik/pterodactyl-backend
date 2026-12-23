# Pterodactyl Panel — Rust backend

This is the Rust backend of a Pterodactyl Panel rewrite, built on Laravel for Rust. It is API-only: the SPA lives in the separate `pterodactyl-frontend` repository, and game servers run on the stock Go Wings daemon, whose wire contract must be kept exactly. The overall plan is in `../REWRITE_PLAN.md` when this repo is checked out next to it.

## Project Layout

- `src/app.rs` — Application configuration (`Application::configure()`), migrations, auth, routing, and middleware.
- `src/routes/` — `spa.rs` (`/api/v1`, `web` group: session + CSRF, used by the SPA) and `remote.rs` (`/api/remote`, `api` group: called by Wings).
- `src/http/handlers/` — Request handlers organized by resource.
- `src/http/middleware/` — Application middleware.
- `src/models/` — Database models and factories.
- `src/config/` — Application configuration structs.
- `src/console/` — Console commands.
- `src/openapi.rs` — The `/api/v1` OpenAPI document (utoipa). Every `/api/v1` route needs a `#[utoipa::path]` and an entry here; `tests/openapi.rs` enforces it.
- `database/migrations/` — SQL migrations.
- `tests/` — Feature and direct component tests (`#[laravel::test]`).

## Commands

- Run tests: `cargo test` (filter by name, e.g. `cargo test posts`)
- Start local services: `docker compose -f compose.dev.yml up -d` (Postgres, Redis, Mailpit)
- Run the server and queue worker with reload: `laravel dev`
- Run app commands through the `laravel` CLI: `laravel migrate`, `laravel route:list`, `laravel list`, `laravel p:openapi --output openapi.json`
- Lint Rust: `cargo clippy --all-targets`
- Format Rust: `cargo fmt`

## Conventions

- Commits use Conventional Commits (`feat(nodes): …`, `fix(auth): …`, `chore: …`).
- SPA endpoints return plain JSON resources (no `{object, attributes}` envelope) and use the framework's error shapes.
- Check the installed framework docs first. Never guess Laravel for Rust APIs from Laravel PHP or other Rust frameworks—use the `writing-laravel-rust-apps` skill to locate and read the exact Markdown docs for the installed `laravel-rust` version.
- Check sibling files before adding new code and match the application's existing patterns. Be disciplined about creating new folders—organize cleanly by domain, keep a model's factory and policy in the same file as the model, and group small sets of events or listeners together rather than splitting every type into its own file.
- Keep handlers lean and resource-oriented, using standard CRUD actions (`index`, `show`, `create`, `store`, `edit`, `update`, `destroy`). When an operation doesn't fit those verbs, create a focused sub-resource handler module rather than adding custom verb functions to an existing resource.
- Write expressive, direct, idiomatic Rust. Favor clear domain names, short cohesive functions, and shallow structure over layers of indirection (no speculative repositories or abstract wrappers). Use comments sparingly—only for a non-obvious *why*, never to narrate what the code does.
- Keep tests straightforward and focused on app behavior. Write HTTP feature tests (`app.get`, `app.post`, etc.) with subsystem fakes (`queue::fake`, `mail::fake`, etc.), and test jobs, listeners, and scheduled logic directly in their own test files. Verify changes with real tests rather than throwaway scripts, and do not test framework behavior itself.

## Skills

Load the relevant skill under `.agents/skills/` when working on these areas:

- `writing-laravel-rust-apps` — Locating version-matched framework docs, application structure, resource handlers, action functions, and Rust style.
- `database-and-models` — Models, typed queries, relationships, forward-only migrations, schema builder, and factories.
- `validation-and-input` — Typed request bodies (`Valid<T>`), query structs (`Query<T>`), authorization hooks, and custom rules.
- `auth-and-authorization` — Session/request authentication, auth pages, `#[policy]` structs, and permission checks.
- `queues-and-workflows` — Queued jobs, durable workflows, events, listeners, and scheduled tasks.
- `testing-laravel-rust-apps` — Writing feature tests, database/factory/seeder setup, faking subsystems, and testing jobs and scheduled code directly.
- `upgrading-laravel-rust` — Upgrading `laravel-rust` to the latest release and applying applicable changes from the bundled `docs/upgrade.md`.
