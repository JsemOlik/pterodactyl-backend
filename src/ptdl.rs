//! Pterodactyl egg files (`PTDL_v1` and `PTDL_v2`), the format eggs are shared in.

use std::collections::HashSet;

use laravel::time::Timestamp;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::models::{DockerImage, Egg, EggVariable, RESERVED_VARIABLES, Tag};

pub const VERSION: &str = "PTDL_v2";

/// An egg read from a file, ready to save.
#[derive(Debug, Clone)]
pub struct EggFile {
    pub name: String,
    pub author: String,
    pub description: Option<String>,
    pub features: Vec<String>,
    pub docker_images: Vec<DockerImage>,
    pub file_denylist: Vec<String>,
    pub update_url: Option<String>,
    pub startup: String,
    pub config_files: Value,
    pub config_startup: Value,
    pub config_logs: Value,
    pub config_stop: Option<String>,
    pub script_install: Option<String>,
    pub script_entry: String,
    pub script_container: String,
    pub variables: Vec<VariableFile>,
    /// Tag slugs. `None` when the file predates tags, so an update keeps the egg's tags.
    pub tags: Option<Vec<String>>,
}

#[derive(Debug, Clone)]
pub struct VariableFile {
    pub name: String,
    pub description: String,
    pub env_variable: String,
    pub default_value: String,
    pub user_viewable: bool,
    pub user_editable: bool,
    pub rules: String,
}

#[derive(Deserialize)]
struct Raw {
    meta: Meta,
    name: String,
    author: String,
    description: Option<String>,
    features: Option<Vec<String>>,
    docker_images: Option<Map<String, Value>>,
    images: Option<Value>,
    image: Option<String>,
    file_denylist: Option<Value>,
    startup: Option<String>,
    config: RawConfig,
    scripts: RawScripts,
    #[serde(default)]
    variables: Vec<RawVariable>,
    tags: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct Meta {
    version: String,
    update_url: Option<String>,
}

#[derive(Deserialize)]
struct RawConfig {
    files: Option<Value>,
    startup: Option<Value>,
    logs: Option<Value>,
    stop: Option<String>,
}

#[derive(Deserialize)]
struct RawScripts {
    installation: RawInstallation,
}

#[derive(Deserialize)]
struct RawInstallation {
    script: Option<String>,
    container: String,
    entrypoint: String,
}

#[derive(Deserialize)]
struct RawVariable {
    name: String,
    description: Option<String>,
    env_variable: String,
    default_value: Option<Value>,
    user_viewable: Value,
    user_editable: Value,
    rules: Option<String>,
}

/// Reads an egg file, already parsed as JSON.
pub fn parse(value: Value) -> Result<EggFile, String> {
    let raw: Raw = serde_json::from_value(value).map_err(|error| format!("This isn't a valid egg file: {error}."))?;
    if raw.meta.version != "PTDL_v1" && raw.meta.version != VERSION {
        return Err(format!("Egg files of version {} aren't supported.", raw.meta.version));
    }

    let docker_images = docker_images(&raw)?;
    let variables = raw.variables.into_iter().map(variable).collect::<Result<Vec<_>, _>>()?;

    let file = EggFile {
        name: raw.name.trim().to_owned(),
        author: raw.author.trim().to_owned(),
        description: raw.description.filter(|description| !description.trim().is_empty()),
        features: raw.features.unwrap_or_default(),
        docker_images,
        file_denylist: string_list(raw.file_denylist, "file_denylist")?,
        update_url: raw.meta.update_url.filter(|url| !url.is_empty()),
        startup: raw.startup.unwrap_or_default(),
        config_files: object(raw.config.files, "config.files")?,
        config_startup: object(raw.config.startup, "config.startup")?,
        config_logs: object(raw.config.logs, "config.logs")?,
        config_stop: raw.config.stop.filter(|stop| !stop.is_empty()),
        script_install: raw.scripts.installation.script.filter(|script| !script.is_empty()),
        script_entry: raw.scripts.installation.entrypoint,
        script_container: raw.scripts.installation.container,
        variables,
        tags: raw.tags.map(|tags| {
            let mut slugs: Vec<String> = tags
                .iter()
                .map(|tag| tag.trim().to_owned())
                .filter(|tag| !tag.is_empty())
                .collect();
            slugs.dedup();
            slugs
        }),
    };
    file.check()?;

    Ok(file)
}

impl EggFile {
    fn check(&self) -> Result<(), String> {
        if self.name.is_empty() || self.name.len() > 191 {
            return Err("The egg's name must be 1 to 191 characters.".into());
        }
        if self.author.len() > 191 {
            return Err("The egg's author can be at most 191 characters.".into());
        }

        let mut seen = HashSet::new();
        for variable in &self.variables {
            check_env_variable(&variable.env_variable)?;
            if !seen.insert(&variable.env_variable) {
                return Err(format!("The variable {} is defined twice.", variable.env_variable));
            }
        }

        Ok(())
    }
}

/// Whether `name` can be an egg variable: a shell-safe name that Wings and the panel don't set themselves.
pub fn check_env_variable(name: &str) -> Result<(), String> {
    let valid = !name.is_empty()
        && name.len() <= 191
        && name
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '_')
        && !name.starts_with(|character: char| character.is_ascii_digit());
    if !valid {
        return Err(format!("{name} isn't a valid environment variable name."));
    }
    if RESERVED_VARIABLES.contains(&name.to_uppercase().as_str()) {
        return Err(format!("{name} is set by the panel and can't be an egg variable."));
    }

