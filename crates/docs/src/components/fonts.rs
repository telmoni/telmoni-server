//! The fonts, bundled with the site.

use topcoat::{
    asset::asset,
    font::{
        Font, UnicodeRanges, font,
        fontsource::{Subset, families},
    },
};

// Bundled with the site, so no third-party font request. Each file is pinned to
// a Fontsource release and its checksum, so every build ships the same bytes.
pub const GEIST_MONO: Font = font! {
    "Geist Mono",
    @font-face {
        src: url(
            asset!(
                "https://cdn.jsdelivr.net/npm/@fontsource/geist-mono@5.3.1/files/geist-mono-latin-400-normal.woff2",
                checksum: "sha256:3f98383b122fe015a48536cd4a1cda855a201718923ffe74931a01597107b9b5",
            )
        ) format("woff2");
        font-weight: 400;
        font-style: normal;
        font-display: swap;
        unicode-range: LATIN;
    }
};
pub const INTER: Font = font! {
    "Inter",
    @font-face {
        src: url(
            asset!(
                "https://cdn.jsdelivr.net/npm/@fontsource/inter@5.3.2/files/inter-latin-400-normal.woff2",
                checksum: "sha256:8909904ab6c872eb994093482a88a28eca2cd95912d7b6fecd72103b0dc07edc",
            )
        ) format("woff2");
        font-weight: 400;
        font-style: normal;
        font-display: swap;
        unicode-range: LATIN;
    }
    @font-face {
        src: url(
            asset!(
                "https://cdn.jsdelivr.net/npm/@fontsource/inter@5.3.2/files/inter-latin-500-normal.woff2",
                checksum: "sha256:f3779f1efccc4bdcdf9c0a02ab95bf6bd092ed09c48c08cedc725889edd1d19f",
            )
        ) format("woff2");
        font-weight: 500;
        font-style: normal;
        font-display: swap;
        unicode-range: LATIN;
    }
};
/// The characters in Fontsource's Latin files, the only subset bundled.
const LATIN: UnicodeRanges = families::INTER
    .unicode_range(Subset::Latin)
    .expect("Fontsource cuts a Latin subset");
