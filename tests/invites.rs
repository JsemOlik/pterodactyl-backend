use app::models::{ActivityLog, Allocation, Node, Server, ServerInvite, Subuser, User};
use app::permissions::Permission;
use laravel::db::Json;
use laravel::model::{create, update};
use laravel::queue;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;

struct Setup {
    owner: User,
    server: Server,
}

async fn setup() -> laravel::Result<Setup> {
    let owner = create!(User::factory() { username: "olivia" }).await?;
    let node = Node::factory().create().await?;
    let allocation = create!(Allocation::factory() { node: &node }).await?;
    let server =
        create!(Server::factory() { node: &node, allocation: &allocation, owner: &owner, name: "Survival" }).await?;

    Ok(Setup { owner, server })
}

async fn subuser(server: &Server, user: &User, permissions: &[Permission]) -> laravel::Result<Subuser> {
    create!(Subuser {
        user_id: user.id,
        server_id: server.id,
        permissions: Json(permissions.to_vec()),
    })
    .await
}

fn url(server: &Server, path: &str) -> String {
    format!("/api/v1/servers/{}/invites{path}", server.short_id)
}

/// Makes a link and returns where its API is.
async fn invite(app: &Application, server: &Server, user: &User, max_uses: i32) -> String {
    let created = app
        .post(url(server, ""))
        .acting_as(user)
        .json(json!({ "permissions": ["file.read", "control.console"], "max_uses": max_uses, "expires_in_minutes": 168 * 60 }))
        .await
        .assert_created()
        .json();
    let token = created["url"]
        .as_str()
        .unwrap()
        .split("/invite/")
        .nth(1)
        .unwrap()
        .to_owned();

    format!("/api/v1/invites/{token}")
}

fn account(name: &str) -> serde_json::Value {
    json!({
        "username": name, "email": format!("{name}@example.com"),
        "password": "a-long-password", "password_confirmation": "a-long-password",
    })
}

async fn access(server: &Server, user: &User) -> laravel::Result<Option<Vec<Permission>>> {
    let subuser = Subuser::first_where(Subuser::server_id.eq(server.id) & Subuser::user_id.eq(user.id)).await?;

    Ok(subuser.map(|subuser| subuser.permissions.0))
}

#[laravel::test]
async fn people_with_an_account_join(app: Application) -> laravel::Result<()> {
    let Setup { owner, server } = setup().await?;
    let friend = User::factory().create().await?;
    let link = invite(&app, &server, &owner, 1).await;

    app.get(&link)
        .await
        .assert_ok()
        .assert_json_path("server_name", json!("Survival"))
        .assert_json_path("invited_by", json!("olivia"));
    app.post(format!("{link}/accept")).await.assert_unauthorized();

    // The owner opening their own link doesn't use it up.
    app.post(format!("{link}/accept")).acting_as(&owner).await.assert_ok();
    assert_eq!(access(&server, &owner).await?, None);

    app.post(format!("{link}/accept"))
        .acting_as(&friend)
        .await
        .assert_ok()
        .assert_json_path("server", json!(server.short_id));
    assert_eq!(
        access(&server, &friend).await?.unwrap(),
        [
            Permission::WebsocketConnect,
            Permission::FileRead,
            Permission::ControlConsole
        ]
    );
    let entry = ActivityLog::query()
        .order_by(ActivityLog::id.desc())
        .first()
        .await?
        .unwrap();
    assert_eq!(entry.event, "server:invite.accept");
    assert_eq!(entry.actor_id, Some(friend.id));

    // It was for one person.
    let other = User::factory().create().await?;
    app.post(format!("{link}/accept"))
        .acting_as(&other)
        .await
        .assert_not_found();
    app.get(&link).await.assert_not_found();
    assert_eq!(access(&server, &other).await?, None);

    Ok(())
}

#[laravel::test]
async fn people_without_an_account_make_one(app: Application) -> laravel::Result<()> {
    let Setup { owner, server } = setup().await?;
    let link = invite(&app, &server, &owner, 2).await;

    let joined = app
        .post(format!("{link}/account"))
        .json(account("steve"))
        .await
        .assert_created()
        .json();
    assert_eq!(joined["account"]["username"], "steve");
    let steve = User::find_by_login("steve").await?.unwrap();
    assert!(!steve.root_admin);
    assert!(access(&server, &steve).await?.is_some());

    // They can sign in with it later.
    app.post("/api/v1/auth/login")
        .json(json!({ "user": "steve", "password": "a-long-password" }))
        .await
        .assert_ok();

    Ok(())
}

