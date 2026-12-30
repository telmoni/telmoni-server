//! Sign-in settings, from the environment.

use openidconnect::{ClientSecret, IssuerUrl, RedirectUrl, url::Url};

use crate::oidc::secure_endpoint;

/// One OpenID Connect provider: any that speaks discovery. Dex locally.
#[derive(Debug, Clone)]
pub struct OidcConfig {
    pub(crate) issuer: IssuerUrl,
    pub(crate) client_id: String,
    /// Its `Debug` is `ClientSecret([redacted])`.
    pub(crate) client_secret: ClientSecret,
    /// Where the provider sends the person back; registered with the provider.
    pub(crate) redirect_url: RedirectUrl,
    /// Send PKCE (`OIDC_PKCE`, on unless `false`). Leave it on: turn it off
    /// only for a provider that refuses it for confidential clients.
    pub(crate) pkce: bool,
    /// How the client secret reaches the token endpoint (`OIDC_CLIENT_AUTH`).
    pub(crate) client_auth: ClientAuth,
}

/// `client_secret_basic` (an Authorization header, the OIDC default) or
/// `client_secret_post` (in the form body).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientAuth {
    Basic,
    Post,
}

/// A setting refused, by name and never by value.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum ConfigError {
    #[error("{0} is not set")]
    Unset(&'static str),
    #[error("{key} must be {expected}")]
    Invalid {
        key: &'static str,
        expected: &'static str,
    },
}

const SECURE: &str = "HTTPS (or loopback HTTP locally), without credentials or a fragment";

impl OidcConfig {
    /// `None` when none of the four provider settings is set (sign-in is off);
    /// an error when only some are. The redirect must share `public`'s origin.
    ///
    /// # Errors
    /// A setting missing or refused, by `setting` or here.
    pub fn from_settings(
        setting: impl Fn(&str) -> anyhow::Result<Option<String>>,
        public: &str,
    ) -> anyhow::Result<Option<Self>> {
        Self::read(setting, public)
    }

    fn read<E: From<ConfigError>>(
        get: impl Fn(&'static str) -> Result<Option<String>, E>,
        public: &str,
    ) -> Result<Option<Self>, E> {
        // Trimmed, so a secret mounted from a file keeps no newline.
        let get = |key| -> Result<Option<String>, E> {
            Ok(get(key)?
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty()))
        };
        let issuer = get("OIDC_ISSUER")?;
        let id = get("OIDC_CLIENT_ID")?;
        let secret = get("OIDC_CLIENT_SECRET")?;
        let redirect = get("OIDC_REDIRECT_URL")?;
        if issuer.is_none() && id.is_none() && secret.is_none() && redirect.is_none() {
            return Ok(None);
        }
        let pkce = match get("OIDC_PKCE")?.as_deref() {
            None | Some("true") => true,
            Some("false") => false,
            Some(_) => return Err(invalid("OIDC_PKCE", "true or false").into()),
        };
        let client_auth = match get("OIDC_CLIENT_AUTH")?.as_deref() {
            None | Some("basic") => ClientAuth::Basic,
            Some("post") => ClientAuth::Post,
            Some(_) => return Err(invalid("OIDC_CLIENT_AUTH", "basic or post").into()),
        };
        let issuer = IssuerUrl::new(issuer.ok_or(ConfigError::Unset("OIDC_ISSUER"))?)
            .map_err(|_| invalid("OIDC_ISSUER", "a URL"))?;
        if !secure_endpoint(issuer.url(), true) {
            return Err(invalid("OIDC_ISSUER", SECURE).into());
        }
        let client_id = id.ok_or(ConfigError::Unset("OIDC_CLIENT_ID"))?;
        let client_secret =
            ClientSecret::new(secret.ok_or(ConfigError::Unset("OIDC_CLIENT_SECRET"))?);
        let redirect_url =
            RedirectUrl::new(redirect.ok_or(ConfigError::Unset("OIDC_REDIRECT_URL"))?)
                .map_err(|_| invalid("OIDC_REDIRECT_URL", "a URL"))?;
        if !secure_endpoint(redirect_url.url(), true) {
            return Err(invalid("OIDC_REDIRECT_URL", SECURE).into());
        }
        // Signed in elsewhere, a person's links from PUBLIC_URL, invitations
        // among them, would reach a site without their session.
        let public = Url::parse(public).map_err(|_| invalid("PUBLIC_URL", "a URL"))?;
        if redirect_url.url().origin() != public.origin() {
            return Err(invalid(
                "OIDC_REDIRECT_URL",
                "on PUBLIC_URL's address: {PUBLIC_URL}/auth/callback",
            )
            .into());
        }
        Ok(Some(Self {
            issuer,
            client_id,
            client_secret,
            redirect_url,
            pkce,
            client_auth,
        }))
    }
}

