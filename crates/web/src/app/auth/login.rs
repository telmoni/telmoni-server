use std::{
    collections::{HashMap, VecDeque, hash_map::RandomState},
    hash::BuildHasher,
    net::IpAddr,
    sync::Mutex,
    time::{Duration, Instant},
};

use topcoat::{
    Result,
    context::{Cx, context},
    router::{
        error::{internal_server_error, see_other, service_unavailable, too_many_requests},
        header::{CACHE_CONTROL, HeaderValue},
        query_params, request,
        response::{IntoResponse, Response},
        route,
    },
};

use telmoni_auth_provider::Screen;

use super::{Began, remember_attempt};
use crate::guard::{NO_STORE, auth};

#[query_params(error = bad_request)]
struct LoginQuery {
    return_to: Option<String>,
    email: Option<String>,
    /// Sign in again even while signed in: a fresh session before this one
    /// ends.
    again: Option<bool>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Step {
    Start,
    Callback,
    /// A CLI's sign-in begun (`/cli/v1/device`).
    Device,
}

impl Step {
    fn name(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Callback => "callback",
            Self::Device => "device",
        }
    }
}

const SOURCE_BUCKETS: u16 = 5_000;
type Windows = HashMap<(Step, u16), VecDeque<Instant>>;

#[derive(Default)]
pub(crate) struct SignInLimits {
    windows: Mutex<Windows>,
    sources: RandomState,
}

impl SignInLimits {
    // Collisions share allowance, so bounded storage never erases live history.
    fn source_bucket(&self, ip: Option<IpAddr>) -> u16 {
        let ip = ip.map(|ip| match ip {
            IpAddr::V6(ip) => match ip.to_ipv4_mapped() {
                Some(ip) => IpAddr::V4(ip),
                None => {
                    let mut bytes = ip.octets();
                    bytes[8..].fill(0);
                    IpAddr::V6(bytes.into())
                }
            },
            ip @ IpAddr::V4(_) => ip,
        });
        // A remainder is below `SOURCE_BUCKETS`, so it always fits.
        u16::try_from(self.sources.hash_one(ip) % u64::from(SOURCE_BUCKETS)).unwrap_or_default()
    }

    pub(crate) fn retry_after(
        &self,
        step: Step,
        ip: Option<IpAddr>,
        now: Instant,
    ) -> Result<Option<u64>> {
        const WINDOW: Duration = Duration::from_secs(60);
        let key = (step, self.source_bucket(ip));
        let mut windows = self.windows.lock().map_err(|_| {
            tracing::error!(
                event = "auth.rate_limiter_poisoned",
                "the sign-in rate limiter is unusable: a thread panicked holding it"
            );
            internal_server_error(telmoni_types::Error::Internal)
        })?;
        let times = windows.entry(key).or_default();
        while times
            .front()
            .is_some_and(|at| now.duration_since(*at) >= WINDOW)
        {
            times.pop_front();
        }
        let limit: usize = match step {
            Step::Start | Step::Device => 60,
            Step::Callback => 30,
        };
        if times.len() >= limit {
            let remaining =
                WINDOW.saturating_sub(now.duration_since(*times.front().expect("full window")));
            drop(windows);
            // The source is never logged: an address is personal data.
            tracing::info!(
                target: "telmoni_security",
                event = "auth.rate_limited",
                step = step.name(),
                "sign-in refused: too many from one source"
            );
            return Ok(Some(
                remaining
                    .as_secs()
                    .saturating_add(u64::from(remaining.subsec_nanos() > 0))
                    .max(1),
            ));
        }
        times.push_back(now);
        Ok(None)
    }
}

pub(super) fn no_store(cx: &Cx, response: impl IntoResponse) -> Result<Response> {
    let mut response = response.into_response(cx)?;
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static(NO_STORE));
    Ok(response)
}

/// Start a sign-in: remember the attempt, send the browser to the provider.
#[route(GET)]
pub async fn login(cx: &Cx) -> Result<Response> {
    begin(cx, Screen::SignIn).await
}

