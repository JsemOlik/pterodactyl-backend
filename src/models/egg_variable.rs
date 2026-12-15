use laravel::model::{BelongsTo, Faker, IntoCreate, create, factory, model};
use laravel::time::Timestamp;

use crate::models::Egg;

/// Environment variables Wings and the panel set themselves, which an egg may not define.
pub const RESERVED_VARIABLES: &[&str] = &[
    "SERVER_MEMORY",
    "SERVER_IP",
    "SERVER_PORT",
    "ENV",
    "HOME",
    "USER",
    "STARTUP",
    "SERVER_UUID",
    "UUID",
];

/// A setting an egg exposes to its servers as an environment variable.
#[model]
pub struct EggVariable {
    pub id: u64,
    pub egg_id: u64,
    pub name: String,
    #[default]
    pub description: String,
    pub env_variable: String,
    #[default]
    pub default_value: String,
    /// The server's users can see it.
    #[default]
    pub user_viewable: bool,
    /// The server's users can change it.
    #[default]
    pub user_editable: bool,
    #[default]
    pub rules: String,
    #[default]
    pub sort_order: i32,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    #[belongs_to]
    pub egg: BelongsTo<Egg>,
}

#[factory(EggVariable)]
pub struct EggVariableFactory;

impl EggVariableFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<EggVariable> {
        create!(EggVariable {
            egg: Egg::factory(),
            name: fake.words(2),
            env_variable: format!("VAR_{}", fake.unique().number(1..=1_000_000)),
            rules: "required|string|max:20",
        })
    }
}
