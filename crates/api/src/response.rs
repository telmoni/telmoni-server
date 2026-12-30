//! Machine response headers and JSON, including the `/v1` error contract.
use serde::Serialize;
use telmoni_types::Error;
use topcoat::{
    Result,
    context::Cx,
    router::{
        HeaderValue, StatusCode,
        content::Json,
        header,
        response::{IntoResponse, Response},
    },
};

/// How a response that must never be kept is cached: not at all.
pub const NO_STORE: &str = "no-store, max-age=0";

/// What every answer to a machine carries: never cached, sniffed or indexed.
pub fn machine_headers(response: &mut Response) {
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(NO_STORE));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        "x-robots-tag",
        HeaderValue::from_static("noindex, nofollow"),
    );
}

/// `body` as JSON with `status`, as every JSON answer to a machine is sent.
pub fn machine_json(cx: &Cx, status: StatusCode, body: impl Serialize) -> Result<Response> {
    let mut response = (status, Json(body)).into_response(cx)?;
    machine_headers(&mut response);
    Ok(response)
}

pub(crate) fn json_result(
    cx: &Cx,
    result: std::result::Result<impl Serialize, Error>,
) -> Result<Response> {
    match result {
        Ok(body) => machine_json(cx, StatusCode::OK, body),
        Err(error) => api_error(cx, error),
    }
}

#[derive(Serialize)]
struct ErrorBody<'a> {
    error: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    code: Option<&'static str>,
}

// RFC 8628 polling errors put the protocol code directly in the error field.
pub(crate) fn device_error(cx: &Cx, status: StatusCode, error: &str) -> Result<Response> {
    machine_json(
        cx,
        status,
        ErrorBody {
            error,
            code: (status == StatusCode::TOO_MANY_REQUESTS).then_some("rate_limited"),
        },
    )
}

/// Clients branch on the code and display the message.
pub(crate) fn api_error(cx: &Cx, error: Error) -> Result<Response> {
    let code = error.kind();
    let text = error.to_string();
    let (status, message) = match &error {
        Error::ResourceNotFound => (StatusCode::NOT_FOUND, text.as_str()),
        Error::FeedChanged => (StatusCode::CONFLICT, text.as_str()),
        Error::Unauthenticated => (
            StatusCode::UNAUTHORIZED,
            "A valid access token is required.",
        ),
        Error::Forbidden(reason) | Error::Restricted(reason) => {
            (StatusCode::FORBIDDEN, reason.as_str())
        }
        Error::NotFound => (
            StatusCode::NOT_FOUND,
            "No such workspace, or you are not a member of it.",
        ),
        Error::Conflict(message) => (StatusCode::CONFLICT, message.as_str()),
        Error::Invalid(message) => (StatusCode::UNPROCESSABLE_ENTITY, message.as_str()),
        Error::Internal => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "The request could not be completed.",
        ),
    };
    let mut response = machine_json(
        cx,
        status,
        ErrorBody {
            error: message,
            code: Some(code),
        },
    )?;
    if status == StatusCode::UNAUTHORIZED {
        response
            .headers_mut()
            .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
    }
    Ok(response)
}
