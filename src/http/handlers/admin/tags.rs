use laravel::http::NoContent;
use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::validation::invalid;
use serde::Serialize;
use utoipa::ToSchema;

use crate::models::{Tag, slugify};

#[derive(Serialize, ToSchema)]
pub struct TagResource {
    pub id: u64,
    pub name: String,
    pub slug: String,
    pub color: Option<String>,
    pub eggs_count: u64,
}

impl From<Tag> for TagResource {
    fn from(tag: Tag) -> Self {
        Self {
            id: tag.id,
            eggs_count: tag.eggs.count(),
            name: tag.name,
            slug: tag.slug,
            color: tag.color,
        }
    }
}

/// Every tag, alphabetically.
#[utoipa::path(
    get,
    path = "/api/v1/admin/tags", operation_id = "listTags",
    tag = "admin",
    responses((status = 200, body = Vec<TagResource>))
)]
pub async fn index() -> laravel::Result<Json<Vec<TagResource>>> {
    let tags = Tag::query().with_count(Tag::eggs).order_by(Tag::slug).get().await?;

    Ok(Json(tags.into_iter().map(TagResource::from).collect()))
}

#[laravel::input]
#[validate(authenticated)]
#[derive(ToSchema)]
pub struct TagInput {
    #[validate(required, max_length(64))]
    name: String,
    /// A CSS color for the badge, like `#22c55e`.
    #[validate(hex_color)]
    color: Option<String>,
}

impl TagInput {
    /// The slug for the name, refused when it's empty or another tag has it.
    async fn slug(&self, ignore: Option<u64>) -> laravel::Result<String> {
        let slug = slugify(&self.name);
        if slug.is_empty() {
            invalid!(name => "Use at least one letter or digit.");
        }

        let taken = Tag::query()
            .filter(Tag::slug.eq(&slug))
            .when_some(ignore, |query, id| query.filter(Tag::id.ne(id)))
            .exists()
            .await?;
        if taken {
            invalid!(name => "A tag with this name already exists.");
        }

        Ok(slug)
    }
}

#[utoipa::path(
    post,
    path = "/api/v1/admin/tags", operation_id = "createTag",
    tag = "admin",
    request_body = TagInput,
    responses((status = 201, body = TagResource), (status = 422))
)]
pub async fn store(Valid(input): Valid<TagInput>) -> laravel::Result<(StatusCode, Json<TagResource>)> {
    let slug = input.slug(None).await?;
    let tag = create!(Tag {
        name: input.name.trim(),
        slug,
        color: input.color
    })
    .await?;

    Ok((StatusCode::CREATED, Json(find(tag.id).await?)))
}

/// Rename or recolor a tag. Its slug follows the name.
#[utoipa::path(
    put,
    path = "/api/v1/admin/tags/{tag}", operation_id = "updateTag",
    tag = "admin",
    params(("tag" = u64, Path)),
    request_body = TagInput,
    responses((status = 200, body = TagResource), (status = 404), (status = 422))
)]
pub async fn update(mut tag: Tag, Valid(input): Valid<TagInput>) -> laravel::Result<Json<TagResource>> {
    let slug = input.slug(Some(tag.id)).await?;
    update!(tag {
        name: input.name.trim(),
        slug,
        color: input.color
    })
    .await?;

    Ok(Json(find(tag.id).await?))
}

/// Delete a tag. Its eggs keep existing, without it.
#[utoipa::path(
    delete,
    path = "/api/v1/admin/tags/{tag}", operation_id = "deleteTag",
    tag = "admin",
    params(("tag" = u64, Path)),
    responses((status = 204), (status = 404))
)]
pub async fn destroy(tag: Tag) -> laravel::Result<NoContent> {
    Tag::query().filter(Tag::id.eq(tag.id)).delete().await?;

    Ok(NoContent)
}

async fn find(id: u64) -> laravel::Result<TagResource> {
    let tag = Tag::query()
        .filter(Tag::id.eq(id))
        .with_count(Tag::eggs)
        .first_or_fail()
        .await?;

    Ok(TagResource::from(tag))
}

/// The tags with these slugs, created for slugs that don't have one yet.
pub async fn find_or_create(slugs: &[String]) -> laravel::Result<Vec<Tag>> {
    let mut tags = Vec::with_capacity(slugs.len());
    for name in slugs {
        let slug = slugify(name);
        if slug.is_empty() {
            continue;
        }
        let tag = match Tag::first_where(Tag::slug.eq(&slug)).await? {
            Some(tag) => tag,
            None => {
                create!(Tag {
                    name: name.trim(),
                    slug
                })
                .await?
            }
        };
        tags.push(tag);
    }

    Ok(tags)
}
