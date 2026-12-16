use app::models::{ActivityLog, Allocation, Node, Server, User};
use jsonwebtoken::{DecodingKey, Validation, decode};
use laravel::http::Method;
use laravel::http::client;
use laravel::model::create;
use laravel::testing::prelude::*;

struct Setup {
    owner: User,
    node: Node,
    server: Server,
}

async fn setup() -> laravel::Result<Setup> {
    let owner = User::factory().create().await?;
    let node = create!(Node::factory() { name: "Frankfurt", fqdn: "node.example.com", daemon_listen: 8080 }).await?;
    let allocation = create!(Allocation::factory() { node: &node }).await?;
    let server = create!(Server::factory() { node: &node, allocation: &allocation, owner: &owner }).await?;

    Ok(Setup { owner, node, server })
}

fn url(server: &Server, path: &str) -> String {
    format!("/api/v1/servers/{}/files{path}", server.uuid)
}

fn wings(server: &Server, endpoint: &str) -> String {
    format!("/api/servers/{}/files/{endpoint}", server.uuid)
}

fn entry(name: &str, directory: bool) -> serde_json::Value {
    json!({
        "name": name,
        "created": "2026-12-16T10:00:00Z",
        "modified": "2026-12-16T10:00:00Z",
        "mode": if directory { "drwxr-xr-x" } else { "-rw-r--r--" },
        "mode_bits": if directory { "755" } else { "644" },
        "size": 12,
        "directory": directory,
        "file": !directory,
        "symlink": false,
        "mime": if directory { "inode/directory" } else { "text/plain" },
    })
}

async fn events() -> laravel::Result<Vec<(String, serde_json::Value)>> {
    Ok(ActivityLog::query()
        .order_by(ActivityLog::id)
        .get()
        .await?
        .into_iter()
        .map(|log| (log.event, log.properties))
        .collect())
}

#[laravel::test]
async fn directories_are_listed_by_wings(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let http = client::fake().with(
        "*/files/list-directory*",
        json!([entry("plugins", true), entry("eula.txt", false)]),
    );

    let list = app
        .get(format!("{}?directory=/config", url(&setup.server, "/list")))
        .acting_as(&setup.owner)
        .await
        .assert_ok()
        .json();

    assert_eq!(list[0]["name"], "plugins");
    assert_eq!(list[0]["directory"], true);
    assert_eq!(list[1]["mode_bits"], "644");
    http.assert_sent(|request| {
        request.method() == Method::GET
            && request.url().contains(&wings(&setup.server, "list-directory"))
            && request.url().ends_with("directory=%2Fconfig")
    });

    // Someone else's server isn't there at all.
    let stranger = User::factory().create().await?;
    app.get(url(&setup.server, "/list"))
        .acting_as(&stranger)
        .await
        .assert_not_found();

    Ok(())
}

#[laravel::test]
async fn files_are_read_and_written_as_they_are(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let http = client::fake()
        .with("*/files/contents*", "eula=false\n")
        .with("*/files/list-directory*", json!([entry("eula.txt", false)]))
        .with("*/files/write*", 204);

    let response = app
        .get(format!("{}?file=/eula.txt", url(&setup.server, "/contents")))
        .acting_as(&setup.owner)
        .await;
    response
        .assert_ok()
        .assert_header("content-type", "text/plain; charset=utf-8");
    assert_eq!(response.text(), "eula=false\n");

    app.post(format!("{}?file=/eula.txt", url(&setup.server, "/write")))
        .acting_as(&setup.owner)
        .header("content-type", "text/plain")
        .body("eula=true\n")
        .await
        .assert_no_content();
    http.assert_sent(|request| {
        request.method() == Method::POST
            && request.url().contains(&wings(&setup.server, "write"))
            && request.url().ends_with("file=%2Feula.txt")
            && request.body() == b"eula=true\n"
    });

    let events = events().await?;
    assert_eq!(
        events[0],
        ("server:file.read".to_owned(), json!({ "file": "/eula.txt" }))
    );
    assert_eq!(
        events[1],
        ("server:file.write".to_owned(), json!({ "file": "/eula.txt" }))
    );

    Ok(())
}

