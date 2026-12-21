//! TOTP (RFC 6238) and recovery codes for signing in with a second factor.

use laravel::model::{create, update};
use sha2::{Digest, Sha256};
use totp_rs::{Builder, Secret, Totp};

use crate::models::{AdminAccess, RecoveryCode, User};
use crate::settings::{Settings, TwoFactorPolicy};

pub const RECOVERY_CODES: usize = 10;

/// A new random secret, base32-encoded as authenticator apps expect it.
pub fn new_secret() -> String {
    Secret::generate().to_base32()
}

/// The authenticator for a secret: SHA-1, 6 digits, 30-second steps, accepting one step of clock drift. The issuer,
/// the panel's name, only labels the account in authenticator apps.
pub fn authenticator(secret: &str, account: &str, issuer: String) -> laravel::Result<Totp> {
    Ok(Builder::new()
        .with_secret(Secret::try_from_base32(secret)?)
        .with_skew(1)
        .with_issuer(Some(issuer))
        .with_account_name(account)
        .build()?)
}

fn now() -> u64 {
    laravel::now().timestamp().as_second().unsigned_abs()
}

/// Checks a code against the user's secret and records its step, so the same code is never accepted twice.
pub async fn verify(user: &User, code: &str) -> laravel::Result<bool> {
    let Some(secret) = user.totp_secret.as_deref() else {
        return Ok(false);
    };
    let code: String = code.chars().filter(|c| !c.is_whitespace()).collect();

    let Some(step) = authenticator(secret, &user.email, String::new())?.check(&code, now()) else {
        return Ok(false);
    };
    let step = i64::try_from(step)?;

    // Conditional on the stored step so two concurrent requests can't both spend the same code.
    let claimed = update!(User::query().filter(
        User::id.eq(user.id) & (User::totp_last_step.is_null() | User::totp_last_step.lt(step))
    ) {
        totp_last_step: step,
    })
    .await?;

    Ok(claimed == 1)
}

fn hash(code: &str) -> String {
    let normalized: String = code
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();

    hex::encode(Sha256::digest(normalized.as_bytes()))
}

/// Replaces the user's recovery codes and returns the new ones. They are only stored hashed.
pub async fn regenerate_recovery_codes(user: &User) -> laravel::Result<Vec<String>> {
    RecoveryCode::query()
        .filter(RecoveryCode::user_id.eq(user.id))
        .delete()
        .await?;

    let mut codes = Vec::with_capacity(RECOVERY_CODES);
    for _ in 0..RECOVERY_CODES {
        let random = laravel::str::random(10).to_lowercase();
        let code = format!("{}-{}", &random[..5], &random[5..]);

        create!(RecoveryCode {
            user_id: user.id,
            code_hash: hash(&code),
        })
        .await?;
        codes.push(code);
    }

    Ok(codes)
}

/// Spends one of the user's unused recovery codes.
pub async fn use_recovery_code(user: &User, code: &str) -> laravel::Result<bool> {
    let spent = update!(RecoveryCode::query().filter(
        RecoveryCode::user_id.eq(user.id) & RecoveryCode::code_hash.eq(hash(code)) & RecoveryCode::used_at.is_null()
    ) {
        used_at: laravel::now(),
    })
    .await?;

    Ok(spent == 1)
}

/// What users who must set up two-factor authentication are told.
pub const REQUIRED: &str = "Two-factor authentication is required on this account in order to access this endpoint.";

/// Whether the panel requires two-factor authentication of the user.
pub async fn required(user: &User) -> laravel::Result<bool> {
    Ok(match Settings::load().await?.security.two_factor {
        TwoFactorPolicy::Optional => false,
        TwoFactorPolicy::Admins => AdminAccess::of(user).await?.any(),
        TwoFactorPolicy::Everyone => true,
    })
}

/// Whether the user must have two-factor authentication, but hasn't set it up. A passkey doesn't count: the password
/// alone would still sign them in.
pub async fn missing(user: &User) -> laravel::Result<bool> {
    Ok(!user.has_two_factor() && required(user).await?)
}
