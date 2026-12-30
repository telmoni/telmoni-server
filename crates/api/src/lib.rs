//! The HTTP API, `/v1`, and common request handling.
mod handlers;
pub mod request;
pub mod response;
mod v1;

use request::{Locations, Proxies};
use telmoni_auth::session::BrowserSignIn;
use topcoat::{
    context::Cx,
    router::{RouterBuilder, TrustedProxies},
};

/// Typed browser destinations resolved against the same router as the API.
pub struct DeviceLinks {
    pub device: fn(&Cx) -> String,
    pub with_code: fn(&Cx, &str) -> String,
    /// Where a person approves a sign-in, and the `User-Agent` that asked.
    pub in_browser: fn(&Cx, &BrowserSignIn, Option<&str>) -> String,
}

pub fn install(router: RouterBuilder, proxies: Proxies, device: DeviceLinks) -> RouterBuilder {
    router
        .trusted_proxies(TrustedProxies::new().nearest(usize::from(proxies.hops)))
        .with(Locations::trusted(proxies))
        .with(device)
}
