# Telmoni

[![License: Apache-2.0](https://img.shields.io/badge/License-Apache_2.0-blue.svg)](LICENSE)

Telmoni puts the coding agents a developer already uses behind one chat in the terminal or an ACP editor's agent panel, over the Agent Client Protocol; that chat is the `telmoni` command, from [telmoni](https://github.com/telmoni/telmoni). This repository is its open core, the server and its console:

- accounts, each with a workspace made with it that its owner can rename, and as many more as they create, while workspace sign-ups are open;
- workspaces: their members and roles, and invitations by link or email address;
- an audit log and a documentation assistant, each a workspace's own;
- what a developer's machines share with a workspace: personal memories, team proposals that its owner and admins review in the console before any other member’s agent is given them, and evaluation records every member reads, through `/cli/v1` and the console's Memory and Evaluations pages;
- an MCP endpoint for each workspace at `/mcp/{workspace}`, which a client reaches after a member approves it through OAuth in the console and which the member sees and revokes under Settings → Privacy (it offers no tools yet);
- sign-in through OpenID Connect and browser approval for CLI device sign-in, each CLI sign-in registering a machine, optionally named when it is approved, that only its person sees on the Machines page, last seen as it is used, and that goes when Privacy signs it out or its 90 days end.

It is one Rust server, `telmoni-server`, over Postgres, where row-level security keeps each workspace's data its own. The web app is server-rendered with Topcoat: no wasm, no Node. A deployment can bring its own sign-in, mail, limits and billing through `telmoni_server::Parts`, and its own migrations beside the core's.

Workspace links use `/workspaces/{id}` and stay valid after a rename. Settings → Workspaces and `telmoni workspaces` show the same ID.

Every public docs page is available as plain text or Markdown. **Ask about this page** prepares your question and the article for you to paste into ChatGPT, Claude or Gemini. The console’s documentation assistant uses the model providers configured by the operator.

## Run it locally

You need [rustup](https://rustup.rs) (the repository pins its toolchain), a C compiler and linker, Docker with Compose, and topcoat-cli at the version of `topcoat` in `Cargo.toml`:

```console
cargo install topcoat-cli --version 0.12.1 --locked
cargo xtask dev
```

`cargo xtask dev` and `cargo xtask db` apply the migrations with the server's own `migrate` command before anything serves; the server never migrates. `cargo xtask check` runs cargo-deny when it is installed (`cargo install cargo-deny --version 0.19.4 --locked`) and skips it otherwise.

`cargo xtask dev` starts Postgres, a local [Dex](https://dexidp.io) for sign-in and [Mailpit](https://mailpit.axllent.org) for mail, then serves http://127.0.0.1:3000 and rebuilds on every change. Sign in as `ada@example.com` or `grace@example.com`, password `password`, at that address only: it is the one redirect the local Dex knows. Invitation and account deletion mail lands in http://127.0.0.1:8025. A first run copies `.env.example` to `.env`, which lists every setting. The local tasks use the server's dotenv syntax, including quoted values and spaces around `=`. An exported setting takes precedence. Use `127.0.0.1` for this stack. Keep the demo listener on loopback and off public tunnels because its sign-in accounts have published passwords.

## Tasks

| Task | What it does |
|---|---|
| `cargo xtask dev` | start the services, apply the migrations, then build, serve and reload the app; the services keep running until `cargo xtask db stop` |
| `cargo xtask db` | start the services and apply the migrations (`telmoni-server migrate`) |
| `cargo xtask db stop` / `reset` / `wipe` / `shell` | stop the containers / empty every table / delete the data volume / open `psql` |
| `cargo xtask check` | `cargo fmt --check`, `topcoat fmt --check`, clippy, the default test suites and `cargo-deny` |
| `cargo xtask check-cli ../telmoni/target/release/telmoni` | test a built CLI against the core on loopback, with temporary Postgres data and an isolated login. Exercises device approval, the workspace list and logout. |
| `cargo xtask e2e` | drive a real browser (Chrome or Chromium) through the default scenarios and both mailed invitations. It refuses while `dev` holds the port, and **empties the dev database** |
| `cargo xtask all` | `check`, then `e2e`, so it **empties the dev database** too |

The database tests in `cargo xtask check` use temporary databases. The separate browser suite uses the dev database. Until 0.1.0 the schema is one migration edited in place. If its checksum changes, `cargo xtask db wipe` followed by `cargo xtask db` rebuilds a **disposable dev database**. For a deployment with data to keep, retain the previous binary, assets and database backup until you have tested a schema upgrade on a restored copy.

## Self-host

```console
topcoat asset bundle --release --package telmoni --bin telmoni-server
```

This builds `target/release/telmoni-server` and, beside it, the `assets` folder it serves its stylesheet, scripts, fonts and icons from: deploy the two together. The first build downloads Tailwind's CLI and the fonts, so it needs the network. The server reads its settings from the environment (an optional `.env` in its working directory fills in the rest).

Migrating is its own step, run before the first start and before each new version starts:

```console
DATABASE_URL=postgresql://owner:…@db/telmoni telmoni-server migrate   # applies the schema, then exits
APP_DATABASE_URL=postgresql://telmoni_app:…@db/telmoni telmoni-server # serves; set its other settings too
```

`migrate` signs in as the tables' owner, needs no sign-in, mail or assistant settings, and changes nothing when run again. The server never migrates and never reads `DATABASE_URL`, so leave the owner's login out of its environment; it refuses to start on a database that does not hold its version's schema. It needs:

- Postgres 17 or later with the pgvector extension. New databases restrict CREATE on the public schema by default. If an upgrade, restore or custom grant gave PUBLIC that privilege, run `REVOKE CREATE ON SCHEMA public FROM PUBLIC`. `DATABASE_URL`, for `migrate` alone, signs in as the database's owner: the migrations create the `app` schema and, unless they are there already, the `vector` extension and the `telmoni_app` role, so it needs the rights to make those. `APP_DATABASE_URL` signs in as `telmoni_app`, the role every query runs as. The migration makes that role without a login, so create it first with one (`CREATE ROLE telmoni_app LOGIN PASSWORD '…' NOSUPERUSER NOBYPASSRLS`), and the migration keeps it. The server checks this login at start-up and refuses the tables' owner, a superuser or a role with `BYPASSRLS`.
- For sign-in, an OpenID Connect provider that supports discovery and returns `email` and `email_verified=true` in the ID token. The discovery document, signing key set and token response must each fit within 1 MiB. Register `{PUBLIC_URL}/auth/callback` with the provider.
- A TLS-terminating proxy and an explicit `PUBLIC_URL` set to the HTTPS address people visit. Bind `HOST` to loopback for a same-host proxy or tunnel, or to a private interface reachable by the proxy. A container can use `0.0.0.0` on an isolated network.
- If you trust forwarding headers, restrict access to the HTTP listener to your proxy chain. Set `TRUSTED_PROXY_HOPS` to the number of addresses your trusted proxies append to `X-Forwarded-For`, usually one for each proxy. The edge must replace client-supplied forwarding and location headers. `LOCATION_HEADERS` should name only proxy-supplied place fields such as city or country.

To email invitations and the code that confirms deleting an account, set `SMTP_URL`. A username in the URL requires a password. Omit both for anonymous SMTP. Without `SMTP_URL`, you can share invitation links yourself, and an account is deleted with its typed phrase alone.

Servers sharing one PostgreSQL database share sign-in limits and the assistant's eight response slots. A restart preserves the rolling sign-in windows. If a worker exits unexpectedly, its slot becomes available at the response deadline.

### In a container, and on Kubernetes

The `Dockerfile` at the root builds the binary and its assets into one small image that runs as a user without privileges. No image is published, so build your own:

```console
docker build -t telmoni-server .
docker run --rm -e DATABASE_URL=… telmoni-server migrate
docker run --rm -p 3000:3000 --env-file server.env telmoni-server
```

`deploy/charts/telmoni` is a Helm chart for the same image: the server, a job that migrates before each install and upgrade, network policies, and an optional Gateway. [The chart's README](deploy/charts/telmoni/README.md) has the steps.

The settings are on the docs pages every Telmoni server serves, `cargo xtask dev`'s included (http://127.0.0.1:3000/docs/self-hosting): *Self-hosting* for the database, sign-in, addresses, mail and logs, and *Assistant* (`/docs/assistant`) for its model. `.env.example` lists every one.

## Layout

```text
ARCHITECTURE.md       how a request is served, who may make it, and how a change is verified
crates/telmoni        the telmoni-server binary
crates/server         Parts, what a deployment supplies, the migrate command, and the database and sign-up settings
crates/web            the web app and its start-up: the console, the docs, /cli/v1, /mcp and its OAuth
crates/auth           the service, its queries, and the one migration for every table
crates/types          ids, roles, permissions and the other shared types
crates/auth-provider  the sign-in contract; crates/oidc implements it for OpenID Connect
crates/mail           mail and the SMTP sender
crates/agent          the documentation assistant
crates/log            logging and redaction
crates/http           the one client policy for outbound calls (sign-in, models)
crates/web-tests      the page tests; crates/e2e the browser suite; crates/http-fake a test server
xtask                 the tasks above
deploy                the Helm chart, deploy/charts/telmoni
dev                   the local Dex's configuration, templates and theme
```

## Contributing

Read `ARCHITECTURE.md` before a structural change. A change passes `cargo xtask check`, and each commit is signed off (`git commit -s`), certifying the [Developer Certificate of Origin](https://developercertificate.org/). The [Code of Conduct](https://github.com/telmoni/.github/blob/main/CODE_OF_CONDUCT.md) applies; report a vulnerability as [SECURITY.md](https://github.com/telmoni/.github/blob/main/SECURITY.md) says. `AGENTS.md` holds the rules a coding agent follows here.

## License

Apache-2.0 ([LICENSE](LICENSE)). Unless you say otherwise, a contribution you submit is licensed the same way.
