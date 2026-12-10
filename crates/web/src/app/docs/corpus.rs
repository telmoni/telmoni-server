//! The index and downloadable corpus come from the pages people read.

use std::sync::Arc;

use telmoni_agent::Document;
use topcoat::{
    Result,
    context::{Cx, context},
    view::ViewExt,
};

use super::{Format, PAGES, article, overview};
use crate::links;

/// The docs as text, rendered at their first use and kept: they change only
/// with a deploy, and every question to the assistant reads them.
#[derive(Default)]
pub(crate) struct Corpus(tokio::sync::OnceCell<Arc<[Document]>>);

pub(crate) async fn documents(cx: &Cx) -> Result<Arc<[Document]>> {
    context::<Corpus>(cx)
        .0
        .get_or_try_init(|| async { render(cx).await.map(Arc::from) })
        .await
        .cloned()
}

async fn render(cx: &Cx) -> Result<Vec<Document>> {
    let mut documents = Vec::with_capacity(PAGES.len());
    for page in PAGES {
        documents.push(Document {
            title: page.title.to_owned(),
            url: links::doc(cx, page.slug),
            text: corpus_text(&page_html(cx, page.slug).await?),
        });
    }
    Ok(documents)
}

/// Export only the article, including the settings rendered for this installation.
pub(super) async fn page_text(cx: &Cx, slug: &str, format: Format) -> Result<String> {
    let html = page_html(cx, slug).await?;
    Ok(transcribe(&html, format, |href| links::absolute(cx, href)))
}

async fn page_html(cx: &Cx, slug: &str) -> Result<String> {
    Ok(if slug.is_empty() {
        overview(cx).await?.single().await?.render(cx)
    } else {
        article::content(cx, slug)?.single().await?.render(cx)
    })
}

// Only reads our own rendered articles. A literal angle bracket in their text or attributes is escaped.
fn parts(mut html: &str) -> impl Iterator<Item = (&str, &str)> {
    std::iter::from_fn(move || {
        if html.is_empty() {
            return None;
        }
        let (words, tags) = html.split_once('<').unwrap_or((html, ""));
        let (tag, tail) = tags.split_once('>').unwrap_or(("", ""));
        html = tail;
        Some((words, tag))
    })
}

// Keep the retrieval passages and the published full corpus in their existing format.
fn corpus_text(html: &str) -> String {
    let mut text = String::new();
    for (words, tag) in parts(html) {
        text.push_str(&decode(words));
        match tag.split_whitespace().next().unwrap_or_default() {
            "h2" => text.push_str("\n\n## "),
            "h3" => text.push_str("\n\n### "),
            "li" => text.push_str("\n- "),
            "/p" | "/h1" | "/h2" | "/h3" | "/tr" | "/pre" => text.push_str("\n\n"),
            "/td" | "/th" => text.push_str(" | "),
            "br" => text.push('\n'),
            _ => {}
        }
    }
    text.trim().to_owned()
}

