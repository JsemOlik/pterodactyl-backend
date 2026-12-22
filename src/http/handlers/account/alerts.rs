use laravel::auth::Authenticated;
use laravel::prelude::*;

use crate::alerts::{self, AlertSettings};
use crate::models::User;

/// Which emails the account gets when something goes wrong.
#[utoipa::path(
    get,
    path = "/api/v1/account/alerts", operation_id = "getAlertSettings",
    tag = "account",
    responses((status = 200, body = AlertSettings))
)]
pub async fn show(Authenticated(user): Authenticated<User>) -> Json<AlertSettings> {
    Json(user.alert_settings())
}

/// Choose which emails the account gets.
#[utoipa::path(
    put,
    path = "/api/v1/account/alerts", operation_id = "updateAlertSettings",
    tag = "account",
    request_body = AlertSettings,
    responses((status = 200, body = AlertSettings), (status = 422))
)]
pub async fn update(
    Authenticated(user): Authenticated<User>,
    Valid(settings): Valid<AlertSettings>,
) -> laravel::Result<Json<AlertSettings>> {
    alerts::save_settings(&user, settings.clone()).await?;

    Ok(Json(settings))
}
