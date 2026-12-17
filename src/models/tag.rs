use laravel::model::{BelongsToMany, Faker, IntoCreate, create, factory, model};
use laravel::time::Timestamp;

use crate::models::Egg;

/// A label for grouping eggs, like `minecraft` or `source-engine`. Replaces nests.
#[model]
pub struct Tag {
    pub id: u64,
    pub name: String,
    pub slug: String,
    /// A CSS color for the badge.
    pub color: Option<String>,
    /// The 1.x nest this tag was made from, which older API clients still ask for.
    pub legacy_nest_id: Option<u64>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    #[belongs_to_many]
    pub eggs: BelongsToMany<Egg>,
}

/// A URL-safe slug for a tag name: lowercase letters, digits and dashes.
pub fn slugify(name: &str) -> String {
    let mut slug = String::new();
    for character in name.trim().to_lowercase().chars() {
        if character.is_ascii_alphanumeric() {
            slug.push(character);
        } else if !slug.ends_with('-') && !slug.is_empty() {
            slug.push('-');
        }
    }

    slug.trim_end_matches('-').to_owned()
}

#[factory(Tag)]
pub struct TagFactory;

impl TagFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<Tag> {
        let name = fake.unique().word();

        create!(Tag {
            slug: slugify(&name),
            name,
        })
    }
}
