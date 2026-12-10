# Telmoni server architecture

`telmoni-server` serves the workspace console, public documentation and HTTP APIs from one Rust process. Topcoat renders pages on the server and serves the asset bundle packaged beside the binary. PostgreSQL stores accounts and sessions, and for each workspace its members, invitations, audit log and assistant conversations. The documentation assistant runs in the same process as the HTTP routes. [Binary entry point](crates/telmoni/src/main.rs) · [Web application](crates/web/src/lib.rs)

## Accounts and workspaces

A person signs in to an account. When workspace sign-ups are open (the newest `signup` row in `feature_flags` is enabled, or there is none; `AUTH_DISABLE_SIGNUP` closes account sign-ups instead), the server provisions a default workspace for that person. They can rename it, create additional workspaces while workspace sign-ups are open, and join other people's workspaces by invitation. Each workspace keeps its founder as owner and its `/workspaces/{id}` address across renames. The owner can delete an additional workspace. The default workspace is deleted with the account. [Workspace service](crates/auth/src/service.rs)

Membership gives a person access to a workspace. Members can read the member list. Owners and admins manage access, see open invitations and view usage. They can read the audit log when the deployment includes it. The console groups these pages under **Manage**. Under **Agents**, Memory, Evaluations, Clients and Guard each display an empty-state page. [Roles and actions](crates/types/src/role.rs) · [Workspace pages](crates/web/src/app/_console/workspaces/workspace/_sections)

## Request boundaries

| Entry point | How the server authorizes the request |
| --- | --- |
| Browser console | The sign-in provider verifies identity. The server tracks the login attempt, establishes a browser session and uses the signed-in person's ID for console operations. [Sign-in routes](crates/web/src/app/auth) · [Session handling](crates/web/src/guard.rs) |
| Device sign-in and session API, `/cli/v1` | `POST /cli/v1/device` needs no credential and issues a device code and a user code that last ten minutes. A person signed in to the console approves or denies the user code at `/device`, and an approval not collected within two minutes lapses. `POST /cli/v1/token` exchanges an approved device code, once, for a CLI session bearer that lasts 90 days. The server stores the device code and the bearer only as hashes. `/cli/v1/me`, `/cli/v1/workspaces` and `/cli/v1/logout` accept that bearer alone, never a browser cookie, and no other route accepts it. They return the person's ID, email and names and the session's seconds left, list the ID and name of each workspace the person belongs to, and end the session. [HTTP handlers](crates/web/src/app/cli.rs) · [Approval page](crates/web/src/app/_console/device.rs) |
| Incoming webhooks, `/webhooks/v1` | The billing route passes the request body and headers to the deployment's billing implementation for verification. [Webhook handlers](crates/web/src/app/webhooks.rs) |
| Public pages and files | Need no credential: the splash at `/`, the docs at `/docs` with each page's text and Markdown (`GET /docs/export`) and the form that prepares a question about a page (`POST /docs/question`), `/plans`, the display choices kept in cookies (`/preferences`), `robots.txt`, `sitemap.xml`, `llms.txt`, `llms-full.txt`, the favicon and the web app manifest. A signed-in browser opening `/` enters its console unless `?splash=true` asks for the splash. [Routes](crates/web/src/app.rs) · [Docs pages](crates/web/src/app/docs.rs) |

## Tenancy and writes

`Auth::scoped` starts a PostgreSQL transaction, assumes the `telmoni_app` role and sets the transaction-local `app.person_id`. The value is empty for an operation without an acting person. Row-level security policies use that context to determine which rows the operation can read or change. Explicitly granted `SECURITY DEFINER` functions in the `app` schema handle operations such as admitting an identity and accepting an invitation. [Scoped transactions](crates/auth/src/service.rs) · [Policies and grants](crates/auth/migrations/20261112000000_initial.sql)

A workspace rename illustrates the write path. The console and service use the same `can(role, action)` permission matrix. The service checks `Action::UpdateWorkspace` and the deployment's write restriction. If the name changes, the update and its audit event commit together. [Rename operation](crates/auth/src/service.rs) · [Audit function](crates/auth/migrations/20261112000000_initial.sql)

## Building and running a deployment

A deployment assembles the binary by supplying `telmoni_server::Parts` for sign-in, invitation mail, entitlements and optional billing. Billing belongs to the account. Entitlements determine whether a person may create an additional workspace, whether a particular workspace accepts writes and may read its audit log, and the caps the Usage page shows. Removing access, declining an invitation, lowering an admin to member, deleting the workspace and deleting one's own assistant conversations stay available in a restricted workspace. [Server assembly](crates/server/src/lib.rs) · [Deployment contracts](crates/auth/src/seam.rs)

The self-hosted binary uses `NoLimits` and can enable OIDC and SMTP through configuration. OIDC discovery runs at startup, and sign-in requires a verified email address. Invitations can also be shared by link. Self-hosting requires PostgreSQL with pgvector. [Self-hosting requirements](README.md#self-host)

1. **Migrate.** Run `telmoni-server migrate` with the owner credential in `DATABASE_URL`. It applies the core schema followed by any migrations supplied by the deployment, then exits. The Helm chart runs this command in a Job before install and upgrade by default. [Migrations](crates/server/src/lib.rs) · [Kubernetes chart](deploy/charts/telmoni/README.md)
2. **Serve.** The server loads its configuration and assets, then connects using `APP_DATABASE_URL`. Startup checks the recorded core migration versions and checksums. It verifies that the runtime login and `telmoni_app` are subject to row-level security, including checking for superuser access, `BYPASSRLS` and membership in the table owner's role. It assembles the services, mounts the routes and binds the HTTP listener. [Startup](crates/web/src/lib.rs) · [Database checks](crates/auth/src/store.rs)

## Background services

**Documentation assistant.** When configured, the assistant searches the product docs by text and embedding and uses the operator's model to answer questions. Each conversation belongs to its author within a workspace. PostgreSQL stores the conversation and answer progress so generation can continue after the HTTP request ends. The server stops active answers during shutdown. [Retrieval](crates/agent/src/docs.rs) · [Answer lifecycle](crates/agent/src/lib.rs)

Operational logs use tracing events and IDs. Workspace audit events are database records with their own access policies. [Logging](crates/log/src/lib.rs) · [Audit actions](crates/types/src/audit.rs)

## Verification

Service tests cover workspace operations. Database tests exercise row visibility, grants and locking. Router tests send in-process HTTP requests to check session boundaries, permissions and rendered pages. Run `cargo xtask check` for the repository gate. The separate browser suite, `cargo xtask e2e`, empties the dev database and requires approval. [Auth tests](crates/auth/tests) · [Row-level security tests](crates/auth/tests/rls.rs) · [Router tests](crates/web-tests/tests/routes.rs)
