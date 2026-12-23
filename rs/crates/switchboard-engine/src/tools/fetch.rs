//! `web_fetch`: a page as text, loaded from inside the sandbox, so that the environment's network rules hold.

use serde::Deserialize;
use switchboard_core::id::random_token;
use url::Url;

use super::{ToolResult, refused};
use crate::{
    calls::CallEnd,
    transcript::cut_middle,
    workspace::{Desk, shell_word},
};

const MAX_PAGE_BYTES: usize = 10 * 1024 * 1024;
const MAX_TEXT_BYTES: usize = 80_000;
const LINE_WIDTH: usize = 120;

#[derive(Deserialize)]
pub(super) struct FetchInput {
    url: String,
}

pub(super) async fn web_fetch(desk: &Desk, input: FetchInput) -> ToolResult {
    let url = Url::parse(input.url.trim())
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https") && url.host_str().is_some())
        .ok_or_else(|| refused(format!("'{}' is not a web address.", input.url)))?;
    let file = format!("/tmp/web-fetch-{}", random_token(8));
    let script = format!(
        "curl --silent --show-error --location --max-redirs 5 --max-time 40 --max-filesize {MAX_PAGE_BYTES} \
         --compressed --proto '=http,https' --user-agent 'Mozilla/5.0 (compatible; switchboard)' --output {file} \
         --write-out '%{{http_code}}\\n%{{content_type}}\\n%{{url_effective}}' -- {} || {{ code=$?; rm -f {file}; exit $code; }}",
        shell_word(url.as_str())
    );
    let output = desk.exec(&script).await?;
    if output.exit_code != 0 {
        return Err(refused(format!(
            "The page could not be loaded: {}",
            output.stderr.trim()
        )));
    }
    let mut lines = output.stdout.lines();
    let mut next = || lines.next().unwrap_or_default().to_owned();
    let (status, media_type, address) = (next(), next(), next());
    let content = desk.read_file(&file, MAX_PAGE_BYTES).await;
    let is_text = is_text(&media_type);
    if is_text || content.is_err() {
        desk.exec(&format!("rm -f {file}")).await?;
    }
    let content = content?;
    let text = if is_text {
        let page = as_text(&media_type, &content);
        cut_middle(page.trim(), MAX_TEXT_BYTES)
    } else {
        format!("(not a text: {} bytes, saved as {file})", content.len())
    };
    let text = format!("{address} (status {status}, {media_type})\n\n{text}");
    Ok(if status.starts_with('2') {
        CallEnd::text(text)
    } else {
        CallEnd::error(text)
    })
}

fn is_text(media_type: &str) -> bool {
    let media_type = media_type.to_ascii_lowercase();
    media_type.is_empty()
        || media_type.starts_with("text/")
        || ["json", "xml", "javascript", "yaml", "markdown"]
            .iter()
            .any(|kind| media_type.contains(kind))
}

fn as_text(media_type: &str, content: &[u8]) -> String {
    if media_type.to_ascii_lowercase().contains("html")
        && let Ok(text) = html2text::from_read(content, LINE_WIDTH)
    {
        return text;
    }
    String::from_utf8_lossy(content).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_become_text() {
        let page = b"<html><head><title>T</title><script>x()</script></head><body><h1>Hi</h1><p>there</p></body></html>";
        let text = as_text("text/html; charset=utf-8", page);
        assert!(text.contains("Hi") && text.contains("there"), "{text}");
        assert!(!text.contains("x()"), "{text}");
        assert_eq!(as_text("application/json", b"{}"), "{}");
        assert!(is_text("application/ld+json") && !is_text("application/zip"));
    }
}
