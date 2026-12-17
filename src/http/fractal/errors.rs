//! Errors on `/api/application` in the old panel's shape:
//! `{"errors": [{"code": "NotFoundHttpException", "status": "404", "detail": "..."}]}`.

use laravel::http::{Request, Response, StatusCode};
use laravel::prelude::*;
use laravel::validation::InvalidInput;
use serde_json::{Value, json};

/// A failure the old panel reported under its own name, like `HasActiveNodesException`.
#[derive(Debug, thiserror::Error)]
#[error("{detail}")]
pub struct ApiError {
    pub code: &'static str,
    pub detail: String,
}

/// An error that renders as `{"code": code, "status": status, "detail": detail}`.
pub fn api_error(code: &'static str, status: StatusCode, detail: impl Into<String>) -> laravel::Error {
    laravel::Error::new(
        status,
        ApiError {
            code,
            detail: detail.into(),
        },
    )
}

const PREFIX: &str = "/api/application/";

/// Rewrites the error responses of `/api/application`; others pass through untouched.
pub fn respond(response: Response, error: &laravel::Error, request: &Request) -> Response {
    if !request.path().starts_with(PREFIX) {
        return response;
    }

    // The panel reports Wings being unreachable as a 502; the old panel called it a 504.
    let status = match response.status() {
        StatusCode::BAD_GATEWAY => StatusCode::GATEWAY_TIMEOUT,
        status => status,
    };
    Response::new((status, Json(json!({ "errors": errors(error, status) }))))
}

fn errors(error: &laravel::Error, status: StatusCode) -> Vec<Value> {
    if let Some(invalid) = error.downcast_ref::<InvalidInput>() {
        return invalid
            .errors()
            .iter()
            .flat_map(|(field, messages)| {
                messages.iter().map(move |message| {
                    json!({
                        "code": "ValidationException",
                        "status": "422",
                        "detail": message,
                        "meta": { "source_field": field },
                    })
                })
            })
            .collect();
    }
    if let Some(error) = error.downcast_ref::<ApiError>() {
        return vec![entry(error.code, status, &error.detail)];
    }

    let message = error.to_string();
    let (code, detail) = match status.as_u16() {
        400 | 409 => ("DisplayException", message.as_str()),
        401 => ("AuthenticationException", "Unauthenticated."),
        403 => ("AccessDeniedHttpException", message.as_str()),
        404 => (
            "NotFoundHttpException",
            "The requested resource could not be found on the server.",
        ),
        405 => ("MethodNotAllowedHttpException", message.as_str()),
        429 => ("TooManyRequestsHttpException", "Too Many Attempts."),
        504 => (
            "DaemonConnectionException",
            "Could not establish a connection to the machine running this server. Please try again.",
        ),
        500.. => (
            "HttpException",
            "An unexpected error was encountered while processing this request, please try again.",
        ),
        _ => ("HttpException", message.as_str()),
    };

    vec![entry(code, status, detail)]
}

fn entry(code: &str, status: StatusCode, detail: &str) -> Value {
    json!({ "code": code, "status": status.as_u16().to_string(), "detail": detail })
}
