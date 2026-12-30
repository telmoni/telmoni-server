//! Environment handling shared with the development launcher. Keep this
//! module independent of Topcoat so xtask can run before building the site.

use std::env::{self, VarError};

pub(crate) fn read(name: &str, default: &str) -> Result<String, String> {
    match env::var(name) {
        Ok(value) => Ok(value),
        Err(VarError::NotPresent) => Ok(default.to_owned()),
        Err(VarError::NotUnicode(_)) => Err(format!("{name} must be valid Unicode")),
    }
}

/// The preview listener. Static exports do not need a host or port.
pub struct Preview {
    pub host: String,
    pub port: u16,
}

impl Preview {
    /// Read the bind address, defaulting to the local preview.
    ///
    /// # Errors
    ///
    /// An environment value is malformed or the port is out of range.
    pub fn from_env() -> Result<Self, String> {
        let host = read("HOST", "127.0.0.1")?;
        if host.is_empty() || host.contains(char::is_whitespace) {
            return Err("HOST must be a hostname or IP address".into());
        }
        let port = read("PORT", "3000")?
            .parse()
            .map_err(|_| "PORT must be a port number from 0 to 65535")?;
        Ok(Self { host, port })
    }
}
