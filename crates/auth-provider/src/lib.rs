//! The provider contract: a provider identifies the person without owning their
//! session storage or the application's account rules.
//!
//! `Auth` runs the flow and keeps its secrets: it makes the state, nonce and
//! PKCE verifier, remembers them, and checks the callback came back to the
//! browser that started it (the web layer hands it the browser's cookie). A
//! provider only builds the URL to send the browser to, trades the code it
//! returns for who signed in, and ends its own sessions where it has them.

use async_trait::async_trait;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rand::Rng;
use sha2::{Digest, Sha256};
use telmoni_types::Error;

/// A [`new_token`]'s random bytes.
const TOKEN_BYTES: usize = 32;

/// How long a [`new_token`] is: unpadded base64 carries six bits a character.
pub const TOKEN_LEN: usize = (TOKEN_BYTES * 8).div_ceil(6);

/// A fresh token: 256 random bits, URL-safe.
#[must_use]
pub fn new_token() -> String {
    let mut bytes = [0u8; TOKEN_BYTES];
    rand::rng().fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

fn s256(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// The S256 challenge (RFC 7636 §4.2) a client's verifier answers; `None` for
/// a verifier §4.1 does not allow: 43 to 128 unreserved characters.
#[must_use]
pub fn pkce_challenge(verifier: &str) -> Option<String> {
    let allowed = |b: u8| b.is_ascii_alphanumeric() || b"-._~".contains(&b);
    ((43..=128).contains(&verifier.len()) && verifier.bytes().all(allowed)).then(|| s256(verifier))
}

/// Whether `text` could be an S256 challenge: 32 bytes, unpadded base64url.
#[must_use]
pub fn is_pkce_challenge(text: &str) -> bool {
    text.len() == 43
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Whether `text` is a [`new_token`]'s encoding, so junk is refused before any
/// lookup. The engine refuses padding and stray trailing bits, so each token
/// has one spelling.
#[must_use]
pub fn is_token(text: &str) -> bool {
    let mut bytes = [0u8; TOKEN_BYTES];
    text.len() == TOKEN_LEN
        && URL_SAFE_NO_PAD
            .decode_slice(text, &mut bytes)
            .is_ok_and(|decoded| decoded == TOKEN_BYTES)
}

/// What a person is shown when the provider will not complete their sign-in:
/// fixed words, so nothing the provider said reaches them.
#[must_use]
pub fn refused() -> Error {
    Error::Forbidden("The sign-in could not be completed. Try again.".into())
}

/// One sign-in in flight: what its callback must present.
pub struct Attempt {
    /// Echoed back by the provider; ties the callback to this attempt.
    pub state: String,
    /// For providers that sign an ID token: checked inside it.
    pub nonce: String,
    /// PKCE: the secret whose hash the authorize URL carries.
    pub pkce_verifier: String,
}

impl Attempt {
    /// A new sign-in's values: 256 random bits each.
    #[must_use]
    pub fn start() -> Self {
        Self {
            state: new_token(),
            nonce: new_token(),
            pkce_verifier: new_token(),
        }
    }

    /// The PKCE challenge for this attempt's verifier (S256).
    #[must_use]
    pub fn pkce_challenge(&self) -> String {
        s256(&self.pkce_verifier)
    }
}

/// Which screen the provider opens on. A person's first sign-in creates
/// their account either way; this only picks what they see first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    SignIn,
    SignUp,
}

/// Who the provider says signed in.
pub struct Identity {
    /// The namespace `subject` is unique in, fixed for a deployment: a person
    /// is the (issuer, subject) pair.
    pub issuer: String,
    pub subject: String,
    pub email: Option<Email>,
    pub name: Option<String>,
    /// The provider's own session, when signing out must end it too. A
    /// provider that returns one overrides [`SignIn::revoke_session`] and
    /// [`SignIn::logout_url`].
    pub provider_session: Option<String>,
}

/// The issuer alone: the rest names a person and their provider session.
impl std::fmt::Debug for Identity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Identity")
            .field("issuer", &self.issuer)
            .finish_non_exhaustive()
    }
}

/// The address the provider shares. Verified, the provider vouches it is
/// theirs: an invitation sent to it can then be found in their account.
pub enum Email {
    Verified(String),
    Unverified(String),
}

impl Email {
    /// `address`, verified only when the provider says so.
    #[must_use]
    pub fn new(address: String, verified: bool) -> Self {
        if verified {
            Self::Verified(address)
        } else {
            Self::Unverified(address)
        }
    }
}

