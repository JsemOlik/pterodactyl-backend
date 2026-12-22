//! Plugins and mods: finding them on the sites that publish them, and putting them on a Minecraft server.

pub mod environment;
pub mod installed;
pub mod versions;

use laravel::db;
use laravel::http::client;
use laravel::model::create;
use laravel::prelude::*;
use laravel::validation::ValidRequest;
use utoipa::ToSchema;

use crate::addons::{self, AddonLoader, AddonPage, AddonProvider, Target};
use crate::http::server_access::{ClientServer, ServerAccess};
use crate::models::ServerAddon;
use crate::permissions::Permission;
use crate::wings::files::{self, Pull};
use crate::workloads::Capability;
use installed::InstalledAddon;

/// Refuses servers that don't take plugins or mods.
pub(super) fn supported(access: &ServerAccess) -> laravel::Result<()> {
    if access.server.capabilities().contains(&Capability::Addons) {
        Ok(())
    } else {
        Err(laravel::abort_with(
            404,
            "This server's game doesn't take plugins or mods.",
        ))
    }
}

#[laravel::query]
pub struct AddonSearch {
    provider: AddonProvider,
    loader: AddonLoader,
    #[validate(max_length(32))]
    game_version: Option<String>,
    #[validate(max_length(100))]
    query: Option<String>,
    #[default = 1]
    #[validate(min_value(1), max_value(100))]
    page: u64,
}

/// Look for plugins or mods on one site. Without a query, the most popular ones.
#[utoipa::path(
    get,
    path = "/api/v1/servers/{server}/addons", operation_id = "searchMyServerAddons",
    tag = "addons",
    params(
        ("server" = String, Path, description = "The server's UUID or short id"),
        ("provider" = inline(AddonProvider), Query),
        ("loader" = inline(AddonLoader), Query, description = "What the server runs them with"),
        ("game_version" = Option<String>, Query, description = "Only ones for this version. Ignored for proxies"),
        ("query" = Option<String>, Query),
        ("page" = Option<u64>, Query, description = "20 to a page"),
    ),
    responses(
        (status = 200, body = AddonPage),
        (status = 403),
        (status = 404),
        (status = 409, description = "The server can't be used, or CurseForge has no API key"),
        (status = 422),
        (status = 502, description = "The site couldn't be reached")
    )
)]
pub async fn index(access: ClientServer, Query(search): Query<AddonSearch>) -> laravel::Result<Json<AddonPage>> {
    access.authorize(Permission::FileRead)?;
    supported(&access)?;

    let target = Target::new(search.loader, search.game_version);
    let query = search.query.as_deref().map(str::trim).unwrap_or_default();

    Ok(Json(
        addons::search(search.provider, &target, query, search.page).await?,
    ))
}

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct InstallAddon {
    provider: AddonProvider,
    #[validate(required, max_length(64))]
    project_id: String,
    /// One of the project's versions. The newest release when left out.
    #[validate(max_length(64))]
    version_id: Option<String>,
    loader: AddonLoader,
    #[validate(max_length(32))]
    game_version: Option<String>,
    /// Only replace one that's still on the server, so an update can't bring back a file somebody deleted.
    #[serde(default)]
    only_update: bool,
}

