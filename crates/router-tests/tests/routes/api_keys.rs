use super::*;
use serde_json::{Value, json};

async fn call(
    app: &App,
    token: &str,
    method: &str,
    path: &str,
    body: Value,
    status: StatusCode,
) -> Value {
    let data = (!body.is_null()).then(|| body.to_string());
    let response = cli_json(app, method, path, token, data.as_deref()).await;
    assert_eq!(response.status, status, "{method} {path}");
    assert!(cli_headers(&response));
    serde_json::from_str(&response.body).unwrap()
}

async fn post(app: &App, token: &str, path: &str, body: Value) -> Value {
    call(app, token, "POST", path, body, StatusCode::OK).await
}

#[sqlx::test(migrations = "../auth/migrations")]
async fn workspace_credentials_are_one_time_scoped_and_revocable(pool: PgPool) {
    let restricted = App::new(
        assets(),
        Auth::new(pool.clone(), None, Arc::new(RestrictedWorkspaces)),
        pool.clone(),
    );
    let app = app(pool);
    let world = app.peopled("App").await;
    let owner = signed_in_cli(&app, world.owner).await;
    let member = signed_in_cli(&app, world.member).await;
    let workspace = world.workspace_id;
    let keys = format!("/v1/workspaces/{workspace}/api-keys");
    let key_id = Uuid::now_v7();
    let key = json!({"id":key_id});
    for (server, token, code) in [
        (&app, &member, "forbidden"),
        (&restricted, &owner, "workspace_restricted"),
    ] {
        let response = call(
            server,
            token,
            "POST",
            &keys,
            key.clone(),
            StatusCode::FORBIDDEN,
        )
        .await;
        assert_eq!(response["code"], code);
    }
    let outsider = app.person("outsider").await;
    let stranger = signed_in_cli(&app, outsider).await;
    let other = app
        .auth
        .create_workspace(outsider, "Other")
        .await
        .unwrap()
        .id;
    call(
        &app,
        &stranger,
        "GET",
        &keys,
        Value::Null,
        StatusCode::NOT_FOUND,
    )
    .await;
    for (method, path) in [
        ("GET", format!("/v1/workspaces/{workspace}/projects")),
        ("POST", format!("/v1/workspaces/{workspace}/projects")),
        (
            "GET",
            format!("/v1/workspaces/{workspace}/projects/{other}/credentials"),
        ),
        (
            "GET",
            format!("/v1/workspaces/{workspace}/customers/{key_id}"),
        ),
    ] {
        let bearer = format!("Bearer {owner}");
        let reply = app
            .send(method, &path, &[("authorization", &bearer)], None)
            .await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{method} {path}");
    }
    app.auth
        .change_role(world.owner, world.workspace_id, world.member, Role::Admin)
        .await
        .unwrap();
    let issued = post(&app, &member, &keys, key.clone()).await;
    let secret = issued["secret"].as_str().unwrap();
    assert!(secret.starts_with("tmp_"));
    call(
        &app,
        &owner,
        "POST",
        &keys,
        key.clone(),
        StatusCode::CONFLICT,
    )
    .await;
    assert_eq!(
        call(&app, &owner, "GET", &keys, Value::Null, StatusCode::OK).await,
        json!({"items":[key]})
    );
    call(
        &app,
        secret,
        "GET",
        "/v1/auth/session",
        Value::Null,
        StatusCode::UNAUTHORIZED,
    )
    .await;
    let read = format!("/v1/workspaces/{workspace}");
    let none = Value::Null;
    for token in [&owner, &member] {
        let status = StatusCode::UNAUTHORIZED;
        call(&app, token, "GET", &read, none.clone(), status).await;
    }
    let canonical = workspace.to_string();
    for address in [
        other.to_string(),
        Uuid::now_v7().to_string(),
        "not-an-id".to_owned(),
        canonical.to_ascii_uppercase(),
        canonical.replacen('-', "%2D", 1),
    ]
    .into_iter()
    .filter(|address| address != &canonical)
    {
        let path = format!("/v1/workspaces/{address}");
        let reply = cli_json(&app, "GET", &path, secret, None).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{address}");
        assert_eq!(
            reply.body,
            api_error("resource_not_found", "This resource was not found.")
        );
        assert!(cli_headers(&reply));

        let keys = format!("{path}/api-keys");
        let reply = cli_json(&app, "GET", &keys, &member, None).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{address}");
        assert!(cli_headers(&reply));
        for method in ["GET", "POST"] {
            let reply = cli_json(&app, method, &keys, "invalid", None).await;
            assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
        }
    }
    let named = json!({"id":workspace,"name":"App"});
    // A restriction never keeps a key from reading.
    for server in [&app, &restricted] {
        let answer = call(server, secret, "GET", &read, none.clone(), StatusCode::OK).await;
        assert_eq!(answer, named);
    }
    for _ in 0..2 {
        call(
            &restricted,
            &owner,
            "DELETE",
            &format!("{keys}/{key_id}"),
            Value::Null,
            StatusCode::OK,
        )
        .await;
    }
    call(
        &app,
        secret,
        "GET",
        &read,
        Value::Null,
        StatusCode::UNAUTHORIZED,
    )
    .await;
    let delayed = Uuid::now_v7();
    call(
        &app,
        &owner,
        "DELETE",
        &format!("{keys}/{delayed}"),
        Value::Null,
        StatusCode::OK,
    )
    .await;
    call(
        &app,
        &member,
        "POST",
        &keys,
        json!({"id":delayed}),
        StatusCode::CONFLICT,
    )
    .await;
    let next = post(&app, &member, &keys, json!({"id":Uuid::now_v7()})).await;
    let next = next["secret"].as_str().unwrap();
    for role in [Role::Member, Role::Admin] {
        app.auth
            .change_role(world.owner, world.workspace_id, world.member, role)
            .await
            .unwrap();
        call(
            &app,
            next,
            "GET",
            &read,
            Value::Null,
            StatusCode::UNAUTHORIZED,
        )
        .await;
    }
    let events: i64 =
        sqlx::query_scalar("SELECT count(*) FROM audit_events WHERE action='credential.revoked'")
            .fetch_one(&app.pool)
            .await
            .unwrap();
    // Two revoked by hand, and the live one its issuer's demotion ended.
    assert_eq!(events, 3);
    post(&app, &member, &keys, json!({"id":Uuid::now_v7()})).await;
    app.auth
        .remove_member(world.owner, world.workspace_id, world.member)
        .await
        .unwrap();
    let ended: Vec<String> = sqlx::query_scalar(
        "SELECT detail FROM audit_events WHERE action='credential.revoked'
         AND detail LIKE '%issuer no longer manages API keys'",
    )
    .fetch_all(&app.pool)
    .await
    .unwrap();
    assert_eq!(ended.len(), 2, "{ended:?}");
}

