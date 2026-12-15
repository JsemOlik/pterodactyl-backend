use laravel::auth::{Authenticatable, RememberToken};
use laravel::hash::PasswordHash;
use laravel::model::{Faker, IntoCreate, create, factory, model};
use laravel::str::Uuid;
use laravel::time::Timestamp;

#[model]
#[derive(Authenticatable)]
pub struct User {
    pub id: u64,
    pub uuid: Uuid,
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
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl User {
    /// Users sign in with either their username or their email address.
    pub async fn find_by_login(login: &str) -> laravel::Result<Option<Self>> {
        let login = login.trim().to_lowercase();

        Self::first_where(Self::username.eq(&login) | Self::email.eq(&login)).await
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
