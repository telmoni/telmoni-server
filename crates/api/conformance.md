# Client conformance

Use the same server revision and [OpenAPI document](openapi.json) for Python, TypeScript, Rust and Go. Run against disposable test data on a loopback instance. Give each client an independent workspace. Configure the server address through `TELMONI_URL` and provide a one-time workspace API key through `TELMONI_CREDENTIAL` on the backend. Never include credentials in logs. Each SDK should run the same checks before publication.

## Test cases

| Test | Procedure and expected result |
| --- | --- |
| Browser session | Listen on `127.0.0.1`, then `POST /v1/auth/browser-sign-ins` with the port, an S256 challenge and a fresh state. Open `authorization_uri` and approve. Ignore a callback with another state. Redeem the code with its verifier at `POST /v1/auth/token`. Repeating it, or sending another verifier, must return 400 `invalid_grant`. Cancel once and expect `error=access_denied`. |
| Human session | Start with `POST /v1/auth/device-codes`, poll `POST /v1/auth/token` at the supplied interval, handle pending and slowdown, then approve. Match the identity from `GET /v1/auth/session`. Page the workspace list using the opaque next value. Remove and rejoin the last membership on a page. Its old cursor must return 409 feed_changed. Restart and verify every current workspace, then call `DELETE /v1/auth/session` twice. A new identity request must return 401. Issue and list keys with a session at `/v1/workspaces/{workspace}/api-keys`. Revoke with `DELETE` at `/{key}` under that path. |
| Workspaces | Create one with `POST /v1/workspaces`, then repeat the same request ID. Expect the same workspace and one new row in the list. Ask for confirmation before `DELETE /v1/workspaces/{workspace}`. Expect 204, then 404 on a repeat, 403 for a member and 422 for the default workspace. |
| App authentication | Read `GET /v1/workspaces/{workspace}` with the workspace key and match its id and name. Reject a missing credential, a browser cookie alone and a session bearer with 401. Refuse the same key on a different workspace with 404. After revocation, issuer departure, account deletion or demotion the key must return 401. Rejoining or promotion must leave it revoked. |
| Transport | Issue JSON only to the configured origin. Treat 204 as empty. Preserve absent fields, explicit null and false. Lowercase and hyphenate UUIDs. Encode objects by field name. An array sent to issue a key returns 422 `invalid`. The device token endpoint treats an array as an unknown grant and returns 400 `invalid_grant`. |
| Errors | Branch on the error code, including with a changed human message. Return typed failures for authentication, access, validation and conflicts. Tell apart the 403 codes forbidden and workspace_restricted. Surface read failures. |
| Pagination | Issue 101 keys. Follow `next` as `?after=` and assert 101 distinct IDs in UUID order. |
| Retries | Issue a key, then repeat the request with the same ID. Expect 409 conflict and no secret. Revoke an ID that was never issued, then try to issue it. Expect 409. Revoke the same key twice and expect success both times. |

## Language checks

Python should distinguish an omitted argument from `None`. Rust should distinguish missing fields from nullable ones. Go should preserve explicit zero and false. All clients should recognize the standard device polling errors separately.

## Server fixtures

The [router](../router-tests/tests/routes.rs), [API key workflows](../router-tests/tests/routes/api_keys.rs) and [database isolation tests](../auth/tests/rls.rs) supply the expected behavior. The [contract test](../router-tests/tests/routes/contract.rs) checks registered operations, bearer requirements, examples and actual JSON exchanges. The SDK test runners and publication gates are separate deliverables.
