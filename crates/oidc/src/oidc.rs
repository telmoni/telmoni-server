//! The core's [`SignIn`]: any OpenID Connect provider, by discovery. The
//! authorization code flow with PKCE, and the ID token checked (signature,
//! issuer, audience, expiry and the attempt's nonce).
//!
//! Sign-up: a provider that lists `create` in `prompt_values_supported`
//! (OpenID Connect Prompt Create 1.0) opens on its sign-up screen when asked;
//! any other shows its sign-in, and registration is its own business.

use std::{
    fmt,
    sync::{
        Arc, PoisonError, RwLock,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use async_trait::async_trait;
use openidconnect::{
    AdditionalProviderMetadata, AuthType, AuthorizationCode, ClaimsVerificationError, ClientId,
    CsrfToken, DiscoveryError, EndpointMaybeSet, EndpointNotSet, EndpointSet, HttpRequest,
    HttpResponse, IssuerUrl, Nonce, PkceCodeChallenge, PkceCodeVerifier, ProviderMetadata,
    RequestTokenError, Scope, SignatureVerificationError, StandardErrorResponse, TokenResponse,
    core::{
        CoreAuthDisplay, CoreAuthPrompt, CoreAuthenticationFlow, CoreClaimName, CoreClaimType,
        CoreClient, CoreClientAuthMethod, CoreErrorResponseType, CoreGrantType, CoreIdTokenClaims,
        CoreJsonWebKey, CoreJweContentEncryptionAlgorithm, CoreJweKeyManagementAlgorithm,
        CoreResponseMode, CoreResponseType, CoreSubjectIdentifierType,
    },
};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use telmoni_auth_provider::{Attempt, Email, Identity, Screen, SignIn, refused};
use telmoni_http::BodyError;
use telmoni_types::Error;
use tokio::sync::Mutex;

use crate::config::{ClientAuth, OidcConfig};

/// The one discovery field beyond the core set that sign-in reads.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct PromptValues {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    prompt_values_supported: Option<Vec<String>>,
}

impl AdditionalProviderMetadata for PromptValues {}

type Metadata = ProviderMetadata<
    PromptValues,
    CoreAuthDisplay,
    CoreClientAuthMethod,
    CoreClaimName,
    CoreClaimType,
    CoreGrantType,
    CoreJweContentEncryptionAlgorithm,
    CoreJweKeyManagementAlgorithm,
    CoreJsonWebKey,
    CoreResponseMode,
    CoreResponseType,
    CoreSubjectIdentifierType,
>;

/// The longest the provider may take to connect, and to answer in all: a
/// stalled one fails the sign-in instead of holding it forever.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const TIMEOUT: Duration = Duration::from_secs(15);
/// The most a provider's reply may hold: its metadata, its keys or a token
/// response, each a few KiB.
const MAX_REPLY: usize = 1024 * 1024;
/// The least time between two fetches of the provider's keys.
const REFRESH_EVERY: Duration = Duration::from_secs(60);

pub struct Oidc {
    config: OidcConfig,
    /// The client for the provider's endpoints and keys, discovered again when
    /// a token names an unknown key: providers rotate them (Dex every 6 hours).
    discovered: RwLock<Arc<Discovered>>,
    refreshed: Mutex<Option<(Instant, Result<(), DiscoveryFailure>)>>,
    http: reqwest::Client,
}

/// A client whose token endpoint is known, so a code exchange cannot lack one.
type Client = CoreClient<
    EndpointSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointSet,
    EndpointMaybeSet,
>;

/// What one discovery yields: the client, built once, and whether the
/// provider has a sign-up screen to open on.
struct Discovered {
    client: Client,
    sign_up: bool,
}

impl Discovered {
    /// The two endpoints used after discovery, by the browser and by this
    /// server, need HTTPS too; the keys' was checked as they were fetched.
    fn new(metadata: Metadata, config: &OidcConfig) -> Result<Self, DiscoveryFailure> {
        let local = config.issuer.url().scheme() == "http";
        let token = metadata
            .token_endpoint()
            .filter(|url| secure_endpoint(url.url(), local))
            .cloned()
            .ok_or(DiscoveryFailure::InsecureEndpoint)?;
        if !secure_endpoint(metadata.authorization_endpoint().url(), local) {
            return Err(DiscoveryFailure::InsecureEndpoint);
        }
        let sign_up = metadata
            .additional_metadata()
            .prompt_values_supported
            .as_ref()
            .is_some_and(|values| values.iter().any(|v| v == "create"));
        let auth_type = match config.client_auth {
            ClientAuth::Basic => AuthType::BasicAuth,
            ClientAuth::Post => AuthType::RequestBody,
        };
        let client = CoreClient::from_provider_metadata(
            metadata,
            ClientId::new(config.client_id.clone()),
            Some(config.client_secret.clone()),
        )
        .set_token_uri(token)
        .set_redirect_uri(config.redirect_url.clone())
        .set_auth_type(auth_type);
        Ok(Self { client, sign_up })
    }
}

/// Why the provider could not be discovered, in words of our own: its own
/// text may carry anything.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DiscoveryFailure {
    #[error("the sign-in provider is limiting requests for its {0}")]
    Throttled(Fetched),
    #[error("the sign-in provider's {0} could not be reached")]
    Unreachable(Fetched),
    #[error("the sign-in provider's {0} could not be asked for")]
    Unsent(Fetched),
    #[error("the sign-in provider names an endpoint without HTTPS or with credentials for its {0}")]
    Insecure(Fetched),
    #[error("the sign-in provider's answer was not its {0} (HTTP {1})")]
    Unexpected(Fetched, StatusCode),
    #[error("the sign-in provider's {0} could not be read")]
    Unreadable(Fetched),
    #[error("the sign-in provider's metadata names an issuer other than OIDC_ISSUER")]
    OtherIssuer,
    #[error(
        "the sign-in provider's metadata must name authorization and token endpoints with secure addresses and no credentials or fragments"
    )]
    InsecureEndpoint,
    #[error("an HTTP client for the sign-in provider could not be built")]
    Client,
}

