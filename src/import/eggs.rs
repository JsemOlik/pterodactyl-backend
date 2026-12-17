//! Tags (1.11's nests), eggs with their inheritance flattened, egg variables and egg mounts.

use std::collections::{HashMap, HashSet};

use laravel::db::{self, Json};
use laravel::model::row;
use laravel::time::Timestamp;

use super::nodes::Pivot;
use super::users::parse_uuid;
use super::{Report, Source, Version, chunks, json, or_now};
use crate::models::{DockerImage, Egg, EggKind, EggVariable, Tag, slugify};

/// Our slugs are at most this long.
const SLUG_LENGTH: usize = 64;

#[derive(db::FromRow)]
struct OldTag {
    id: u64,
    name: String,
    slug: String,
    color: Option<String>,
    legacy_nest_id: Option<u64>,
    created_at: Option<Timestamp>,
    updated_at: Option<Timestamp>,
}

#[derive(db::FromRow)]
struct OldEgg {
    id: u64,
    uuid: String,
    author: String,
    name: String,
    description: Option<String>,
    features: Option<String>,
    docker_images: Option<String>,
    file_denylist: Option<String>,
    update_url: Option<String>,
    config_files: Option<String>,
    config_startup: Option<String>,
    config_logs: Option<String>,
    config_stop: Option<String>,
    config_from: Option<u64>,
    startup: Option<String>,
    script_container: String,
    copy_script_from: Option<u64>,
    script_entry: String,
    script_is_privileged: bool,
    script_install: Option<String>,
    force_outgoing_ip: bool,
    created_at: Option<Timestamp>,
    updated_at: Option<Timestamp>,
}

#[derive(db::FromRow)]
struct OldVariable {
    id: u64,
    egg_id: u64,
    name: String,
    description: String,
    env_variable: String,
    default_value: String,
    user_viewable: bool,
    user_editable: bool,
    rules: Option<String>,
    sort_order: i64,
    created_at: Option<Timestamp>,
    updated_at: Option<Timestamp>,
}

pub async fn import(source: &Source, report: &mut Report) -> laravel::Result<()> {
    let egg_tags = match source.version {
        Version::V1 => nests(source, report).await?,
        Version::V2 => tags(source, report).await?,
    };
    eggs(source, report).await?;
    for chunk in chunks(egg_tags) {
        db::query!("INSERT INTO egg_tag (egg_id, tag_id) VALUES {...chunk(left, right)}")
            .insert()
            .await?;
    }
    variables(source, report).await?;

    let mounts = db::query!(
        source.connection,
        "SELECT egg_id AS `left`, mount_id AS `right` FROM egg_mount"
    )
    .select_as::<Pivot>()
    .await?;
    for chunk in chunks(mounts) {
        db::query!("INSERT INTO egg_mount (egg_id, mount_id) VALUES {...chunk(left, right)}")
            .insert()
            .await?;
    }

    Ok(())
}

/// Each of 1.11's nests becomes a tag on its eggs, as 2.x does. Returns the eggs' tags.
async fn nests(source: &Source, report: &mut Report) -> laravel::Result<Vec<Pivot>> {
    let nests = db::query!(
        source.connection,
        "SELECT id, name, name AS slug, NULL AS color, id AS legacy_nest_id, created_at, updated_at FROM nests \
         ORDER BY id"
    )
    .select_as::<OldTag>()
    .await?;
    insert_tags(nests, report).await?;

    db::query!(source.connection, "SELECT id AS `left`, nest_id AS `right` FROM eggs")
        .select_as::<Pivot>()
        .await
}

