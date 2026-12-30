//! The brand pack's mark and word, drawn as SVG in the page.

use topcoat::{
    Result,
    asset::{Asset, asset},
    context::Cx,
    metadata::{Image, Metadata, OpenGraph, Twitter, TwitterCard},
    view::{View, class, component, view},
};

// The brand pack's icons, and the card a shared link shows.
pub const ICON_SVG: Asset = asset!("assets/brand/icon.svg");
pub const FAVICON: Asset = asset!("assets/brand/favicon.ico");
pub const APPLE_ICON: Asset = asset!("assets/brand/apple-icon.png");
const OPENGRAPH: Asset = asset!("assets/brand/opengraph-image.png");

pub const DESCRIPTION: &str = "Plan with Claude Code, build with Codex and review with Antigravity in one terminal. Each agent gets the context it missed.";

pub fn site_metadata() -> Metadata {
    Metadata::new()
        .title("Telmoni")
        .description(DESCRIPTION)
        .open_graph(
            // No title or description of its own: a page's are its preview's.
            OpenGraph::new()
                .site_name("Telmoni")
                .image(Image::new(OPENGRAPH).size(1200, 630).alt("Telmoni")),
        )
        .twitter(Twitter::new().card(TwitterCard::SummaryLargeImage))
}

// The pack's `masters/wordmark.svg`, its baseline at y = 0.
const WORD: &str = "M171.5 -1000H343V-700H514.5V-545.65H343V0H171.5V-545.65H0V-700H171.5ZM1250.01 -455.18A347.88 360.5 0 1 0 1198.56 -137.9H917.26A166.09 202.72 0 0 1 756.13 -300.83H1261.89A347.88 360.5 0 0 0 1250.01 -455.18ZM775.27 -455.18A166.09 202.72 0 0 1 1059.25 -455.18ZM1378.34 -1000H1549.84V0H1378.34ZM1700.75 -700H1996.59A295.84 295.84 0 0 1 2203.79 -615.32A295.84 304.24 0 0 1 2712.6 -404.16V0H2541.1V-404.16C2541.1 -503.2 2503.8 -545.65 2416.77 -545.65C2329.73 -545.65 2292.43 -503.2 2292.43 -404.16V0H2120.93V-404.16C2120.93 -503.2 2083.63 -545.65 1996.59 -545.65C1909.56 -545.65 1872.25 -503.2 1872.25 -404.16V0H1700.75ZM3181.15 -710.5A360.5 360.5 0 1 1 3181.15 10.5A360.5 360.5 0 1 1 3181.15 -710.5ZM3181.15 -552.72A178.71 202.72 0 1 0 3181.15 -147.28A178.71 202.72 0 1 0 3181.15 -552.72ZM3651.41 -700H3968.68A317.27 317.27 0 0 1 4285.96 -382.73V0H4114.46V-382.73C4114.46 -496.77 4070.73 -545.65 3968.68 -545.65C3866.64 -545.65 3822.91 -496.77 3822.91 -382.73V0H3651.41ZM4438.59 -700H4610.09V0H4438.59ZM4434.31 -1000H4614.38V-819.92H4434.31Z";

/// The TM mark, also used alone by the footer and sidebar controls.
#[component]
pub async fn mark(cx: &Cx, #[default("h-6 w-auto")] class: &'static str) -> Result<impl View> {
    Ok(view! {
        <svg
            viewBox="0 -820 1070.1 827.35"
            preserveAspectRatio="xMinYMin slice"
            aria-hidden="true"
            class=(class!("overflow-visible", class))
        >
            <g transform="translate(0 -820) scale(0.82)">
                <rect x="200" y="0" width="200" height="1000" fill="currentColor"></rect>
                <rect x="0" y="300" width="400" height="180" fill="currentColor"></rect>
                <path
                    d="M300 300H525A325 325 0 0 1 850 625V1000H650V625C650 523.5 612.5 480 525 480C437.5 480 400 523.5 400 625H300Z"
                    fill="currentColor"
                ></path>
                <path
                    d="M650 625A325 337.5 0 0 1 1300 625V720H1100V625C1100 523.5 1062.5 480 975 480C887.5 480 850 523.5 850 625Z"
                    fill="currentColor"
                ></path>
                <rect x="1095" y="790" width="210" height="210" class="fill-brand-unit"></rect>
            </g>
        </svg>
    })
}

/// The drawn word alone, beside the mark where the header draws them apart.
#[component]
pub async fn wordmark(cx: &Cx) -> Result<impl View> {
    Ok(view! {
        <svg
            viewBox="0 -1000 4614.38 1010.5"
            aria-hidden="true"
            class="overflow-visible h-6 w-auto shrink-0"
        >
            <path fill="currentColor" d=(WORD)></path>
        </svg>
    })
}