/// Discovery's two requests: the metadata, then the keys it names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fetched {
    Metadata,
    Keys,
}

impl fmt::Display for Fetched {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Metadata => "metadata",
            Self::Keys => "keys",
        })
    }
}

impl Oidc {
    /// Fetch the provider's metadata (its endpoints and signing keys).
    ///
    /// # Errors
    /// The provider cannot be discovered, or names an insecure endpoint.
    pub async fn discover(config: OidcConfig) -> Result<Self, DiscoveryFailure> {
        // No redirects: following one opens the client to SSRF. Plain HTTP is
        // a loopback issuer's alone, past any proxy.
        let http = telmoni_http::client_for(config.issuer.url())
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(TIMEOUT)
            .build()
            .map_err(|_| DiscoveryFailure::Client)?;
        let discovered = Discovered::new(fetch(&config.issuer, &http).await?, &config)?;
        Ok(Self {
            config,
            discovered: RwLock::new(Arc::new(discovered)),
            refreshed: Mutex::new(None),
            http,
        })
    }

    /// Wait for an in-flight refresh before applying the one-minute throttle.
    async fn refresh(&self) -> Result<bool, DiscoveryFailure> {
        let mut last = self.refreshed.lock().await;
        if let Some((at, outcome)) = last.as_ref()
            && at.elapsed() < REFRESH_EVERY
        {
            tracing::debug!("the provider's keys were fetched under a minute ago; not again yet");
            return outcome.clone().map(|()| false);
        }
        let started = Instant::now();
        let outcome = fetch(&self.config.issuer, &self.http)
            .await
            .and_then(|fresh| Discovered::new(fresh, &self.config))
            .map(|fresh| {
                *self
                    .discovered
                    .write()
                    .unwrap_or_else(PoisonError::into_inner) = Arc::new(fresh);
                tracing::info!(
                    event = "oidc.keys_refreshed",
                    duration_ms = telmoni_types::millis(started.elapsed()),
                    "fetched the sign-in provider's keys again: a token named a key not yet known"
                );
            });
        // Waiters need the outcome, too: a failed fetch cannot confirm a bad token.
        *last = Some((Instant::now(), outcome.clone()));
        outcome.map(|()| true)
    }

    fn discovered(&self) -> Arc<Discovered> {
        self.discovered
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    async fn token_response(
        http: reqwest::Client,
        request: HttpRequest,
    ) -> Result<HttpResponse, Error> {
        let (status, response) = match call(&http, request).await {
            Ok(response) => (response.status(), Some(response)),
            Err(Uncalled::TooLarge(status)) => (status, None),
            Err(failure) => {
                tracing::error!(
                    event = "oidc.unreachable",
                    timeout = failure.is_timeout(),
                    "the sign-in provider could not be reached"
                );
                return Err(Error::Internal);
            }
        };
        // oauth2 discards the status when it decodes an OAuth error body.
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            tracing::warn!(
                event = "oidc.throttled",
                "the sign-in provider is limiting code exchanges"
            );
            return Err(Error::Internal);
        }
        if status != reqwest::StatusCode::OK && !status.is_client_error() {
            tracing::error!(
                event = "oidc.failed",
                status = status.as_u16(),
                "the sign-in provider failed a code exchange"
            );
            return Err(Error::Internal);
        }
        response.ok_or_else(|| {
            tracing::error!(
                event = "oidc.failed",
                status = status.as_u16(),
                limit_bytes = MAX_REPLY,
                "the sign-in provider's token reply exceeded the size limit"
            );
            Error::Internal
        })
    }
}

