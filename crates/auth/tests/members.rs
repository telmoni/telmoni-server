//! Members, invitations, renaming and deleting, through the service.

use sqlx::PgPool;
use telmoni_auth::Auth;
use telmoni_auth::test_support::{
    ALL, auth, blocked_on_lock, lab, logged, made, open_invites, person,
};
use telmoni_types::{Error, PersonId, Role, WorkspaceId, dto::InviteState};

#[sqlx::test(migrations = "./migrations")]
async fn manual_creation_requires_a_verified_account(pool: PgPool) {
    let a = auth(&pool);
    let owner = person(&pool, "unverified").await;
    sqlx::query("UPDATE persons SET email_verified = false WHERE id = $1")
        .bind(owner.0)
        .execute(&pool)
        .await
        .unwrap();
    assert!(matches!(
        a.create_workspace(owner, "Refused").await,
        Err(Error::Forbidden(_))
    ));
    assert!(a.workspaces(owner).await.unwrap().is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn invitation_replays_share_one_admission_and_one_token(pool: PgPool) {
    let a = auth(&pool);
    let owner = person(&pool, "owner").await;
    let workspace = a.create_workspace(owner, "Lab").await.unwrap().id;
    let request = telmoni_types::RequestId::generate();
    let (first, second) = tokio::join!(
        a.create_invite_once(owner, workspace, Role::Member, None, request),
        a.create_invite_once(owner, workspace, Role::Member, None, request),
    );
    assert_eq!(
        usize::from(made(first).is_some()) + usize::from(made(second).is_some()),
        1
    );
    let invitations = open_invites(&a, owner, workspace).await;
    assert_eq!(invitations.len(), 1);
    a.revoke_invite(owner, workspace, invitations[0].id)
        .await
        .unwrap();
    assert!(
        made(
            a.create_invite_once(owner, workspace, Role::Member, None, request)
                .await
        )
        .is_none()
    );
    assert!(matches!(
        a.create_invite_once(owner, workspace, Role::Admin, None, request)
            .await,
        Err(Error::Invalid(_))
    ));
    assert_eq!(logged(&pool, workspace, "member.invited").await, 1);
}

/// A replay can be the first request after older invitations and usage fall due for cleanup.
#[sqlx::test(migrations = "./migrations")]
async fn invitation_replays_still_clear_old_records(pool: PgPool) {
    let a = auth(&pool);
    let owner = person(&pool, "owner").await;
    let workspace = a.create_workspace(owner, "Lab").await.unwrap().id;
    let old = a
        .create_invite(owner, workspace, Role::Member, Some("guest@example.com"))
        .await
        .unwrap();
    let request = telmoni_types::RequestId::generate();
    let send = || a.create_invite_once(owner, workspace, Role::Member, None, request);
    let fresh = send().await.unwrap();
    sqlx::query(
        "UPDATE invites SET expires_at = now() - interval '8 days' WHERE email IS NOT NULL",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE invitation_usage SET created_at = now() - interval '25 hours'
         WHERE recipient_hash IS NOT NULL",
    )
    .execute(&pool)
    .await
    .unwrap();

    assert!(matches!(send().await, Err(Error::Conflict(_))));
    assert_eq!(
        a.invite_preview(owner, &old).await.unwrap_err(),
        Error::NotFound
    );
    assert_eq!(
        a.invite_preview(owner, &fresh.token)
            .await
            .unwrap()
            .workspace_id,
        workspace
    );
    let remaining: Vec<uuid::Uuid> = sqlx::query_scalar("SELECT request_id FROM invitation_usage")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(remaining, [request.0]);
    assert_eq!(logged(&pool, workspace, "member.invited").await, 2);
}

/// Each sender's invitation form can be replayed independently of another sender's form.
#[sqlx::test(migrations = "./migrations")]
async fn invitation_request_ids_belong_to_the_sender(pool: PgPool) {
    let a = auth(&pool);
    let request = telmoni_types::RequestId::generate();
    for name in ["First", "Second"] {
        let owner = person(&pool, name).await;
        let workspace = a.create_workspace(owner, name).await.unwrap();
        for expected_new in [true, false] {
            let invite = made(
                a.create_invite_once(owner, workspace.id, Role::Member, None, request)
                    .await,
            );
            assert_eq!(invite.is_some(), expected_new);
        }
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn sender_allowance_survives_revocation_and_renews_after_an_hour(pool: PgPool) {
    let a = auth(&pool);
    let owner = person(&pool, "owner").await;
    let lab = a.create_workspace(owner, "Lab").await.unwrap().id;
    for _ in 0..20 {
        a.create_invite(owner, lab, Role::Member, None)
            .await
            .unwrap();
    }
    for invite in open_invites(&a, owner, lab).await {
        a.revoke_invite(owner, lab, invite.id).await.unwrap();
    }
    assert!(
        matches!(a.create_invite(owner, lab, Role::Member, None).await, Err(Error::Invalid(message)) if message.contains("20 invitations"))
    );
    sqlx::query(
        "UPDATE invitation_usage SET created_at = clock_timestamp() - interval '61 minutes'",
    )
    .execute(&pool)
    .await
    .unwrap();
    a.create_invite(owner, lab, Role::Member, None)
        .await
        .unwrap();
}

#[sqlx::test(migrations = "./migrations")]
async fn recipient_allowance_spans_senders_and_survives_account_deletion(pool: PgPool) {
    let a = auth(&pool);
    for index in 0..3 {
        let name = format!("sender-{index}");
        let sender = person(&pool, &name).await;
        let workspace = a.create_workspace(sender, &name).await.unwrap().id;
        a.create_invite(sender, workspace, Role::Member, Some("Target@example.com"))
            .await
            .unwrap();
        a.delete_account(
            sender,
            "",
            "delete",
            &telmoni_auth::test_support::deletion_phrases(&a, sender).await,
        )
        .await
        .unwrap();
    }
    let owner = person(&pool, "fourth").await;
    let lab = a.create_workspace(owner, "Lab").await.unwrap().id;
    assert!(
        matches!(a.create_invite(owner, lab, Role::Member, Some("target@example.com")).await, Err(Error::Invalid(message)) if message.contains("Try again tomorrow."))
    );
    sqlx::query("UPDATE invitation_usage SET created_at = clock_timestamp() - interval '25 hours'")
        .execute(&pool)
        .await
        .unwrap();
    a.create_invite(owner, lab, Role::Member, Some("target@example.com"))
        .await
        .unwrap();
}

/// Only a bare address is invited, and the one counted is the one to mail.
#[sqlx::test(migrations = "./migrations")]
async fn invitations_take_only_a_bare_address(pool: PgPool) {
    let a = auth(&pool);
    let owner = person(&pool, "owner").await;
    let lab = a.create_workspace(owner, "Lab").await.unwrap().id;
    for typed in [
        "x<target@example.com>",
        "<target@example.com>",
        "Target <target@example.com>",
        "\"target\"@example.com",
        "target@[127.0.0.1]",
        "target@127.0.0.1",
        "target@exa_mple.com",
        "tärget@example.com",
    ] {
        assert!(
            matches!(
                a.create_invite(owner, lab, Role::Member, Some(typed)).await,
                Err(Error::Invalid(_))
            ),
            "{typed}"
        );
    }
    let made = a
        .create_invite_once(
            owner,
            lab,
            Role::Member,
            Some(" Target+tag@Example.COM "),
            telmoni_types::RequestId::generate(),
        )
        .await
        .unwrap();
    assert_eq!(made.email.as_deref(), Some("target+tag@example.com"));
    let stored: String = sqlx::query_scalar("SELECT email FROM invites WHERE email IS NOT NULL")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(stored, "target+tag@example.com");
    for typed in ["target+tag@EXAMPLE.COM", "TARGET+TAG@example.com"] {
        a.create_invite(owner, lab, Role::Member, Some(typed))
            .await
            .unwrap();
    }
    // One inbox, whatever tag reaches it: the allowance is spent.
    for typed in [
        "target+tag@example.com",
        "target@example.com",
        "target+other@example.com",
    ] {
        assert!(
            matches!(
                a.create_invite(owner, lab, Role::Member, Some(typed))
                    .await,
                Err(Error::Invalid(message)) if message.contains("Try again tomorrow.")
            ),
            "{typed}"
        );
    }
    a.create_invite(owner, lab, Role::Member, Some("other@example.com"))
        .await
        .unwrap();
    // A Gmail inbox, however it is dotted, under either of its domains.
    for typed in [
        "some.one@gmail.com",
        "someone@googlemail.com",
        "So.Me.One+x@gmail.com",
    ] {
        a.create_invite(owner, lab, Role::Member, Some(typed))
            .await
            .unwrap();
    }
    for typed in ["someone@gmail.com", "s.omeone@googlemail.com"] {
        assert!(
            matches!(
                a.create_invite(owner, lab, Role::Member, Some(typed))
                    .await,
                Err(Error::Invalid(message)) if message.contains("Try again tomorrow.")
            ),
            "{typed}"
        );
    }
    // Elsewhere a dot is part of the address.
    for typed in ["some.one@example.com", "someone@example.com"] {
        a.create_invite(owner, lab, Role::Member, Some(typed))
            .await
            .unwrap();
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn accepted_invitations_cannot_be_revoked(pool: PgPool) {
    let (a, lab, owner, admin, _) = lab(&pool).await;
    let accepted: uuid::Uuid = sqlx::query_scalar("SELECT id FROM invites WHERE accepted_by = $1")
        .bind(admin.0)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(
        a.revoke_invite(owner, lab, accepted.into())
            .await
            .unwrap_err(),
        Error::Conflict("That invitation is no longer open.".into())
    );
    assert_eq!(role_of(&a, owner, lab, admin).await, Some(Role::Admin));
    let retained: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM invites WHERE id = $1 AND accepted_at IS NOT NULL)",
    )
    .bind(accepted)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(retained);
    assert_eq!(
        logged(&pool, lab, "invite.revoked").await,
        0,
        "a stale revoke records no successful revocation"
    );
    let mut tx = a.scoped(Some(owner)).await.unwrap();
    let deleted = sqlx::query("DELETE FROM invites WHERE id = $1")
        .bind(accepted)
        .execute(&mut *tx)
        .await
        .unwrap()
        .rows_affected();
    assert_eq!(deleted, 0, "RLS also protects acceptance metadata");
    tx.commit().await.unwrap();
}

#[sqlx::test(migrations = "./migrations")]
async fn a_demoted_inviter_cannot_restore_their_old_role(pool: PgPool) {
    let (a, lab, owner, admin, _) = lab(&pool).await;
    let token = a
        .create_invite(admin, lab, Role::Admin, None)
        .await
        .unwrap();
    a.change_role(owner, lab, admin, Role::Member)
        .await
        .unwrap();
    a.remove_member(admin, lab, admin).await.unwrap();
    assert_eq!(
        a.accept_invite(admin, &token).await.unwrap_err(),
        Error::NotFound
    );
    assert_eq!(role_of(&a, owner, lab, admin).await, None);
}

#[sqlx::test(migrations = "./migrations")]
async fn removing_or_leaving_revokes_only_the_creators_open_invitations(pool: PgPool) {
    let (a, lab, owner, admin, _) = lab(&pool).await;
    let guest = person(&pool, "guest").await;
    let accepted = a
        .create_invite(admin, lab, Role::Member, None)
        .await
        .unwrap();
    a.accept_invite(guest, &accepted).await.unwrap();
    for actor in [owner, admin] {
        let token = a
            .create_invite(admin, lab, Role::Admin, None)
            .await
            .unwrap();
        a.remove_member(actor, lab, admin).await.unwrap();
        assert_eq!(
            a.accept_invite(admin, &token).await.unwrap_err(),
            Error::NotFound
        );
        assert_eq!(role_of(&a, owner, lab, admin).await, None);
        assert_eq!(role_of(&a, owner, lab, guest).await, Some(Role::Member));
        let replacement = a
            .create_invite(owner, lab, Role::Admin, None)
            .await
            .unwrap();
        a.accept_invite(admin, &replacement).await.unwrap();
    }
    let retained: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM invites WHERE created_by = $1 AND accepted_by = $2 AND accepted_at IS NOT NULL)",
    )
    .bind(admin.0)
    .bind(guest.0)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(retained, "departure preserves invitations already accepted");
}

#[sqlx::test(migrations = "./migrations")]
async fn invitation_creation_waits_for_concurrent_demotion(pool: PgPool) {
    let (a, workspace, owner, admin, _) = lab(&pool).await;
    let mut demotion = a.scoped(Some(owner)).await.unwrap();
    sqlx::query(
        "UPDATE workspace_members SET role = 'member' WHERE workspace_id = $1 AND person_id = $2",
    )
    .bind(workspace.0)
    .bind(admin.0)
    .execute(&mut *demotion)
    .await
    .unwrap();
    let creating = tokio::spawn({
        let a = a.clone();
        async move { a.create_invite(admin, workspace, Role::Admin, None).await }
    });
    blocked_on_lock(&pool, &mut demotion).await;
    demotion.commit().await.unwrap();
    assert_eq!(
        creating.await.unwrap().err(),
        Some(Error::Invalid(
            "That invitation is no longer available.".into()
        ))
    );
    assert!(open_invites(&a, owner, workspace).await.is_empty());
}

async fn role_of(
    a: &Auth,
    viewer: PersonId,
    workspace: WorkspaceId,
    who: PersonId,
) -> Option<Role> {
    a.members(viewer, workspace, "", ALL)
        .await
        .unwrap()
        .members
        .shown
        .into_iter()
        .find(|m| m.person == who)
        .map(|m| m.role)
}

/// The members list is searched by name or address as plain text, whatever
/// its case, and cut to its limit with the whole count kept.
#[sqlx::test(migrations = "./migrations")]
async fn members_are_found_by_name_or_address_and_cut_to_a_limit(pool: PgPool) {
    let (a, lab, ada, grace, linus) = lab(&pool).await;
    a.set_display_name(grace, "Rear Admiral").await.unwrap();
    let found = |search: &'static str, limit: i64| {
        let a = a.clone();
        async move {
            let members = a.members(linus, lab, search, limit).await.unwrap().members;
            let shown: Vec<_> = members.shown.iter().map(|m| m.person).collect();
            (shown, members.total)
        }
    };
    assert_eq!(found("", ALL).await, (vec![ada, grace, linus], 3));
    assert_eq!(found("ADA", ALL).await, (vec![ada], 1));
    assert_eq!(found("admiral", ALL).await, (vec![grace], 1));
    assert_eq!(
        found("grace@", ALL).await,
        (vec![grace], 1),
        "the address under a chosen name"
    );
    for wildcard in ["%", "_", "a%a"] {
        assert_eq!(found(wildcard, ALL).await, (vec![], 0), "{wildcard}");
    }
    assert_eq!(found("", 2).await, (vec![ada, grace], 3));
    assert_eq!(found("example.com", 1).await, (vec![ada], 3));
}

#[sqlx::test(migrations = "./migrations")]
async fn an_invitation_lets_one_person_in_once(pool: PgPool) {
    let a = auth(&pool);
    let (ada, grace, mallory) = (
        person(&pool, "ada").await,
        person(&pool, "grace").await,
        person(&pool, "mallory").await,
    );
    let lab = a.create_workspace(ada, "Lab").await.unwrap().id;
    let token = a.create_invite(ada, lab, Role::Member, None).await.unwrap();
    assert_eq!(
        open_invites(&a, ada, lab).await.len(),
        1,
        "the invitation is listed as open"
    );

    let preview = a.invite_preview(grace, &token).await.unwrap();
    assert_eq!((preview.workspace_id, preview.role), (lab, Role::Member));
    assert_eq!(preview.state, InviteState::Open);

    assert_eq!(a.accept_invite(grace, &token).await.unwrap(), lab);
    assert_eq!(a.workspace(grace, lab).await.unwrap().role, Role::Member);
    assert!(
        open_invites(&a, ada, lab).await.is_empty(),
        "a used invitation is no longer open"
    );

    let used = a.accept_invite(mallory, &token).await.unwrap_err();
    assert!(
        matches!(used, Error::Invalid(ref m) if m.contains("already been used")),
        "{used:?}"
    );
    assert_eq!(
        a.workspace(mallory, lab).await.unwrap_err(),
        Error::NotFound
    );
    assert_eq!(
        a.invite_preview(mallory, &token).await.unwrap().state,
        InviteState::Used
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn an_expired_or_revoked_or_made_up_invitation_lets_nobody_in(pool: PgPool) {
    let a = auth(&pool);
    let (ada, grace) = (person(&pool, "ada").await, person(&pool, "grace").await);
    let lab = a.create_workspace(ada, "Lab").await.unwrap().id;

    let old = a.create_invite(ada, lab, Role::Member, None).await.unwrap();
    sqlx::query("UPDATE invites SET expires_at = now() - interval '1 minute'")
        .execute(&pool)
        .await
        .unwrap();
    assert!(
        matches!(a.accept_invite(grace, &old).await, Err(Error::Invalid(m)) if m.contains("expired"))
    );

    let revoked = a.create_invite(ada, lab, Role::Member, None).await.unwrap();
    let id = open_invites(&a, ada, lab).await[0].id;
    a.revoke_invite(ada, lab, id).await.unwrap();
    assert_eq!(
        a.accept_invite(grace, &revoked).await.unwrap_err(),
        Error::NotFound
    );

    assert_eq!(
        a.accept_invite(grace, "made-up").await.unwrap_err(),
        Error::NotFound
    );
    assert_eq!(
        a.invite_preview(grace, "made-up").await.unwrap_err(),
        Error::NotFound
    );
    assert_eq!(a.workspace(grace, lab).await.unwrap_err(), Error::NotFound);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_member_already_in_keeps_the_invitation_for_its_owner(pool: PgPool) {
    let (a, lab, ada, grace, _) = lab(&pool).await;
    let token = a.create_invite(ada, lab, Role::Admin, None).await.unwrap();
    assert_eq!(
        a.invite_preview(grace, &token).await.unwrap().state,
        InviteState::AlreadyMember
    );
    assert_eq!(a.accept_invite(grace, &token).await.unwrap(), lab);
    assert_eq!(
        role_of(&a, ada, lab, grace).await,
        Some(Role::Admin),
        "unchanged"
    );
    assert_eq!(
        open_invites(&a, ada, lab).await.len(),
        1,
        "still open for whoever it was for"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn who_may_invite(pool: PgPool) {
    let (a, lab, ada, grace, linus) = lab(&pool).await;
    let mallory = person(&pool, "mallory").await;
    assert!(
        a.create_invite(grace, lab, Role::Member, None)
            .await
            .is_ok(),
        "an admin invites"
    );
    assert!(matches!(
        a.create_invite(linus, lab, Role::Member, None).await,
        Err(Error::Forbidden(_))
    ));
    assert_eq!(
        a.create_invite(mallory, lab, Role::Member, None)
            .await
            .unwrap_err(),
        Error::NotFound
    );
    assert!(matches!(
        a.create_invite(ada, lab, Role::Owner, None).await,
        Err(Error::Invalid(_))
    ));
    assert!(
        open_invites(&a, linus, lab).await.is_empty(),
        "a member is not shown the invitations"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn roles_change_but_never_into_or_out_of_owner(pool: PgPool) {
    let (a, lab, ada, grace, linus) = lab(&pool).await;
    a.change_role(ada, lab, linus, Role::Admin).await.unwrap();
    assert_eq!(role_of(&a, ada, lab, linus).await, Some(Role::Admin));
    a.change_role(grace, lab, linus, Role::Member)
        .await
        .unwrap();
    assert_eq!(
        role_of(&a, ada, lab, linus).await,
        Some(Role::Member),
        "an admin demotes another admin"
    );

    assert!(matches!(
        a.change_role(ada, lab, linus, Role::Owner).await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        a.change_role(grace, lab, ada, Role::Member).await,
        Err(Error::Forbidden(_))
    ));
    assert!(matches!(
        a.change_role(linus, lab, grace, Role::Member).await,
        Err(Error::Forbidden(_))
    ));
    assert_eq!(role_of(&a, ada, lab, ada).await, Some(Role::Owner));
}

#[sqlx::test(migrations = "./migrations")]
async fn role_changes_are_private_dismissible_and_end_with_membership(pool: PgPool) {
    let (a, workspace, owner, admin, member) = lab(&pool).await;
    let stranger = person(&pool, "stranger").await;
    assert!(a.inbox(member).await.unwrap().changes.is_empty());
    assert!(
        a.change_role(stranger, workspace, member, Role::Admin)
            .await
            .is_err()
    );
    assert!(
        a.change_role(owner, workspace, member, Role::Owner)
            .await
            .is_err()
    );
    assert!(a.inbox(member).await.unwrap().changes.is_empty());

    a.change_role(owner, workspace, member, Role::Admin)
        .await
        .unwrap();
    let changes = a.inbox(member).await.unwrap().changes;
    assert_eq!(changes.len(), 1);
    let promotion = changes[0].id;
    assert_eq!(
        (changes[0].old_role, changes[0].new_role),
        (Role::Member, Role::Admin)
    );
    for viewer in [owner, admin, stranger] {
        assert!(a.inbox(viewer).await.unwrap().changes.is_empty());
        a.dismiss_role_change(viewer, promotion).await.unwrap();
        assert_eq!(a.inbox(member).await.unwrap().changes.len(), 1);
    }
    let recorded = || logged(&pool, workspace, "member.role_changed");
    let before = recorded().await;
    a.change_role(owner, workspace, member, Role::Admin)
        .await
        .unwrap();
    assert_eq!(
        a.inbox(member).await.unwrap().changes.len(),
        1,
        "unchanged role"
    );
    assert_eq!(recorded().await, before, "nor is it recorded");
    a.change_role(owner, workspace, member, Role::Member)
        .await
        .unwrap();
    let changes = a.inbox(member).await.unwrap().changes;
    assert_eq!(changes.len(), 2);
    assert_eq!(
        (changes[0].old_role, changes[0].new_role),
        (Role::Admin, Role::Member)
    );
    let demotion = changes[0].id;
    a.dismiss_role_change(member, promotion).await.unwrap();
    a.dismiss_role_change(member, promotion).await.unwrap();
    assert_eq!(a.inbox(member).await.unwrap().changes[0].id, demotion);
    assert_eq!(a.inbox(member).await.unwrap().changes.len(), 1);

    let mut forged = a.scoped(Some(member)).await.unwrap();
    assert!(sqlx::query("INSERT INTO role_changes (workspace_id, person_id, old_role, new_role) VALUES ($1, $2, 'member', 'admin')")
        .bind(workspace.0).bind(member.0).execute(&mut *forged).await.is_err());
    forged.rollback().await.unwrap();
    a.remove_member(owner, workspace, member).await.unwrap();
    assert!(a.inbox(member).await.unwrap().changes.is_empty());
    let remaining: i64 =
        sqlx::query_scalar("SELECT count(*) FROM role_changes WHERE person_id = $1")
            .bind(member.0)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(remaining, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn role_notifications_commit_with_the_change_and_concurrent_saves_notify_once(pool: PgPool) {
    let (a, workspace, owner, _, member) = lab(&pool).await;
    let mut change = a.scoped(Some(owner)).await.unwrap();
    sqlx::query(
        "UPDATE workspace_members SET role = 'admin' WHERE workspace_id = $1 AND person_id = $2",
    )
    .bind(workspace.0)
    .bind(member.0)
    .execute(&mut *change)
    .await
    .unwrap();
    assert!(
        a.inbox(member).await.unwrap().changes.is_empty(),
        "uncommitted change"
    );
    change.rollback().await.unwrap();
    assert!(a.inbox(member).await.unwrap().changes.is_empty());
    assert_eq!(
        role_of(&a, owner, workspace, member).await,
        Some(Role::Member)
    );
    let (first, second) = tokio::join!(
        a.change_role(owner, workspace, member, Role::Admin),
        a.change_role(owner, workspace, member, Role::Admin),
    );
    first.unwrap();
    second.unwrap();
    assert_eq!(a.inbox(member).await.unwrap().changes.len(), 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn removing_and_leaving(pool: PgPool) {
    let (a, lab, ada, grace, linus) = lab(&pool).await;
    assert!(
        matches!(
            a.remove_member(linus, lab, grace).await,
            Err(Error::Forbidden(_))
        ),
        "a member removes nobody"
    );
    assert!(
        matches!(
            a.remove_member(grace, lab, ada).await,
            Err(Error::Forbidden(_))
        ),
        "nobody removes the owner"
    );
    assert!(
        matches!(a.remove_member(ada, lab, ada).await, Err(Error::Invalid(m)) if m.contains("owner cannot leave"))
    );

    a.remove_member(linus, lab, linus).await.unwrap();
    assert_eq!(
        a.workspace(linus, lab).await.unwrap_err(),
        Error::NotFound,
        "left"
    );
    a.remove_member(ada, lab, grace).await.unwrap();
    assert_eq!(
        a.workspace(grace, lab).await.unwrap_err(),
        Error::NotFound,
        "removed"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn who_may_rename(pool: PgPool) {
    let (a, lab, ada, grace, linus) = lab(&pool).await;
    assert_eq!(
        a.rename_workspace(grace, lab, "The Lab")
            .await
            .unwrap()
            .name,
        "The Lab"
    );
    assert_eq!(
        a.workspace(ada, lab).await.unwrap().name,
        "The Lab",
        "same id, new name"
    );
    assert!(matches!(
        a.rename_workspace(linus, lab, "Mine").await,
        Err(Error::Forbidden(_))
    ));
    assert!(matches!(
        a.rename_workspace(ada, lab, "  ").await,
        Err(Error::Invalid(_))
    ));
}

/// Only its owner deletes a workspace, with `delete` and its name typed, and
/// everything it holds goes with it.
#[sqlx::test(migrations = "./migrations")]
async fn deleting_a_workspace_is_its_owners_with_its_phrase_typed(pool: PgPool) {
    let (a, lab, ada, grace, linus) = lab(&pool).await;
    for other in [grace, linus] {
        assert_eq!(
            a.delete_workspace(other, lab, "delete Lab").await,
            Err(Error::Forbidden("Only the owner can delete it.".into()))
        );
    }
    for typed in ["nope", "Lab", "delete lab"] {
        assert_eq!(
            a.delete_workspace(ada, lab, typed).await,
            Err(Error::Invalid(
                "Type \u{2068}delete Lab\u{2069} to confirm.".into()
            )),
            "{typed}"
        );
    }
    a.delete_workspace(ada, lab, " delete  Lab ").await.unwrap();
    for who in [ada, grace, linus] {
        assert_eq!(a.workspace(who, lab).await.unwrap_err(), Error::NotFound);
    }
    let left: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM workspace_members WHERE workspace_id = $1)
              + (SELECT count(*) FROM audit_events WHERE workspace_id = $1)
              + (SELECT count(*) FROM invites WHERE workspace_id = $1)",
    )
    .bind(lab.0)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(left, 0, "everything it held goes with it");
    // Their accounts are untouched.
    assert!(a.workspaces(grace).await.unwrap().is_empty());
}

/// The workspace made with an account is renamed freely and never deleted on
/// its own.
#[sqlx::test(migrations = "./migrations")]
async fn the_default_workspace_goes_only_with_its_account(pool: PgPool) {
    let a = auth(&pool);
    let ada = person(&pool, "ada").await;
    a.initialize_person(ada).await.unwrap();
    let default = a.workspaces(ada).await.unwrap().remove(0);
    assert!(default.is_default);
    a.rename_workspace(ada, default.id, "Ada's place")
        .await
        .unwrap();
    assert_eq!(
        a.delete_workspace(ada, default.id, "delete Ada's place")
            .await,
        Err(Error::Invalid(
            "Your default workspace is deleted with your account, not on its own.".into()
        ))
    );
    // Another of theirs is no default, and goes when asked.
    let extra = a.create_workspace(ada, "Side").await.unwrap();
    assert!(!extra.is_default);
    a.delete_workspace(ada, extra.id, "delete Side")
        .await
        .unwrap();
    let left = a.workspaces(ada).await.unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(
        (left[0].id, left[0].name.as_str(), left[0].is_default),
        (default.id, "Ada's place", true)
    );
    assert_eq!(a.landing_workspace(ada).await.unwrap(), Some(default.id));
    // The database refuses it too, whatever the service asked.
    let mut tx = a.scoped(Some(ada)).await.unwrap();
    let deleted = sqlx::query("DELETE FROM workspaces WHERE id = $1")
        .bind(default.id.0)
        .execute(&mut *tx)
        .await
        .unwrap();
    assert_eq!(deleted.rows_affected(), 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_workspace_dashboard_says_whose_it_is_and_when_it_was_made(pool: PgPool) {
    let (a, lab, _, _, linus) = lab(&pool).await;
    let (workspace, detail) = a.workspace_detail(linus, lab).await.unwrap();
    assert_eq!(
        (workspace.role, detail.owner.as_str()),
        (Role::Member, "ada")
    );
    // One instant, to the second, in UTC: `YYYY-MM-DDTHH:MM:SSZ`.
    let at = detail.created_at.as_bytes();
    assert_eq!(
        (at.len(), at[10], at[19]),
        (20, b'T', b'Z'),
        "{}",
        detail.created_at
    );
    let stranger = person(&pool, "stranger").await;
    assert_eq!(
        a.workspace_detail(stranger, lab).await.unwrap_err(),
        Error::NotFound
    );
}

/// An invitation a week past its expiry or its acceptance goes, with its address, when the next one is made; a younger one stays.
#[sqlx::test(migrations = "./migrations")]
async fn settled_invitations_go_a_week_on(pool: PgPool) {
    let (a, lab, ada, grace, _) = lab(&pool).await;
    for address in ["old@example.com", "recent@example.com"] {
        a.create_invite(ada, lab, Role::Member, Some(address))
            .await
            .unwrap();
    }
    for (address, days) in [("old@example.com", 8), ("recent@example.com", 6)] {
        sqlx::query(
            "UPDATE invites SET expires_at = now() - make_interval(days => $2) WHERE email = $1",
        )
        .bind(address)
        .bind(days)
        .execute(&pool)
        .await
        .unwrap();
    }
    sqlx::query(
        "UPDATE invites SET accepted_at = now() - interval '8 days' WHERE accepted_by = $1",
    )
    .bind(grace.0)
    .execute(&pool)
    .await
    .unwrap();
    a.create_invite(ada, lab, Role::Member, None).await.unwrap();
    let addressed: Vec<String> =
        sqlx::query_scalar("SELECT email FROM invites WHERE email IS NOT NULL ORDER BY email")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(addressed, ["recent@example.com"]);
    let accepted: i64 =
        sqlx::query_scalar("SELECT count(*) FROM invites WHERE accepted_at IS NOT NULL")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(accepted, 1, "Linus's, accepted just now, stays");
}
