//! A line for every request, and the span that ties every other line logged
//! while serving it to that request.

use std::time::{Duration, Instant};

use telmoni_types::millis;
use topcoat::{
    context::{Cx, try_context},
    router::{
        Body, HeaderMap, HeaderName, HeaderValue, Layer, LayerFuture, Next, Path,
        error::{
            BadRequestError, ContentTooLargeError, ForbiddenError, MethodNotAllowedError,
            NotFoundError, RedirectError, RewriteError, SeeOther, ServiceUnavailableError,
            TooManyRequestsError, UnauthorizedError,
        },
        request,
        response::{IntoResponse as _, response_headers},
        try_endpoint,
    },
    runtime::connected_untracked,
};
use tracing::Instrument as _;

/// Handed on when a request is re-dispatched (a refused form shown again as
/// a GET), so one HTTP request keeps one id and one clock.
#[derive(Clone)]
struct Tag {
    id: String,
    started: Instant,
}

/// Wraps every request, matched or not.
pub(crate) struct RequestLog;

impl Layer for RequestLog {
    fn path(&self) -> Option<&Path> {
        None
    }

    fn handle<'a>(&'a self, cx: &'a Cx, body: Body, next: Next<'a>) -> LayerFuture<'a> {
        Box::pin(async move {
            let tag = try_context::<Tag>(cx).cloned().unwrap_or_else(|| Tag {
                id: telmoni_log::new_request_id(),
                started: Instant::now(),
            });
            // The route's pattern, never the path: paths hold invitation
            // tokens and workspace ids. The root's pattern is empty.
            let route = match try_endpoint(cx).map(|e| e.path().to_string()) {
                None => "(no route)".to_owned(),
                Some(pattern) if pattern.is_empty() => "/".to_owned(),
                Some(pattern) => pattern,
            };
            // Stylesheets, fonts and scripts, and a page's live regions
            // connecting: each one a page, and rarely of interest.
            let quiet = route.starts_with("/_topcoat/") || connected_untracked(cx);
            let span = tracing::info_span!(
                "request",
                request_id = %tag.id,
                // As the client sent it: a refused form shown again is still its POST.
                method = %request::original_method(cx),
                route = %route,
                trace_id = trace_id(request::headers(cx)).as_deref(),
            );
            if let Ok(id) = HeaderValue::from_str(&tag.id) {
                response_headers(cx).append(HeaderName::from_static("x-request-id"), id);
            }
            span.in_scope(|| tracing::debug!(event = "http.request.started", "request started"));
            let mut pending = Pending {
                span: span.clone(),
                started: tag.started,
                done: false,
            };
            let result = next.run(cx, body).instrument(span.clone()).await;
            pending.done = true;
            let elapsed = tag.started.elapsed();
            match result {
                Ok(response) => {
                    span.in_scope(|| finished(response.status().as_u16(), elapsed, quiet));
                    Ok(response)
                }
                Err(error) => match error.downcast::<RewriteError>() {
                    Ok(rewrite) => {
                        span.in_scope(|| {
                            tracing::debug!(
                                event = "http.request.rewritten",
                                "request dispatched again"
                            );
                        });
                        Err(rewrite.with(tag).into())
                    }
                    Err(failed) => {
                        let error = failed.into_error();
                        span.in_scope(|| finished(status_of(cx, &error), elapsed, quiet));
                        Err(error)
                    }
                },
            }
        })
    }
}

/// Says so when a request ends without an answer from its handler: the
/// client left, or the handler panicked (Topcoat then answers 500, and the
/// panic itself is logged by the panic hook).
struct Pending {
    span: tracing::Span,
    started: Instant,
    done: bool,
}

impl Drop for Pending {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        let duration_ms = millis(self.started.elapsed());
        self.span.in_scope(|| {
            if std::thread::panicking() {
                tracing::error!(
                    event = "http.request.completed",
                    status = 500_u16,
                    duration_ms,
                    "request failed: its handler panicked"
                );
            } else {
                tracing::info!(
                    event = "http.request.abandoned",
                    duration_ms,
                    "request ended without a response: the client left"
                );
            }
        });
    }
}

fn finished(status: u16, elapsed: Duration, quiet: bool) {
    let duration_ms = millis(elapsed);
    if status >= 500 {
        tracing::error!(
            event = "http.request.completed",
            status,
            duration_ms,
            "request failed"
        );
    } else if quiet {
        tracing::debug!(
            event = "http.request.completed",
            status,
            duration_ms,
            "request finished"
        );
    } else {
        tracing::info!(
            event = "http.request.completed",
            status,
            duration_ms,
            "request finished"
        );
    }
}

/// The status an error leaving the layers becomes, as the router maps it.
fn status_of(cx: &Cx, error: &topcoat::Error) -> u16 {
    if let Some(redirect) = error.downcast_ref::<RedirectError>() {
        return redirect
            .clone()
            .into_response(cx)
            .map_or(307, |response| response.status().as_u16());
    }
    [
        (error.is::<SeeOther>(), 303),
        (error.is::<BadRequestError>(), 400),
        (error.is::<UnauthorizedError>(), 401),
        (error.is::<ForbiddenError>(), 403),
        (error.is::<NotFoundError>(), 404),
        (error.is::<MethodNotAllowedError>(), 405),
        (error.is::<ContentTooLargeError>(), 413),
        (error.is::<TooManyRequestsError>(), 429),
        (error.is::<ServiceUnavailableError>(), 503),
    ]
    .into_iter()
    .find_map(|(is, status)| is.then_some(status))
    .unwrap_or(500)
}

/// The trace id of a well-formed W3C `traceparent` header, to match this
/// request's lines with a proxy's or a tracer's.
fn trace_id(headers: &HeaderMap) -> Option<String> {
    let value = headers.get("traceparent")?.to_str().ok()?.trim();
    let parts: Vec<&str> = value.split('-').collect();
    let hex = |s: &str, len: usize| {
        s.len() == len
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    };
    let [version, trace, parent, flags, ..] = parts.as_slice() else {
        return None;
    };
    let well_formed = hex(version, 2)
        && *version != "ff"
        && (*version != "00" || parts.len() == 4)
        && hex(trace, 32)
        && trace.bytes().any(|b| b != b'0')
        && hex(parent, 16)
        && hex(flags, 2);
    well_formed.then(|| (*trace).to_owned())
}

#[cfg(test)]
mod tests {
    use topcoat::router::{HeaderMap, HeaderValue};

    use super::trace_id;

    fn with(value: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert("traceparent", value.parse().unwrap());
        headers
    }

    /// Only a well-formed `traceparent` gives a trace id; anything else is ignored.
    #[test]
    fn trace_ids_come_from_well_formed_traceparents() {
        assert_eq!(
            trace_id(&with(
                "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01"
            ))
            .as_deref(),
            Some("4bf92f3577b34da6a3ce929d0e0e4736")
        );
        for bad in [
            "00-00000000000000000000000000000000-00f067aa0ba902b7-01",
            "00-4BF92F3577B34DA6A3CE929D0E0E4736-00f067aa0ba902b7-01",
            "ff-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01",
            "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01-extra",
            "00-4bf92f-00f067aa0ba902b7-01",
            "not a header\nERROR forged",
        ] {
            // A line break is no header value at all: nothing to read.
            let headers = bad
                .parse::<HeaderValue>()
                .map_or_else(|_| HeaderMap::new(), |_| with(bad));
            assert_eq!(trace_id(&headers), None, "{bad:?}");
        }
        assert_eq!(trace_id(&HeaderMap::new()), None);
    }
}