    Ok(())
}

fn docker_images(raw: &Raw) -> Result<Vec<DockerImage>, String> {
    let images: Vec<DockerImage> = if let Some(images) = &raw.docker_images {
        images
            .iter()
            .map(|(name, image)| match image {
                Value::String(image) => Ok(DockerImage {
                    name: name.clone(),
                    image: image.clone(),
                }),
                _ => Err(format!("The Docker image {name} isn't a string.")),
            })
            .collect::<Result<_, _>>()?
    } else {
        let legacy = raw.images.clone().or_else(|| raw.image.clone().map(Value::String));
        string_list(legacy, "images")?
            .into_iter()
            .map(|image| DockerImage {
                name: image.clone(),
                image,
            })
            .collect()
    };

    if images.is_empty() {
        return Err("The egg has no Docker images.".into());
    }

    Ok(images)
}

fn variable(raw: RawVariable) -> Result<VariableFile, String> {
    let default_value = match raw.default_value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(value)) => value,
        Some(other) => other.to_string(),
    };

    Ok(VariableFile {
        user_viewable: flag(&raw.user_viewable, &raw.env_variable)?,
        user_editable: flag(&raw.user_editable, &raw.env_variable)?,
        name: raw.name,
        description: raw.description.unwrap_or_default(),
        env_variable: raw.env_variable.trim().to_owned(),
        default_value,
        rules: raw.rules.unwrap_or_default(),
    })
}

/// Older exports wrote booleans as `0` and `1`.
fn flag(value: &Value, variable: &str) -> Result<bool, String> {
    match value {
        Value::Bool(flag) => Ok(*flag),
        Value::Number(number) if number.as_u64() == Some(0) => Ok(false),
        Value::Number(number) if number.as_u64() == Some(1) => Ok(true),
        Value::String(text) if text == "0" || text == "1" => Ok(text == "1"),
        _ => Err(format!("The variable {variable} has an invalid visibility flag.")),
    }
}

fn string_list(value: Option<Value>, field: &str) -> Result<Vec<String>, String> {
    match value {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::String(item)) => Ok(vec![item].into_iter().filter(|item| !item.is_empty()).collect()),
        Some(Value::Array(items)) => items
            .into_iter()
            .filter_map(|item| match item {
                Value::String(item) if item.is_empty() => None,
                Value::String(item) => Some(Ok(item)),
                _ => Some(Err(format!("{field} must be a list of strings."))),
            })
            .collect(),
        Some(_) => Err(format!("{field} must be a list of strings.")),
    }
}

/// Egg files carry their configuration as JSON objects encoded in strings.
fn object(value: Option<Value>, field: &str) -> Result<Value, String> {
    let value = match value {
        None | Some(Value::Null) => return Ok(json!({})),
        Some(Value::String(text)) if text.trim().is_empty() => return Ok(json!({})),
        Some(Value::String(text)) => {
            serde_json::from_str(&text).map_err(|error| format!("{field} isn't valid JSON: {error}."))?
        }
        Some(value) => value,
    };

    match value {
        Value::Object(_) => Ok(value),
        Value::Array(items) if items.is_empty() => Ok(json!({})),
        _ => Err(format!("{field} must be a JSON object.")),
    }
}

/// Writes an egg file in the current format.
pub fn export(egg: &Egg, variables: &[EggVariable], tags: &[Tag]) -> Value {
    let mut slugs: Vec<&str> = tags.iter().map(|tag| tag.slug.as_str()).collect();
    slugs.sort_unstable();
    let docker_images: Map<String, Value> = egg
        .docker_images
        .iter()
        .map(|image| (image.name.clone(), Value::String(image.image.clone())))
        .collect();
    let encode = |value: &Value| serde_json::to_string_pretty(value).unwrap_or_else(|_| "{}".into());

    json!({
        "_comment": "DO NOT EDIT: FILE GENERATED AUTOMATICALLY BY PTERODACTYL PANEL - PTERODACTYL.IO",
        "meta": { "version": VERSION, "update_url": egg.update_url },
        "exported_at": Timestamp::now().to_string(),
        "name": egg.name,
        "author": egg.author,
        "description": egg.description,
        "features": *egg.features,
        "tags": slugs,
        "docker_images": docker_images,
        "file_denylist": *egg.file_denylist,
        "startup": egg.startup,
        "config": {
            "files": encode(&egg.config_files),
            "startup": encode(&egg.config_startup),
            "logs": encode(&egg.config_logs),
            "stop": egg.config_stop,
        },
        "scripts": {
            "installation": {
                "script": egg.script_install,
                "container": egg.script_container,
                "entrypoint": egg.script_entry,
            },
        },
        "variables": variables.iter().map(|variable| json!({
            "name": variable.name,
            "description": variable.description,
            "env_variable": variable.env_variable,
            "default_value": variable.default_value,
            "user_viewable": variable.user_viewable,
            "user_editable": variable.user_editable,
            "rules": variable.rules,
            "field_type": "text",
        })).collect::<Vec<_>>(),
    })
}
