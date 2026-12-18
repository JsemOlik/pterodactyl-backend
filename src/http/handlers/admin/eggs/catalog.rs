//! Browsing and importing bundled and community eggs.

use laravel::http::NoContent;
use laravel::prelude::*;
use serde::Serialize;
use utoipa::ToSchema;

use super::import::create_egg;
use super::{EggResource, find};
use crate::catalog;
use crate::models::EggIcon;
use crate::ptdl;

/// An egg in the catalog.
#[derive(Serialize, ToSchema)]
pub struct CatalogEgg {
    /// Pass this to the import endpoint.
    pub id: String,
    pub name: String,
    /// Empty when the catalog has none.
    pub description: String,
    /// `managed`, `games`, `applications` or `generic`, or empty.
    pub category: String,
    /// The egg's page on eggs.pterodactyl.io.
    pub source_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<EggIcon>,
}

#[derive(Serialize, ToSchema)]
pub struct Catalog {
    pub data: Vec<CatalogEgg>,
}

/// The eggs in the catalog. The list is cached for an hour.
#[utoipa::path(
    get,
    path = "/api/v1/admin/eggs/catalog", operation_id = "listEggCatalog",
    tag = "admin",
    responses((status = 200, body = Catalog), (status = 502, description = "The catalog couldn't be reached or read"))
)]
pub async fn index() -> laravel::Result<Json<Catalog>> {
    let data = catalog::entries()
        .await?
        .into_iter()
        .filter(|entry| !entry.id.starts_with("managed:") && entry.category != "managed")
        .map(|entry| CatalogEgg {
            source_url: Some(entry.source_url()),
            icon: None,
            id: entry.id,
            name: entry.name,
            description: entry.description,
            category: entry.category,
        })
        .collect();

    Ok(Json(Catalog { data }))
}

/// Managed eggs ship with the panel and remain available offline.
#[utoipa::path(
    get, path = "/api/v1/admin/eggs/catalog/managed", operation_id = "listManagedEggs",
    tag = "admin", responses((status = 200, body = Catalog))
)]
pub async fn managed() -> laravel::Result<Json<Catalog>> {
    let mut data = Vec::new();
    for &(id, json) in catalog::MANAGED {
        let file = catalog::parse_managed(json)?;
        data.push(CatalogEgg {
            id: id.into(),
            name: file.name,
            description: file.description.unwrap_or_default(),
            category: "managed".into(),
            source_url: None,
            icon: crate::workloads::managed_engine(&file.features).map(|engine| engine.icon),
        });
    }
    Ok(Json(Catalog { data }))
}

/// Forget the cached catalog, so the next listing downloads it again.
#[utoipa::path(
    post,
    path = "/api/v1/admin/eggs/catalog/refresh", operation_id = "refreshEggCatalog",
    tag = "admin",
    responses((status = 204))
)]
pub async fn refresh() -> laravel::Result<NoContent> {
    catalog::refresh().await?;

    Ok(NoContent)
}

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct ImportCatalogEgg {
    /// A catalog egg's `id`.
    #[validate(required, max_length(255))]
    catalog_id: String,
}

/// Create a bundled egg locally or download an official community egg.
#[utoipa::path(
    post,
    path = "/api/v1/admin/eggs/catalog/import", operation_id = "importCatalogEgg",
    tag = "admin",
    request_body = ImportCatalogEgg,
    responses(
        (status = 201, body = EggResource),
        (status = 404, description = "The catalog has no egg with this id"),
        (status = 502, description = "The catalog or the egg's file couldn't be downloaded or read")
    )
)]
pub async fn import(Valid(input): Valid<ImportCatalogEgg>) -> laravel::Result<(StatusCode, Json<EggResource>)> {
    let file = if input.catalog_id.starts_with("managed:") {
        let (_, json) = catalog::MANAGED
            .iter()
            .find(|(id, _)| *id == input.catalog_id)
            .ok_or_else(|| laravel::abort(404))?;
        catalog::parse_managed(json)?
    } else {
        community_egg(&input.catalog_id).await?
    };
    let id = create_egg(&file).await?;
    Ok((StatusCode::CREATED, Json(find(id).await?)))
}

async fn community_egg(id: &str) -> laravel::Result<ptdl::EggFile> {
    let Some(entry) = catalog::find(id).await? else {
        return Err(laravel::abort_with(
            404,
            "This egg is no longer in the Pterodactyl catalog. Refresh the catalog and try again.",
        ));
    };

    ptdl::parse(catalog::download(&entry).await?).map_err(|message| {
        laravel::abort_with(
            502,
            format!("The catalog's file for {} can't be imported. {message}", entry.name),
        )
    })
}
