//! Links supplied by a deployment and the articles available to its assistant.

use std::{collections::HashMap, io::Read, path::Path, sync::Arc};

use anyhow::{Context, ensure};
use telmoni_agent::Document;
use telmoni_docs::FooterLink;
use telmoni_types::{Role, dto::WorkspaceSummary};
use topcoat::{
    asset::Asset,
    context::{BaseUrl, Cx, context},
    icon::IconData,
    router::RouterBuilder,
};

/// The public site's external destinations.
pub struct Website {
    pub home: String,
    pub docs: String,
    pub mcp_guide: String,
}

/// A deployment's own page, listed last in the rail's settings. What the
/// deployment refuses a workspace sends its owner here.
pub struct SettingsLink {
    pub title: &'static str,
    pub icon: IconData,
    /// The letter after `g` that opens it, unlike any other row's there.
    pub key: &'static str,
    pub href: fn(&Cx) -> String,
}

type Install = Box<dyn FnOnce(RouterBuilder) -> RouterBuilder + Send + Sync>;
struct PublicLink {
    title: &'static str,
    href: fn(&Cx) -> String,
    in_header: bool,
}

#[derive(Default)]
pub struct Pages {
    settings_link: Option<SettingsLink>,
    footer_links: Vec<PublicLink>,
    stylesheet: Option<Asset>,
    services: Vec<Install>,
    website: Option<Website>,
    pub(crate) local_site: Option<telmoni_docs::Mount>,
    custom_file: bool,
    sources: HashMap<String, String>,
    documents: Arc<[Document]>,
}

impl Pages {
    /// Serve the public site and its versioned guides here. A custom assistant
    /// corpus stays private and keeps its own citation destinations.
    #[must_use]
    pub fn with_local_website(mut self) -> Self {
        self.website = None;
        self.local_site = Some(telmoni_docs::Mount::Website);
        self
    }

    /// Whether the home page is at `/`, and so the console at `/auth`.
    #[must_use]
    pub fn site_at_root(&self) -> bool {
        self.local_site == Some(telmoni_docs::Mount::Website)
    }

    pub(crate) fn use_local_sources(&mut self, base: &BaseUrl) {
        if self.website.is_none() && !self.custom_file {
            for (path, url) in &mut self.sources {
                *url = base.join(path);
            }
        }
    }

    #[must_use]
    pub fn with_website(mut self, website: Website) -> Self {
        self.local_site = None;
        self.website = Some(website);
        self
    }

    /// The deployment's own page, a row in everyone's settings.
    #[must_use]
    pub fn with_settings_link(mut self, link: SettingsLink) -> Self {
        self.settings_link = Some(link);
        self
    }

    /// A public page of the deployment's own, linked in the footer of every
    /// public page. Search engines may read one served here, and nothing else.
    #[must_use]
    pub fn with_footer_link(mut self, title: &'static str, href: fn(&Cx) -> String) -> Self {
        self.footer_links.push(PublicLink {
            title,
            href,
            in_header: false,
        });
        self
    }

    /// Link a public page in the home page navigation and every public footer.
    /// `ui::message_page` keeps that navigation over the page with `header`.
    #[must_use]
    pub fn with_navigation_link(mut self, title: &'static str, href: fn(&Cx) -> String) -> Self {
        self.footer_links.push(PublicLink {
            title,
            href,
            in_header: true,
        });
        self
    }

    /// A stylesheet built over the console's, for a deployment with pages of its own.
    #[must_use]
    pub fn with_stylesheet(mut self, stylesheet: Asset) -> Self {
        self.stylesheet = Some(stylesheet);
        self
    }

    /// A value the deployment's own routes read from the app's context.
    #[must_use]
    pub fn with_service<T: Send + Sync + 'static>(mut self, service: T) -> Self {
        self.services
            .push(Box::new(move |router| router.with(service)));
        self
    }

    pub(crate) fn install_services(&mut self, router: RouterBuilder) -> RouterBuilder {
        std::mem::take(&mut self.services)
            .into_iter()
            .fold(router, |router, install| install(router))
    }

    /// During local development, serve the site here in place of the
    /// deployment's own, so console and guide links stay on this origin.
    #[cfg(debug_assertions)]
    pub fn preview(&mut self, base: &BaseUrl) {
        if self.website.take().is_some() {
            self.local_site = Some(telmoni_docs::Mount::Preview);
            self.use_local_sources(base);
        }
    }

    /// The validated citation URL for a guide in the supplied export.
    pub fn source(&self, path: &str) -> Option<&str> {
        self.sources.get(path).map(String::as_str)
    }

    /// # Errors
    /// A configured file must contain UTF-8 text in the full documentation export format.
    pub fn from_file(path: &Path) -> anyhow::Result<Self> {
        const MAX: u64 = 16 * 1024 * 1024;
        let mut text = String::new();
        let read = std::fs::File::open(path)
            .and_then(|file| file.take(MAX + 1).read_to_string(&mut text))
            .context("could not read AGENT_DOCS_FILE")?;
        ensure!(read as u64 <= MAX, "AGENT_DOCS_FILE exceeds 16 MiB");
        let pages = Self::from_text(&text).context("invalid AGENT_DOCS_FILE")?;
        Ok(Self {
            custom_file: true,
            ..pages
        })
    }

    /// # Errors
    /// Each article must have a title, an absolute source URL and a body.
    pub fn from_text(text: &str) -> anyhow::Result<Self> {
        let (documents, sources) = parse(&text.replace("\r\n", "\n"))
            .context("documentation must contain articles in llms-full.txt format")?;
        Ok(Self {
            sources,
            documents: documents.into(),
            ..Self::default()
        })
    }

    /// # Errors
    /// An enabled assistant needs a documentation export.
    pub fn check_assistant(&self, enabled: bool) -> anyhow::Result<()> {
        ensure!(
            !enabled || !self.documents.is_empty(),
            "an enabled assistant needs documentation from the deployment"
        );
        Ok(())
    }
}

