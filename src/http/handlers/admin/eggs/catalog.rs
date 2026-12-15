//! Browsing and importing eggs from the public catalog at eggs.pterodactyl.io.

use laravel::http::NoContent;
use laravel::prelude::*;
use serde::Serialize;
use utoipa::ToSchema;

use super::import::create_egg;
use super::{EggResource, find};
use crate::catalog;
use crate::ptdl;

/// An egg in the catalog.
#[derive(Serialize, ToSchema)]
pub struct CatalogEgg {
    /// Pass this to the import endpoint.
    pub id: String,
    pub name: String,
    /// Empty when the catalog has none.
    pub description: String,
    /// `games`, `applications` or `generic`, or empty.
    pub category: String,
    /// The egg's page on eggs.pterodactyl.io.
    pub source_url: String,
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
        .map(|entry| CatalogEgg {
            source_url: entry.source_url(),
            id: entry.id,
            name: entry.name,
            description: entry.description,
            category: entry.category,
        })
        .collect();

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

/// Download an egg from the catalog and create it.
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
    let Some(entry) = catalog::find(&input.catalog_id).await? else {
        return Err(laravel::abort_with(
            404,
            "This egg is no longer in the Pterodactyl catalog. Refresh the catalog and try again.",
        ));
    };

    let file = ptdl::parse(catalog::download(&entry).await?).map_err(|message| {
        laravel::abort_with(
            502,
            format!("The catalog's file for {} can't be imported. {message}", entry.name),
        )
    })?;
    let id = create_egg(&file).await?;

    Ok((StatusCode::CREATED, Json(find(id).await?)))
}