const fn invalid(key: &'static str, expected: &'static str) -> ConfigError {
    ConfigError::Invalid { key, expected }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PUBLIC: &str = "https://telmoni.example";

    fn read(pairs: &[(&'static str, &str)]) -> Result<Option<OidcConfig>, ConfigError> {
        OidcConfig::read(
            |key| {
                Ok(pairs
                    .iter()
                    .find(|(name, _)| *name == key)
                    .map(|(_, value)| (*value).to_owned()))
            },
            PUBLIC,
        )
    }

    const ALL: [(&str, &str); 4] = [
        ("OIDC_ISSUER", "https://issuer.example"),
        ("OIDC_CLIENT_ID", "telmoni"),
        ("OIDC_CLIENT_SECRET", "s3cret-marker"),
        ("OIDC_REDIRECT_URL", "https://telmoni.example/auth/callback"),
    ];

    /// With `pair` in place of its setting, the four core settings.
    fn with(pair: (&'static str, &'static str)) -> Vec<(&'static str, &'static str)> {
        let mut pairs: Vec<_> = ALL
            .iter()
            .filter(|(key, _)| *key != pair.0)
            .copied()
            .collect();
        pairs.push(pair);
        pairs
    }

    /// Printing the settings never prints the secret.
    #[test]
    fn debug_leaves_the_secret_out() {
        let config = read(&ALL).unwrap().unwrap();
        let shown = format!("{config:?}");
        assert!(!shown.contains("s3cret-marker"), "{shown}");
        assert!(shown.contains("[redacted]"));
    }

    /// None is off, some is a mistake, and every value is trimmed.
    #[test]
    fn settings_are_all_or_nothing_and_trimmed() {
        assert!(read(&[]).unwrap().is_none());
        assert!(read(&[("OIDC_ISSUER", "  ")]).unwrap().is_none());
        assert_eq!(
            read(&[("OIDC_ISSUER", "https://issuer.example")]).unwrap_err(),
            ConfigError::Unset("OIDC_CLIENT_ID")
        );
        let config = read(&[
            ("OIDC_ISSUER", " https://issuer.example\n"),
            ("OIDC_CLIENT_ID", "telmoni "),
            ("OIDC_CLIENT_SECRET", "s3cret-marker\n"),
            (
                "OIDC_REDIRECT_URL",
                "\thttps://telmoni.example/auth/callback",
            ),
        ])
        .unwrap()
        .unwrap();
        assert_eq!(config.issuer.as_str(), "https://issuer.example");
        assert_eq!(config.client_id, "telmoni");
        assert_eq!(config.client_secret.secret(), "s3cret-marker");
        assert_eq!(
            config.redirect_url.as_str(),
            "https://telmoni.example/auth/callback"
        );
        assert!(config.pkce);
        assert_eq!(config.client_auth, ClientAuth::Basic);
    }

    /// The two switches take their words, and nothing else.
    #[test]
    fn pkce_and_client_authentication_are_switches() {
        let mut pairs = ALL.to_vec();
        pairs.extend([("OIDC_PKCE", "false"), ("OIDC_CLIENT_AUTH", "post")]);
        let config = read(&pairs).unwrap().unwrap();
        assert!(!config.pkce);
        assert_eq!(config.client_auth, ClientAuth::Post);
        for (key, value, expected) in [
            ("OIDC_PKCE", "off", "true or false"),
            ("OIDC_CLIENT_AUTH", "header", "basic or post"),
        ] {
            let mut pairs = ALL.to_vec();
            pairs.push((key, value));
            assert_eq!(
                read(&pairs).unwrap_err(),
                ConfigError::Invalid { key, expected }
            );
        }
    }

    /// The issuer and the way back need HTTPS, and the way back is the site's own address.
    #[test]
    fn the_issuer_and_redirect_are_refused_unless_secure_and_ours() {
        for (pair, key, expected) in [
            (
                ("OIDC_ISSUER", "http://issuer.example"),
                "OIDC_ISSUER",
                SECURE,
            ),
            (("OIDC_ISSUER", "issuer"), "OIDC_ISSUER", "a URL"),
            (
                ("OIDC_REDIRECT_URL", "http://telmoni.example/auth/callback"),
                "OIDC_REDIRECT_URL",
                SECURE,
            ),
            (
                (
                    "OIDC_REDIRECT_URL",
                    "https://telmoni.example.org/auth/callback",
                ),
                "OIDC_REDIRECT_URL",
                "on PUBLIC_URL's address: {PUBLIC_URL}/auth/callback",
            ),
            (
                (
                    "OIDC_REDIRECT_URL",
                    "https://telmoni.example:8443/auth/callback",
                ),
                "OIDC_REDIRECT_URL",
                "on PUBLIC_URL's address: {PUBLIC_URL}/auth/callback",
            ),
        ] {
            assert_eq!(
                read(&with(pair)).unwrap_err(),
                ConfigError::Invalid { key, expected },
                "{pair:?}"
            );
        }
        let local = OidcConfig::read::<ConfigError>(
            |key| {
                Ok(match key {
                    "OIDC_ISSUER" => Some("http://127.0.0.1:5556/dex".into()),
                    "OIDC_REDIRECT_URL" => Some("http://127.0.0.1:3000/auth/callback".into()),
                    "OIDC_CLIENT_ID" | "OIDC_CLIENT_SECRET" => Some("telmoni".into()),
                    _ => None,
                })
            },
            "http://127.0.0.1:3000",
        );
        assert!(local.unwrap().is_some(), "loopback HTTP for development");
        let default_port = (
            "OIDC_REDIRECT_URL",
            "https://telmoni.example:443/auth/callback",
        );
        assert!(read(&with(default_port)).is_ok());
    }

    /// Origins compare canonical hosts and effective ports independently of the mount path.
    #[test]
    fn a_redirect_shares_the_public_origin() {
        let read = |redirect: &str| {
            OidcConfig::read::<ConfigError>(
                |key| {
                    Ok(Some(
                        match key {
                            "OIDC_REDIRECT_URL" => redirect,
                            "OIDC_ISSUER" => "https://issuer.example",
                            "OIDC_CLIENT_ID" | "OIDC_CLIENT_SECRET" => "fixture",
                            _ => return Ok(None),
                        }
                        .into(),
                    ))
                },
                "https://xn--bcher-kva.example/site",
            )
        };
        assert!(
            read("https://bücher.example:443/site/auth/callback")
                .unwrap()
                .is_some()
        );
        assert!(read("https://bücher.example/other-path").unwrap().is_some());
        assert!(read("https://bücher.example:444/site/auth/callback").is_err());
    }
}
