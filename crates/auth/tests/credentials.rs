//! Workspace API keys: what one opens, and when it ends.

use sqlx::PgPool;
use telmoni_auth::test_support::{deletion_phrases, join, lab};
use telmoni_types::{CredentialId, Error, Role};

/// A key opens its own workspace and no other, until it is revoked, and the
/// app cannot read what was stored of its secret.
#[sqlx::test(migrations = "./migrations")]
async fn a_key_opens_its_own_workspace_alone(pool: PgPool) {
    let (auth, workspace, owner, _, member) = lab(&pool).await;
    let other = auth.create_workspace(owner, "Other").await.unwrap().id;
    assert!(matches!(
        auth.issue_credential(member, workspace, CredentialId::generate())
            .await,
        Err(Error::Forbidden(_))
    ));
    let key = auth
        .issue_credential(owner, workspace, CredentialId::generate())
        .await
        .unwrap();
    let found = auth
        .key_workspace(&key.secret, Some(workspace))
        .await
        .unwrap();
    assert_eq!((found.id, found.name.as_str()), (workspace, "Lab"));
    for wrong in [Some(other), None] {
        assert_eq!(
            auth.key_workspace(&key.secret, wrong).await,
            Err(Error::ResourceNotFound)
        );
    }
    let mut tx = auth.scoped(Some(owner)).await.unwrap();
    let hashes: Result<Vec<Vec<u8>>, _> =
        sqlx::query_scalar("SELECT token_hash FROM workspace_credentials")
            .fetch_all(&mut *tx)
            .await;
    assert!(hashes.is_err());
    drop(tx);
    auth.revoke_credential(owner, workspace, key.id)
        .await
        .unwrap();
    for at in [Some(workspace), None] {
        assert_eq!(
            auth.key_workspace(&key.secret, at).await,
            Err(Error::Unauthenticated)
        );
    }
}

/// Leaving, removal, demotion and account deletion each end the keys a
/// person issued, recorded once, and an ID revoked unseen stays taken.
#[sqlx::test(migrations = "./migrations")]
async fn issuer_departure_ends_each_key_once_and_preserves_reservations(pool: PgPool) {
    let (auth, workspace, owner, admin, _) = lab(&pool).await;
    let delayed = CredentialId::generate();
    auth.revoke_credential(admin, workspace, delayed)
        .await
        .unwrap();
    enum End {
        Leave,
        Remove,
        Demote,
        Delete,
    }
    for end in [End::Leave, End::Remove, End::Demote, End::Delete] {
        match end {
            End::Leave => (),
            End::Remove | End::Demote => join(&pool, workspace, admin, Role::Admin).await,
            End::Delete => auth
                .change_role(owner, workspace, admin, Role::Admin)
                .await
                .unwrap(),
        }
        let first = auth
            .issue_credential(admin, workspace, CredentialId::generate())
            .await
            .unwrap();
        let second = auth
            .issue_credential(admin, workspace, CredentialId::generate())
            .await
            .unwrap();
        match end {
            End::Leave => auth.remove_member(admin, workspace, admin).await.unwrap(),
            End::Remove => auth.remove_member(owner, workspace, admin).await.unwrap(),
            End::Demote => auth
                .change_role(owner, workspace, admin, Role::Member)
                .await
                .unwrap(),
            End::Delete => auth
                .delete_account(admin, "", "delete", &deletion_phrases(&auth, admin).await)
                .await
                .unwrap(),
        }
        for credential in [first, second] {
            assert!(matches!(
                auth.key_workspace(&credential.secret, Some(workspace))
                    .await,
                Err(Error::Unauthenticated)
            ));
            let events: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM audit_events
                 WHERE action='credential.revoked' AND detail LIKE $1",
            )
            .bind(format!("%{}%", credential.id))
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(events, 1);
        }
        assert!(matches!(
            auth.issue_credential(owner, workspace, delayed).await,
            Err(Error::Conflict(_))
        ));
    }
    auth.issue_credential(owner, workspace, CredentialId::generate())
        .await
        .unwrap();
    auth.delete_workspace(
        owner,
        workspace,
        &telmoni_auth::service::deletion_phrase("Lab"),
    )
    .await
    .unwrap();
}
