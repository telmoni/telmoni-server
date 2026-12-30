//! The site as files, for a static host such as GitHub Pages: each page as
//! `<path>.html`, every other file under its own name, and the bundled
//! assets where the pages link them.
//!
//! The pages are found by following the links in them, from the home page
//! and the files machines read, so a link to a page the site does not have
//! stops the export.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs, io,
    path::Path,
};

use topcoat::{
    asset::{AssetBundle, BundledAsset},
    router::{
        Body, Router, StatusCode,
        request::{Bytes, Request},
        to_bytes,
    },
};

/// Where Topcoat serves the bundled assets, and where they are written.
const ASSETS: &str = "/_topcoat/assets/";

/// Where the export starts: the home page, what machines ask for without a
/// link, and a path no page has, for the host's not-found page.
const SEEDS: [&str; 6] = [
    "/",
    "/robots.txt",
    "/sitemap.xml",
    "/llms.txt",
    "/llms-full.txt",
    "/favicon.ico",
];
const NOT_FOUND: &str = "/404";

/// Writes every page and file `router` serves into the folder `out`, which
/// must be missing or empty, with the files of `assets`. Returns how many
/// files it wrote.
///
/// # Errors
///
/// Returns an error for an empty path, a nonempty destination, an unexpected
/// response status (200 for normal pages and 404 for the fallback), or an I/O failure.
pub async fn export(router: &Router, assets: &AssetBundle, out: &Path) -> io::Result<usize> {
    // Joining a filename onto an empty path would write it in the working directory.
    if out.as_os_str().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "an export directory is required",
        ));
    }
    if out.try_exists()? && fs::read_dir(out)?.next().transpose()?.is_some() {
        return Err(io::Error::new(
            io::ErrorKind::DirectoryNotEmpty,
            "the destination directory is not empty",
        ));
    }
    // Resolve every link before writing anything, so a broken link leaves
    // the destination untouched.
    let mut files = crawl(router).await?;
    add_directory_indexes(&mut files);
    for (file, body) in &files {
        write(&out.join(file), body)?;
    }
    Ok(files.len() + copy_assets(assets, out)?)
}

async fn crawl(router: &Router) -> io::Result<BTreeMap<String, Bytes>> {
    let mut files = BTreeMap::new();
    let mut seen = BTreeSet::from(SEEDS.map(str::to_owned));
    let mut queue: VecDeque<String> = seen.iter().cloned().collect();
    while let Some(path) = queue.pop_front() {
        let body = fetch(router, &path, StatusCode::OK).await?;
        if is_page(&path) {
            for link in internal_links(&String::from_utf8_lossy(&body)) {
                if seen.insert(link.clone()) {
                    queue.push_back(link);
                }
            }
        }
        files.insert(file_name(&path), body);
    }
    files.insert(
        file_name(NOT_FOUND),
        fetch(router, NOT_FOUND, StatusCode::NOT_FOUND).await?,
    );
    Ok(files)
}

/// A host may serve a page with children, such as `/docs`, from the folder's
/// index instead. The two names share the same response bytes.
fn add_directory_indexes(files: &mut BTreeMap<String, Bytes>) {
    let folders: BTreeSet<_> = files
        .keys()
        .flat_map(|file| file.match_indices('/').map(|(i, _)| &file[..i]))
        .collect();
    let indexes: Vec<_> = folders
        .into_iter()
        .filter_map(|folder| {
            let html = files.get(&format!("{folder}.html"))?;
            Some((format!("{folder}/index.html"), html.clone()))
        })
        .collect();
    files.extend(indexes);
}

fn copy_assets(assets: &AssetBundle, out: &Path) -> io::Result<usize> {
    let assets_dir = out.join(ASSETS.trim_matches('/'));
    fs::create_dir_all(&assets_dir)?;
    // The build directory can retain hashed files from older bundles.
    // Multiple asset IDs may also resolve to the same file.
    let files: BTreeSet<_> = assets.catalog().assets().map(BundledAsset::name).collect();
    for name in &files {
        if Path::new(name).file_name() != Some(name.as_ref()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid asset filename",
            ));
        }
        fs::copy(assets.dir().join(name), assets_dir.join(name))
            .map_err(|e| io::Error::new(e.kind(), format!("copying {name}: {e}")))?;
    }
    Ok(files.len())
}