async fn tags(source: &Source, report: &mut Report) -> laravel::Result<Vec<Pivot>> {
    let tags = if source.has_column("tags", "legacy_nest_id").await? {
        db::query!(
            source.connection,
            "SELECT id, name, slug, color, legacy_nest_id, created_at, updated_at FROM tags ORDER BY id"
        )
        .select_as::<OldTag>()
        .await?
    } else {
        db::query!(
            source.connection,
            "SELECT id, name, slug, color, NULL AS legacy_nest_id, created_at, updated_at FROM tags ORDER BY id"
        )
        .select_as::<OldTag>()
        .await?
    };
    insert_tags(tags, report).await?;
    let nodes = db::query!(
        source.connection,
        "SELECT COUNT(*) FROM taggables WHERE taggable_type = 'node'"
    )
    .scalar::<i64>()
    .await?
    .unwrap_or(0);
    if nodes > 0 {
        report.note(format!(
            "{nodes} tags on nodes weren't copied: this panel tags eggs only."
        ));
    }

    db::query!(
        source.connection,
        "SELECT taggable_id AS `left`, tag_id AS `right` FROM taggables WHERE taggable_type = 'egg'"
    )
    .select_as::<Pivot>()
    .await
}

async fn insert_tags(old: Vec<OldTag>, report: &mut Report) -> laravel::Result<()> {
    let mut taken = HashSet::new();
    let rows: Vec<_> = old
        .iter()
        .map(|tag| {
            let base: String = slugify(&tag.slug).chars().take(SLUG_LENGTH - 4).collect();
            let base = if base.is_empty() {
                format!("tag-{}", tag.id)
            } else {
                base
            };
            let mut slug = base.clone();
            let mut n = 2;
            while !taken.insert(slug.clone()) {
                slug = format!("{base}-{n}");
                n += 1;
            }
            row!(Tag {
                id: tag.id,
                name: tag.name.clone(),
                slug: slug,
                color: tag.color.clone(),
                legacy_nest_id: tag.legacy_nest_id,
                created_at: or_now(tag.created_at),
                updated_at: or_now(tag.updated_at),
            })
        })
        .collect();
    for chunk in chunks(rows) {
        Tag::insert(chunk).await?;
    }
    report.count("tags", old.len());

    Ok(())
}

async fn eggs(source: &Source, report: &mut Report) -> laravel::Result<()> {
    let old = db::query!(
        source.connection,
        "SELECT id, uuid, author, name, description, features, docker_images, file_denylist, update_url, \
         config_files, config_startup, config_logs, config_stop, config_from, startup, script_container, \
         copy_script_from, script_entry, script_is_privileged, script_install, force_outgoing_ip, created_at, \
         updated_at FROM eggs ORDER BY id"
    )
    .select_as::<OldEgg>()
    .await?;
    let by_id: HashMap<u64, &OldEgg> = old.iter().map(|egg| (egg.id, egg)).collect();

    let mut rows = Vec::with_capacity(old.len());
    for egg in &old {
        let what = || format!("egg {}", egg.name);
        let config = parent(egg, &by_id, |egg| egg.config_from);
        let script = parent(egg, &by_id, |egg| egg.copy_script_from).unwrap_or(egg);
        let inherited = |field: fn(&OldEgg) -> &Option<String>| {
            field(egg)
                .clone()
                .filter(|value| !value.trim().is_empty())
                .or_else(|| config.and_then(|parent| field(parent).clone()))
        };
        let config_json = |field: fn(&OldEgg) -> &Option<String>, name: &str| -> laravel::Result<serde_json::Value> {
            match inherited(field) {
                Some(text) => json(&text, || format!("{name} of {}", what())),
                None => Ok(serde_json::json!({})),
            }
        };

        rows.push(row!(Egg {
            id: egg.id,
            uuid: parse_uuid(&egg.uuid, what)?,
            kind: EggKind::Game,
            author: egg.author.clone(),
            name: egg.name.clone(),
            description: egg.description.clone(),
            features: Json(strings(egg.features.as_deref(), || format!("features of {}", what()))?),
            docker_images: Json(docker_images(egg.docker_images.as_deref(), what)?),
            file_denylist: Json(strings(egg.file_denylist.as_deref(), || format!(
                "file denylist of {}",
                what()
            ))?),
            update_url: egg.update_url.clone(),
            startup: egg.startup.clone().unwrap_or_default(),
            config_files: config_json(|egg| &egg.config_files, "configuration files")?,
            config_startup: config_json(|egg| &egg.config_startup, "startup configuration")?,
            config_logs: config_json(|egg| &egg.config_logs, "log configuration")?,
            config_stop: inherited(|egg| &egg.config_stop),
            script_install: script.script_install.clone(),
            script_entry: script.script_entry.clone(),
            script_container: script.script_container.clone(),
            script_is_privileged: script.script_is_privileged,
            force_outgoing_ip: egg.force_outgoing_ip,
            created_at: or_now(egg.created_at),
            updated_at: or_now(egg.updated_at),
        }));
    }
    for chunk in chunks(rows) {
        Egg::insert(chunk).await?;
    }
    report.count("eggs", old.len());

    Ok(())
}

