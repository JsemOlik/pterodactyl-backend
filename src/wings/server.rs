//! The server configuration Wings reads from `GET /api/remote/servers`. Its shape is a contract with Wings.

use laravel::prelude::*;
use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::models::{Egg, EggVariable, Location, Node, Server};

/// A server as Wings boots it.
#[derive(Debug, Serialize)]
pub struct RawServer {
    pub uuid: String,
    pub settings: Value,
    pub process_configuration: Value,
}

/// Loads what the configuration needs for these servers, in one query per relationship.
pub async fn load(servers: Vec<Server>) -> laravel::Result<Vec<RawServer>> {
    let mut servers = servers;
    servers
        .load((
            Server::egg.with(Egg::variables),
            Server::node.with(Node::location),
            Server::allocation,
            Server::allocations,
            Server::mounts,
            Server::variables,
        ))
        .await?;

    Ok(servers.iter().map(raw).collect())
}

pub fn raw(server: &Server) -> RawServer {
    let legacy = legacy_structure(server);
    RawServer {
        uuid: server.uuid.to_string(),
        settings: settings(server),
        process_configuration: process_configuration(server, &legacy),
    }
}

fn settings(server: &Server) -> Value {
    let egg = &server.egg;
    let allocation = &server.allocation;

    // Keep credentials out of startup interpolation and the application API.
    let mut env = environment(server);
    if let Some(engine) = egg.engine()
        && let Some(password) = &server.database_password
    {
        env.insert(engine.password_env.into(), Value::String(password.to_string()));
    }
    json!({
        "uuid": server.uuid.to_string(),
        "meta": { "name": server.name, "description": server.description },
        "suspended": server.is_suspended(),
        "environment": env,
        "invocation": server.startup,
        "skip_egg_scripts": server.skip_scripts,
        "build": {
            "memory_limit": server.memory,
            "swap": server.swap,
            "io_weight": server.io,
            "cpu_limit": server.cpu,
            "threads": server.threads,
            "disk_space": server.disk,
            "oom_disabled": server.oom_disabled,
        },
        "container": { "image": server.image, "requires_rebuild": false },
        "allocations": {
            "force_outgoing_ip": egg.force_outgoing_ip,
            "default": { "ip": allocation.ip.to_string(), "port": allocation.port },
            "mappings": port_mappings(server),
        },
        "mounts": server.mounts.iter().map(|mount| json!({
            "source": mount.source,
            "target": mount.target,
            "read_only": mount.read_only,
        })).collect::<Vec<_>>(),
        "egg": { "id": egg.uuid.to_string(), "file_denylist": egg.file_denylist.0 },
    })
}

/// The server's environment variables. Wings reads every value as a string.
pub fn environment(server: &Server) -> Map<String, Value> {
    let mut environment = Map::new();
    for (variable, value) in server_variables(server) {
        environment.insert(variable.env_variable.clone(), Value::String(value));
    }

    let location: &Location = &server.node.location;
    environment.insert("STARTUP".into(), server.startup.clone().into());
    environment.insert("P_SERVER_LOCATION".into(), location.short.clone().into());
    environment.insert("P_SERVER_UUID".into(), server.uuid.to_string().into());
    environment.insert(
        "P_SERVER_ALLOCATION_LIMIT".into(),
        server.allocation_limit.to_string().into(),
    );

    environment
}

/// The egg's variables in their order, each with the server's value or else the default.
pub fn server_variables(server: &Server) -> Vec<(&EggVariable, String)> {
    let mut variables: Vec<&EggVariable> = server.egg.variables.iter().collect();
    variables.sort_by_key(|variable| (variable.sort_order, variable.id));

    variables
        .into_iter()
        .map(|variable| {
            let value = server
                .variables
                .iter()
                .find(|value| value.variable_id == variable.id)
                .map_or_else(|| variable.default_value.clone(), |value| value.value.clone());
            (variable, value)
        })
        .collect()
}

/// `{ip: [ports]}`, in the order the server got them.
fn port_mappings(server: &Server) -> Map<String, Value> {
    let mut allocations: Vec<_> = server.allocations.iter().collect();
    allocations.sort_by_key(|allocation| allocation.id);

    let mut mappings = Map::new();
    for allocation in allocations {
        let ports = mappings
            .entry(allocation.ip.to_string())
            .or_insert_with(|| Value::Array(Vec::new()));
        if let Value::Array(ports) = ports {
            ports.push(allocation.port.into());
        }
    }
    mappings
}

