//! Public settings used by both the preview and the static exporter.

use topcoat::{context::BaseUrl, router::Uri};

use crate::{environment::read, links::FooterLink};

/// The site's own address when `SITE_URL` is unset.
pub const DEFAULT_SITE_URL: &str = "https://telmoni.com";
/// The console Sign in and Sign up open when `CONSOLE_URL` is unset.
pub const DEFAULT_CONSOLE_URL: &str = "https://cloud.telmoni.com";

/// Where the site and the console are, and what the publisher adds.
pub struct Settings {
    /// The site's own address: the sitemap, robots.txt, the llms files and
    /// the docs' text editions write full URLs from it.
    pub(crate) site: BaseUrl,
    /// The Telmoni console that Sign in and Sign up open.
    pub(crate) console: BaseUrl,
    /// The publisher's own pages, linked in the footer.
    pub(crate) footer: Vec<FooterLink>,
}

impl Settings {
    /// The site at `site`, linking to the console at `console`: each an
    /// `http` or `https` address with no path.
    ///
    /// # Errors
    ///
    /// Either is not such an address.
    pub fn new(site: &str, console: &str) -> Result<Self, String> {
        Ok(Self {
            site: origin("SITE_URL", site)?,
            console: origin("CONSOLE_URL", console)?,
            footer: Vec::new(),
        })
    }

    /// With `links` in the footer: `Title=https://address`, separated by
    /// commas. Blank text adds none.
    ///
    /// # Errors
    ///
    /// An entry has no title or no full `http` or `https` address.
    pub fn with_footer_links(mut self, links: &str) -> Result<Self, String> {
        self.footer = links
            .split(',')
            .map(str::trim)
            .filter(|entry| !entry.is_empty())
            .map(footer_link)
            .collect::<Option<_>>()
            .ok_or("FOOTER_LINKS must list Title=https://address, separated by commas")?;
        Ok(self)
    }

    /// From `SITE_URL` and `CONSOLE_URL`, each Telmoni's own when unset, and
    /// `FOOTER_LINKS`, none when unset.
    ///
    /// # Errors
    ///
    /// One is set to something [`new`](Self::new) or
    /// [`with_footer_links`](Self::with_footer_links) refuses.
    pub fn from_env() -> Result<Self, String> {
        Self::new(
            &read("SITE_URL", DEFAULT_SITE_URL)?,
            &read("CONSOLE_URL", DEFAULT_CONSOLE_URL)?,
        )?
        .with_footer_links(&read("FOOTER_LINKS", "")?)
    }
}

/// `entry` as a link. A path is refused: the site has no pages but its own.
fn footer_link(entry: &str) -> Option<FooterLink> {
    let (title, href) = entry.split_once('=')?;
    let (title, href) = (title.trim(), href.trim());
    let uri = href.parse::<Uri>().ok()?;
    let web = matches!(uri.scheme_str(), Some("http" | "https"));
    (web && !title.is_empty()).then(|| FooterLink {
        title: title.to_owned(),
        href: href.to_owned(),
        in_header: false,
    })
}

/// `value` as the address `name` names. The site's files are written for
/// its root, so the address has no path.
fn origin(name: &str, value: &str) -> Result<BaseUrl, String> {
    let invalid = || format!("{name} must be an HTTP(S) origin without credentials");
    let base = BaseUrl::new(value).map_err(|_| invalid())?;
    let (_, authority) = value.split_once("://").ok_or_else(invalid)?;
    let authority = authority.strip_suffix('/').unwrap_or(authority);
    if authority.contains(['@', '/']) || !base.prefix().is_empty() {
        return Err(invalid());
    }
    let host = if authority.ends_with(']') {
        authority
    } else if let Some((host, port)) = authority.rsplit_once(':') {
        if !port.bytes().all(|b| b.is_ascii_digit()) || port.parse::<u16>().is_err() {
            return Err(invalid());
        }
        host
    } else {
        authority
    };
    if host.starts_with('[') {
        host.trim_matches(['[', ']'])
            .parse::<std::net::Ipv6Addr>()
            .map_err(|_| invalid())?;
    } else if host
        .strip_suffix('.')
        .unwrap_or(host)
        .split('.')
        .any(str::is_empty)
    {
        return Err(invalid());
    }
    Ok(base)
}
