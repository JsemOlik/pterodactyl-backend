use app::models::{Allocation, Backup, BackupDisk, Node, Server, User};
use laravel::http::Method;
use laravel::http::client;
use laravel::model::create;
use laravel::testing::prelude::*;
use laravel::time::Timestamp;

fn s3() -> Application {
    app::testing::configure()
        .with_envs([
            ("APP_BACKUP_DRIVER", "s3"),
            ("AWS_BACKUPS_BUCKET", "backups"),
            ("AWS_DEFAULT_REGION", "eu-central-1"),
            ("AWS_ACCESS_KEY_ID", "key"),
            ("AWS_SECRET_ACCESS_KEY", "secret"),
            ("AWS_ENDPOINT", "https://s3.example.test"),
            ("BACKUP_MAX_PART_SIZE", "100"),
        ])
        .create()
}

fn s3_without_a_bucket() -> Application {
    app::testing::configure().with_env("APP_BACKUP_DRIVER", "s3").create()
}

struct Setup {
    owner: User,
    node: Node,
    server: Server,
}

async fn setup() -> laravel::Result<Setup> {
    let owner = User::factory().create().await?;
    let node = create!(Node::factory() { fqdn: "node.example.com", daemon_listen: 8080 }).await?;
    let allocation = create!(Allocation::factory() { node: &node }).await?;
    let server = create!(Server::factory() {
        node: &node,
        allocation: &allocation,
        owner: &owner,
        backup_limit: 3,
    })
    .await?;

    Ok(Setup { owner, node, server })
}

fn url(server: &Server, path: &str) -> String {
    format!("/api/v1/servers/{}/backups{path}", server.uuid)
}

fn wings_token(node: &Node) -> String {
    format!("{}.{}", node.daemon_token_id, node.daemon_token.as_str())
}

fn object(setup: &Setup, backup: &Backup) -> String {
    format!(
        "https://backups.s3.example.test/{}/{}.tar.gz?",
        setup.server.uuid, backup.uuid
    )
}

async fn s3_backup(setup: &Setup, pending: bool) -> laravel::Result<Backup> {
    if pending {
        create!(Backup::factory() {
            server: &setup.server,
            disk: BackupDisk::S3,
            completed_at: None::<Timestamp>,
            is_successful: false,
            upload_id: Some("upload-1".to_owned()),
        })
        .await
    } else {
        create!(Backup::factory() { server: &setup.server, disk: BackupDisk::S3 }).await
    }
}

#[laravel::test(app = s3)]
async fn wings_uploads_to_the_bucket_in_parts(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let http = client::fake()
        .with("*/backup", 204)
        .with(
            "*&uploads=&*",
            client::response()
                .body("<InitiateMultipartUploadResult><UploadId>upload-1</UploadId></InitiateMultipartUploadResult>"),
        )
        .with("*&uploadId=upload-1&*", 200);

    let created = app
        .post(url(&setup.server, ""))
        .acting_as(&setup.owner)
        .json(json!({ "name": "Nightly" }))
        .await
        .assert_status(201)
        .json();
    assert_eq!(created["disk"], "s3");
    let uuid = created["uuid"].as_str().unwrap().to_owned();
    http.assert_sent(|request| {
        request.url().ends_with("/backup")
            && request
                .json::<serde_json::Value>()
                .ok()
                .map(|body| body["adapter"].clone())
                == Some(json!("s3"))
    });

    // 250 bytes in 100-byte parts.
    let upload = app
        .get(format!("/api/remote/backups/{uuid}?size=250"))
        .token(wings_token(&setup.node))
        .await
        .assert_ok()
        .json();
    assert_eq!(upload["part_size"], 100);
    let parts = upload["parts"].as_array().unwrap();
    assert_eq!(parts.len(), 3);
    let key = format!("https://backups.s3.example.test/{}/{uuid}.tar.gz?", setup.server.uuid);
    for (index, part) in parts.iter().enumerate() {
        let part = part.as_str().unwrap();
        assert!(part.starts_with(&key));
        assert!(part.contains(&format!("&partNumber={}&uploadId=upload-1&", index + 1)));
        assert!(part.contains("X-Amz-Credential=key%2F") && part.contains("%2Feu-central-1%2Fs3%2Faws4_request"));
        assert!(part.contains("X-Amz-Expires=3600"));
    }
    http.assert_sent(|request| {
        request.method() == Method::POST
            && request.url().starts_with(&key)
            && request.url().contains("&uploads=&")
            && request.has_header("content-type", "application/x-gzip")
            && request.url().contains("X-Amz-SignedHeaders=content-type%3Bhost")
    });
    let backup = Backup::first_where(Backup::uuid.eq(uuid.parse::<laravel::str::Uuid>().unwrap()))
        .await?
        .unwrap();
    assert_eq!(backup.upload_id.as_deref(), Some("upload-1"));

    // Parts can arrive in any order; S3 wants them sorted.
    app.post(format!("/api/remote/backups/{uuid}"))
        .token(wings_token(&setup.node))
        .json(json!({
            "successful": true, "checksum": "abc", "checksum_type": "sha1", "size": 250,
            "parts": [
                { "etag": "\"b\"", "part_number": 2 },
                { "etag": "\"a\"", "part_number": 1 },
                { "etag": "\"c\"", "part_number": 3 },
            ],
        }))
        .await
        .assert_no_content();
    http.assert_sent(|request| {
        request.method() == Method::POST
            && request.url().contains("&uploadId=upload-1&")
            && request.body()
                == b"<CompleteMultipartUpload>\
                     <Part><ETag>&quot;a&quot;</ETag><PartNumber>1</PartNumber></Part>\
                     <Part><ETag>&quot;b&quot;</ETag><PartNumber>2</PartNumber></Part>\
                     <Part><ETag>&quot;c&quot;</ETag><PartNumber>3</PartNumber></Part>\
                     </CompleteMultipartUpload>"
    });
    assert!(Backup::find_or_fail(backup.id).await?.is_complete());

    Ok(())
}

