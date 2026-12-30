//! A workspace's API keys: administering them, and what one opens.
use super::*;
use telmoni_types::{CredentialId, credential::*, prefix};
use uuid::Uuid;

fn page<T, K>(mut items: Vec<T>, key: impl Fn(&T) -> K) -> Page<T, K> {
    let next = (items.len() > 100).then(|| key(&items[99]));
    items.truncate(100);
    Page { items, next }
}

impl Auth {
    async fn key_admin(
        &self,
        actor: impl Into<Actor>,
        workspace: WorkspaceId,
        write: bool,
    ) -> Result<Tx<'static>, Error> {
        let actor = actor.into();
        let mut tx = self.scoped(Some(actor.person)).await?;
        store::hold_workspace(&mut tx, workspace).await?;
        workspace_allowing(
            &mut tx,
            actor.person,
            workspace,
            Action::ManageApiKeys,
            "manage API keys",
        )
        .await?;
        if let Some(token) = actor.cli {
            store::hold_device(&mut tx, token).await?;
        }
        if write {
            self.require_workspace_writable(&mut tx, workspace).await?;
        }
        Ok(tx)
    }

    pub async fn credentials(
        &self,
        actor: impl Into<Actor>,
        workspace: WorkspaceId,
        after: Option<CredentialId>,
    ) -> Result<Page<Credential, CredentialId>, Error> {
        let mut tx = self.key_admin(actor, workspace, false).await?;
        let ids: Vec<Uuid> = sqlx::query_scalar(
            "SELECT id FROM workspace_credentials
             WHERE workspace_id=$1 AND NOT revoked
             AND ($2::uuid IS NULL OR id>$2)
             ORDER BY id LIMIT 101",
        )
        .bind(workspace.0)
        .bind(after.map(|id| id.0))
        .fetch_all(&mut *tx)
        .await
        .map_err(database_error)?;
        commit(
            tx,
            page(
                ids.into_iter()
                    .map(|id| Credential { id: id.into() })
                    .collect(),
                |c| c.id,
            ),
        )
        .await
    }

    pub async fn issue_credential(
        &self,
        actor: impl Into<Actor>,
        workspace: WorkspaceId,
        id: CredentialId,
    ) -> Result<Issued, Error> {
        let mut tx = self.key_admin(actor, workspace, true).await?;
        let (secret, hash) = prefixed_token(prefix::WORKSPACE_KEY);
        let made = sqlx::query(
            "INSERT INTO workspace_credentials(workspace_id,id,token_hash)
             VALUES($1,$2,$3) ON CONFLICT DO NOTHING",
        )
        .bind(workspace.0)
        .bind(id.0)
        .bind(hash.as_bytes())
        .execute(&mut *tx)
        .await
        .map_err(database_error)?;
        if made.rows_affected() == 0 {
            return Err(Error::Conflict(
                "Credential ID already used. If you lost the secret, revoke this ID and issue a new key with a fresh ID.".into(),
            ));
        }
        audit(
            &mut tx,
            workspace,
            AuditAction::CredentialIssued,
            &id.to_string(),
        )
        .await?;
        commit(tx, Issued { id, secret }).await
    }

    pub async fn revoke_credential(
        &self,
        actor: impl Into<Actor>,
        workspace: WorkspaceId,
        id: CredentialId,
    ) -> Result<bool, Error> {
        let mut tx = self.key_admin(actor, workspace, false).await?;
        // Reserve an unseen ID too. A delayed issue request cannot undo revocation.
        let reserved = sqlx::query(
            "INSERT INTO workspace_credentials(workspace_id,id,revoked)
             VALUES($1,$2,true) ON CONFLICT DO NOTHING",
        )
        .bind(workspace.0)
        .bind(id.0)
        .execute(&mut *tx)
        .await
        .map_err(database_error)?;
        let changed = sqlx::query(
            "UPDATE workspace_credentials SET revoked=true
             WHERE workspace_id=$1 AND id=$2 AND NOT revoked",
        )
        .bind(workspace.0)
        .bind(id.0)
        .execute(&mut *tx)
        .await
        .map_err(database_error)?;
        if reserved.rows_affected() + changed.rows_affected() > 0 {
            audit(
                &mut tx,
                workspace,
                AuditAction::CredentialRevoked,
                &id.to_string(),
            )
            .await?;
        }
        commit(tx, true).await
    }

    /// The workspace a live key belongs to. The key is checked first: an
    /// address that names no workspace (`None`) must not answer an invalid key.
    pub async fn key_workspace(
        &self,
        token: &str,
        workspace: Option<WorkspaceId>,
    ) -> Result<WorkspaceSummary, Error> {
        let hash = prefixed_hash(token, prefix::WORKSPACE_KEY).ok_or(Error::Unauthenticated)?;
        let mut tx = self.scoped(None).await?;
        let (target, _, issuer): (Uuid, Uuid, Uuid) =
            sqlx::query_as("SELECT * FROM app.open_credential($1)")
                .bind(hash.as_bytes())
                .fetch_optional(&mut *tx)
                .await
                .map_err(database_error)?
                .ok_or(Error::Unauthenticated)?;
        let workspace = workspace
            .filter(|workspace| target == workspace.0)
            .ok_or(Error::ResourceNotFound)?;
        let issuer = issuer.into();
        store::act_as(&mut tx, Some(issuer)).await?;
        let found = store::workspace(&mut tx, issuer, workspace).await?;
        commit(tx, found).await
    }
}
