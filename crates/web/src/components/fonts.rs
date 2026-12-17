//! The fonts, bundled with the app.

use topcoat::font::{Font, fontsource::fontsource_font};

/// Bundled with the app (`host: Asset`), so no third-party font request.
pub const GEIST_MONO: Font = fontsource_font!(GEIST_MONO, weight: 400, style: Normal, host: Asset);
pub const INTER: Font = fontsource_font!(INTER, weight: [400, 500], style: Normal, host: Asset);
