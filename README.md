# Telmoni

[Telmoni](https://github.com/telmoni/telmoni) lets you work with several coding agents in one terminal thread. You can chat, hand work between agents and undo changes without a Telmoni account or server.

This repository holds the optional server and the [public website and guides](crates/docs). The server provides accounts, workspaces, members and roles, API keys, devices, an audit log and a workspace assistant. One Rust process serves the console, MCP and the public HTTP API. PostgreSQL isolates workspaces with row-level security. Signing in does not upload your local threads. Thread sync and sharing are planned.

## Run it locally

You’ll need [rustup](https://rustup.rs), a C compiler and linker, and Docker with Compose.

```sh
cargo install topcoat-cli --version 0.12.1 --locked
cargo xtask dev
```

At [127.0.0.1:3000](http://127.0.0.1:3000/), Sign in opens the identity provider directly. Use `ada@example.com` with password `password`. Sign up appears only with a provider that has a sign-up screen, which the demo's doesn't. Keep the demo on loopback. Local mail goes to [Mailpit](http://127.0.0.1:8025).

`.env.example` leaves the home page and guides off. To see them, set `DISABLE_WEBSITE=false` in `.env` and restart: the home page is then at `/`, the guides at `/docs` and the console at `/auth`. Open Docs from the home page header or footer. Once signed in, Console takes the place of Sign in on the home page and opens your workspace.

## Website and guides

The [docs crate](crates/docs) builds the home page and guides for [telmoni.com](https://telmoni.com). The guides cover the terminal app first and the optional server last. Search in the docs rail lists that site's guides and searches their text with JavaScript. The standalone site also lists the hosted service guide. A server's own site, its preview mount and the assistant text bundled with every server omit that guide. Edit a shared [article](crates/docs/src/app/docs/article.rs) once to update all three on the next build. Publishing the public site is independent of releasing the server.

- For website work alone, run `cargo xtask docs dev` in place of `cargo xtask dev`. It serves the site at [127.0.0.1:3000](http://127.0.0.1:3000) without Docker or Postgres.
- `cargo xtask docs check` checks the site and tests a static export.
- `cargo xtask docs build` exports a release to `dist/`. The directory must be empty or absent.

To publish, run the [Pages workflow](.github/workflows/pages.yml) manually on `main`. Select GitHub Actions as the Pages source for this repository. See the [docs guide](crates/docs/README.md) for URL settings and how to add a page.

## Tasks

- `cargo xtask check` runs formatting checks, Clippy, the server and docs tests, and cargo-deny when installed.
- `cargo xtask db stop` stops the local services and keeps their data.
- `cargo xtask --help` lists all tasks. **Both `e2e` and `all` empty the dev database.**

Before 0.1.0 the initial migration can change in place. The chassis release is incompatible with the previous schema. For an existing installation, follow the [backup, transfer and verification procedure](dev/chassis-upgrade.md) before any upgrade. Old Assistant conversations and retired audit actions remain in the restricted backup only.

## Self-host

Build the [Docker image](Dockerfile) with `docker build -t telmoni .` or follow the [Helm guide](deploy/charts/telmoni/README.md).

1. Prepare PostgreSQL 17+ with pgvector and a separate `telmoni_app` login without superuser or `BYPASSRLS` privileges.
2. Set `PUBLIC_URL` to the server’s HTTPS origin without a path. Register `{PUBLIC_URL}/auth/callback` with an OpenID Connect provider that returns a verified email.
3. Run `telmoni-server migrate` with the database owner’s `DATABASE_URL` before the first start and each compatible upgrade.
4. Start `telmoni-server` with `APP_DATABASE_URL` for `telmoni_app` and the [sign-in settings](.env.example). Keep owner credentials out of the server environment.

The Docker image, the Helm chart and `.env.example` set `DISABLE_WEBSITE=true`, so `/` opens the console. Set it to `false` to serve the home page at `/` and the guides for the installed version at `/docs`. The guides work offline and require no sign-in or model provider. `AGENT_DOCS_FILE` replaces the assistant’s guides only. The server never publishes the contents of that file.

Connect an MCP client at `{PUBLIC_URL}/mcp/{workspace-id}`. Its one tool, `get_workspace`, reads the workspace’s ID, name and your role in it. For HTTP clients, the [OpenAPI contract](crates/api/openapi.json) and the API guide at `/docs/connect` cover [the same /v1 routes](ARCHITECTURE.md#request-boundaries).

A client that can open a browser on its own computer signs in with `POST /v1/auth/browser-sign-ins` (authorization code with PKCE). Use a loopback port from 1024 to 65535 and encode both the S256 challenge and the random 32-byte state as unpadded base64url. Any other device uses `POST /v1/auth/device-codes`. Both get a session from `POST /v1/auth/token`. Use `GET /v1/auth/session` to check it and `DELETE /v1/auth/session` to sign out. A session creates workspaces with `POST /v1/workspaces` and deletes one its person owns with `DELETE /v1/workspaces/{workspace}`. Owners and admins issue keys for applications under Manage → API keys or with `POST /v1/workspaces/{workspace}/api-keys`. Revoke one with `DELETE /v1/workspaces/{workspace}/api-keys/{key}`. Save the key ID and secret when issued. Resubmitting the console form shows the ID. Repeating the API request with the same ID returns 409 `conflict`. Neither reveals the secret again. A key opens its one workspace, and `GET /v1/workspaces/{workspace}` shows that it works. Keep it out of browsers. Rotate before its issuer leaves or loses admin access. Both events revoke the key.

Page workspaces with the opaque membership cursor in `next`. Restart on `feed_changed` when the anchor membership ends, including after readmission. See the [client checks](crates/api/conformance.md) before shipping an integration.

The [workspace assistant](ARCHITECTURE.md#workspace-assistant) is off until you set its provider. The embeddings provider receives questions and the guide passages it indexes. The chat provider receives the question, recent completed messages, relevant passages, the workspace name and the asker’s role.

### Check server health

Helm checks the TCP listener for liveness and `/robots.txt` for readiness so the public site stays available during database outages. For deployments where every request needs the database, set `server.readinessPath` to `/readyz`. A shared outage can then remove every pod from service. Restrict this unauthenticated path at the ingress.

`GET /readyz` returns an empty 204 when the app completes a database transaction with read-only mode off within one second, or an empty 503 otherwise. Each server shares the result for one second. Only requests to `/readyz` trigger readiness logs. Look for `server.not_ready` on a timeout or read-only database and `server.ready` on recovery. Database errors appear as `database.failed`.

At INFO, each server logs `server.health` about once a minute with the database size when available and reserved assistant slots across the installation. Check `assistant.pruned` for successful cleanup, `assistant.prune_slow` for a round still running after a minute and `assistant.prune_failed` for failures. The self-hosting guide at `/docs/self-hosting` shows how to extract diagnostics from JSON logs without conversation text or credentials.

## Contributing

Read the [architecture](ARCHITECTURE.md), run `cargo xtask check` and [sign off](https://developercertificate.org/) with `git commit -s`. Contributions use the project’s [Apache 2.0 license](LICENSE) unless you specify otherwise.

[Code of conduct](https://github.com/telmoni/.github/blob/main/CODE_OF_CONDUCT.md) · [Report a vulnerability](https://github.com/telmoni/.github/blob/main/SECURITY.md)
