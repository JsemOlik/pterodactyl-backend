use app::models::{SshKey, User};
use laravel::testing::prelude::*;

const ED25519: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAILMEiC0c0aF6tmfJRMqJiF7RCM/jOEW4x65VGrKQ8589 laptop";
const ED25519_FINGERPRINT: &str = "SHA256:MPJh6bFhvy3b+YDzbP5z82SMFykH7dA+IqyEIWPYgEg";
const RSA_2048: &str = "ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAABAQC4c0OUHbv9ePhIEKT/1YUd4V1pZS2bKZuZxICyC78V1hm3LGXIgZZmYjrZWrNDORCbyEObQSv1g8gaBm9f3j10LShObh9MCXEdHfrLbzTr3dOnVuFhrux25jshtRJas5pi6RY2aYMPkulLv4lfK8kY/ua4X6aUYLoHJpxeXXrQAYNzrNveIf7SRZ0jYAPiW7W9KsbluEayHiNw2CD+kAwnIckqZNsnW2o+Hvpn/rugWViqc7H4pkPej9juky25fwXzRBv40+eHzj4GNLkwzFzt5tzA9lWMf9GzJqvyG6FZlmS/6K2ZPY98PfADZh3C55soEzy6AVJfV0PJkeano9vz work";
const RSA_2048_FINGERPRINT: &str = "SHA256:eaVcXXJwB7dDG7JQ9w1ppBF2ppDz65zhaRS+T0BAl5I";
const RSA_1024: &str = "ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAAAgQCihndd1KdS78kxhfEUp3OwapPFLzp8Pc/9YfIUqCLJmJ1L+o+8MGqFTh3RIOaupS4xQn5LS2ktDjB5cL15vahTfwD/BdQiub6pGQfUHiYYjcoFoOl5jkj8UovFqFXAUmLtnr7wgxnXqUNxNQmRDNuhhF82Z3apZ0SAPNydeo4o0Q==";
const ECDSA: &str = "ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBPTaddjFrrTj7fIjcDxWfbuTMLEPt993NDaUUSrRvJ4Krgw3SSWjwyF4JSDPOOoKs9q88Lyb+Etqk4MFV+++V5s=";

#[laravel::test]
async fn users_can_add_an_ssh_key(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;

    app.post("/api/v1/account/ssh-keys")
        .acting_as(&user)
        .json(json!({ "name": "Laptop", "public_key": format!("  {ED25519}\n") }))
        .await
        .assert_created()
        .assert_json_path("name", json!("Laptop"))
        .assert_json_path("fingerprint", json!(ED25519_FINGERPRINT))
        .assert_json_path("public_key", json!(ED25519.trim_end_matches(" laptop")));

    app.get("/api/v1/account/ssh-keys")
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_json_path("0.fingerprint", json!(ED25519_FINGERPRINT));

    app.get("/api/v1/account/activity")
        .acting_as(&user)
        .await
        .assert_json_path("data.0.event", json!("user:ssh-key.create"));

    Ok(())
}

#[laravel::test]
async fn rsa_and_ecdsa_keys_are_accepted(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;

    app.post("/api/v1/account/ssh-keys")
        .acting_as(&user)
        .json(json!({ "name": "Work", "public_key": RSA_2048 }))
        .await
        .assert_created()
        .assert_json_path("fingerprint", json!(RSA_2048_FINGERPRINT));

    app.post("/api/v1/account/ssh-keys")
        .acting_as(&user)
        .json(json!({ "name": "Yubikey", "public_key": ECDSA }))
        .await
        .assert_created();

    Ok(())
}

#[laravel::test]
async fn weak_invalid_and_duplicate_keys_are_refused(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;

    app.post("/api/v1/account/ssh-keys")
        .acting_as(&user)
        .json(json!({ "name": "Old", "public_key": RSA_1024 }))
        .await
        .assert_invalid_messages(&[("public_key", "at least 2048 bits")]);

    app.post("/api/v1/account/ssh-keys")
        .acting_as(&user)
        .json(json!({ "name": "Junk", "public_key": "ssh-ed25519 not-base64" }))
        .await
        .assert_invalid(&["public_key"]);

    app.post("/api/v1/account/ssh-keys")
        .acting_as(&user)
        .json(json!({ "name": "Laptop", "public_key": ED25519 }))
        .await
        .assert_created();
    app.post("/api/v1/account/ssh-keys")
        .acting_as(&user)
        .json(json!({ "name": "Laptop again", "public_key": ED25519 }))
        .await
        .assert_invalid_messages(&[("public_key", "already on your account")]);

    Ok(())
}

#[laravel::test]
async fn the_same_key_may_be_on_two_accounts(app: Application) -> laravel::Result<()> {
    for _ in 0..2 {
        let user = User::factory().create().await?;
        app.post("/api/v1/account/ssh-keys")
            .acting_as(&user)
            .json(json!({ "name": "Shared", "public_key": ED25519 }))
            .await
            .assert_created();
    }

    Ok(())
}

#[laravel::test]
async fn users_can_remove_only_their_own_keys(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let other = User::factory().create().await?;
    let created = app
        .post("/api/v1/account/ssh-keys")
        .acting_as(&user)
        .json(json!({ "name": "Laptop", "public_key": ED25519 }))
        .await;
    let id = created.json()["id"].as_u64().unwrap();

    app.delete(format!("/api/v1/account/ssh-keys/{id}"))
        .acting_as(&other)
        .await
        .assert_not_found();

    app.delete(format!("/api/v1/account/ssh-keys/{id}"))
        .acting_as(&user)
        .await
        .assert_no_content();

    assert_eq!(SshKey::query().count().await?, 0);

    Ok(())
}