#[laravel::test(app = s3)]
async fn a_failed_upload_is_thrown_away(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let http = client::fake().with("*", 204);
    let backup = s3_backup(&setup, true).await?;

    app.post(format!("/api/remote/backups/{}", backup.uuid))
        .token(wings_token(&setup.node))
        .json(json!({ "successful": false }))
        .await
        .assert_no_content();
    http.assert_sent(|request| {
        request.method() == Method::DELETE
            && request.url().starts_with(&object(&setup, &backup))
            && request.url().contains("&uploadId=upload-1&")
    });
    assert!(Backup::find_or_fail(backup.id).await?.is_failed());

    Ok(())
}

#[laravel::test(app = s3)]
async fn a_backup_s3_wont_finish_fails(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    // S3 can say 200 and put the error in the body.
    let _http = client::fake().with("*", client::response().body("<Error><Code>InvalidPart</Code></Error>"));
    let backup = s3_backup(&setup, true).await?;

    let response = app
        .post(format!("/api/remote/backups/{}", backup.uuid))
        .token(wings_token(&setup.node))
        .json(json!({
            "successful": true, "checksum": "abc", "checksum_type": "sha1", "size": 10,
            "parts": [{ "etag": "\"a\"", "part_number": 1 }],
        }))
        .await;
    response.assert_status(502);
    assert!(response.text().contains("InvalidPart"));
    let backup = Backup::find_or_fail(backup.id).await?;
    assert!(backup.is_failed());
    assert_eq!(backup.checksum, None);

    Ok(())
}

#[laravel::test(app = s3)]
async fn upload_urls_are_only_for_unfinished_s3_backups(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let _http = client::fake().prevent_stray_requests();
    let finished = s3_backup(&setup, false).await?;
    let on_wings = create!(Backup::factory() {
        server: &setup.server,
        completed_at: None::<Timestamp>,
        is_successful: false,
    })
    .await?;
    let pending = s3_backup(&setup, true).await?;

    for backup in [&finished, &on_wings] {
        app.get(format!("/api/remote/backups/{}?size=10", backup.uuid))
            .token(wings_token(&setup.node))
            .await
            .assert_status(409);
    }
    // 10,001 parts of 100 bytes.
    app.get(format!("/api/remote/backups/{}?size=1000001", pending.uuid))
        .token(wings_token(&setup.node))
        .await
        .assert_invalid(&["size"]);

    Ok(())
}

#[laravel::test(app = s3)]
async fn downloads_and_restores_use_presigned_bucket_urls(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let http = client::fake().with("*/restore", 204);
    let backup = s3_backup(&setup, false).await?;

    let download = app
        .get(url(&setup.server, &format!("/{}/download", backup.uuid)))
        .acting_as(&setup.owner)
        .await
        .assert_ok()
        .json();
    let download = download["url"].as_str().unwrap();
    assert!(download.starts_with(&object(&setup, &backup)));
    assert!(download.contains("X-Amz-Expires=300&") && download.contains("X-Amz-Signature="));

    app.post(url(&setup.server, &format!("/{}/restore", backup.uuid)))
        .acting_as(&setup.owner)
        .json(json!({ "truncate": false }))
        .await
        .assert_no_content();
    http.assert_sent(|request| {
        let body = request.json::<serde_json::Value>().unwrap_or_default();
        body["adapter"] == "s3"
            && body["download_url"]
                .as_str()
                .is_some_and(|url| url.starts_with(&object(&setup, &backup)) && url.contains("X-Amz-Expires=900&"))
    });

    Ok(())
}

#[laravel::test(app = s3)]
async fn deleting_removes_the_object_from_the_bucket(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    // Already gone from the bucket is fine.
    let http = client::fake().with("*", 404);
    let backup = s3_backup(&setup, false).await?;

    app.delete(url(&setup.server, &format!("/{}", backup.uuid)))
        .acting_as(&setup.owner)
        .await
        .assert_no_content();
    http.assert_sent(|request| {
        request.method() == Method::DELETE
            && request.url().starts_with(&object(&setup, &backup))
            && !request.url().contains("uploadId")
    });
    http.assert_sent_count(1);
    assert!(Backup::find(backup.id).await?.is_none());

    Ok(())
}

#[laravel::test(app = s3_without_a_bucket)]
async fn s3_backups_need_a_bucket(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let http = client::fake();

    app.post(url(&setup.server, ""))
        .acting_as(&setup.owner)
        .json(json!({}))
        .await
        .assert_status(503);
    http.assert_nothing_sent();
    assert_eq!(Backup::query().count().await?, 0);

    Ok(())
}