#[laravel::test]
async fn accounts_need_a_link_that_works(app: Application) -> laravel::Result<()> {
    let Setup { owner, server } = setup().await?;
    let link = invite(&app, &server, &owner, 1).await;

    // Taken names only show to people who have a link.
    app.post(format!("{link}/account"))
        .json(account("olivia"))
        .await
        .assert_invalid(&["username"]);
    app.post("/api/v1/invites/nope/account")
        .json(account("olivia"))
        .await
        .assert_not_found();

    // Someone who's signed in already has an account.
    app.post(format!("{link}/account"))
        .acting_as(&owner)
        .json(account("second"))
        .await
        .assert_conflict();

    app.travel(169.hours());
    app.post(format!("{link}/account"))
        .json(account("late"))
        .await
        .assert_not_found();
    assert!(User::find_by_login("late").await?.is_none());

    ServerInvite::prune().await?;
    assert_eq!(ServerInvite::query().count().await?, 0);

    Ok(())
}

#[laravel::test]
async fn links_are_listed_and_deleted(app: Application) -> laravel::Result<()> {
    let Setup { owner, server } = setup().await?;
    let link = invite(&app, &server, &owner, 5).await;
    let list = app.get(url(&server, "")).acting_as(&owner).await;
    list.assert_ok()
        .assert_json_path("0.created_by", json!("olivia"))
        .assert_json_path("0.uses", json!(0))
        .assert_json_path("0.max_uses", json!(5));
    let id = list.json()[0]["id"].clone();

    // Not through another server.
    let other = create!(Server::factory() { owner: &owner }).await?;
    app.delete(url(&other, &format!("/{id}")))
        .acting_as(&owner)
        .await
        .assert_not_found();

    app.delete(url(&server, &format!("/{id}")))
        .acting_as(&owner)
        .await
        .assert_no_content();
    app.get(&link).await.assert_not_found();

    for (max_uses, minutes, field) in [
        (0, 60, "max_uses"),
        (1001, 60, "max_uses"),
        (1, 0, "expires_in_minutes"),
        (1, 525_601, "expires_in_minutes"),
    ] {
        app.post(url(&server, ""))
            .acting_as(&owner)
            .json(json!({ "permissions": ["file.read"], "max_uses": max_uses, "expires_in_minutes": minutes }))
            .await
            .assert_invalid(&[field]);
    }

    // One for a big community, for ten minutes.
    app.post(url(&server, ""))
        .acting_as(&owner)
        .json(json!({ "permissions": ["file.read"], "max_uses": 1000, "expires_in_minutes": 10 }))
        .await
        .assert_created();
    app.travel(11.minutes());
    let list = app.get(url(&server, "")).acting_as(&owner).await.assert_ok().json();
    assert_eq!(list, json!([]));

    Ok(())
}

#[laravel::test]
async fn links_never_give_more_than_their_maker_has(app: Application) -> laravel::Result<()> {
    let Setup { owner, server } = setup().await?;
    let manager = User::factory().create().await?;
    let mut held = subuser(
        &server,
        &manager,
        &[Permission::UserCreate, Permission::FileRead, Permission::ControlConsole],
    )
    .await?;

    app.post(url(&server, ""))
        .acting_as(&manager)
        .json(json!({ "permissions": ["file.delete"], "max_uses": 1, "expires_in_minutes": 1440 }))
        .await
        .assert_forbidden();

    // What they lose, the link loses.
    let link = invite(&app, &server, &manager, 5).await;
    update!(held {
        permissions: Json(vec![Permission::UserCreate, Permission::FileRead])
    })
    .await?;
    let friend = User::factory().create().await?;
    app.post(format!("{link}/accept")).acting_as(&friend).await.assert_ok();
    assert_eq!(
        access(&server, &friend).await?.unwrap(),
        [Permission::WebsocketConnect, Permission::FileRead]
    );

    // People who can't add others can't make, see or use links for it.
    app.get(url(&server, "")).acting_as(&friend).await.assert_forbidden();

    // And their links go with them.
    let _queue = queue::fake();
    app.delete(format!("/api/v1/servers/{}/users/{}", server.short_id, manager.uuid))
        .acting_as(&owner)
        .await
        .assert_no_content();
    app.get(&link).await.assert_not_found();
    app.post(format!("{link}/accept"))
        .acting_as(&manager)
        .await
        .assert_not_found();

    Ok(())
}
