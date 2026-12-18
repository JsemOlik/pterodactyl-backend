use app::models::{Access, AdminPermissions, AdminRole, Server, User};
use laravel::db::Json;
use laravel::model::create;
use laravel::testing::prelude::*;

async fn role(name: &str, permissions: AdminPermissions) -> laravel::Result<AdminRole> {
    create!(AdminRole {
        name,
        permissions: Json(permissions),
    })
    .await
}

/// A user who isn't a root admin, with the given roles.
async fn staff(roles: &[&AdminRole]) -> laravel::Result<User> {
    let user = User::factory().create().await?;
    let ids: Vec<u64> = roles.iter().map(|role| role.id).collect();
    user.admin_roles().sync(&ids).await?;
    Ok(user)
}

#[laravel::test]
async fn root_admins_manage_roles(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;

    let created = app
        .post("/api/v1/admin/roles")
        .acting_as(&admin)
        .json(json!({
            "name": "Support", "description": "  ",
            "permissions": { "servers": "read", "users": "write", "access_servers": true }
        }))
        .await
        .assert_created()
        .assert_json_path("description", json!(null))
        .assert_json_path("permissions.servers", json!("read"))
        .assert_json_path("permissions.nodes", json!("none"))
        .assert_json_path("permissions.access_servers", json!(true))
        .assert_json_path("users_count", json!(0))
        .json();
    let id = created["id"].as_u64().unwrap();

    app.post("/api/v1/admin/roles")
        .acting_as(&admin)
        .json(json!({ "name": "Support", "permissions": {} }))
        .await
        .assert_unprocessable();
    app.put(format!("/api/v1/admin/roles/{id}"))
        .acting_as(&admin)
        .json(json!({ "name": "Helpdesk", "permissions": { "settings": "read" } }))
        .await
        .assert_ok()
        .assert_json_path("name", json!("Helpdesk"))
        .assert_json_path("permissions.servers", json!("none"));
    app.get("/api/v1/admin/roles")
        .acting_as(&admin)
        .await
        .assert_ok()
        .assert_json_path("0.name", json!("Helpdesk"));
    app.delete(format!("/api/v1/admin/roles/{id}"))
        .acting_as(&admin)
        .await
        .assert_no_content();
    assert!(AdminRole::find(id).await?.is_none());

    Ok(())
}

#[laravel::test]
async fn roles_allow_reading_or_managing_their_areas(app: Application) -> laravel::Result<()> {
    let readers = role(
        "Node watchers",
        AdminPermissions {
            nodes: Access::Read,
            ..AdminPermissions::default()
        },
    )
    .await?;
    let locations = role(
        "Location managers",
        AdminPermissions {
            locations: Access::Write,
            ..AdminPermissions::default()
        },
    )
    .await?;
    let user = staff(&[&readers, &locations]).await?;

    app.get("/api/v1/admin/nodes").acting_as(&user).await.assert_ok();
    app.post("/api/v1/admin/nodes")
        .acting_as(&user)
        .json(json!({}))
        .await
        .assert_forbidden();
    // Their roles together allow managing locations too.
    app.post("/api/v1/admin/locations")
        .acting_as(&user)
        .json(json!({ "short": "fra1" }))
        .await
        .assert_created();
    app.get("/api/v1/admin/users").acting_as(&user).await.assert_forbidden();
    app.get("/api/v1/admin/settings")
        .acting_as(&user)
        .await
        .assert_forbidden();
    // Roles and application keys stay with root admins.
    app.get("/api/v1/admin/roles").acting_as(&user).await.assert_forbidden();
    app.get("/api/v1/admin/application-keys")
        .acting_as(&user)
        .await
        .assert_forbidden();

    // Taking a role away takes effect at once.
    user.admin_roles().sync(&[locations.id]).await?;
    app.get("/api/v1/admin/nodes").acting_as(&user).await.assert_forbidden();

    Ok(())
}

#[laravel::test]
async fn the_account_shows_what_an_admin_may_do(app: Application) -> laravel::Result<()> {
    let regular = User::factory().create().await?;
    let root = User::factory().admin().create().await?;
    let support = staff(&[&role(
        "Support",
        AdminPermissions {
            servers: Access::Read,
            ..AdminPermissions::default()
        },
    )
    .await?])
    .await?;

    app.get("/api/v1/account")
        .acting_as(&regular)
        .await
        .assert_json_path("admin", json!(null));
    app.get("/api/v1/account")
        .acting_as(&root)
        .await
        .assert_json_path("admin.settings", json!("write"))
        .assert_json_path("admin.access_servers", json!(true));
    app.get("/api/v1/account")
        .acting_as(&support)
        .await
        .assert_json_path("root_admin", json!(false))
        .assert_json_path("admin.servers", json!("read"))
        .assert_json_path("admin.users", json!("none"));

    Ok(())
}