/// `path`'s body, which must come with `status`.
pub(super) async fn fetch(router: &Router, path: &str, status: StatusCode) -> io::Result<Bytes> {
    let request = Request::<()>::builder()
        .uri(path)
        .body(Body::empty())
        .map_err(|e| io::Error::other(format!("{path}: {e}")))?;
    let response = router.handle(request).await;
    if response.status() != status {
        return Err(io::Error::other(format!(
            "{path} answered {}, not {status}",
            response.status()
        )));
    }
    to_bytes(response.into_body(), usize::MAX)
        .await
        .map_err(|e| io::Error::other(format!("{path}: {e}")))
}

/// A page is a path whose last segment names no file type.
fn is_page(path: &str) -> bool {
    !path.rsplit('/').next().unwrap_or_default().contains('.')
}

/// The file a static host serves `path` from.
fn file_name(path: &str) -> String {
    match path.trim_start_matches('/') {
        "" => "index.html".to_owned(),
        file if !is_page(path) => file.to_owned(),
        page => format!("{page}.html"),
    }
}

/// The site's own paths a page links to, but for the bundled assets.
fn internal_links(html: &str) -> impl Iterator<Item = String> + '_ {
    html.split(" href=\"").skip(1).filter_map(|rest| {
        let (href, _) = rest.split_once('"')?;
        let path = href.split(['#', '?']).next()?;
        (path.starts_with('/') && !path.starts_with("//") && !path.starts_with(ASSETS))
            .then(|| path.replace("&amp;", "&"))
    })
}

fn write(file: &Path, body: &[u8]) -> io::Result<()> {
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    fs::write(file, body)
}

#[cfg(test)]
mod tests {
    use std::{fs, io};

    use super::{
        ASSETS, AssetBundle, BTreeMap, Bytes, add_directory_indexes, copy_assets, file_name,
        internal_links,
    };

    #[test]
    fn only_current_assets_are_published() -> io::Result<()> {
        let cache = tempfile::tempdir()?;
        let out = tempfile::tempdir()?;
        fs::write(
            cache.path().join("manifest.toml"),
            r#"
            version = 1
            [[assets]]
            id = 1
            file = "current.css"
            hash = "abc"
            content_type = "text/css"
        "#,
        )?;
        fs::write(cache.path().join("current.css"), "current")?;
        fs::write(cache.path().join("old.css"), "stale")?;

        let assets = AssetBundle::load_dir(cache.path())?;
        assert_eq!(copy_assets(&assets, out.path())?, 1);
        let dir = out.path().join(ASSETS.trim_matches('/'));
        assert!(dir.join("current.css").is_file());
        assert!(!dir.join("old.css").exists());
        Ok(())
    }

    #[test]
    fn only_folders_with_a_page_get_an_index() {
        let mut files = BTreeMap::from([
            ("docs.html".to_owned(), Bytes::from_static(b"docs")),
            ("doc.html".to_owned(), Bytes::from_static(b"doc")),
            (
                "docs/export/members.md".to_owned(),
                Bytes::from_static(b"members"),
            ),
        ]);
        add_directory_indexes(&mut files);
        assert_eq!(files.len(), 4);
        assert_eq!(files["docs/index.html"], files["docs.html"]);
    }

    /// Pages become `.html` files, other files keep their names.
    #[test]
    fn each_path_has_the_file_a_static_host_serves() {
        assert_eq!(file_name("/"), "index.html");
        assert_eq!(file_name("/docs"), "docs.html");
        assert_eq!(file_name("/docs/members"), "docs/members.html");
        assert_eq!(
            file_name("/docs/export/members.md"),
            "docs/export/members.md"
        );
        assert_eq!(file_name("/robots.txt"), "robots.txt");
    }

    /// Only the site's own pages are followed: not other sites, nor assets.
    #[test]
    fn only_internal_links_are_followed() {
        let html = r#"<a href="/docs">D</a><a href="https://github.com/x">G</a><link href="/_topcoat/assets/a.css"><a href="//cdn.example/x">C</a><a href="/docs/members#top">P</a>"#;
        assert_eq!(
            internal_links(html).collect::<Vec<_>>(),
            ["/docs", "/docs/members"]
        );
    }

    #[test]
    fn links_drop_queries_and_fragments_and_decode_html_ampersands() {
        let html = r##"<a href="/a&amp;b?x=1&amp;y=2#top">A</a><a href="#top">B</a>"##;
        assert_eq!(internal_links(html).collect::<Vec<_>>(), ["/a&b"]);
    }
}