/// Put a plugin or mod on the server. One that's already there is replaced, which is also how to update it. The server
/// loads it the next time it starts.
#[utoipa::path(
    post,
    path = "/api/v1/servers/{server}/addons", operation_id = "installMyServerAddon",
    tag = "addons",
    params(("server" = String, Path, description = "The server's UUID or short id")),
    request_body = InstallAddon,
    responses(
        (status = 201, body = InstalledAddon),
        (status = 403),
        (status = 404, description = "There's no such project or version for this server, or nothing to update"),
        (status = 409, description = "The file can't be downloaded by the panel, or the server can't be used"),
        (status = 422),
        (status = 429),
        (status = 502, description = "The site or Wings couldn't be reached, or the download failed")
    )
)]
pub async fn store(
    access: ClientServer,
    input: ValidRequest<InstallAddon>,
) -> laravel::Result<(StatusCode, Json<InstalledAddon>)> {
    access.authorize(Permission::FileCreate)?;
    access.authorize(Permission::FileUpdate)?;
    supported(&access)?;

    let target = Target::new(input.loader, input.game_version.clone());
    let versions = addons::versions(input.provider, &target, &input.project_id).await?;
    let version = match &input.version_id {
        Some(id) => versions.iter().find(|version| version.id == *id),
        None => addons::recommended(&versions).or(versions.first()),
    }
    .ok_or_else(|| laravel::abort_with(404, "There's no version of that for this server."))?;
    let file = version.file.as_ref().ok_or_else(|| {
        laravel::abort_with(
            409,
            "This one can't be downloaded by the panel. Get the file from its page and upload it.",
        )
    })?;
    let project = addons::project(input.provider, &input.project_id).await?;
    let folder = input.loader.folder();

    let (node, server) = (&access.node, &access.server);
    let previous = ServerAddon::first_where(
        ServerAddon::server_id.eq(server.id)
            & ServerAddon::provider.eq(input.provider)
            & ServerAddon::project_id.eq(&project.project_id),
    )
    .await?;
    if input.only_update {
        let there = match &previous {
            Some(old) => installed::jars(&access, old.folder)
                .await?
                .iter()
                .any(|jar| jar.name == old.file),
            None => false,
        };
        if !there {
            return Err(laravel::abort_with(
                404,
                format!("{} isn't on the server any more.", project.name),
            ));
        }
    }
    let replaced = previous
        .as_ref()
        .filter(|old| old.file != file.name || old.folder != folder);
    if replaced.is_some() {
        access.authorize(Permission::FileDelete)?;
    }

    // Waits for the download, so a failure is reported instead of leaving nothing behind.
    let pull = Pull {
        url: &file.url,
        directory: &format!("/{}", folder.name()),
        file_name: Some(&file.name),
        use_header: false,
        foreground: true,
    };
    files::pull(node, server, &pull).await.map_err(|error| match &error {
        // All Wings says when a download fails is that something unexpected happened.
        client::Error::Status(response) if response.status().is_server_error() => {
            tracing::warn!(server = server.id, url = %file.url, %error, "Wings couldn't download an add-on");
            laravel::abort_with(
                502,
                format!(
                    "Wings on {} couldn't download {}. The server's disk may be full, or the site may be down.",
                    node.name, file.name
                ),
            )
        }
        _ => files::error(node, server, error),
    })?;

    // Only now that the new file is there. Two versions side by side would keep the server from starting properly.
    if let Some(old) = replaced
        && installed::jars(&access, old.folder)
            .await?
            .iter()
            .any(|jar| jar.name == old.file)
    {
        files::delete(
            node,
            server,
            &format!("/{}", old.folder.name()),
            std::slice::from_ref(&old.file),
        )
        .await
        .map_err(|error| files::error(node, server, error))?;
    }

    let saved = db::transaction(async |_| {
        ServerAddon::query()
            .filter(
                ServerAddon::server_id.eq(server.id)
                    & ((ServerAddon::provider.eq(input.provider) & ServerAddon::project_id.eq(&project.project_id))
                        | (ServerAddon::folder.eq(folder) & ServerAddon::file.eq(&file.name))),
            )
            .delete()
            .await?;
        create!(ServerAddon {
            server_id: server.id,
            provider: input.provider,
            project_id: &project.project_id,
            version_id: &version.id,
            version_name: &version.name,
            name: &project.name,
            icon_url: project.icon_url.clone(),
            page_url: &project.page_url,
            folder: folder,
            file: &file.name,
            loader: Some(input.loader),
            game_version: target.game_version.clone(),
        })
        .await
    })
    .await?;

    let event = if previous.is_some() {
        "server:addon.update"
    } else {
        "server:addon.install"
    };
    access
        .activity(event, input.request())
        .property("name", &project.name)
        .property("version", &version.name)
        .property("provider", input.provider)
        .property("file", format!("/{}/{}", folder.name(), file.name))
        .log()
        .await?;

    let resource = InstalledAddon {
        file: saved.file.clone(),
        size: file.size,
        source: Some(saved.into()),
    };

    Ok((StatusCode::CREATED, Json(resource)))
}
