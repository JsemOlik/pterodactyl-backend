use laravel::http::{Next, header, middleware};
use laravel::prelude::*;

/// SPA API routes live in the `web` group, which renders errors as HTML unless the client asks for JSON.
#[middleware]
pub async fn accept_json(mut request: Request, next: Next) -> Response {
    request
        .headers_mut()
        .insert(header::ACCEPT, header::HeaderValue::from_static("application/json"));
    next.run(request).await
}