/// Why a discovery request was not answered.
#[derive(Debug, thiserror::Error)]
enum Unanswered {
    #[error("an endpoint without HTTPS")]
    Insecure,
    #[error("the request failed")]
    Failed(#[source] Uncalled),
}

/// Why one of the SDK's requests got no whole reply.
#[derive(Debug, thiserror::Error)]
enum Uncalled {
    #[error("the request failed")]
    Sent(#[source] reqwest::Error),
    #[error("the reply ran past its size limit")]
    TooLarge(StatusCode),
    #[error("the reply was cut off")]
    Interrupted { timeout: bool },
}

impl Uncalled {
    fn is_timeout(&self) -> bool {
        match self {
            Self::Sent(e) => e.is_timeout(),
            Self::TooLarge(_) => false,
            Self::Interrupted { timeout } => *timeout,
        }
    }
}

/// One of the SDK's requests, sent on this crate's client: the SDK is built
/// without an HTTP client of its own.
async fn call(http: &reqwest::Client, request: HttpRequest) -> Result<HttpResponse, Uncalled> {
    let (request, body) = request.into_parts();
    let answer = http
        .request(request.method, request.uri.to_string())
        .headers(request.headers)
        .body(body)
        .send()
        .await
        .map_err(Uncalled::Sent)?;
    let (status, headers) = (answer.status(), answer.headers().clone());
    let mut read = Vec::new();
    telmoni_http::read_bounded(answer, MAX_REPLY, &mut read)
        .await
        .map_err(|e| match e {
            BodyError::TooLarge => Uncalled::TooLarge(status),
            BodyError::Interrupted { timeout } => Uncalled::Interrupted { timeout },
        })?;
    let mut response = HttpResponse::new(read);
    *response.status_mut() = status;
    *response.headers_mut() = headers;
    Ok(response)
}

/// The provider's metadata, by discovery; the issuer is checked already.
async fn fetch(issuer: &IssuerUrl, http: &reqwest::Client) -> Result<Metadata, DiscoveryFailure> {
    let local = issuer.url().scheme() == "http";
    // Discovery fetches the keys before it returns the metadata, through this
    // guard too; the count says which request a failure belongs to.
    let sent = AtomicUsize::new(0);
    let guarded = |request: HttpRequest| {
        sent.fetch_add(1, Ordering::Relaxed);
        let http = http.clone();
        async move {
            if !reqwest::Url::parse(&request.uri().to_string())
                .is_ok_and(|url| secure_endpoint(&url, local))
            {
                return Err(Unanswered::Insecure);
            }
            call(&http, request).await.map_err(Unanswered::Failed)
        }
    };
    let discovered = Metadata::discover_async(issuer.clone(), &guarded).await;
    let calls = sent.load(Ordering::Relaxed);
    let fetched = if calls > 1 {
        Fetched::Keys
    } else {
        Fetched::Metadata
    };
    discovered.map_err(|e| match e {
        DiscoveryError::Request(Unanswered::Insecure) => DiscoveryFailure::Insecure(fetched),
        DiscoveryError::Request(Unanswered::Failed(Uncalled::TooLarge(_))) => {
            DiscoveryFailure::Unreadable(fetched)
        }
        DiscoveryError::Request(Unanswered::Failed(_)) => DiscoveryFailure::Unreachable(fetched),
        DiscoveryError::Response(StatusCode::TOO_MANY_REQUESTS, ..) => {
            DiscoveryFailure::Throttled(fetched)
        }
        DiscoveryError::Response(status, ..) => DiscoveryFailure::Unexpected(fetched, status),
        DiscoveryError::Parse(_) => DiscoveryFailure::Unreadable(fetched),
        DiscoveryError::Validation(_) => DiscoveryFailure::OtherIssuer,
        // The SDK builds the next request before it calls the guard.
        DiscoveryError::Other(_) if calls == 1 => DiscoveryFailure::Unsent(Fetched::Keys),
        _ => DiscoveryFailure::Unsent(fetched),
    })
}

pub(crate) fn secure_endpoint(url: &reqwest::Url, allow_loopback: bool) -> bool {
    telmoni_http::check_endpoint(url, allow_loopback).is_ok()
}

fn identity(claims: &CoreIdTokenClaims) -> Identity {
    Identity {
        issuer: claims.issuer().as_str().to_owned(),
        subject: claims.subject().as_str().to_owned(),
        email: claims.email().map(|e| {
            Email::new(
                e.as_str().to_owned(),
                claims.email_verified().unwrap_or(false),
            )
        }),
        name: claims
            .name()
            .and_then(|n| n.get(None))
            .map(|n| n.as_str().to_owned()),
        provider_session: None,
    }
}

/// A code the provider will not take, expired or used already: the person's
/// to retry.
fn code_refused() -> Error {
    tracing::info!(
        target: "telmoni_security",
        event = "auth.sign_in.refused",
        reason = "provider_refused",
        stage = "token exchange",
        "sign-in refused"
    );
    refused()
}

/// An ID token that fails its checks: unexpected, unlike a stale code.
fn token_refused() -> Error {
    tracing::warn!(
        target: "telmoni_security",
        event = "auth.sign_in.refused",
        reason = "provider_refused",
        stage = "ID token",
        "sign-in refused"
    );
    refused()
}

type ExchangeError = RequestTokenError<Error, StandardErrorResponse<CoreErrorResponseType>>;

/// Only an explicit grant refusal identifies the code as the cause.
fn exchange_failed(error: ExchangeError) -> Error {
    let code = match &error {
        RequestTokenError::ServerResponse(answer) => match answer.error() {
            CoreErrorResponseType::InvalidGrant => return code_refused(),
            CoreErrorResponseType::InvalidClient | CoreErrorResponseType::UnauthorizedClient => {
                tracing::error!(
                    event = "oidc.client_refused",
                    "the sign-in provider refused this server's client; check OIDC_CLIENT_ID and OIDC_CLIENT_SECRET"
                );
                return Error::Internal;
            }
            // An extension's code is the provider's own text.
            CoreErrorResponseType::Extension(_) => Some("extension"),
            registered => Some(registered.as_ref()),
        },
        RequestTokenError::Request(_) => return Error::Internal,
        RequestTokenError::Parse(..) | RequestTokenError::Other(_) => None,
    };
    tracing::error!(
        event = "oidc.failed",
        code,
        "the sign-in provider failed a code exchange"
    );
    Error::Internal
}

#[async_trait]
impl SignIn for Oidc {
    fn authorize_url(
        &self,
        attempt: &Attempt,
        screen: Screen,
        email: Option<&str>,
    ) -> Result<String, Error> {
        let discovered = self.discovered();
        let sign_up = screen == Screen::SignUp && discovered.sign_up;
        let (state, nonce) = (attempt.state.clone(), attempt.nonce.clone());
        let mut request = discovered
            .client
            .authorize_url(
                CoreAuthenticationFlow::AuthorizationCode,
                move || CsrfToken::new(state),
                move || Nonce::new(nonce),
            )
            .add_scope(Scope::new("email".into()))
            .add_scope(Scope::new("profile".into()));
        if self.config.pkce {
            let verifier = PkceCodeVerifier::new(attempt.pkce_verifier.clone());
            request =
                request.set_pkce_challenge(PkceCodeChallenge::from_code_verifier_sha256(&verifier));
        }
        if sign_up {
            request = request.add_prompt(CoreAuthPrompt::Extension("create".into()));
        }
        if let Some(email) = email {
            request = request.set_login_hint(openidconnect::LoginHint::new(email.to_owned()));
        }
        // Not the URL itself: it carries the state, nonce and PKCE challenge.
        tracing::debug!(
            pkce = self.config.pkce,
            sign_up_screen = sign_up,
            hinted = email.is_some(),
            "sending the browser to the sign-in provider"
        );
        Ok(request.url().0.to_string())
    }

