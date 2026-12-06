//! Argon2id password hashing (PHC string format).
//!
//! A wrong password and a malformed stored hash both fail verification —
//! we never distinguish them to the caller, and the stored hash never
//! leaves the database.

use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::{Algorithm, Argon2, Params, Version};

use crate::error::ApiError;

/// OWASP-recommended minimum parameters for Argon2id.
fn argon2() -> Result<Argon2<'static>, ApiError> {
    let params = Params::new(19 * 1024, 2, 1, Some(32)).map_err(ApiError::internal)?;
    Ok(Argon2::new(Algorithm::Argon2id, Version::V0x13, params))
}

pub fn hash_password(password: &str) -> Result<String, ApiError> {
    let salt = SaltString::generate(&mut argon2::password_hash::rand_core::OsRng);
    let hash = argon2()?
        .hash_password(password.as_bytes(), &salt)
        .map_err(ApiError::internal)?;
    Ok(hash.to_string())
}

/// Verify a password against a stored hash. Returns `Err` only for a
/// malformed stored hash (a server-side problem); a wrong password is
/// `Ok(false)`.
pub fn verify_password(password: &str, hash: &str) -> Result<bool, ApiError> {
    let parsed = PasswordHash::new(hash).map_err(|e| {
        // A stored hash we cannot parse is a server-side problem, not a
        // client error; log the detail, return the generic message.
        tracing::error!(err = %e, "stored password hash is malformed");
        ApiError::Internal("internal server error".to_string())
    })?;
    Ok(argon2()?
        .verify_password(password.as_bytes(), &parsed)
        .is_ok())
}
