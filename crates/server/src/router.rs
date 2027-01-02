//! One router shared by the listener and in-process requests.
use anyhow::Context;
use telmoni_auth::Auth;
use telmoni_console::ResourceLinks;
use topcoat::{
    asset::{AssetBundle, RouterBuilderAssetExt},
    context::BaseUrl,
    router::Router,
};

use crate::{Mail, Pages, Proxies, request_log::RequestLog};

/// The app's router: its routes, the auth service, the asset bundle (the
/// stylesheet, fonts and runtime script), the public address, the mailer,
/// the deployment pages, the assistant (`Agent::disabled` for none) and the proxies in front.
///
/// # Errors
/// A bad public address or an enabled assistant without documentation.
pub fn router(
    auth: Auth,
    assets: AssetBundle,
    base_url: &str,
    mail: Mail,
    assistant: telmoni_agent::Agent,
    proxies: Proxies,
    pages: Pages,
) -> anyhow::Result<Router> {
    pages.check_assistant(assistant.enabled())?;
    let base = checked_base_url(base_url)?;
    Ok(build_router(
        auth, assets, base, mail, assistant, proxies, pages,
    ))
}

pub(crate) fn build_router(
    auth: Auth,
    assets: AssetBundle,
    base: BaseUrl,
    mail: Mail,
    assistant: telmoni_agent::Agent,
    proxies: Proxies,
    pages: Pages,
) -> Router {
    tracing::debug!(trusted_proxy_hops = proxies.hops, "router configured");
    let device = telmoni_api::DeviceLinks {
        device: telmoni_console::device_absolute,
        with_code: telmoni_console::device_code_absolute,
        in_browser: telmoni_console::device_browser_absolute,
    };
    let consent = telmoni_mcp::ConsentLinks {
        issuer: telmoni_console::oauth_issuer,
        authorize: telmoni_console::oauth_authorize_absolute,
        documentation: telmoni_console::mcp_guide,
    };
    let resources = ResourceLinks {
        absolute: telmoni_mcp::mcp_absolute,
        workspace: telmoni_mcp::mcp_workspace,
    };
    let sign_up = auth.offers_sign_up();
    let router =
        telmoni_console::builder(mail, pages, resources, &assets, &base, sign_up).layer(RequestLog);
    let router = telmoni_api::install(router, proxies, device);
    telmoni_mcp::install(router, &authority(&base), consent)
        .assets(assets)
        .with(base)
        .with(crate::health::Probe::default())
        .with(auth)
        .with(assistant)
        .build()
}

/// The host people reach the site at, and its port when the address names
/// one: what a request's `Host` must say.
fn authority(base: &BaseUrl) -> String {
    url::Url::parse(base.as_str())
        .ok()
        .and_then(|url| {
            let host = url.host_str()?;
            Some(match url.port() {
                Some(port) => format!("{host}:{port}"),
                None => host.to_owned(),
            })
        })
        .unwrap_or_default()
}

pub(crate) fn checked_base_url(value: &str) -> anyhow::Result<BaseUrl> {
    let base = BaseUrl::new(value).context("PUBLIC_URL")?;
    let url = url::Url::parse(base.as_str()).context("PUBLIC_URL")?;
    anyhow::ensure!(
        url.username().is_empty() && url.password().is_none(),
        "PUBLIC_URL must not contain credentials"
    );
    Ok(base)
}
