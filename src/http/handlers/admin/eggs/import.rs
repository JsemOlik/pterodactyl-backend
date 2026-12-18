use std::collections::HashMap;

use laravel::db::{self, Json as JsonColumn};
use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::validation::invalid;

use super::{EggResource, find};
use crate::http::handlers::admin::tags::find_or_create;
use crate::models::{Egg, EggVariable};
use crate::ptdl::{self, EggFile};

fn read(body: serde_json::Value) -> laravel::Result<EggFile> {
    match ptdl::parse(body) {
        Ok(file) => Ok(file),
        Err(message) => invalid!(file => message),
    }
}

/// Create an egg from an egg file (`PTDL_v1` or `PTDL_v2`), sent as the request body.
#[utoipa::path(
    post,
    path = "/api/v1/admin/eggs/import", operation_id = "importEgg",
    tag = "admin",
    request_body(content = Object, description = "An egg file"),
    responses((status = 201, body = EggResource), (status = 422, description = "Not a valid egg file"))
)]
pub async fn store(Json(body): Json<serde_json::Value>) -> laravel::Result<(StatusCode, Json<EggResource>)> {
    let file = read(body)?;
    let id = create_egg(&file).await?;

    Ok((StatusCode::CREATED, Json(find(id).await?)))
}

/// Creates an egg, with its variables and tags, from an egg file. Returns its id.
pub(super) async fn create_egg(file: &EggFile) -> laravel::Result<u64> {
    db::transaction(async |_| {
        let egg = create!(Egg {
            uuid: laravel::str::uuid(),
            kind: if crate::workloads::managed_engine(&file.features).is_some() {
                crate::models::EggKind::Database
            } else {
                crate::models::EggKind::Game
            },
            name: &file.name,
            author: &file.author,
            description: file.description.clone(),
            features: JsonColumn(file.features.clone()),
            docker_images: JsonColumn(file.docker_images.clone()),
            file_denylist: JsonColumn(file.file_denylist.clone()),
            update_url: file.update_url.clone(),
            startup: &file.startup,
            config_files: file.config_files.clone(),
            config_startup: file.config_startup.clone(),
            config_logs: file.config_logs.clone(),
            config_stop: file.config_stop.clone(),
            script_install: file.script_install.clone(),
            script_entry: &file.script_entry,
            script_container: &file.script_container,
        })
        .await?;
        save_variables(&egg, file).await?;
        save_tags(&egg, file).await?;

        Ok(egg.id)
    })
    .await
}

/// Replace an egg's settings with an egg file's. Variables are matched by name, so servers keep the values they
/// set; variables the file no longer has are deleted. Tags are replaced when the file lists them.
#[utoipa::path(
    put,
    path = "/api/v1/admin/eggs/{egg}/import", operation_id = "updateEggFromImport",
    tag = "admin",
    params(("egg" = u64, Path)),
    request_body(content = Object, description = "An egg file"),
    responses((status = 200, body = EggResource), (status = 404), (status = 422, description = "Not a valid egg file"))
)]
pub async fn update(egg: Egg, Json(body): Json<serde_json::Value>) -> laravel::Result<Json<EggResource>> {
    let file = read(body)?;

    db::transaction(async |_| {
        let mut egg = egg.clone();
        let kind = if crate::workloads::managed_engine(&file.features).is_some() {
            crate::models::EggKind::Database
        } else {
            egg.kind
        };
        update!(egg {
            kind,
            name: &file.name,
            author: &file.author,
            description: file.description.clone(),
            features: JsonColumn(file.features.clone()),
            docker_images: JsonColumn(file.docker_images.clone()),
            file_denylist: JsonColumn(file.file_denylist.clone()),
            update_url: file.update_url.clone(),
            startup: &file.startup,
            config_files: file.config_files.clone(),
            config_startup: file.config_startup.clone(),
            config_logs: file.config_logs.clone(),
            config_stop: file.config_stop.clone(),
            script_install: file.script_install.clone(),
            script_entry: &file.script_entry,
            script_container: &file.script_container,
        })
        .await?;
        save_variables(&egg, &file).await?;
        save_tags(&egg, &file).await?;

        Ok(())
    })
    .await?;

    Ok(Json(find(egg.id).await?))
}

/// Makes the egg's variables match the file's, keeping the rows (and so servers' values) of ones it already has.
async fn save_variables(egg: &Egg, file: &EggFile) -> laravel::Result<()> {
    let existing: HashMap<String, EggVariable> = EggVariable::query()
        .filter(EggVariable::egg_id.eq(egg.id))
        .get()
        .await?
        .into_iter()
        .map(|variable| (variable.env_variable.clone(), variable))
        .collect();

    let mut kept = Vec::new();
    for (position, variable) in file.variables.iter().enumerate() {
        let sort_order = i32::try_from(position).unwrap_or(i32::MAX);
        match existing.get(&variable.env_variable) {
            Some(current) => {
                let mut current = current.clone();
                update!(current {
                    name: &variable.name,
                    description: &variable.description,
                    default_value: &variable.default_value,
                    user_viewable: variable.user_viewable,
                    user_editable: variable.user_editable,
                    rules: &variable.rules,
                    sort_order,
                })
                .await?;
                kept.push(current.id);
            }
            None => {
                let created = create!(EggVariable {
                    egg_id: egg.id,
                    name: &variable.name,
                    description: &variable.description,
                    env_variable: &variable.env_variable,
                    default_value: &variable.default_value,
                    user_viewable: variable.user_viewable,
                    user_editable: variable.user_editable,
                    rules: &variable.rules,
                    sort_order,
                })
                .await?;
                kept.push(created.id);
            }
        }
    }

    EggVariable::query()
        .filter(EggVariable::egg_id.eq(egg.id) & EggVariable::id.is_not_in(kept))
        .delete()
        .await?;

    Ok(())
}

async fn save_tags(egg: &Egg, file: &EggFile) -> laravel::Result<()> {
    if let Some(slugs) = &file.tags {
        let tags = find_or_create(slugs).await?;
        egg.tags()
            .sync(tags.iter().map(|tag| tag.id).collect::<Vec<_>>())
            .await?;
    }

    Ok(())
}