    fn has_sign_up(&self) -> bool {
        self.discovered().sign_up
    }

    async fn finish(&self, code: String, attempt: &Attempt) -> Result<Identity, Error> {
        let discovered = self.discovered();
        let mut exchange = discovered
            .client
            .exchange_code(AuthorizationCode::new(code));
        if self.config.pkce {
            exchange =
                exchange.set_pkce_verifier(PkceCodeVerifier::new(attempt.pkce_verifier.clone()));
        }
        let started = Instant::now();
        let http = self.http.clone();
        let response = exchange
            .request_async(&move |request| Self::token_response(http.clone(), request))
            .await
            .map_err(exchange_failed)?;
        tracing::debug!(
            event = "oidc.code_exchanged",
            duration_ms = telmoni_types::millis(started.elapsed()),
            "the provider traded the code for tokens"
        );
        let id_token = response.id_token().ok_or_else(|| {
            // Asked with the `openid` scope, so every answer must carry one.
            tracing::error!(
                event = "oidc.failed",
                "the sign-in provider answered a code exchange without an ID token"
            );
            Error::Internal
        })?;
        let nonce = Nonce::new(attempt.nonce.clone());
        match id_token.claims(&discovered.client.id_token_verifier(), &nonce) {
            Ok(claims) => Ok(identity(claims)),
            // Signed with a key not among those known: the provider rotated
            // its keys. Fetch them again (at most once a minute; another
            // sign-in may just have) and check once more with what is now
            // known.
            Err(ClaimsVerificationError::SignatureVerification(
                SignatureVerificationError::NoMatchingKey,
            )) => {
                let started = Instant::now();
                self.refresh().await.map_err(|failure| {
                    let duration_ms = telmoni_types::millis(started.elapsed());
                    match failure {
                        DiscoveryFailure::Throttled(_) => tracing::warn!(
                            event = "oidc.throttled",
                            duration_ms,
                            "the sign-in provider is limiting signing-key refreshes"
                        ),
                        failure => tracing::error!(
                            event = "oidc.keys_refresh_failed",
                            duration_ms,
                            error = %failure,
                            "the sign-in provider's keys could not be fetched again"
                        ),
                    }
                    Error::Internal
                })?;
                let claims = id_token
                    .claims(&self.discovered().client.id_token_verifier(), &nonce)
                    .map_err(|_| token_refused())?;
                Ok(identity(claims))
            }
            Err(_) => Err(token_refused()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{Mutex as StdMutex, atomic::AtomicBool},
        time::{SystemTime, UNIX_EPOCH},
    };

    use base64::{Engine, engine::general_purpose::STANDARD};
    use openidconnect::{
        ClientSecret, JsonWebKeyId, RedirectUrl,
        core::{CoreEdDsaPrivateSigningKey, CoreIdToken, CoreJwsSigningAlgorithm},
    };
    use telmoni_http_fake::{Fake, Hold, Reply};
    use telmoni_log::test_support::Capture;
    use tokio::net::TcpListener;

    use super::*;

    /// Plain HTTP only to this machine, and never credentials or a fragment.
    #[test]
    fn credentials_require_encrypted_endpoints_except_for_local_development() {
        let secure_endpoint =
            |raw, local| super::secure_endpoint(&reqwest::Url::parse(raw).unwrap(), local);
        for url in [
            "http://identity.example.com/token",
            "https://secret@identity.example.com",
            "https://identity.example.com/#secret",
            "http://localhost.example.com",
        ] {
            assert!(!secure_endpoint(url, true));
        }
        for url in [
            "http://127.0.0.1:5556/dex",
            "http://[::1]:5556/dex",
            "http://localhost:5556/dex",
        ] {
            assert!(secure_endpoint(url, true));
            assert!(!secure_endpoint(url, false));
        }
        assert!(secure_endpoint("https://identity.example.com/token", false));
    }

    /// What the fake provider answers, as each test sets it.
    #[derive(Default)]
    struct State {
        /// Discovery requests answered.
        asked: AtomicUsize,
        /// Key-set requests answered.
        key_requests: AtomicUsize,
        /// Holds the next discovery request back.
        pause: StdMutex<Option<Hold>>,
        /// The key set; none is an empty one.
        keys: StdMutex<Option<Reply>>,
        /// The ID token a code is traded for; none refuses the code.
        token: StdMutex<Option<String>>,
        /// Replaces the token endpoint's answer.
        answer: StdMutex<Option<Reply>>,
        /// Discovery's endpoints, when not the fake's own.
        jwks: StdMutex<Option<String>>,
        token_endpoint: StdMutex<Option<String>>,
        authorization_endpoint: StdMutex<Option<String>>,
        /// Discovery lists `create` among the prompts.
        sign_up: AtomicBool,
    }

    struct Provider {
        issuer: String,
        state: Arc<State>,
    }

    /// The settings for a provider at `issuer`.
    fn config(issuer: &str) -> OidcConfig {
        OidcConfig {
            issuer: IssuerUrl::new(issuer.to_owned()).unwrap(),
            client_id: "telmoni".into(),
            client_secret: ClientSecret::new("secret".into()),
            redirect_url: RedirectUrl::new("http://127.0.0.1:3000/auth/callback".into()).unwrap(),
            pkce: true,
            client_auth: ClientAuth::Basic,
        }
    }

    impl Provider {
        async fn oidc(&self) -> Oidc {
            Oidc::discover(config(&self.issuer)).await.unwrap()
        }

        fn rotate(&self, nonce: &str) {
            // A key from a seed of sevens, built here so no key sits in the source.
            let mut der = vec![
                0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22,
                0x04, 0x20,
            ];
            der.extend([7u8; 32]);
            let pem = format!(
                "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----",
                STANDARD.encode(der)
            );
            let key = CoreEdDsaPrivateSigningKey::from_ed25519_pem(
                &pem,
                Some(JsonWebKeyId::new("rotated".into())),
            )
            .unwrap();
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs();
            // From JSON: the claims' constructor takes chrono times, and nothing here uses chrono.
            let claims: CoreIdTokenClaims = serde_json::from_value(serde_json::json!({
                "iss": self.issuer,
                "aud": ["telmoni"],
                "exp": now + 300,
                "iat": now,
                "sub": "person-1",
                "nonce": nonce,
            }))
            .unwrap();
            let token =
                CoreIdToken::new(claims, &key, CoreJwsSigningAlgorithm::EdDsa, None, None).unwrap();
            *self.state.token.lock().unwrap() = Some(token.to_string());
            *self.state.keys.lock().unwrap() = Some(Reply::raw(
                200,
                r#"{"keys":[{"kty":"OKP","crv":"Ed25519","use":"sig","kid":"rotated","x":"6kpsY-KcUgq-9VB7Ey7F-ZVHdq6-vnuSQh7qaRRG0iw"}]}"#,
            ));
        }
    }

    /// Discovery can be held back while other token exchanges continue.
    async fn provider() -> Provider {
        let state = Arc::new(State::default());
        let answering = state.clone();
        let fake = Fake::start(move |request| {
            let state = &answering;
            if request.route().ends_with("/.well-known/openid-configuration") {
                state.asked.fetch_add(1, Ordering::SeqCst);
                let base = format!("http://{}/dex", request.header("host").unwrap());
                let endpoint = |set: &StdMutex<Option<String>>, path: &str| {
                    set.lock().unwrap().clone().unwrap_or_else(|| format!("{base}/{path}"))
                };
                let (authorization, token, jwks) = (
                    endpoint(&state.authorization_endpoint, "auth"),
                    endpoint(&state.token_endpoint, "token"),
                    endpoint(&state.jwks, "keys"),
                );
                let prompts = if state.sign_up.load(Ordering::SeqCst) {
                    r#","prompt_values_supported":["login","create"]"#
                } else {
                    ""
                };
                let reply = Reply::raw(200, format!(
                    r#"{{"issuer":"{base}","authorization_endpoint":"{authorization}","token_endpoint":"{token}","jwks_uri":"{jwks}","response_types_supported":["code"],"subject_types_supported":["public"],"id_token_signing_alg_values_supported":["EdDSA"]{prompts}}}"#
                ));
                match state.pause.lock().unwrap().take() {
                    Some(hold) => reply.hold(hold),
                    None => reply,
                }
            } else if request.method == "POST" && request.route() == "/dex/token" {
                if let Some(answer) = state.answer.lock().unwrap().clone() {
                    return answer;
                }
                match state.token.lock().unwrap().as_ref() {
                    Some(token) => Reply::raw(200, format!(r#"{{"access_token":"fixture","token_type":"Bearer","id_token":"{token}"}}"#)),
                    None => Reply::raw(400, r#"{"error":"invalid_grant","error_description":"synthetic-person@example.invalid synthetic-code-marker","error_uri":"https://example.invalid/synthetic-code-marker"}"#),
                }
            } else {
                state.key_requests.fetch_add(1, Ordering::SeqCst);
                state.keys.lock().unwrap().clone().unwrap_or_else(|| Reply::raw(200, r#"{"keys":[]}"#))
            }
        }).await;
        Provider {
            issuer: format!("{}/dex", fake.base),
            state,
        }
    }

    /// A plain-HTTP key set elsewhere is refused before it is asked for, as the keys'.
    #[tokio::test]
    async fn discovery_rejects_remote_plaintext_keys_before_requesting_them() {
        let provider = provider().await;
        let port = reqwest::Url::parse(&provider.issuer)
            .unwrap()
            .port()
            .unwrap();
        *provider.state.jwks.lock().unwrap() =
            Some(format!("http://keys.example.test:{port}/dex/keys"));
        let http = telmoni_http::client()
            .no_proxy()
            .resolve("keys.example.test", ([127, 0, 0, 1], port).into())
            .build()
            .unwrap();
        let refused = fetch(&config(&provider.issuer).issuer, &http)
            .await
            .unwrap_err();
        assert_eq!(refused, DiscoveryFailure::Insecure(Fetched::Keys));
        assert_eq!(
            refused.to_string(),
            "the sign-in provider names an endpoint without HTTPS or with credentials for its keys"
        );
        assert_eq!(provider.state.asked.load(Ordering::SeqCst), 1);
        assert_eq!(provider.state.key_requests.load(Ordering::SeqCst), 0);
    }

    /// Remote plain-HTTP endpoints for the browser or the code exchange are refused at discovery.
    #[tokio::test]
    async fn discovery_refuses_remote_plaintext_sign_in_endpoints() {
        for endpoint in ["authorization", "token"] {
            let provider = provider().await;
            let set = match endpoint {
                "authorization" => &provider.state.authorization_endpoint,
                _ => &provider.state.token_endpoint,
            };
            *set.lock().unwrap() = Some("http://identity.example.test/endpoint".into());
            assert_eq!(
                Oidc::discover(config(&provider.issuer)).await.err(),
                Some(DiscoveryFailure::InsecureEndpoint),
                "{endpoint}"
            );
        }
    }

    /// A failed discovery says which request failed and how, in words of our own.
    #[tokio::test]
    async fn a_failed_discovery_says_why() {
        let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let nobody = format!("http://{}/dex", closed.local_addr().unwrap());
        drop(closed);
        let unreachable = Oidc::discover(config(&nobody)).await.err().unwrap();
        assert_eq!(
            unreachable.to_string(),
            "the sign-in provider's metadata could not be reached"
        );

        let provider = provider().await;
        let other = Oidc::discover(config(&format!("{}x", provider.issuer)))
            .await
            .err()
            .unwrap();
        assert_eq!(
            other.to_string(),
            "the sign-in provider's metadata names an issuer other than OIDC_ISSUER"
        );

        for (keys, expected, words) in [
            (
                Reply::raw(429, "{}"),
                DiscoveryFailure::Throttled(Fetched::Keys),
                "the sign-in provider is limiting requests for its keys",
            ),
            (
                Reply::raw(404, "{}"),
                DiscoveryFailure::Unexpected(Fetched::Keys, StatusCode::NOT_FOUND),
                "the sign-in provider's answer was not its keys (HTTP 404 Not Found)",
            ),
            (
                Reply::raw(200, "synthetic unreadable keys"),
                DiscoveryFailure::Unreadable(Fetched::Keys),
                "the sign-in provider's keys could not be read",
            ),
            // Key sets read whole are refused past the limit, readable or not.
            (
                Reply::raw(200, format!(r#"{{"keys":[]}}{}"#, " ".repeat(MAX_REPLY))),
                DiscoveryFailure::Unreadable(Fetched::Keys),
                "the sign-in provider's keys could not be read",
            ),
        ] {
            *provider.state.keys.lock().unwrap() = Some(keys);
            let failure = Oidc::discover(config(&provider.issuer))
                .await
                .err()
                .unwrap();
            assert_eq!(failure, expected);
            assert_eq!(failure.to_string(), words);
        }
        *provider.state.jwks.lock().unwrap() =
            Some(format!("{}/invalid key path", provider.issuer));
        let failure = Oidc::discover(config(&provider.issuer))
            .await
            .err()
            .unwrap();
        assert_eq!(failure, DiscoveryFailure::Unsent(Fetched::Keys));
        assert_eq!(
            failure.to_string(),
            "the sign-in provider's keys could not be asked for"
        );
    }

    /// The keys are fetched again when asked, but not more than once a minute.
    #[tokio::test]
    async fn keys_are_fetched_again_at_most_once_a_minute() {
        let provider = provider().await;
        let oidc = provider.oidc().await;
        assert_eq!(provider.state.asked.load(Ordering::SeqCst), 1, "at start");
        assert!(oidc.refresh().await.unwrap(), "a rotation is followed");
        assert_eq!(provider.state.asked.load(Ordering::SeqCst), 2);
        assert!(!oidc.refresh().await.unwrap(), "but not twice in a minute");
        assert_eq!(provider.state.asked.load(Ordering::SeqCst), 2);
    }

    /// A prefilled address goes to the provider as the login hint and in no other parameter.
    #[tokio::test]
    async fn a_prefilled_email_is_sent_only_as_the_login_hint() {
        let provider = provider().await;
        let oidc = provider.oidc().await;
        let attempt = Attempt::start();
        let url = oidc
            .authorize_url(&attempt, Screen::SignUp, Some("ada+invite@example.com"))
            .unwrap();
        let url = reqwest::Url::parse(&url).unwrap();
        let carrying: Vec<_> = url
            .query_pairs()
            .filter(|(_, v)| v.contains("ada+invite@example.com"))
            .map(|(k, _)| k.into_owned())
            .collect();
        assert_eq!(carrying, ["login_hint"]);
        assert!(
            url.query_pairs()
                .any(|(k, v)| k == "state" && v == attempt.state)
        );
    }

    /// Sign-up asks for the provider's sign-up screen only where discovery lists one.
    #[tokio::test]
    async fn sign_up_asks_for_the_create_prompt_only_where_offered() {
        for (offered, screen, expected) in [
            (true, Screen::SignUp, Some("create")),
            (true, Screen::SignIn, None),
            (false, Screen::SignUp, None),
        ] {
            let provider = provider().await;
            provider.state.sign_up.store(offered, Ordering::SeqCst);
            let oidc = provider.oidc().await;
            assert_eq!(oidc.has_sign_up(), offered);
            let url = oidc.authorize_url(&Attempt::start(), screen, None).unwrap();
            let url = reqwest::Url::parse(&url).unwrap();
            let prompt = url
                .query_pairs()
                .find(|(k, _)| k == "prompt")
                .map(|(_, v)| v.into_owned());
            assert_eq!(prompt.as_deref(), expected, "{offered} {screen:?}");
        }
    }

    /// Overlapping sign-ins wait for the rotated keys and still check the nonce.
    #[tokio::test]
    async fn overlapping_sign_ins_share_the_rotated_keys() {
        let provider = provider().await;
        let oidc = provider.oidc().await;
        let attempt = Attempt::start();
        provider.rotate(&attempt.nonce);
        let (hold, arrived, release) = Hold::until();
        *provider.state.pause.lock().unwrap() = Some(hold);
        let first = oidc.finish("first-code".into(), &attempt);
        let second = async {
            arrived.notified().await;
            let mut second = std::pin::pin!(oidc.finish("second-code".into(), &attempt));
            assert!(
                tokio::time::timeout(Duration::from_millis(100), &mut second)
                    .await
                    .is_err(),
                "the second sign-in must wait for the keys"
            );
            release.notify_one();
            second.await
        };
        let (first, second) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(first, second)
        })
        .await
        .expect("both sign-ins finished");
        assert_eq!(first.unwrap().subject, "person-1");
        assert_eq!(second.unwrap().subject, "person-1");
        assert_eq!(provider.state.asked.load(Ordering::SeqCst), 2);
        assert!(matches!(
            oidc.finish("wrong-nonce".into(), &Attempt::start()).await,
            Err(Error::Forbidden(_))
        ));
    }

    /// Canceling a refresh does not throttle the waiter that must finish it.
    #[tokio::test]
    async fn a_canceled_refresh_does_not_throttle_its_replacement() {
        let provider = provider().await;
        let oidc = provider.oidc().await;
        let (hold, arrived, release) = Hold::until();
        *provider.state.pause.lock().unwrap() = Some(hold);
        let mut first = Box::pin(oidc.refresh());
        tokio::select! {
            () = arrived.notified() => {}
            _ = &mut first => panic!("the refresh should be waiting"),
        }
        drop(first);
        release.notify_one();
        assert!(
            tokio::time::timeout(Duration::from_secs(5), oidc.refresh())
                .await
                .unwrap()
                .unwrap()
        );
        assert_eq!(provider.state.asked.load(Ordering::SeqCst), 3);
    }

    /// Provider-supplied descriptions and URLs never enter refusal logs or errors.
    #[tokio::test]
    async fn a_provider_refusal_does_not_log_its_description() {
        let provider = provider().await;
        let oidc = provider.oidc().await;
        let log = Capture::start();
        let error = oidc
            .finish("fixture-code".into(), &Attempt::start())
            .await
            .unwrap_err();
        let logs = log.text();
        let line = logged_once(&logs);
        for field in [
            "event=\"auth.sign_in.refused\"",
            "reason=\"provider_refused\"",
            "stage=\"token exchange\"",
        ] {
            assert!(line.contains(field), "{logs}");
        }
        let shown = format!("{logs} {error}");
        for marker in [
            "synthetic-person",
            "synthetic-code-marker",
            "example.invalid",
            "fixture-code",
        ] {
            assert!(!shown.contains(marker), "provider text was logged");
        }
    }

    /// The one line at INFO or above that a failed sign-in logged.
    fn logged_once(logs: &str) -> &str {
        let loud: Vec<_> = logs
            .lines()
            .filter(|line| {
                ["level=INFO ", "level=WARN ", "level=ERROR "]
                    .iter()
                    .any(|level| line.starts_with(level))
            })
            .collect();
        assert_eq!(loud.len(), 1, "{logs}");
        loud[0]
    }

    /// An unavailable key set leaves verification unconfirmed throughout the refresh interval.
    #[tokio::test]
    async fn a_failed_key_refresh_reports_an_outage_to_each_waiter() {
        for (status, level, event) in [
            (200, "ERROR", "oidc.keys_refresh_failed"),
            (429, "WARN", "oidc.throttled"),
        ] {
            let provider = provider().await;
            let oidc = provider.oidc().await;
            let attempt = Attempt::start();
            provider.rotate(&attempt.nonce);
            *provider.state.keys.lock().unwrap() =
                Some(Reply::raw(status, "synthetic unreadable keys"));
            for _ in 0..2 {
                let log = Capture::start();
                assert_eq!(
                    oidc.finish("fixture".into(), &attempt).await.unwrap_err(),
                    Error::Internal
                );
                let logs = log.text();
                let line = logged_once(&logs);
                assert!(
                    line.starts_with(&format!("level={level} target=telmoni_oidc::oidc "))
                        && line.contains(&format!("event=\"{event}\"")),
                    "{logs}"
                );
                assert!(!logs.contains("synthetic"), "{logs}");
            }
            assert_eq!(provider.state.key_requests.load(Ordering::SeqCst), 2);
        }
    }

    /// A code or token the provider will not take refuses the person; anything else is ours, logged once.
    #[tokio::test]
    async fn only_a_rejected_code_or_token_refuses_the_person() {
        let ours = "level=ERROR target=telmoni_oidc::oidc ";
        let answering = provider().await;
        let oidc = answering.oidc().await;
        let refused_code =
            r#"{"error":"invalid_grant","error_description":"synthetic private text"}"#;
        let mib = 1024 * 1024;
        let oversized = format!("{refused_code}{}", " ".repeat(mib + 1 - refused_code.len()));
        for (status, body, expected, origin, needle) in [
            (
                400,
                &oversized[..mib],
                refused(),
                "level=INFO target=telmoni_security ",
                "stage=\"token exchange\"",
            ),
            (
                200,
                oversized.as_str(),
                Error::Internal,
                ours,
                "exceeded the size limit",
            ),
            (
                400,
                oversized.as_str(),
                Error::Internal,
                ours,
                "exceeded the size limit",
            ),
            (503, oversized.as_str(), Error::Internal, ours, "status=503"),
            (
                429,
                oversized.as_str(),
                Error::Internal,
                "level=WARN target=telmoni_oidc::oidc ",
                "event=\"oidc.throttled\"",
            ),
            (
                400,
                refused_code,
                refused(),
                "level=INFO target=telmoni_security ",
                "stage=\"token exchange\"",
            ),
            (
                401,
                r#"{"error":"invalid_client","error_description":"synthetic private text"}"#,
                Error::Internal,
                ours,
                "event=\"oidc.client_refused\"",
            ),
            (
                400,
                r#"{"error":"unauthorized_client"}"#,
                Error::Internal,
                ours,
                "event=\"oidc.client_refused\"",
            ),
            (
                400,
                r#"{"error":"invalid_request"}"#,
                Error::Internal,
                ours,
                "code=\"invalid_request\"",
            ),
            (
                400,
                r#"{"error":"synthetic_private_code"}"#,
                Error::Internal,
                ours,
                "code=\"extension\"",
            ),
            (503, "", Error::Internal, ours, "event=\"oidc.failed\""),
            (
                503,
                r#"{"error":"invalid_grant"}"#,
                Error::Internal,
                ours,
                "event=\"oidc.failed\"",
            ),
            (
                429,
                r#"{"error":"invalid_grant"}"#,
                Error::Internal,
                "level=WARN target=telmoni_oidc::oidc ",
                "event=\"oidc.throttled\"",
            ),
            (
                502,
                "<p>synthetic private text</p>",
                Error::Internal,
                ours,
                "event=\"oidc.failed\"",
            ),
            (
                200,
                r#"{"access_token":"fixture","token_type":"Bearer","id_token":"synthetic malformed token"}"#,
                Error::Internal,
                ours,
                "event=\"oidc.failed\"",
            ),
            (
                200,
                r#"{"access_token":"fixture","token_type":"Bearer"}"#,
                Error::Internal,
                ours,
                "without an ID token",
            ),
        ] {
            *answering.state.answer.lock().unwrap() = Some(Reply::raw(status, body));
            let log = Capture::start();
            let error = oidc
                .finish("fixture-code".into(), &Attempt::start())
                .await
                .unwrap_err();
            assert_eq!(error, expected, "{status} {needle}");
            let logs = log.text();
            let line = logged_once(&logs);
            assert!(line.starts_with(origin) && line.contains(needle), "{logs}");
            assert!(!logs.contains("synthetic"), "{logs}");
        }

        // A token that fails its checks, here another attempt's nonce, with its key known.
        *answering.state.answer.lock().unwrap() = None;
        answering.rotate("another-attempt");
        assert!(oidc.refresh().await.unwrap());
        let log = Capture::start();
        assert_eq!(
            oidc.finish("fixture-code".into(), &Attempt::start())
                .await
                .unwrap_err(),
            refused()
        );
        let logs = log.text();
        let line = logged_once(&logs);
        assert!(
            line.starts_with("level=WARN target=telmoni_security ")
                && line.contains("stage=\"ID token\""),
            "{logs}"
        );

        let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let unreachable = provider().await;
        *unreachable.state.token_endpoint.lock().unwrap() =
            Some(format!("http://{}/token", closed.local_addr().unwrap()));
        drop(closed);
        let oidc = unreachable.oidc().await;
        let log = Capture::start();
        assert_eq!(
            oidc.finish("fixture-code".into(), &Attempt::start())
                .await
                .unwrap_err(),
            Error::Internal
        );
        let logs = log.text();
        let line = logged_once(&logs);
        assert!(
            line.starts_with(ours)
                && line.contains("event=\"oidc.unreachable\"")
                && line.contains("timeout=false"),
            "{logs}"
        );
    }
}
