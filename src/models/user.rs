use laravel::auth::{Authenticatable, RememberToken};
use laravel::crypt::Encrypted;
use laravel::db::Json;
use laravel::hash::PasswordHash;
use laravel::mail::Address;
use laravel::model::{BelongsToMany, Faker, IntoCreate, create, factory, model};
use laravel::str::Uuid;
use laravel::time::Timestamp;

use crate::alerts::AlertSettings;
use crate::models::AdminRole;

#[model]
#[derive(Authenticatable)]
pub struct User {
    pub id: u64,
    pub uuid: Uuid,
    /// An ID another system, like a billing panel, knows the user by.
    pub external_id: Option<String>,
    pub username: String,
    pub email: String,
    pub name: String,
    #[serde(skip)]
    pub password: PasswordHash,
    #[serde(skip)]
    pub remember_token: Option<RememberToken>,
    #[default]
    pub root_admin: bool,
    #[default]
    pub language: String,
    #[serde(skip)]
    pub totp_secret: Option<Encrypted<String>>,
    pub totp_enabled_at: Option<Timestamp>,
    #[serde(skip)]
    pub totp_last_step: Option<i64>,
    #[serde(skip)]
    pub alerts: Option<Json<AlertSettings>>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    /// Admin roles, for staff who aren't root admins.
    #[belongs_to_many]
    pub admin_roles: BelongsToMany<AdminRole>,
}

impl User {
    pub fn has_two_factor(&self) -> bool {
        self.totp_enabled_at.is_some()
    }

    /// Users sign in with either their username or their email address.
    pub async fn find_by_login(login: &str) -> laravel::Result<Option<Self>> {
        let login = login.trim().to_lowercase();

        Self::first_where(Self::username.eq(&login) | Self::email.eq(&login)).await
    }
}

impl From<&User> for Address {
    fn from(user: &User) -> Self {
        Address::new(&user.email).with_name(&user.name)
    }
}

#[factory(User)]
pub struct UserFactory;

impl UserFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<User> {
        create!(User {
            uuid: laravel::str::uuid(),
            username: fake.unique().user_name().to_lowercase(),
            email: fake.unique().email().to_lowercase(),
            name: fake.name(),
            password: "password",
        })
    }

    pub fn admin(self) -> Self {
        self.state(|user, _| user.root_admin(true))
    }
}
