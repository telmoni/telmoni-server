//! OpenID Connect sign-in, independent of session storage.

mod config;
mod oidc;

pub use config::OidcConfig;
pub use oidc::Oidc;
