use laravel::console::{Console, command};
use laravel::model::create;

use crate::models::User;

/// Create a user account, prompting for anything not passed as an option.
#[command("p:user:make")]
async fn make_user(
    #[arg(long)] email: Option<String>,
    #[arg(long)] username: Option<String>,
    /// The user's display name.
    #[arg(long)]
    name: Option<String>,
    /// Prefer the prompt: a password passed here ends up in your shell history.
    #[arg(long)]
    password: Option<String>,
    /// Make the user a root administrator.
    #[arg(long)]
    admin: bool,
    console: &mut Console,
) -> laravel::Result<u8> {
    let email = match email {
        Some(email) => email,
        None => console.ask("Email address").required(true).await?,
    }
    .trim()
    .to_lowercase();
    let username = match username {
        Some(username) => username,
        None => console.ask("Username").required(true).await?,
    }
    .trim()
    .to_lowercase();
    let name = match name {
        Some(name) => name,
        None => console.ask("Display name").default(&username).await?,
    };
    let password = match password {
        Some(password) => password,
        None => console.password("Password").required(true).await?,
    };

    let problems = [
        (!email.contains('@')).then_some("The email address is not valid."),
        (username.is_empty() || !username.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)))
            .then_some("Usernames may only contain letters, numbers, dots, dashes and underscores."),
        (password.chars().count() < 8).then_some("The password must be at least 8 characters."),
        User::first_where(User::email.eq(&email))
            .await?
            .map(|_| "A user with that email address already exists."),
        User::first_where(User::username.eq(&username))
            .await?
            .map(|_| "A user with that username already exists."),
    ];

    let problems: Vec<_> = problems.into_iter().flatten().collect();
    if !problems.is_empty() {
        for problem in problems {
            console.error(problem);
        }
        return Ok(1);
    }

    let user = create!(User {
        uuid: laravel::str::uuid(),
        username: &username,
        email: &email,
        name: &name,
        password: &password,
        root_admin: admin,
    })
    .await?;

    console.info(format!("Created {} ({}).", user.username, user.uuid));

    Ok(0)
}
