//! The self-hosted website shares one origin with the console. Deployments
//! with an external website can preview it beside their own console root.

use std::pin::Pin;

use topcoat::{
    asset::{AssetBundle, RouterBuilderAssetExt},
    context::{BaseUrl, Cx, context, try_context},
    router::{Body, Method, RouteFn, RouteFuture, Router, RouterBuilder, request},
};

use crate::{
    app,
    links::{Console, FooterLink},
};

/// Asks the console whether the browser on this request is signed in.
pub type SignedIn = fn(&Cx) -> Pin<Box<dyn Future<Output = bool> + Send + '_>>;

struct PublicPages {
    site: Router,
    signed_in: SignedIn,
    footer: fn(&Cx) -> Vec<FooterLink>,
}

/// What the console tells the public renderer about a request.
#[derive(Clone)]
struct Reader {
    signed_in: bool,
    /// Worked out by the console, whose router alone knows its pages.
    footer: Vec<FooterLink>,
}

fn reader(cx: &Cx) -> Option<&Reader> {
    request::extensions(cx).get::<Reader>()
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mount {
    Website,
    Preview,
}

pub(crate) fn embedded(cx: &Cx) -> bool {
    try_context::<Mount>(cx).is_some()
}

pub(crate) fn self_hosted(cx: &Cx) -> bool {
    try_context::<Mount>(cx) == Some(&Mount::Website)
}

pub(crate) fn preview(cx: &Cx) -> bool {
    try_context::<Mount>(cx) == Some(&Mount::Preview)
}

/// Whether the reader is signed in. The published site renders as if nobody
/// were, and its script asks the console.
pub(crate) fn signed_in(cx: &Cx) -> bool {
    reader(cx).is_some_and(|reader| reader.signed_in)
}

/// The console's own footer links, where the site is mounted in one.
pub(crate) fn footer(cx: &Cx) -> Option<&[FooterLink]> {
    reader(cx).map(|reader| reader.footer.as_slice())
}

#[must_use]
pub fn mount_docs(
    builder: RouterBuilder,
    assets: &AssetBundle,
    base: &BaseUrl,
    mount: Mount,
    sign_up: bool,
    signed_in: SignedIn,
    footer: fn(&Cx) -> Vec<FooterLink>,
) -> RouterBuilder {
    let site = app::router()
        .assets(assets.clone())
        .with(base.clone())
        .with(Console {
            base: base.clone(),
            sign_up,
            hosted: false,
        })
        .with(mount)
        .build();
    let mut builder = builder
        .with(PublicPages {
            site,
            signed_in,
            footer,
        })
        .route(RouteFn::new(Method::GET, "/docs", public_page))
        .route(RouteFn::new(Method::GET, "/docs/{*path}", public_page));
    let home = match mount {
        Mount::Website => "/",
        Mount::Preview => "/website",
    };
    for path in [home, "/llms.txt", "/llms-full.txt", "/sitemap.xml"] {
        builder = builder.route(RouteFn::new(Method::GET, path, public_page));
    }
    builder
}

fn public_page(cx: &Cx, _: Body) -> RouteFuture<'_> {
    Box::pin(async move {
        let public = context::<PublicPages>(cx);
        // Only the path, whether the reader is signed in and the footer's
        // links cross into the public renderer, never account headers or
        // cookies.
        let path = request::uri(cx).path();
        let request = request::Request::<()>::builder()
            .uri(if path == "/website" { "/" } else { path })
            .extension(Reader {
                signed_in: (public.signed_in)(cx).await,
                footer: (public.footer)(cx),
            })
            .body(Body::empty())?;
        Ok(public.site.handle(request).await)
    })
}