// The input is the escaped markup of our own docs. Keep prose, code and table
// cells distinct so copying a page also preserves the examples on it.
fn transcribe(html: &str, format: Format, absolute: impl Fn(&str) -> String) -> String {
    use std::fmt::Write;
    let markdown = format == Format::Markdown;
    let mut text = String::new();
    let mut link = None;
    let mut code = false;
    let mut pre = false;
    let mut item = None;
    let mut first_row = false;
    let mut row_start = 0;
    let mut cells = 0;
    let mut has_header = false;
    for (words, tag) in parts(html) {
        let words = decode(words);
        if markdown && !code && !pre {
            for c in words.chars() {
                if matches!(c, '\\' | '*' | '[' | ']' | '_' | '`' | '<' | '>')
                    || (cells > 0 && c == '|')
                {
                    text.push('\\');
                }
                text.push(c);
            }
        } else {
            text.push_str(&words);
        }
        let name = tag.split_whitespace().next().unwrap_or_default();
        match name {
            "h1" if markdown => text.push_str("# "),
            "h2" if markdown => text.push_str("## "),
            "h3" if markdown => text.push_str("### "),
            "/h1" | "/h2" | "/h3" | "/p" | "/table" => text.push_str("\n\n"),
            "ol" => item = Some(1),
            "ul" => item = None,
            "li" => {
                if let Some(n) = &mut item {
                    let _ = write!(text, "{n}. ");
                    *n += 1;
                } else {
                    text.push_str("- ");
                }
            }
            "/li" | "br" => text.push('\n'),
            "/ol" | "/ul" => {
                item = None;
                text.push('\n');
            }
            "pre" => {
                pre = true;
                if markdown {
                    text.push_str("```\n");
                }
            }
            "/pre" => {
                pre = false;
                if markdown {
                    text.push_str("\n```");
                }
                text.push_str("\n\n");
            }
            "code" | "kbd" | "/code" | "/kbd" => {
                code = !name.starts_with('/');
                if markdown && !pre {
                    text.push('`');
                }
            }
            "a" if markdown => {
                link = tag
                    .split_once(" href=\"")
                    .and_then(|(_, value)| value.split_once('"'))
                    .map(|(value, _)| absolute(&decode(value)));
                if link.is_some() {
                    text.push('[');
                }
            }
            "/a" => {
                if let Some(href) = link.take() {
                    let _ = write!(text, "]({href})");
                }
            }
            "table" => first_row = true,
            "tr" => {
                row_start = text.len();
                cells = 0;
                has_header = false;
            }
            "td" | "th" => {
                has_header |= name == "th";
                if markdown {
                    text.push_str("| ");
                } else if cells > 0 {
                    text.push('\t');
                }
                cells += 1;
            }
            "/td" | "/th" if markdown => text.push(' '),
            "/tr" => {
                if markdown {
                    text.push('|');
                    if first_row {
                        let separator = format!("{}|\n", "| --- ".repeat(cells));
                        if has_header {
                            text.push('\n');
                            text.push_str(separator.trim_end());
                        } else {
                            text.insert_str(
                                row_start,
                                &format!("{}|\n{separator}", "| ".repeat(cells)),
                            );
                        }
                    }
                }
                text.push('\n');
                cells = 0;
                first_row = false;
            }
            _ => {}
        }
    }
    text.trim_end().to_owned()
}

fn decode(text: &str) -> String {
    // Decode ampersands last so literal entity text remains literal.
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::{Format, corpus_text, transcribe};

    /// Headings and lists keep their shape, and escaped text stays literal.
    #[test]
    fn documentation_keeps_sections_and_literal_text() {
        let text = corpus_text(
            "<h1>Docs</h1><h2>Members</h2><p>A &amp; B &lt;tag&gt; &amp;lt;</p><ul><li>One</li><li>Two</li></ul>",
        );
        assert_eq!(
            text,
            "Docs\n\n\n\n## Members\n\nA & B <tag> &lt;\n\n\n- One\n- Two"
        );
    }

    /// Both editions preserve examples and rows, and Markdown retains links and heading levels.
    #[test]
    fn docs_copy_preserves_code_tables_and_links() {
        let html = r#"<h1>Docs</h1><h2>Read</h2><ol><li><a href="/docs/cli">CLI</a></li><li>A &amp; B</li></ol><pre><code>a_b
&lt;tag&gt;</code></pre><table><tr><td>One</td><td>Two</td></tr></table>"#;
        let render = |format| transcribe(html, format, |url| format!("https://docs.example{url}"));
        assert_eq!(
            render(Format::Text),
            "Docs\n\nRead\n\n1. CLI\n2. A & B\n\na_b\n<tag>\n\nOne\tTwo"
        );
        assert_eq!(
            render(Format::Markdown),
            "# Docs\n\n## Read\n\n1. [CLI](https://docs.example/docs/cli)\n2. A & B\n\n```\na_b\n<tag>\n```\n\n| | |\n| --- | --- |\n| One | Two |"
        );
    }
}