/// `Auth` sets no deadline. Providers bound each HTTP call and log each
/// failure once without personal data or provider-supplied text.
#[async_trait]
pub trait SignIn: Send + Sync {
    /// Where to send the browser to sign in, opening on `screen` where the
    /// provider has one (a provider without a sign-up screen shows sign-in).
    /// `email` only prefills the form: the provider must still prove the
    /// identity, and one without hints ignores it.
    ///
    /// # Errors
    /// `Error::Internal` only, for a configuration fault.
    fn authorize_url(
        &self,
        attempt: &Attempt,
        screen: Screen,
        email: Option<&str>,
    ) -> Result<String, Error>;

    /// Whether the provider has a sign-up screen. Where it has none, whoever
    /// runs it adds people there, and signing in is the only way in.
    fn has_sign_up(&self) -> bool {
        true
    }

    /// Trade the code the provider sent back for who signed in.
    ///
    /// # Errors
    /// - `Error::Forbidden` refuses this attempt or account in fixed words,
    ///   logged as `auth.sign_in.refused` on `telmoni_security`: [`refused`]
    ///   for an explicitly rejected grant or a token that fails verification.
    ///   A deployment may explain an account refusal in its own fixed words.
    /// - `Error::Internal` covers transport, configuration and provider failures,
    ///   including unrecognized or unreadable answers and unavailable verification
    ///   keys. The provider logs at ERROR, or WARN for a throttle.
    async fn finish(&self, code: String, attempt: &Attempt) -> Result<Identity, Error>;

    /// End a remote session; local invalidation must happen first.
    ///
    /// # Errors
    /// When the provider does not confirm the session ended; one already gone
    /// is `Ok`. Only a provider that returns sessions is asked, so the default
    /// fails rather than report an end it never made.
    async fn revoke_session(&self, _provider_session: &str) -> Result<(), Error> {
        Err(Error::Internal)
    }

    /// Where to send the browser to end the provider's session too, coming
    /// back to `return_to`. `None`: ending ours is enough.
    fn logout_url(&self, _provider_session: &str, _return_to: &str) -> Option<String> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_challenge_is_the_rfc_7636_hash_of_the_verifier() {
        // RFC 7636, appendix B.
        let attempt = Attempt {
            state: String::new(),
            nonce: String::new(),
            pkce_verifier: "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk".into(),
        };
        assert_eq!(
            attempt.pkce_challenge(),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn attempts_are_fresh() {
        let (a, b) = (Attempt::start(), Attempt::start());
        assert_ne!(a.state, b.state);
        assert_ne!(a.pkce_verifier, b.pkce_verifier);
        assert_ne!(a.state, a.nonce);
    }

    /// Every token passes `is_token`; a character too many, too few or outside
    /// the alphabet does not, nor a second spelling of the same bytes.
    #[test]
    fn tokens_have_one_shape() {
        let token = new_token();
        assert_eq!(token.len(), TOKEN_LEN);
        assert_eq!(TOKEN_LEN, 43);
        assert!(is_token(&token));
        assert!(!is_token(&token[1..]));
        assert!(!is_token(&format!("{token}a")));
        assert!(!is_token(&format!("{}+", &token[1..])));
        assert!(!is_token(&format!("{}é", &token[2..])));
        assert!(!is_token(&format!("{}=", &token[1..])));
        // The last character's two unused bits, set, spell the same bytes
        // another way.
        let zero = URL_SAFE_NO_PAD.encode([0u8; TOKEN_BYTES]);
        assert!(is_token(&zero));
        assert!(!is_token(&format!("{}B", &zero[..TOKEN_LEN - 1])));
    }

    /// A provider that keeps the default reports a session it is asked to end as not ended.
    #[test]
    fn the_default_revocation_fails() {
        struct Sessionless;

        #[async_trait]
        impl SignIn for Sessionless {
            fn authorize_url(
                &self,
                _: &Attempt,
                _: Screen,
                _: Option<&str>,
            ) -> Result<String, Error> {
                Err(Error::Internal)
            }

            async fn finish(&self, _: String, _: &Attempt) -> Result<Identity, Error> {
                Err(Error::Internal)
            }
        }

        let provider = Sessionless;
        let mut revoking = provider.revoke_session("session-fixture");
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        assert_eq!(
            revoking.as_mut().poll(&mut context),
            std::task::Poll::Ready(Err(Error::Internal))
        );
        assert_eq!(provider.logout_url("session-fixture", "/"), None);
    }

    /// Debug shows who vouches, never who signed in or their session.
    #[test]
    fn an_identity_prints_only_its_issuer() {
        let identity = Identity {
            issuer: "https://issuer.example".into(),
            subject: "subject-fixture".into(),
            email: Some(Email::Verified("ada@example.com".into())),
            name: Some("Ada".into()),
            provider_session: Some("session-fixture".into()),
        };
        assert_eq!(
            format!("{identity:?}"),
            r#"Identity { issuer: "https://issuer.example", .. }"#
        );
    }
}