#[laravel::test]
async fn the_editor_wont_open_huge_files(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let _http = client::fake().with(
        "*/files/contents*",
        client::response()
            .header("content-length", &(5 * 1024 * 1024).to_string())
            .body("…"),
    );

    app.get(format!("{}?file=/world.zip", url(&setup.server, "/contents")))
        .acting_as(&setup.owner)
        .await
        .assert_status(413);

    Ok(())
}

#[laravel::test]
async fn wings_refusals_keep_their_message(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let _http = client::fake()
        .with(
            "*/files/list-directory*",
            client::response()
                .status(404)
                .json(json!({ "error": "The requested resource was not found on the system." })),
        )
        .with(
            "*/files/contents*",
            client::response()
                .status(400)
                .json(json!({ "error": "Cannot perform that action: file is a directory." })),
        )
        .with(
            "*/files/copy",
            client::response().status(500).json(json!({ "error": "boom" })),
        )
        .with("*/files/delete", client::failed_connection());

    app.get(format!("{}?directory=/missing", url(&setup.server, "/list")))
        .acting_as(&setup.owner)
        .await
        .assert_not_found()
        .assert_json_path("message", json!("The requested resource was not found on the system."));
    app.get(format!("{}?file=/plugins", url(&setup.server, "/contents")))
        .acting_as(&setup.owner)
        .await
        .assert_unprocessable()
        .assert_json_path("message", json!("Cannot perform that action: file is a directory."));
    app.post(url(&setup.server, "/copy"))
        .acting_as(&setup.owner)
        .json(json!({ "location": "/eula.txt" }))
        .await
        .assert_status(502)
        .assert_json_path("message", json!("Wings on Frankfurt couldn't do that: boom"));
    app.post(url(&setup.server, "/delete"))
        .acting_as(&setup.owner)
        .json(json!({ "files": ["a.log"] }))
        .await
        .assert_status(502)
        .assert_json_path("message", json!("Couldn't reach Wings on Frankfurt."));

    Ok(())
}

#[derive(serde::Deserialize)]
struct FileClaims {
    scope: String,
    user_uuid: String,
    server_uuid: String,
    unique_id: String,
    file_path: Option<String>,
    iat: i64,
    exp: i64,
}

fn claims(url: &str, node: &Node) -> FileClaims {
    let token = url.split("token=").nth(1).expect("the URL has a token");
    let validation = Validation {
        validate_aud: false,
        ..Validation::default()
    };
    let key = DecodingKey::from_secret(node.daemon_token.as_str().as_bytes()).unwrap();
    decode::<FileClaims>(token, &key, &validation).unwrap().claims
}

#[laravel::test]
async fn downloads_and_uploads_get_one_time_urls(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;

    let download = app
        .get(format!("{}?file=/logs/latest.log", url(&setup.server, "/download")))
        .acting_as(&setup.owner)
        .await
        .assert_ok()
        .json();
    let download_url = download["url"].as_str().unwrap();
    assert!(download_url.starts_with("https://node.example.com:8080/download/file?token="));
    let first = claims(download_url, &setup.node);
    assert_eq!(first.scope, "file-download");
    assert_eq!(first.file_path.as_deref(), Some("/logs/latest.log"));
    assert_eq!(first.user_uuid, setup.owner.uuid.to_string());
    assert_eq!(first.server_uuid, setup.server.uuid.to_string());
    assert_eq!(first.exp - first.iat, 899);

    // Wings takes each file token once, so every URL is a new one.
    let again = app
        .get(format!("{}?file=/logs/latest.log", url(&setup.server, "/download")))
        .acting_as(&setup.owner)
        .await
        .json();
    assert_ne!(
        claims(again["url"].as_str().unwrap(), &setup.node).unique_id,
        first.unique_id
    );

    let upload = app
        .get(url(&setup.server, "/upload"))
        .acting_as(&setup.owner)
        .await
        .assert_ok()
        .json();
    let upload_url = upload["url"].as_str().unwrap();
    assert!(upload_url.starts_with("https://node.example.com:8080/upload/file?token="));
    let upload = claims(upload_url, &setup.node);
    assert_eq!(upload.scope, "file-upload");
    assert_eq!(upload.file_path, None);

    let events = events().await?;
    assert_eq!(events.len(), 2, "downloads are logged, upload URLs aren't");
    assert_eq!(events[0].0, "server:file.download");

    Ok(())
}

