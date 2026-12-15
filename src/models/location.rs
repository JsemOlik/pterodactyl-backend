use laravel::model::{Faker, HasMany, IntoCreate, create, factory, model};
use laravel::time::Timestamp;

use crate::models::Node;

/// A place nodes live in, like a datacenter or a region. Server deployment can be limited to locations.
#[model]
pub struct Location {
    pub id: u64,
    /// A short code, like `fra1`.
    pub short: String,
    /// A longer description, like `Frankfurt, Germany`.
    pub long: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    #[has_many]
    pub nodes: HasMany<Node>,
}

#[factory(Location)]
pub struct LocationFactory;

impl LocationFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<Location> {
        create!(Location {
            short: fake.unique().alphanumeric(6).to_lowercase(),
            long: Some(fake.city()),
        })
    }
}
