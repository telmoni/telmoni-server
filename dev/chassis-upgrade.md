# Moving a pre-release installation to the chassis

**Stop before running an upgrade on an existing installation.** The build that removed the product tables changed the initial migration. SQLx rejects the previous checksum. Changing the recorded checksum would leave the old columns, policies and functions in service. The older project conversion script does not handle this transition.

## Preserve the source

1. Rehearse with the old binary and a complete backup restored in isolation. Keep the restore read-only. Restrict access to the encrypted backup and apply the installation's retention and deletion rules to every copy.
2. Prepare a separate empty database with the new build's migration command. Keep both servers and background workers off the staging database. Retain the new migration logs, grants, constraints, functions and policies. Transfer data only.
3. Confirm that the source matches the release immediately before the removal. Inspect differences in tables, columns and allowed audit actions. Stop on any difference outside the mapping below. Get approval for the archive boundary before transferring data.

## Map the rows

Export through the restored tables’ owner in a single `BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY` transaction. Set `SET LOCAL row_security = off` so PostgreSQL fails if policies would filter any rows. Record source counts by table and audit action. Use explicit column names and preserve every value except the changes listed here.

Stream the mapped rows into transaction-local temporary tables on the staging database. Use `ON COMMIT DROP` and load and verify the target in the same transaction as the staging owner. Keep foreign keys and checks active.

| Tables | Treatment |
| --- | --- |
| `persons`, `workspaces`, `workspace_members`, `role_changes` | Load people with null home workspace IDs, then workspaces and memberships, then restore home IDs. Preserve membership and request IDs. Omit `memory_generation` and `managed_generation`. |
| `sessions`, `device_authorizations` | Map `machine_name` to `device_name` in both tables and `sessions.machine_id` to `device_id`. Keep the original expiration times. |
| `login_attempts`, `sign_in_salt`, `sign_in_windows`, `device_code_misses`, `deletion_codes`, `invitation_usage`, `agent_usage` | Preserve admissions, request IDs, original timestamps, salts and counts so the move cannot reset a limit or allow a replay. |
| `feature_flags` | Use `INSERT … OVERRIDING SYSTEM VALUE` to retain IDs. Use transactional `ALTER TABLE feature_flags ALTER COLUMN id RESTART WITH …` above the greatest existing ID and at least as high as the source's next value. |
| `invites` | Historical issuers may have left. During the isolated import only, disable the staging table's `invites_guard` trigger for the exact copy and re-enable it before validation. Verify that each open invite still has an eligible issuer. |
| `workspace_credentials` | Include revoked keys and reserved IDs. Keep issuers and hashes unchanged. |
| `mcp_clients`, `mcp_codes`, `mcp_grants` | Preserve the workspace, member, client, hashes and deadlines. Omit `customer_read` from codes and grants. Connected clients retain access to the workspace summary. |
| `audit_events` | Copy the shared actions below with every column unchanged. Retain the other events in the restricted backup under their original names. |
| `agent_conversations`, `agent_turns` | Keep pre-transition history in the restricted backup. Start the new Assistant with empty history. Old answers can contain removed workspace data even when all citations point to guides. Old citations also used a different JSON shape. |
| `agent_slots`, `agent_passages` | Drain workers before the final backup. Start with empty slots and let the new build index its own guides. |
| Retired tables and omitted columns | Keep the original data in the restricted backup. No application role should have access to the archive. |

Use this projection on the read-only restore for the audit copy. The new MCP tool has no historical events. Never relabel a retired event as a call to it.

```sql
SELECT id, workspace_id, actor_id, actor_label, action, detail, at
FROM public.audit_events
WHERE action IN (
    'workspace.created', 'member.created', 'workspace.renamed',
    'member.invited', 'member.joined', 'member.role_changed',
    'member.removed', 'member.left', 'member.account_deleted',
    'invite.revoked', 'invite.declined', 'credential.issued', 'credential.revoked'
);
```

## Verify before switching

- Check the temporary tables against the source counts, including the retained audit subset. Compare each temporary table with the target in both directions using `EXCEPT ALL` on all mapped columns. Both differences must be empty. Include the deployment's tables. Keep row contents out of logs.
- Reconcile every source audit ID to exactly one of the copied and archived-only sets. Verify recovery of the original conversations, turns and source JSON from the backup. Stop if active history is required until there is a separately reviewed conversion.
- Verify the identity sequence, trigger state and absence of running turns. Roll back on failure. Commit only after every comparison passes. Check startup with the restricted application login and test membership, key revocation, invitation redemption and sign-in on a disposable rehearsal copy.
- For the real cutover, stop writers, take and verify a final backup, and repeat the rehearsed transfer and checks. Keep the old database unchanged. Switch only after approval. Before reopening writes, rollback can return to the old database and binary together. Once writes resume, reconcile new writes before any rollback.
