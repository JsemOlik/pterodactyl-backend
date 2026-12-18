use laravel::config::mail::MailerConfig;
use laravel::foundation::ApplicationBuilder;
use laravel::http::middleware::PreventRequestForgery;
use laravel::session::StartSession;
use laravel::{Application, model};

use crate::config::proxies::Proxies;
use crate::http::fractal;
use crate::http::middleware::{StartSessionUnlessBearer, VerifyCsrfUnlessBearer};
use crate::models::User;
use crate::routes;
use crate::smtp::SmtpTransport;

laravel::db::migrations!(fn migrations = "database/migrations");

pub fn configure() -> ApplicationBuilder {
    Application::configure()
        .with_migrations(migrations())
        .with_schema(laravel::db::schema!("database/schema"))
        .with_auth(|auth, _| {
            auth.session::<model::Users<User>>();
        })
        .with_routing(|routing, _| {
            routing
                .web(routes::spa::routes)
                .api(|route| {
                    routes::remote::routes(route);
                    routes::application::routes(route);
                })
                .health("/up");
        })
        .with_errors(|errors, _| {
            errors.respond(fractal::errors::respond);
        })
        .with_middleware(|middleware, config| {
            let proxies = config.section::<Proxies>();
            if let Err(error) = middleware.try_trust_proxies(proxies.list()) {
                panic!("TRUSTED_PROXIES has an entry that isn't an IP address or network: {error}");
            }

            // API-key requests skip the session and CSRF. Re-added in the same order, after `EncryptCookies`.
            middleware.remove::<StartSession>();
            middleware.remove::<PreventRequestForgery>();
            middleware.web(|web| {
                web.append(StartSessionUnlessBearer);
                web.append(VerifyCsrfUnlessBearer::default());
            });
        })
        .with_config(|config, _| {
            config.mail.add_mailer("smtp", MailerConfig::custom("smtp"));
        })
        .with_services(|app| {
            app.mail().extend("smtp", async |_app, _mailer| Ok(SmtpTransport));
        })
}

pub fn create() -> Application {
    configure().create()
}
