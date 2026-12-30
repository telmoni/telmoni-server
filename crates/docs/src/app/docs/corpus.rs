//! The text editions and `llms-full.txt` come from the pages people read.

use std::{borrow::Cow, fmt::Write};

use topcoat::{
    Result,
    context::Cx,
    view::{ViewExt, view},
};

use super::{DocPage, Format, pages};
use crate::links;

/// The assistant reads `llms-full.txt` as a sequence of titled, sourced articles.
pub(crate) async fn full_text(cx: &Cx) -> Result<String> {
    let mut text = String::new();
    for page in pages(cx) {
        if !text.is_empty() {
            text.push('\n');
        }
        let url = links::absolute(cx, &links::doc(cx, page.slug));
        writeln!(text, "# {}\nSource: {url}\n", page.title)?;
        append_article(&mut text, &page_html(cx, page).await?);
        text.push('\n');
    }
    Ok(text)
}

/// The article alone, its links made absolute.
pub(super) async fn page_text(cx: &Cx, page: &DocPage, format: Format) -> Result<String> {
    let html = page_html(cx, page).await?;
    Ok(transcribe(&html, format, |href| links::absolute(cx, href)))
}

async fn page_html(cx: &Cx, page: &DocPage) -> Result<String> {
    // Include the page title without the adjacent copy and chat controls.
    let body = (page.render)(cx);
    let article = view! {
        <h1>(page.heading())</h1>
        (body)
    };
    Ok(article.single().await?.render(cx))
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

// Only an article title starts a new document in the full export.
fn append_article(text: &mut String, html: &str) {
    for (words, tag) in parts(html) {
        text.push_str(&decode(words));
        match tag.split_whitespace().next().unwrap_or_default() {
            // A list ends at the last item's text, without a trailing newline.
            "p" if !text.is_empty() && !text.ends_with('\n') => text.push_str("\n\n"),
            "h2" => text.push_str("\n\n## "),
            "h3" => text.push_str("\n\n### "),
            "li" => text.push_str("\n- "),
            "/p" | "/h1" | "/h2" | "/h3" | "/tr" | "/pre" => text.push_str("\n\n"),
            "td" | "th" if !text.is_empty() && !text.ends_with('\n') => text.push_str(" | "),
            "br" => text.push('\n'),
            _ => {}
        }
    }
    text.truncate(text.trim_end().len());
}

// The input is the escaped markup of our own docs. Keep prose, code and table
// cells distinct so copying a page also preserves the examples on it.
fn transcribe(html: &str, format: Format, absolute: impl Fn(&str) -> String) -> String {
    let markdown = format == Format::Markdown;
    let mut text = String::new();
    let mut link = None;
    let mut code = false;
    let mut pre = false;
    let mut item = None;
    let mut table = Table::default();
    for (words, tag) in parts(html) {
        let words = decode(words);
        if markdown && !code && !pre {
            for c in words.chars() {
                if matches!(c, '\\' | '*' | '[' | ']' | '_' | '`' | '<' | '>')
                    || (table.cells > 0 && c == '|')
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
            "table" => table.first_row = true,
            "tr" => table.row_start = text.len(),
            "td" | "th" => table.start_cell(&mut text, markdown, name == "th"),
            "/td" | "/th" if markdown => text.push(' '),
            "/tr" => table.end_row(&mut text, markdown),
            _ => {}
        }
    }
    text.truncate(text.trim_end().len());
    text
}

/// Plain text separates cells with tabs. Markdown requires a header row,
/// including when the guide has only data cells.
#[derive(Default)]
struct Table {
    first_row: bool,
    row_start: usize,
    cells: usize,
    has_header: bool,
}

impl Table {
    fn start_cell(&mut self, text: &mut String, markdown: bool, header: bool) {
        self.has_header |= header;
        if markdown {
            text.push_str("| ");
        } else if self.cells > 0 {
            text.push('\t');
        }
        self.cells += 1;
    }

    fn end_row(&mut self, text: &mut String, markdown: bool) {
        if markdown {
            text.push('|');
            if self.first_row {
                let separator = format!("{}|", "| --- ".repeat(self.cells));
                if self.has_header {
                    text.push('\n');
                    text.push_str(&separator);
                } else {
                    let header = format!("{}|\n{separator}\n", "| ".repeat(self.cells));
                    text.insert_str(self.row_start, &header);
                }
            }
        }
        text.push('\n');
        *self = Self::default();
    }
}

fn decode(text: &str) -> Cow<'_, str> {
    if !text.contains('&') {
        return Cow::Borrowed(text);
    }
    // Decode ampersands last so literal entity text remains literal.
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&amp;", "&")
        .into()
}

#[cfg(test)]
mod tests {
    use super::{Format, append_article, transcribe};

    /// Headings and lists keep their shape, and escaped text stays literal.
    #[test]
    fn documentation_keeps_sections_and_literal_text() {
        let mut text = String::new();
        append_article(
            &mut text,
            "<h1>Docs</h1><h2>Members</h2><p>A &amp; B &lt;tag&gt; &amp;lt;</p><ul><li>One</li><li>Two</li></ul>",
        );
        assert_eq!(
            text,
            "Docs\n\n\n\n## Members\n\nA & B <tag> &lt;\n\n\n- One\n- Two"
        );
    }

    #[test]
    fn paragraphs_after_lists_start_on_their_own_line() {
        for list in ["ol", "ul"] {
            let mut text = String::new();
            let html = format!("<{list}><li>Last item</li></{list}><p>Next paragraph</p>");
            append_article(&mut text, &html);
            assert!(text.ends_with("- Last item\n\nNext paragraph"), "{text:?}");
        }
    }

    #[test]
    fn markdown_tables_keep_existing_headers_and_escape_cell_pipes() {
        let html = "<table><tr><th>Name</th><th>B</th></tr><tr><td>a|b</td><td>c</td></tr></table>";
        assert_eq!(
            transcribe(html, Format::Markdown, str::to_owned),
            "| Name | B |\n| --- | --- |\n| a\\|b | c |"
        );
    }

    /// Both editions preserve examples and rows, and Markdown retains links and heading levels.
    #[test]
    fn docs_copy_preserves_code_tables_and_links() {
        let html = r#"<h1>Docs</h1><h2>Read</h2><ol><li><a href="/docs/members">Members</a></li><li>A &amp; B</li></ol><pre><code>a_b
&lt;tag&gt;</code></pre><table><tr><td>One</td><td>Two</td></tr></table>"#;
        let render = |format| transcribe(html, format, |url| format!("https://docs.example{url}"));
        assert_eq!(
            render(Format::Text),
            "Docs\n\nRead\n\n1. Members\n2. A & B\n\na_b\n<tag>\n\nOne\tTwo"
        );
        assert_eq!(
            render(Format::Markdown),
            "# Docs\n\n## Read\n\n1. [Members](https://docs.example/docs/members)\n2. A & B\n\n```\na_b\n<tag>\n```\n\n| | |\n| --- | --- |\n| One | Two |"
        );
    }
}