/// The structure the old daemon read, which egg placeholders like `{{server.build.default.port}}` resolve against.
fn legacy_structure(server: &Server) -> Value {
    let allocation = &server.allocation;
    json!({
        "uuid": server.uuid.to_string(),
        "build": {
            "default": { "ip": allocation.ip.to_string(), "port": allocation.port },
            "ports": port_mappings(server),
            "env": environment(server),
            "oom_disabled": server.oom_disabled,
            "memory": server.memory,
            "swap": server.swap,
            "io": server.io,
            "cpu": server.cpu,
            "threads": server.threads,
            "disk": server.disk,
            "image": server.image,
        },
        "service": { "egg": server.egg.uuid.to_string(), "skip_scripts": server.skip_scripts },
        "rebuild": false,
        "suspended": i32::from(server.is_suspended()),
    })
}

fn process_configuration(server: &Server, legacy: &Value) -> Value {
    let egg = &server.egg;
    let startup = &egg.config_startup;
    let done = match startup.get("done") {
        Some(Value::String(line)) => vec![Value::String(line.clone())],
        Some(Value::Array(lines)) => lines.clone(),
        _ => Vec::new(),
    };

    json!({
        "startup": {
            "done": done,
            "user_interaction": [],
            "strip_ansi": startup.get("strip_ansi").and_then(Value::as_bool).unwrap_or(false),
        },
        "stop": stop(egg.config_stop.as_deref().unwrap_or("")),
        "configs": configuration_files(&egg.config_files, legacy),
    })
}

/// `^C` (a caret, then a signal) stops the server with a signal; anything else is typed into its console.
fn stop(stop: &str) -> Value {
    match stop.strip_prefix('^') {
        Some(signal) => json!({ "type": "signal", "value": signal.to_uppercase() }),
        None => json!({ "type": "command", "value": stop }),
    }
}

/// The egg's `{file: {parser, find}}` as Wings' list of files with their replacements, placeholders filled in.
fn configuration_files(files: &Value, legacy: &Value) -> Vec<Value> {
    let Some(files) = files.as_object() else {
        return Vec::new();
    };

    let mut configs = Vec::new();
    for (file, settings) in files {
        let Some(settings) = settings.as_object() else { continue };
        let Some(find) = settings.get("find").and_then(Value::as_object) else {
            continue;
        };

        let mut replace = Vec::new();
        for (key, value) in find {
            match fill(value, legacy) {
                // A map of `{if_value: replace_with}` only replaces when the current value matches.
                Value::Object(conditions) => {
                    for (if_value, replace_with) in conditions {
                        replace.push(json!({ "match": key, "if_value": if_value, "replace_with": replace_with }));
                    }
                }
                replace_with => replace.push(json!({ "match": key, "replace_with": replace_with })),
            }
        }

        let mut config: Map<String, Value> = settings
            .iter()
            .filter(|(key, _)| key.as_str() != "find")
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        config.insert("file".into(), Value::String(file.clone()));
        config.insert("replace".into(), Value::Array(replace));
        configs.push(Value::Object(config));
    }
    configs
}

