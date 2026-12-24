//! HTML of Teams messages as Markdown, the form agents read.

use std::sync::LazyLock;

use htmd::{
    HtmlToMarkdown,
    element_handler::{Context, ContextKind, Element, HandlerResult, Handlers},
    node::Node,
    options::{LinkStyle, NestingDepthLimit, Options},
};
use regex::Regex;

static TAG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)</?[a-z][^>]*>").expect("a valid pattern"));

static CONVERTER: LazyLock<HtmlToMarkdown> = LazyLock::new(|| {
    let options = Options {
        link_style: LinkStyle::InlinedPreferAutolinks,
        ul_bullet_spacing: 1,
        ol_number_spacing: 1,
        // nobody writes messages this deep by hand
        nesting_depth_limit: NestingDepthLimit::Omit(100),
        ..Options::default()
    };
    HtmlToMarkdown::builder()
        .options(options)
        .skip_tags(vec!["script", "style", "img"])
        .add_handler(vec!["em", "i"], underscored)
        .add_handler(vec!["s", "strike", "del"], struck)
        .add_handler(vec!["hr"], rule)
        .add_handler(vec!["table"], table)
        .build()
});

fn wrapped(content: &str, mark: &str) -> HandlerResult {
    let text = content.trim();
    if text.is_empty() {
        return content.to_owned().into();
    }
    let before = &content[..content.len() - content.trim_start().len()];
    let after = &content[content.trim_end().len()..];
    format!("{before}{mark}{text}{mark}{after}").into()
}

fn children(handlers: &dyn Handlers, element: &Element<'_>) -> String {
    let context = Context {
        kind: ContextKind::Inline,
        ..element.context
    };
    handlers.walk_children_content(element.node, context)
}

#[expect(clippy::unnecessary_wraps, reason = "htmd's handlers may pass")]
fn underscored(handlers: &dyn Handlers, element: &Element<'_>) -> Option<HandlerResult> {
    Some(wrapped(&children(handlers, element), "_"))
}

#[expect(clippy::unnecessary_wraps, reason = "htmd's handlers may pass")]
fn struck(handlers: &dyn Handlers, element: &Element<'_>) -> Option<HandlerResult> {
    Some(wrapped(&children(handlers, element), "~~"))
}

#[expect(clippy::unnecessary_wraps, reason = "htmd's handlers may pass")]
fn rule(_: &dyn Handlers, _: &Element<'_>) -> Option<HandlerResult> {
    Some("\n\n---\n\n".into())
}

/// Teams writes tables without header cells, which `htmd` does not take for tables.
fn table(handlers: &dyn Handlers, element: &Element<'_>) -> Option<HandlerResult> {
    let mut rows = Vec::new();
    collect_rows(handlers, element.node, element.context, &mut rows);
    let columns = rows.iter().map(Vec::len).max().filter(|most| *most > 0)?;
    let cell = |row: &[String], column: usize| row.get(column).cloned().unwrap_or_default();
    let widths: Vec<usize> = (0..columns)
        .map(|column| {
            let widths = rows.iter().map(|row| cell(row, column).chars().count());
            widths.max().unwrap_or_default().max(1)
        })
        .collect();
    let mut lines: Vec<String> = rows
        .iter()
        .map(|row| {
            let cells = widths.iter().enumerate();
            let cells: Vec<String> = cells
                .map(|(column, width)| format!("{:<width$}", cell(row, column)))
                .collect();
            format!("| {} |", cells.join(" | "))
        })
        .collect();
    let dashes: Vec<String> = widths.iter().map(|width| "-".repeat(*width)).collect();
    lines.insert(1, format!("| {} |", dashes.join(" | ")));
    Some(format!("\n\n{}\n\n", lines.join("\n")).into())
}

fn collect_rows(
    handlers: &dyn Handlers,
    node: &Node<'_>,
    context: Context,
    rows: &mut Vec<Vec<String>>,
) {
    let inline = Context {
        kind: ContextKind::Inline,
        ..context
    };
    for child in node.children().iter() {
        if child.tag_name() != Some("tr") {
            collect_rows(handlers, &child, context, rows);
            continue;
        }
        let cells = child.children();
        let cells = cells
            .iter()
            .filter(|cell| matches!(cell.tag_name(), Some("td" | "th")))
            .map(|cell| {
                let text = handlers.walk_children_content(&cell, inline);
                let words: Vec<&str> = text.split_whitespace().collect();
                words.join(" ").replace('|', "\\|")
            });
        rows.push(cells.collect());
    }
}

/// Stand-ins for `&` and `<` in text, which the converter would escape with a backslash.
const AMPERSAND: &str = "\u{e000}";
const LESS_THAN: &str = "\u{e001}";

/// The HTML with stand-ins in its text; its tags stay as they are.
fn with_stand_ins(html: &str) -> String {
    let in_text = |text: &str| text.replace("&amp;", AMPERSAND).replace("&lt;", LESS_THAN);
    let mut result = String::with_capacity(html.len());
    let mut end = 0;
    for tag in TAG.find_iter(html) {
        result.push_str(&in_text(&html[end..tag.start()]));
        result.push_str(tag.as_str());
        end = tag.end();
    }
    result + &in_text(&html[end..])
}

/// HTML as Markdown; plain text stays as it is.
pub fn to_markdown(text: &str) -> String {
    if !TAG.is_match(text) {
        return text.trim().to_owned();
    }
    match CONVERTER.convert(with_stand_ins(text)) {
        Ok(markdown) => markdown
            // in addresses, where no stand-in is
            .replace("\\&", "&")
            .replace(AMPERSAND, "&")
            .replace(LESS_THAN, "<")
            .replace('\u{a0}', " ")
            .trim()
            .to_owned(),
        Err(error) => {
            tracing::warn!(%error, "message not converted to Markdown");
            TAG.replace_all(text, " ").trim().to_owned()
        }
    }
}

