use laravel::auth::Authenticate;
use laravel::http::middleware::PreventRequestForgery;
use laravel::http::{Middleware, Next, header, middleware};
use laravel::prelude::*;
use laravel::session::StartSession;

use crate::http::guards::ApiKeys;
use crate::models::User;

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
            Authenticate.handle(request, next).await
        }
    }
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

/// Only root administrators get past this. Runs after authentication.
#[middleware]
pub async fn root_admin(request: Request, next: Next) -> laravel::Result<Response> {
    let user: Option<User> = request.user().await?;
    if !user.is_some_and(|user| user.root_admin) {
        return Err(laravel::abort_with(403, "This action needs an administrator."));
    }

    Ok(next.run(request).await)
}