#[laravel::test]
async fn file_operations_go_to_wings(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let http = client::fake()
        .with("*/files/create-directory", 204)
        .with("*/files/rename", 204)
        .with("*/files/copy", 204)
        .with("*/files/delete", 204)
        .with("*/files/compress", entry("archive-2026-12-16.tar.gz", false))
        .with("*/files/decompress", 204)
        .with("*/files/chmod", 204)
        .with("*/files/pull", 202);
    let as_owner = |method: Method, path: &str, body: serde_json::Value| {
        app.request(method, url(&setup.server, path))
            .acting_as(&setup.owner)
            .json(body)
    };

    as_owner(
        Method::POST,
        "/create-folder",
        json!({ "root": "/plugins", "name": "Essentials" }),
    )
    .await
    .assert_no_content();
    http.assert_sent(|request| {
        request.url().ends_with(&wings(&setup.server, "create-directory"))
            && request.data() == json!({ "name": "Essentials", "path": "/plugins" })
    });

    as_owner(
        Method::PUT,
        "/rename",
        json!({ "files": [{ "from": "a.txt", "to": "old/a.txt" }] }),
    )
    .await
    .assert_no_content();
    http.assert_sent(|request| {
        request.method() == Method::PUT
            && request.data() == json!({ "root": "/", "files": [{ "from": "a.txt", "to": "old/a.txt" }] })
    });

    as_owner(Method::POST, "/copy", json!({ "location": "/server.properties" }))
        .await
        .assert_no_content();

    as_owner(
        Method::POST,
        "/delete",
        json!({ "root": "/logs", "files": ["a.log", "b.log"] }),
    )
    .await
    .assert_no_content();
    http.assert_sent(|request| {
        request.url().ends_with(&wings(&setup.server, "delete"))
            && request.data() == json!({ "root": "/logs", "files": ["a.log", "b.log"] })
    });

    as_owner(Method::POST, "/compress", json!({ "files": ["world"] }))
        .await
        .assert_ok()
        .assert_json_path("name", json!("archive-2026-12-16.tar.gz"));

    as_owner(Method::POST, "/decompress", json!({ "root": "/", "file": "world.zip" }))
        .await
        .assert_no_content();

    as_owner(
        Method::POST,
        "/chmod",
        json!({ "files": [{ "file": "start.sh", "mode": "755" }] }),
    )
    .await
    .assert_no_content();
    http.assert_sent(|request| {
        request.url().ends_with(&wings(&setup.server, "chmod"))
            && request.data() == json!({ "root": "/", "files": [{ "file": "start.sh", "mode": "755" }] })
    });
    as_owner(
        Method::POST,
        "/chmod",
        json!({ "files": [{ "file": "start.sh", "mode": "rwx" }] }),
    )
    .await
    .assert_unprocessable();

    as_owner(
        Method::POST,
        "/pull",
        json!({ "url": "https://example.com/plugin.jar", "directory": "/plugins" }),
    )
    .await
    .assert_no_content();
    http.assert_sent(|request| {
        request.url().ends_with(&wings(&setup.server, "pull"))
            && request.data()
                == json!({
                    "url": "https://example.com/plugin.jar",
                    "root": "/plugins",
                    "use_header": false,
                    "foreground": false,
                })
    });
    as_owner(Method::POST, "/pull", json!({ "url": "not a url" }))
        .await
        .assert_unprocessable();

    let logged: Vec<String> = events().await?.into_iter().map(|(event, _)| event).collect();
    assert_eq!(
        logged,
        [
            "server:file.create-directory",
            "server:file.rename",
            "server:file.copy",
            "server:file.delete",
            "server:file.compress",
            "server:file.decompress",
            "server:file.chmod",
            "server:file.pull",
        ]
    );

    Ok(())
}

#[laravel::test]
async fn pulls_are_rate_limited(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let _http = client::fake().with("*/files/pull", 202);

    for _ in 0..5 {
        app.post(url(&setup.server, "/pull"))
            .acting_as(&setup.owner)
            .json(json!({ "url": "https://example.com/plugin.jar" }))
            .await
            .assert_no_content();
    }
    app.post(url(&setup.server, "/pull"))
        .acting_as(&setup.owner)
        .json(json!({ "url": "https://example.com/plugin.jar" }))
        .await
        .assert_status(429);

    Ok(())
}