/// The egg another one takes its configuration or script from, as the PHP panel resolves it: one step, not a chain.
fn parent<'a>(egg: &OldEgg, eggs: &HashMap<u64, &'a OldEgg>, from: fn(&OldEgg) -> Option<u64>) -> Option<&'a OldEgg> {
    from(egg)
        .filter(|id| *id != egg.id)
        .and_then(|id| eggs.get(&id).copied())
}

fn strings(text: Option<&str>, what: impl FnOnce() -> String) -> laravel::Result<Vec<String>> {
    match text {
        Some(text) if !text.trim().is_empty() => Ok(json::<Option<Vec<String>>>(text, what)?.unwrap_or_default()),
        _ => Ok(Vec::new()),
    }
}

/// 1.11 stores `{"Display name": "image"}`; eggs from before names stored a list of images.
fn docker_images(text: Option<&str>, what: impl FnOnce() -> String) -> laravel::Result<Vec<DockerImage>> {
    let Some(text) = text.filter(|text| !text.trim().is_empty()) else {
        return Ok(Vec::new());
    };
    let images = match json::<serde_json::Value>(text, || format!("Docker images of {}", what()))? {
        serde_json::Value::Object(images) => images
            .into_iter()
            .filter_map(|(name, image)| {
                Some(DockerImage {
                    name,
                    image: image.as_str()?.to_owned(),
                })
            })
            .collect(),
        serde_json::Value::Array(images) => images
            .into_iter()
            .filter_map(|image| {
                let image = image.as_str()?.to_owned();
                Some(DockerImage {
                    name: image.clone(),
                    image,
                })
            })
            .collect(),
        _ => Vec::new(),
    };

    Ok(images)
}

async fn variables(source: &Source, report: &mut Report) -> laravel::Result<()> {
    // 1.11 has no sort order; variables keep their order by id there.
    let sort_order = if source.has_column("egg_variables", "sort_order").await? {
        "COALESCE(sort_order, 0)"
    } else {
        "0"
    };
    let old = source
        .connection
        .query(db::AssertSqlSafe(format!(
            "SELECT id, egg_id, name, description, env_variable, default_value, user_viewable, user_editable, \
             rules, CAST({sort_order} AS SIGNED) AS sort_order, created_at, updated_at FROM egg_variables \
             ORDER BY egg_id, id"
        )))
        .select_as::<OldVariable>()
        .await?;

    let rows: Vec<_> = old
        .iter()
        .map(|variable| {
            row!(EggVariable {
                id: variable.id,
                egg_id: variable.egg_id,
                name: variable.name.clone(),
                description: variable.description.clone(),
                env_variable: variable.env_variable.clone(),
                default_value: variable.default_value.clone(),
                user_viewable: variable.user_viewable,
                user_editable: variable.user_editable,
                rules: variable.rules.clone().unwrap_or_default(),
                sort_order: variable.sort_order as i32,
                created_at: or_now(variable.created_at),
                updated_at: or_now(variable.updated_at),
            })
        })
        .collect();
    for chunk in chunks(rows) {
        EggVariable::insert(chunk).await?;
    }
    report.count("egg variables", old.len());

    Ok(())
}