#[sqlx::test(migrations = "../auth/migrations")]
async fn key_issuance_accepts_only_the_documented_object_within_64_kib(pool: PgPool) {
    let app = app(pool);
    let world = app.peopled("Strict lab").await;
    let token = signed_in_cli(&app, world.owner).await;
    let keys = format!("/v1/workspaces/{}/api-keys", world.workspace_id);
    let id = Uuid::now_v7();
    let object = json!({"id": id}).to_string();
    let limit = format!("{object}{}", " ".repeat(64 * 1024 - object.len()));
    for body in [
        json!({"id":id, "extra":"private"}).to_string(),
        json!([id]).to_string(),
        "{".to_owned(),
        format!("{limit} "),
    ] {
        let reply = cli_json(&app, "POST", &keys, &token, Some(&body)).await;
        assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(
            reply.body,
            api_error(
                "invalid",
                "Expected a JSON object of at most 64 KiB, of the documented fields and no others.",
            )
        );
        assert!(cli_headers(&reply));
    }
    let reply = cli_json(&app, "POST", &keys, &token, Some(&limit)).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert!(cli_headers(&reply));
}

#[sqlx::test(migrations = "../auth/migrations")]
async fn a_revoked_key_is_replaced_without_ending_the_other(pool: PgPool) {
    let app = app(pool);
    let world = app.peopled("Rotation").await;
    let workspace = world.workspace_id;
    let owner = signed_in_cli(&app, world.owner).await;
    let keys = format!("/v1/workspaces/{workspace}/api-keys");
    let id = Uuid::now_v7();
    let issued = post(&app, &owner, &keys, json!({"id":id})).await;
    let original = issued["secret"].as_str().unwrap();
    let issued = post(&app, &owner, &keys, json!({"id":Uuid::now_v7()})).await;
    let replacement = issued["secret"].as_str().unwrap();
    let read = format!("/v1/workspaces/{workspace}");
    let none = Value::Null;
    let before = call(&app, original, "GET", &read, none.clone(), StatusCode::OK).await;
    let old = format!("{keys}/{id}");
    call(&app, &owner, "DELETE", &old, none.clone(), StatusCode::OK).await;
    let status = StatusCode::UNAUTHORIZED;
    call(&app, original, "GET", &read, none.clone(), status).await;
    let after = call(&app, replacement, "GET", &read, none, StatusCode::OK).await;
    assert_eq!(before, after);
    let status = StatusCode::CONFLICT;
    call(&app, &owner, "POST", &keys, json!({"id":id}), status).await;
}