/// Fills placeholders in every string, at any depth.
fn fill(value: &Value, legacy: &Value) -> Value {
    match value {
        Value::String(text) => Value::String(placeholders(text, legacy)),
        Value::Array(items) => Value::Array(items.iter().map(|item| fill(item, legacy)).collect()),
        Value::Object(entries) => Value::Object(
            entries
                .iter()
                .map(|(key, item)| (key.clone(), fill(item, legacy)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// Replaces `{{server.*}}` and `{{env.*}}` with the server's values. `{{config.*}}` is Wings' to fill in.
pub fn placeholders(text: &str, legacy: &Value) -> String {
    let mut output = String::with_capacity(text.len());
    let mut rest = text;

    while let Some(start) = rest.find("{{") {
        output.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            output.push_str(&rest[start..]);
            return output;
        };

        let key = &after[..end];
        let valid = key.chars().all(|c| c.is_alphanumeric() || "_.-".contains(c));
        match valid.then(|| resolve(key, legacy)).flatten() {
            Some(value) => output.push_str(&value),
            None => {
                output.push_str("{{");
                output.push_str(&legacy_config_key(key));
                output.push_str("}}");
            }
        }
        rest = &after[end + 2..];
    }

    output.push_str(rest);
    output
}

fn resolve(key: &str, legacy: &Value) -> Option<String> {
    let path = match key {
        "server.build.env.SERVER_MEMORY" | "env.SERVER_MEMORY" => "build.memory".to_owned(),
        "server.build.env.SERVER_IP" | "env.SERVER_IP" => "build.default.ip".to_owned(),
        "server.build.env.SERVER_PORT" | "env.SERVER_PORT" => "build.default.port".to_owned(),
        _ => key
            .strip_prefix("server.")
            .map(ToOwned::to_owned)
            .or_else(|| key.strip_prefix("env.").map(|name| format!("build.env.{name}")))?,
    };

    let value = path.split('.').try_fold(legacy, |value, part| value.get(part));
    Some(match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::Bool(true)) => "1".into(),
        Some(Value::Bool(false)) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => number.to_string(),
        // PHP turns arrays into the word "Array"; eggs that relied on that keep working.
        Some(Value::Array(_) | Value::Object(_)) => "Array".into(),
    })
}

/// The old daemon called Docker's interface `config.docker.interface`; Wings reads it from a new path.
fn legacy_config_key(key: &str) -> String {
    match key {
        "config.docker.interface" => "config.docker.network.interface".into(),
        _ => key.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn legacy() -> Value {
        json!({
            "uuid": "c0ffee00-0000-4000-8000-000000000000",
            "build": {
                "default": { "ip": "0.0.0.0", "port": 25565 },
                "ports": { "0.0.0.0": [25565, 25566] },
                "env": { "SERVER_JARFILE": "server.jar", "MAX_PLAYERS": "20" },
                "memory": 1024,
                "oom_disabled": true,
                "threads": null,
            },
        })
    }

    #[test]
    fn server_and_env_placeholders_are_filled() {
        let legacy = legacy();
        assert_eq!(placeholders("{{server.build.default.port}}", &legacy), "25565");
        assert_eq!(
            placeholders("ip={{server.build.default.ip}}:{{server.build.default.port}}", &legacy),
            "ip=0.0.0.0:25565"
        );
        assert_eq!(placeholders("{{env.MAX_PLAYERS}}", &legacy), "20");
        assert_eq!(
            placeholders("{{server.build.env.SERVER_JARFILE}}", &legacy),
            "server.jar"
        );
        assert_eq!(placeholders("{{server.build.oom_disabled}}", &legacy), "1");
        assert_eq!(placeholders("{{server.build.threads}}", &legacy), "");
        assert_eq!(placeholders("{{server.build.ports}}", &legacy), "Array");
        assert_eq!(placeholders("{{server.build.missing}}", &legacy), "");
    }

    #[test]
    fn legacy_variables_point_at_the_build() {
        let legacy = legacy();
        assert_eq!(placeholders("{{env.SERVER_PORT}}", &legacy), "25565");
        assert_eq!(placeholders("{{server.build.env.SERVER_MEMORY}}", &legacy), "1024");
        assert_eq!(placeholders("{{env.SERVER_IP}}", &legacy), "0.0.0.0");
    }

    #[test]
    fn wings_fills_config_placeholders() {
        let legacy = legacy();
        assert_eq!(
            placeholders("{{config.docker.interface}}", &legacy),
            "{{config.docker.network.interface}}"
        );
        assert_eq!(placeholders("{{config.docker.dns}}", &legacy), "{{config.docker.dns}}");
        assert_eq!(
            placeholders("{{ not a key }} and {{unclosed", &legacy),
            "{{ not a key }} and {{unclosed"
        );
    }

    #[test]
    fn stops() {
        assert_eq!(stop("stop"), json!({ "type": "command", "value": "stop" }));
        assert_eq!(stop("^c"), json!({ "type": "signal", "value": "C" }));
        assert_eq!(stop("^SIGTERM"), json!({ "type": "signal", "value": "SIGTERM" }));
    }

    #[test]
    fn configuration_files_become_replacements() {
        let files = json!({
            "server.properties": {
                "parser": "properties",
                "find": {
                    "server-port": "{{server.build.default.port}}",
                    "enable-query": { "false": "true" },
                    "max-players": 20,
                }
            },
            "ignored.yml": { "parser": "yaml" },
        });

        assert_eq!(
            configuration_files(&files, &legacy()),
            vec![json!({
                "parser": "properties",
                "file": "server.properties",
                "replace": [
                    { "match": "server-port", "replace_with": "25565" },
                    { "match": "enable-query", "if_value": "false", "replace_with": "true" },
                    { "match": "max-players", "replace_with": 20 },
                ],
            })]
        );
    }
}
