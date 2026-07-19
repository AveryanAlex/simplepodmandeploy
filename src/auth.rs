use std::{
    fmt,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey, Header, Validation, decode, encode};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::patterns::image_matches_any;

pub const MIN_JWT_SECRET_BYTES: usize = 32;

#[derive(Clone)]
pub struct JwtSettings {
    secret: String,
}

impl fmt::Debug for JwtSettings {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("JwtSettings")
            .field("secret", &"[REDACTED]")
            .finish()
    }
}

impl JwtSettings {
    pub fn try_new(secret: String) -> Result<Self, TokenError> {
        if secret.trim().is_empty() {
            return Err(TokenError::EmptySecret);
        }
        if secret.len() < MIN_JWT_SECRET_BYTES {
            return Err(TokenError::WeakSecret {
                minimum: MIN_JWT_SECRET_BYTES,
            });
        }

        Ok(Self { secret })
    }

    pub fn new(secret: String) -> Self {
        Self::try_new(secret).expect("JWT secret must not be empty")
    }

    fn encoding_key(&self) -> EncodingKey {
        EncodingKey::from_secret(self.secret.as_bytes())
    }

    fn decoding_key(&self) -> DecodingKey {
        DecodingKey::from_secret(self.secret.as_bytes())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenClaims {
    pub exp: u64,
    pub iat: u64,
    pub images: Vec<String>,
}

impl TokenClaims {
    pub fn allows_all(&self, requested_images: &[String]) -> bool {
        requested_images
            .iter()
            .all(|image| image_matches_any(image, &self.images))
    }
}

pub fn issue_token(
    settings: &JwtSettings,
    images: Vec<String>,
    expires_in: Duration,
) -> Result<String, TokenError> {
    if images.is_empty() {
        return Err(TokenError::NoAllowedImages);
    }

    let now = unix_timestamp();
    let claims = TokenClaims {
        iat: now,
        exp: now + expires_in.as_secs(),
        images: images
            .into_iter()
            .map(|image| image.trim().to_string())
            .collect(),
    };

    encode(
        &Header::new(Algorithm::HS256),
        &claims,
        &settings.encoding_key(),
    )
    .map_err(TokenError::Invalid)
}

pub fn verify_token(settings: &JwtSettings, token: &str) -> Result<TokenClaims, TokenError> {
    let validation = Validation::new(Algorithm::HS256);
    let data = decode::<TokenClaims>(token, &settings.decoding_key(), &validation)
        .map_err(TokenError::Invalid)?;

    Ok(data.claims)
}

fn unix_timestamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock must be after Unix epoch")
        .as_secs()
}

#[derive(Debug, Error)]
pub enum TokenError {
    #[error("JWT secret must not be empty")]
    EmptySecret,
    #[error("JWT secret must be at least {minimum} bytes")]
    WeakSecret { minimum: usize },
    #[error("at least one allowed image pattern is required")]
    NoAllowedImages,
    #[error("invalid token: {0}")]
    Invalid(jsonwebtoken::errors::Error),
}