#[sqlx::test(migrations = "../auth/migrations")]
async fn only_live_workspace_keys_are_paged_in_id_order(pool: PgPool) {
    let app = app(pool);
    let world = app.peopled("Pages").await;
    let owner = signed_in_cli(&app, world.owner).await;
    let workspace = world.workspace_id;
    let other = app
        .auth
        .create_workspace(world.owner, "Other")
        .await
        .unwrap()
        .id;
    for (id, count) in [(workspace, 101), (other, 1)] {
        sqlx::query(
            "INSERT INTO workspace_credentials(workspace_id,id,issuer,token_hash)
        SELECT $1,gen_random_uuid(),$2,uuid_send(gen_random_uuid()) || uuid_send(gen_random_uuid())
        FROM generate_series(1,$3::int)",
        )
        .bind(id.0)
        .bind(world.owner.0)
        .bind(count)
        .execute(&app.pool)
        .await
        .unwrap();
    }
    let keys = format!("/v1/workspaces/{workspace}/api-keys");
    let revoked = Uuid::now_v7();
    call(
        &app,
        &owner,
        "DELETE",
        &format!("{keys}/{revoked}"),
        Value::Null,
        StatusCode::OK,
    )
    .await;
    let first = call(&app, &owner, "GET", &keys, Value::Null, StatusCode::OK).await;
    let items = first["items"].as_array().unwrap();
    assert_eq!(items.len(), 100);
    assert_eq!(first["next"], items[99]["id"]);
    let path = format!("{keys}?after={}", first["next"].as_str().unwrap());
    let second = call(&app, &owner, "GET", &path, Value::Null, StatusCode::OK).await;
    assert!(second.get("next").is_none());
    let actual: Vec<_> = items
        .iter()
        .chain(second["items"].as_array().unwrap())
        .map(|entry| entry["id"].as_str().unwrap())
        .collect();
    let expected:Vec<String>=sqlx::query_scalar("SELECT id::text FROM workspace_credentials WHERE workspace_id=$1 AND NOT revoked ORDER BY workspace_credentials.id")
        .bind(workspace.0).fetch_all(&app.pool).await.unwrap();
    assert_eq!(expected.len(), 101);
    assert_eq!(actual, expected);
}

