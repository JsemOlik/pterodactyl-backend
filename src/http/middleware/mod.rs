use laravel::auth::Authenticate;
use laravel::http::middleware::PreventRequestForgery;
use laravel::http::{Middleware, Next, header, middleware};
use laravel::prelude::*;
use laravel::session::StartSession;

use crate::http::guards::ApiKeys;
use crate::impersonation::Impersonation;
use crate::models::{Access, AdminAccess, Area, User};
use crate::two_factor;

/// SPA API routes live in the `web` group, which renders errors as HTML unless the client asks for JSON.
#[middleware]
pub async fn accept_json(mut request: Request, next: Next) -> Response {
    request
        .headers_mut()
        .insert(header::ACCEPT, header::HeaderValue::from_static("application/json"));
    next.run(request).await
}

/// Signs a request in with an API key when it carries a bearer token, and with the session cookie otherwise. A
/// request with a bearer token never falls back to the session.
#[derive(Debug, Clone, Copy, Default)]
pub struct AuthenticateSessionOrKey;

impl Middleware for AuthenticateSessionOrKey {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        if request.bearer_token().is_some() {
            Authenticate::via::<ApiKeys>().handle(request, next).await
        } else {
            check_impersonation(&request).await?;
            Authenticate.handle(request, next).await
        }
    }
}

/// Ends an impersonation whose admin was deleted, lost root access or changed their password since it began. The
/// request fails rather than carrying on as whoever the browser's "remember me" cookie belongs to.
async fn check_impersonation(request: &Request) -> laravel::Result<()> {
    let Some(impersonation) = Impersonation::current(request) else {
        return Ok(());
    };
    if impersonation.admin().await?.is_none() {
        request.session()?.invalidate()?;
        return Err(laravel::abort(401));
    }
    let user: Option<User> = request.user().await?;
    if user.is_some_and(|user| user.id != impersonation.user_id) {
        Impersonation::forget(request)?;
    }

    Ok(())
}

/// Sessions for everything but bearer-token requests. An API client sends no cookie back, so starting a session
/// would store a new, never-used session row on every call.
#[derive(Debug, Clone, Copy, Default)]
pub struct StartSessionUnlessBearer;

impl Middleware for StartSessionUnlessBearer {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        if request.bearer_token().is_some() {
            Ok(next.run(request).await)
        } else {
            StartSession.handle(request, next).await
        }
    }
}

/// CSRF protection for everything but bearer-token requests. A browser never attaches an `Authorization` header on
/// its own, so another site can't forge one; only cookie-authenticated requests need the check.
#[derive(Debug, Clone, Default)]
pub struct VerifyCsrfUnlessBearer(PreventRequestForgery);

impl Middleware for VerifyCsrfUnlessBearer {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        if request.bearer_token().is_some() {
            Ok(next.run(request).await)
        } else {
            self.0.handle(request, next).await
        }
    }
}

/// Keeps account-security actions (password, email, two-factor, keys) to signed-in browser sessions, so a leaked
/// API key can't be used to take over the account.
#[middleware]
pub async fn session_only(request: Request, next: Next) -> laravel::Result<Response> {
    if request.bearer_token().is_some() {
        return Err(laravel::abort_with(403, "This action can't be done with an API key."));
    }

    Ok(next.run(request).await)
}

/// Keeps an admin who's impersonating someone from changing how that user signs in, or making keys that would
/// still work afterwards.
#[middleware]
pub async fn not_impersonating(request: Request, next: Next) -> laravel::Result<Response> {
    if Impersonation::current(&request).is_some() {
        return Err(laravel::abort_with(
            403,
            "You can't do this while impersonating someone.",
        ));
    }

    Ok(next.run(request).await)
}

/// Marks the 403 of [`two_factor_policy`], so the SPA can send the user to set it up.
pub const TWO_FACTOR_REQUIRED: &str = "x-two-factor-required";

/// Turns away users who must have two-factor authentication but haven't set it up. Runs after authentication, and
/// covers account API keys too.
#[middleware]
pub async fn two_factor_policy(request: Request, next: Next) -> laravel::Result<Response> {
    if let Some(user) = request.user::<User>().await?
        && two_factor::missing(&user).await?
    {
        return Err(laravel::abort_with(403, two_factor::REQUIRED).with_header(TWO_FACTOR_REQUIRED, "1"));
    }

    Ok(next.run(request).await)
}

/// Lets through admins whose roles cover the area: reading it for `GET`, managing it for anything else. Root admins
/// get through everywhere, and they're the only ones let into [`Area::Root`]. Runs after authentication.
#[middleware]
pub async fn admin_area(request: Request, next: Next, area: Area) -> laravel::Result<Response> {
    let Some(user): Option<User> = request.user().await? else {
        return Err(laravel::abort_with(403, "This action needs an administrator."));
    };
    let needs = if matches!(request.method().as_str(), "GET" | "HEAD") {
        Access::Read
    } else {
        Access::Write
    };
    if !AdminAccess::of(&user).await?.can(area, needs) {
        return Err(laravel::abort_with(403, "Your admin roles don't allow this."));
    }

    Ok(next.run(request).await)
}