pub(crate) fn settings_link(cx: &Cx) -> Option<&SettingsLink> {
    context::<Pages>(cx).settings_link.as_ref()
}

pub(crate) fn footer_links(cx: &Cx) -> Vec<FooterLink> {
    let links = &context::<Pages>(cx).footer_links;
    links
        .iter()
        .map(|link| FooterLink {
            title: link.title.to_owned(),
            href: (link.href)(cx),
            in_header: link.in_header,
        })
        .collect()
}

/// [`settings_link`] for the one person who answers for `workspace`.
pub(crate) fn owner_link<'a>(cx: &'a Cx, workspace: &WorkspaceSummary) -> Option<&'a SettingsLink> {
    settings_link(cx).filter(|_| workspace.role == Role::Owner)
}

pub(crate) fn stylesheet(cx: &Cx) -> Option<Asset> {
    context::<Pages>(cx).stylesheet
}

pub(crate) fn website(cx: &Cx) -> Option<&Website> {
    context::<Pages>(cx).website.as_ref()
}

pub(crate) fn documents(cx: &Cx) -> Arc<[Document]> {
    context::<Pages>(cx).documents.clone()
}

pub(crate) fn sources(cx: &Cx) -> &HashMap<String, String> {
    &context::<Pages>(cx).sources
}

fn parse(text: &str) -> Option<(Vec<Document>, HashMap<String, String>)> {
    if text.contains('\0') {
        return None;
    }
    let mut sources = HashMap::new();
    let mut result = Vec::new();
    let mut rest = text.trim();
    loop {
        let (header, body) = rest.split_once("\n\n")?;
        let (title, source) = header.strip_prefix("# ")?.split_once("\nSource: ")?;
        let url = url::Url::parse(source).ok()?;
        if title.trim().is_empty()
            || title.contains('\n')
            || source.contains(char::is_whitespace)
            || !(url.scheme() == "https"
                || (url.scheme() == "http" && telmoni_types::is_loopback_host(url.host_str()?)))
            || url.path().starts_with("//")
            || url.fragment().is_some()
            || source.contains(char::is_control)
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
        {
            return None;
        }
        let next = body.match_indices("\n\n# ").find_map(|(i, _)| {
            let (_, line) = body[i + 2..].split_once('\n')?;
            line.starts_with("Source: ").then_some(i)
        });
        let article = body[..next.unwrap_or(body.len())].trim();
        if article.is_empty() {
            return None;
        }
        let path = url.path().to_owned();
        if sources.insert(path.clone(), url.into()).is_some() {
            return None;
        }
        result.push(Document {
            title: title.to_owned(),
            url: path,
            text: article.to_owned(),
        });
        match next {
            Some(end) => rest = &body[end + 2..],
            None => return Some((result, sources)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{BaseUrl, Pages, parse};

    #[test]
    fn only_bundled_citations_follow_the_self_hosted_console() {
        let base = BaseUrl::new("https://console.example").unwrap();
        let text = "# Help\nSource: https://guides.example/docs/help\n\nA guide.";
        for (custom_file, expected) in [
            (false, "https://console.example/docs/help"),
            (true, "https://guides.example/docs/help"),
        ] {
            let mut pages = Pages {
                custom_file,
                ..Pages::from_text(text).unwrap()
            }
            .with_local_website();
            pages.use_local_sources(&base);
            assert_eq!(pages.source("/docs/help"), Some(expected));
        }
    }

    #[test]
    fn a_local_file_supplies_articles_without_registering_pages() {
        let text = "# One\nSource: https://example.test/docs\n\nFirst.\n# Sample\nSource text.\n\n# Two\nSource: https://example.test/docs/two\n\nSecond.\n\n";
        let pages = Pages::from_text(&text.replace('\n', "\r\n")).unwrap();
        assert!(pages.website.is_none());
        assert!(pages.check_assistant(true).is_ok());
        let docs = &pages.documents;
        assert_eq!(docs.len(), 2);
        assert_eq!(docs[0].text, "First.\n# Sample\nSource text.");
        assert_eq!(docs[1].title, "Two");
        assert_eq!(docs[1].url, "/docs/two");
        assert_eq!(pages.sources.len(), 2);
        assert_eq!(pages.sources["/docs"], "https://example.test/docs");
        assert_eq!(pages.sources["/docs/two"], "https://example.test/docs/two");
        assert_eq!(docs[1].text, "Second.");
    }

    #[test]
    fn an_enabled_assistant_needs_articles() {
        let pages = Pages::default();
        assert!(pages.check_assistant(false).is_ok());
        assert!(pages.check_assistant(true).is_err());
        assert!(parse("").is_none());
        assert!(parse("# Empty\nSource: https://example.test/docs\n\n").is_none());
        for url in [
            "javascript:alert(1)",
            "/docs",
            "https://user@example.test/",
            "https://example.test/?key=value",
        ] {
            assert!(parse(&format!("# Bad\nSource: {url}\n\nWords.")).is_none());
        }
    }
}