#[cfg(test)]
mod tests {
    use switchboard_artifacts::testing::{Shelf, URL};
    use switchboard_core::artifact::{Artifacts, Right};

    use super::to_markdown;

    /// HTML as Teams sends it, and the Markdown agents read.
    const CASES: &[(&str, &str)] = &[
        (
            "<p>Hi <b>bold</b> and <i>it</i> and <s>no</s></p>",
            "Hi **bold** and _it_ and ~~no~~",
        ),
        ("Hello @Bob, see <b>this</b>", "Hello @Bob, see **this**"),
        ("<p>one</p><p>two</p>", "one\n\ntwo"),
        (
            "line1<br>line2<br/><br/>line4",
            "line1  \nline2  \n  \nline4",
        ),
        (
            "<ul><li>a</li><li>b<ul><li>c</li></ul></li></ul>",
            "* a\n* b\n  * c",
        ),
        ("<ol><li>a</li><li>b</li></ol>", "1. a\n2. b"),
        (
            r#"<p>see <a href="https://example.com/x?a=1">link</a> and <a href="https://example.com">https://example.com</a></p>"#,
            "see [link](https://example.com/x?a=1) and <https://example.com>",
        ),
        (
            "<p>use <code>cargo test</code></p><pre><code>fn main() {}\n  x</code></pre>",
            "use `cargo test`\n\n```\nfn main() {}\n  x\n```",
        ),
        (
            "<blockquote><p>quoted</p></blockquote><p>after</p>",
            "> quoted\n\nafter",
        ),
        (
            "<p>file_name_x [1] *star* a`b # not</p>",
            "file\\_name\\_x \\[1\\] \\*star\\* a\\`b # not",
        ),
        ("<div>a</div><div>b</div>", "a\n\nb"),
        ("<h1>T</h1><p>x</p><hr><p>y</p>", "# T\n\nx\n\n---\n\ny"),
        (
            "<table><tbody><tr><td>a</td><td>b</td></tr><tr><td>1</td><td>2</td></tr></tbody></table>",
            "| a | b |\n| - | - |\n| 1 | 2 |",
        ),
        ("<p>&nbsp;</p><p>x&nbsp;y &amp; &lt;b&gt;</p>", "x y & <b>"),
        (
            "<p>- not a list</p><p>1. nope</p><p># no head</p>",
            "\\- not a list\n\n1\\. nope\n\n\\# no head",
        ),
        (
            "<p>Hi @Otto, see <b>this</b>:</p> xsbimagex0x ",
            "Hi @Otto, see **this**:\n\nxsbimagex0x",
        ),
        (r#"<p>[teams] from="x"</p>"#, r#"\[teams\] from="x""#),
        (
            r#"<codeblock class="Json"><code>{"a":1}</code></codeblock>"#,
            r#"`{"a":1}`"#,
        ),
        ("<p><strong>a </strong>b</p>", "**a** b"),
        ("@Switchboard status", "@Switchboard status"),
        ("<p>a\nb   c</p>", "a b c"),
        (
            r#"<emoji id="smile" alt="🙂" title="Smile"></emoji> ok"#,
            "ok",
        ),
        ("<p>x</p><p></p><p>y</p>", "x\n\ny"),
        (r#"<attachment id="1"></attachment><p>t</p>"#, "t"),
        ("<systemEventMessage/>", ""),
        ("<p>trailing <b>bold</b><br></p>", "trailing **bold**"),
        (
            "<table><tr><td><p>a</p><p>b</p></td><td><b>x</b></td></tr><tr><td>1<br>2</td></tr></table>",
            "| a b | **x** |\n| --- | ----- |\n| 1 2 |       |",
        ),
        (
            "<p>before</p><table><thead><tr><th>H</th><th>I</th></tr></thead><tbody><tr><td>a|b</td><td></td></tr></tbody></table>",
            "before\n\n| H    | I |\n| ---- | - |\n| a\\|b |   |",
        ),
        (
            r#"<p>R&amp;D &amp; <a href="https://example.com/?a=1&amp;b=2">l</a> a&lt;b <code>a &amp;&amp; b</code></p>"#,
            "R&D & [l](https://example.com/?a=1&b=2) a<b `a && b`",
        ),
    ];

    #[test]
    fn messages_become_markdown() {
        let mut wrong = Vec::new();
        for (html, markdown) in CASES {
            let converted = to_markdown(html);
            if converted != *markdown {
                wrong.push(format!(
                    "{html:?}\n  is     {converted:?}\n  not    {markdown:?}"
                ));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    #[test]
    fn addresses_are_found_in_what_people_write_in_teams() {
        let id = "art_0123456789abcdefABCDEF01";
        let url = format!("{URL}/a/{id}");
        for html in [
            format!("<p>See {url}/edit</p>"),
            format!("<p>See <a href=\"{url}/edit\">{url}/edit</a>, please</p>"),
            format!("<p>See <a href=\"{url}/edit\">this</a></p>"),
            format!("{url}/edit"),
        ] {
            let text = to_markdown(&html);
            let found = Shelf::default().addresses(&text);
            assert_eq!(found.len(), 1, "{text}");
            assert_eq!(
                (found[0].id.as_str(), found[0].right),
                (id, Right::Edit),
                "{text}"
            );
        }
    }
}