/// Remember the attempt, then send the browser to the provider's `screen`.
pub(super) async fn begin(cx: &Cx, screen: Screen) -> Result<Response> {
    let query = query_params::<LoginQuery>(cx)?;
    if query.again != Some(true) && crate::guard::me(cx).await?.is_some() {
        return no_store(
            cx,
            see_other(
                query
                    .return_to
                    .as_deref()
                    .and_then(telmoni_auth::session::safe_return_to)
                    .unwrap_or_else(|| crate::links::home(cx)),
            ),
        );
    }
    if let Some(retry) = context::<SignInLimits>(cx).retry_after(
        Step::Start,
        request::client_ip(cx),
        Instant::now(),
    )? {
        return no_store(cx, too_many_requests(retry));
    }
    let email = query.email.as_deref().filter(|_| screen == Screen::SignUp);
    let started = match auth(cx).begin_login(screen, email).await {
        Ok(started) => started,
        Err(e) => {
            tracing::warn!(
                event = "auth.sign_in.unavailable",
                kind = e.kind(),
                "sign-in could not start; asked to retry in a minute"
            );
            return no_store(cx, service_unavailable(60));
        }
    };
    remember_attempt(cx, Began::value(&started.state, query.return_to.as_deref()));
    no_store(cx, see_other(started.url))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each step's window slides, and a refused try does not count against it.
    #[test]
    fn starts_share_a_sliding_window_without_charging_a_refusal() {
        let starts = SignInLimits::default();
        let now = Instant::now();
        for _ in 0..60 {
            assert_eq!(starts.retry_after(Step::Start, None, now).unwrap(), None);
        }
        for _ in 0..30 {
            assert_eq!(starts.retry_after(Step::Callback, None, now).unwrap(), None);
        }
        assert_eq!(
            starts.retry_after(Step::Callback, None, now).unwrap(),
            Some(60)
        );
        assert_eq!(
            starts
                .retry_after(Step::Start, None, now + Duration::from_secs(12))
                .unwrap(),
            Some(48)
        );
        assert_eq!(
            starts
                .retry_after(Step::Start, None, now + Duration::from_secs(60))
                .unwrap(),
            None
        );
    }

    /// An IPv6 /64 is one source, and a mapped IPv4 address is that address.
    #[test]
    fn sources_use_ipv6_prefixes_and_canonical_ipv4() {
        let now = Instant::now();
        for (source, alias) in [
            ("2001:db8:1:2::1", "2001:db8:1:2::ffff"),
            ("192.0.2.1", "::ffff:192.0.2.1"),
        ] {
            let limits = SignInLimits::default();
            for _ in 0..60 {
                assert_eq!(
                    limits
                        .retry_after(Step::Start, Some(source.parse().unwrap()), now)
                        .unwrap(),
                    None
                );
            }
            assert_eq!(
                limits
                    .retry_after(Step::Start, Some(alias.parse().unwrap()), now)
                    .unwrap(),
                Some(60)
            );
        }
    }

    /// With every bucket in use, a new source still gets its allowance.
    #[test]
    fn full_bucket_storage_still_admits_new_sources_without_losing_history() {
        let limits = SignInLimits::default();
        let now = Instant::now();
        {
            let mut windows = limits.windows.lock().unwrap();
            for bucket in 0..SOURCE_BUCKETS {
                for step in [Step::Start, Step::Callback] {
                    windows.insert((step, bucket), VecDeque::from([now]));
                }
            }
        }
        let source = Some("2001:db8:1:2::1".parse().unwrap());
        for (step, limit) in [(Step::Start, 60), (Step::Callback, 30)] {
            for _ in 1..limit {
                assert_eq!(limits.retry_after(step, source, now).unwrap(), None);
            }
            assert_eq!(limits.retry_after(step, source, now).unwrap(), Some(60));
            assert_eq!(
                limits
                    .retry_after(step, source, now + Duration::from_secs(12))
                    .unwrap(),
                Some(48)
            );
            assert_eq!(
                limits
                    .retry_after(step, source, now + Duration::from_secs(60))
                    .unwrap(),
                None
            );
        }
        let windows = limits.windows.lock().unwrap();
        assert_eq!(windows.len(), usize::from(SOURCE_BUCKETS) * 2);
        assert!(windows.values().all(|times| times.len() == 1));
    }

    /// Two sources in one bucket share it; neither empties the other's window.
    #[test]
    fn colliding_sources_share_limits_and_cannot_evict_a_live_counter() {
        use std::net::Ipv6Addr;

        let limits = SignInLimits::default();
        let now = Instant::now();
        let mut seen = HashMap::new();
        let mut collision = None;
        for n in 0..=SOURCE_BUCKETS {
            let source = Some(IpAddr::V6(Ipv6Addr::new(0x2001, 0xdb8, 1, n, 0, 0, 0, 1)));
            let bucket = limits.source_bucket(source);
            if let Some(previous) = seen.insert(bucket, source) {
                collision.get_or_insert((previous, source, bucket));
            }
        }
        let (first, second, bucket) = collision.expect("more prefixes than buckets must collide");
        assert_ne!(first, second);
        for _ in 0..59 {
            assert_eq!(limits.retry_after(Step::Start, first, now).unwrap(), None);
        }
        assert_eq!(limits.retry_after(Step::Start, second, now).unwrap(), None);
        for source in [first, second] {
            assert_eq!(
                limits.retry_after(Step::Start, source, now).unwrap(),
                Some(60)
            );
        }
        let other = seen
            .iter()
            .find(|(key, _)| **key != bucket)
            .map(|(_, source)| *source)
            .expect("the fixture contains an unrelated bucket");
        assert_eq!(limits.retry_after(Step::Start, other, now).unwrap(), None);
        assert_eq!(
            limits.retry_after(Step::Start, first, now).unwrap(),
            Some(60)
        );
        assert_eq!(
            limits.retry_after(Step::Callback, first, now).unwrap(),
            None
        );
        assert_eq!(
            limits.windows.lock().unwrap()[&(Step::Start, bucket)].len(),
            60
        );
    }
}