#[laravel::test]
async fn only_roles_that_allow_it_open_other_peoples_servers(app: Application) -> laravel::Result<()> {
    let server = Server::factory().create().await?;
    let viewer = staff(&[&role(
        "Viewers",
        AdminPermissions {
            servers: Access::Write,
            ..AdminPermissions::default()
        },
    )
    .await?])
    .await?;
    let support = staff(&[&role(
        "Support",
        AdminPermissions {
            access_servers: true,
            ..AdminPermissions::default()
        },
    )
    .await?])
    .await?;
    let url = format!("/api/v1/servers/{}", server.uuid);

    // Managing servers in the admin area isn't the same as opening them.
    app.get(&url).acting_as(&viewer).await.assert_not_found();
    app.get(format!("/api/v1/admin/servers/{}", server.id))
        .acting_as(&viewer)
        .await
        .assert_ok();
    app.get(&url)
        .acting_as(&support)
        .await
        .assert_ok()
        .assert_json_path("is_owner", json!(false));
    app.get("/api/v1/servers?scope=all")
        .acting_as(&support)
        .await
        .assert_json_path("total", json!(1));

    Ok(())
}

#[laravel::test]
async fn root_admins_give_out_roles(app: Application) -> laravel::Result<()> {
    let admin = User::factory().admin().create().await?;
    let support = role("Support", AdminPermissions::default()).await?;
    let user = User::factory().create().await?;

    app.put(format!("/api/v1/admin/users/{}", user.id))
        .acting_as(&admin)
        .json(json!({
            "username": user.username, "email": user.email, "name": user.name,
            "root_admin": false, "role_ids": [support.id]
        }))
        .await
        .assert_ok()
        .assert_json_path("roles.0.name", json!("Support"));
    app.get(format!("/api/v1/admin/users?search={}", user.username))
        .acting_as(&admin)
        .await
        .assert_json_path("data.0.roles.0.id", json!(support.id));

    // Leaving them out keeps them.
    app.put(format!("/api/v1/admin/users/{}", user.id))
        .acting_as(&admin)
        .json(json!({ "username": user.username, "email": user.email, "name": "Renamed", "root_admin": false }))
        .await
        .assert_ok()
        .assert_json_path("roles.0.id", json!(support.id));

    app.post("/api/v1/admin/users")
        .acting_as(&admin)
        .json(json!({
            "username": "new", "email": "new@example.com", "name": "New", "password": "a long enough password",
            "role_ids": [support.id, 9999]
        }))
        .await
        .assert_unprocessable();

    Ok(())
}

#[laravel::test]
async fn staff_who_manage_users_cannot_touch_admins(app: Application) -> laravel::Result<()> {
    let managers = role(
        "User managers",
        AdminPermissions {
            users: Access::Write,
            ..AdminPermissions::default()
        },
    )
    .await?;
    let manager = staff(&[&managers]).await?;
    let colleague = staff(&[&managers]).await?;
    let root = User::factory().admin().create().await?;
    let regular = User::factory().create().await?;
    let body = |user: &User, root_admin: bool| json!({ "username": user.username, "email": user.email, "name": "Changed", "root_admin": root_admin });

    app.put(format!("/api/v1/admin/users/{}", regular.id))
        .acting_as(&manager)
        .json(body(&regular, false))
        .await
        .assert_ok();
    // No promoting anyone, themselves included.
    app.put(format!("/api/v1/admin/users/{}", regular.id))
        .acting_as(&manager)
        .json(body(&regular, true))
        .await
        .assert_forbidden();
    let mut with_role = body(&regular, false);
    with_role["role_ids"] = json!([managers.id]);
    app.put(format!("/api/v1/admin/users/{}", regular.id))
        .acting_as(&manager)
        .json(with_role)
        .await
        .assert_forbidden();
    app.post("/api/v1/admin/users")
        .acting_as(&manager)
        .json(json!({ "username": "boss", "email": "boss@example.com", "name": "Boss", "root_admin": true }))
        .await
        .assert_forbidden();

    for target in [&root, &colleague] {
        app.put(format!("/api/v1/admin/users/{}", target.id))
            .acting_as(&manager)
            .json(body(target, target.root_admin))
            .await
            .assert_forbidden();
        app.delete(format!("/api/v1/admin/users/{}", target.id))
            .acting_as(&manager)
            .await
            .assert_forbidden();
        app.delete(format!("/api/v1/admin/users/{}/two-factor", target.id))
            .acting_as(&manager)
            .await
            .assert_forbidden();
    }
    app.delete(format!("/api/v1/admin/users/{}", regular.id))
        .acting_as(&manager)
        .await
        .assert_no_content();

    Ok(())
}