#[sqlx::test(migrations = "../auth/migrations")]
async fn the_console_shows_a_working_key_once(pool: PgPool) {
    let restricted = App::new(
        assets(),
        Auth::new(pool.clone(), None, Arc::new(RestrictedWorkspaces)),
        pool.clone(),
    );
    let app = app(pool);
    let world = app.peopled("Keys").await;
    let keys = ws(world.workspace_id, "/api-keys");
    let owner = Some(world.owner_cookie.as_str());
    let member = Some(world.member_cookie.as_str());
    let hidden = |body: &str, name: &str| {
        between(body, &format!(r#"name="{name}" value=""#), "\"").to_owned()
    };

    let dashboard = app.get(&ws(world.workspace_id, ""), member).await;
    assert_eq!(dashboard.status, StatusCode::OK);
    assert!(!dashboard.body.contains(&keys));
    assert_eq!(app.get(&keys, member).await.status, StatusCode::NOT_FOUND);

    let panel = format!("{keys}?create=key");
    let form = app.get(&panel, owner).await;
    let key = hidden(&form.body, "key");
    let issue = format!("intent=issue&key={key}");
    assert_eq!(
        app.post(&panel, member, &issue).await.status,
        StatusCode::NOT_FOUND
    );
    let held = restricted.post(&panel, owner, &issue).await;
    assert!(held.body.contains("read-only until activated"));
    let shown = app.post(&panel, owner, &issue).await;
    assert_eq!(shown.status, StatusCode::OK, "{}", shown.body);
    assert_eq!(shown.cache_control(), Some(NO_STORE));
    let secret = between(&shown.body, "id=\"key-secret\"", "</textarea>");
    let secret = secret.split('>').next_back().unwrap().trim().to_owned();
    assert!(secret.starts_with("tmp_"));
    assert!(start_tag(&shown.body, r#"id="key-id""#).contains(&format!(r#"value="{key}""#)));
    assert!(shown.location().is_none());
    for address in shown
        .body
        .split("href=\"")
        .skip(1)
        .chain(shown.body.split("action=\"").skip(1))
    {
        assert!(!address.split('"').next().unwrap().contains(&secret));
    }
    // The request shown is one the key can make as it is.
    let request = between(&shown.body, "curl ", "</textarea>");
    let path = between(request, BASE, " ");
    assert!(request.contains(&secret));
    let answer = call(&app, &secret, "GET", path, Value::Null, StatusCode::OK).await;
    assert_eq!(answer, json!({"id":world.workspace_id,"name":"Keys"}));
    let again = app.post(&panel, owner, &issue).await;
    assert!(again.body.contains("shown only once") && !again.body.contains("tmp_"));
    assert!(
        again
            .body
            .contains(&format!("Key {key} has already been issued or revoked"))
    );
    let page = app.get(&keys, owner).await;
    assert!(page.body.contains(&key) && !page.body.contains("tmp_"));

    let beyond = app.get(&format!("{keys}?after={key}"), owner).await;
    assert!(
        beyond.body.contains("No more live keys.") && beyond.body.contains("First page of keys")
    );
    assert!(!beyond.body.contains("No live keys."));

    // A restriction never keeps a key alive.
    let revoke = format!("intent=revoke&key={key}");
    assert_eq!(
        app.post(&keys, member, &revoke).await.status,
        StatusCode::NOT_FOUND
    );
    let read_only = restricted.get(&keys, owner).await;
    assert_eq!(read_only.status, StatusCode::OK);
    assert!(read_only.body.contains(&key) && !read_only.body.contains(&secret));
    for _ in 0..2 {
        let reply = restricted.post(&keys, owner, &revoke).await;
        assert_flashed_to(&reply, &keys, "Key revoked.");
    }
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM audit_events WHERE action='credential.revoked'")
            .fetch_one(&app.pool)
            .await
            .unwrap();
    assert_eq!(count, 1);
    call(
        &app,
        &secret,
        "GET",
        path,
        Value::Null,
        StatusCode::UNAUTHORIZED,
    )
    .await;
    assert!(app.get(&keys, owner).await.body.contains("No live keys."));
}
