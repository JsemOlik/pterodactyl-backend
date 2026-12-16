use laravel::testing::prelude::*;

#[laravel::test]
async fn every_spa_route_is_documented(app: Application) {
    let document = app::openapi::document();

    let undocumented: Vec<String> = app
        .routes()
        .iter()
        .filter(|route| route.uri.starts_with("/api/v1/"))
        .flat_map(|route| {
            route
                .methods
                .iter()
                .map(move |method| (method.to_lowercase(), &route.uri))
        })
        .filter(|(method, _)| method != "head")
        .filter(|(method, uri)| {
            let item = document.paths.paths.get(uri.as_str());
            let operation = item.and_then(|item| match method.as_str() {
                "get" => item.get.as_ref(),
                "post" => item.post.as_ref(),
                "put" => item.put.as_ref(),
                "patch" => item.patch.as_ref(),
                "delete" => item.delete.as_ref(),
                _ => None,
            });
            operation.is_none()
        })
        .map(|(method, uri)| format!("{} {uri}", method.to_uppercase()))
        .collect();

    assert!(
        undocumented.is_empty(),
        "routes missing from the OpenAPI document: {undocumented:?}"
    );
}

#[laravel::test]
async fn the_document_is_served(app: Application) {
    app.get("/api/v1/openapi.json")
        .await
        .assert_ok()
        .assert_json_path("info.title", json!("Pterodactyl Panel API"));
}

#[laravel::test]
async fn every_operation_has_a_unique_id(_app: Application) {
    let document = serde_json::to_value(app::openapi::document()).unwrap();
    let mut ids = Vec::new();
    for (path, item) in document["paths"].as_object().unwrap() {
        for (method, operation) in item.as_object().unwrap() {
            let id = operation["operationId"].as_str();
            assert!(id.is_some(), "{method} {path} has no operationId");
            ids.push(id.unwrap().to_owned());
        }
    }

    let count = ids.len();
    ids.sort();
    ids.dedup();
    assert_eq!(
        ids.len(),
        count,
        "operationIds must be unique, since the SPA's client is named after them"
    );
}

#[test]
fn every_schema_reference_resolves() {
    let document = serde_json::to_value(app::openapi::document()).unwrap();
    let schemas = &document["components"]["schemas"];

    let mut dangling = Vec::new();
    collect_dangling(&document, schemas, &mut dangling);
    dangling.sort();
    dangling.dedup();

    assert!(
        dangling.is_empty(),
        "schemas referenced but never defined: {dangling:?}"
    );
}

fn collect_dangling(value: &serde_json::Value, schemas: &serde_json::Value, dangling: &mut Vec<String>) {
    match value {
        serde_json::Value::Object(map) => {
            if let Some(name) = map
                .get("$ref")
                .and_then(|reference| reference.as_str())
                .and_then(|reference| reference.strip_prefix("#/components/schemas/"))
                && schemas.get(name).is_none()
            {
                dangling.push(name.to_owned());
            }
            map.values()
                .for_each(|value| collect_dangling(value, schemas, dangling));
        }
        serde_json::Value::Array(items) => items
            .iter()
            .for_each(|value| collect_dangling(value, schemas, dangling)),
        _ => {}
    }
}
