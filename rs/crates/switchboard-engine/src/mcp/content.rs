//! Results of MCP tools as content of a conversation.

use base64::{Engine as _, prelude::BASE64_STANDARD};
use serde::Deserialize;
use serde_json::Value;
use switchboard_core::content::{ContentBlock, Source};

use crate::media::{PDF, media_type, size_limit};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CallResult {
    #[serde(default)]
    content: Vec<Value>,
    structured_content: Option<Value>,
    #[serde(default)]
    is_error: bool,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Part {
    Text {
        text: String,
    },
    Image {
        data: String,
        #[serde(rename = "mimeType")]
        mime_type: String,
    },
    Audio {
        #[serde(rename = "mimeType")]
        mime_type: String,
    },
    Resource {
        resource: Resource,
    },
    ResourceLink {
        uri: String,
        #[serde(default)]
        name: String,
    },
}

#[derive(Deserialize)]
struct Resource {
    uri: String,
    text: Option<String>,
}

/// The content of a `tools/call` result and whether the tool reports an error.
pub(crate) fn tool_result(result: Value) -> (Vec<ContentBlock>, bool) {
    let Ok(result) = serde_json::from_value::<CallResult>(result) else {
        let text = "The MCP server gave an answer that is not a tool result.";
        return (vec![ContentBlock::text(text)], true);
    };
    let mut content: Vec<ContentBlock> = result.content.into_iter().map(part).collect();
    if let Some(value) = result.structured_content {
        let texts: Vec<&str> = content.iter().filter_map(ContentBlock::as_text).collect();
        if !is_said(&value, &texts) {
            content.push(ContentBlock::text(value.to_string()));
        }
    }
    if content.is_empty() {
        content.push(ContentBlock::text("(empty result)"));
    }
    (content, result.is_error)
}

/// Whether the texts of a result have its structured content already. Servers repeat it there as JSON, for clients that
/// do not know it; many wrap a plain value or a list, whose items are texts of their own, in an object with one field.
fn is_said(value: &Value, texts: &[&str]) -> bool {
    let is_text = |text: &&str| match value {
        Value::String(string) => string == text,
        value => serde_json::from_str(text).is_ok_and(|said: Value| said == *value),
    };
    if texts.iter().any(is_text) {
        return true;
    }
    match value {
        Value::Array(items) => !items.is_empty() && items.iter().all(|item| is_said(item, texts)),
        Value::Object(fields) if fields.len() == 1 => {
            fields.values().all(|inner| is_said(inner, texts))
        }
        _ => false,
    }
}

fn part(value: Value) -> ContentBlock {
    match serde_json::from_value::<Part>(value) {
        Ok(Part::Text { text }) => ContentBlock::Text { text },
        Ok(Part::Image { data, mime_type }) => image(data, &mime_type),
        Ok(Part::Audio { mime_type }) => ContentBlock::text(format!(
            "(audio of type {mime_type}, which cannot be shown)"
        )),
        Ok(Part::Resource { resource }) => ContentBlock::text(match resource.text {
            Some(text) => format!("{}\n{text}", resource.uri),
            None => format!("(binary resource {})", resource.uri),
        }),
        Ok(Part::ResourceLink { uri, name }) => ContentBlock::text(format!("{name} {uri}").trim()),
        Err(_) => ContentBlock::text("(content of a kind that cannot be shown)"),
    }
}

fn image(data: String, mime_type: &str) -> ContentBlock {
    let known = BASE64_STANDARD.decode(&data).ok().and_then(|content| {
        media_type(&content).filter(|kind| *kind != PDF && content.len() <= size_limit(kind))
    });
    match known {
        Some(media_type) => ContentBlock::Image {
            source: Source::Base64 {
                media_type: media_type.to_owned(),
                data,
            },
        },
        None => ContentBlock::text(format!(
            "(an image of type {mime_type}, which cannot be shown)"
        )),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn every_kind_of_content_arrives() {
        let (content, is_error) = tool_result(json!({"isError": true, "content": [
            {"type": "text", "text": "rows"},
            {"type": "image", "data": "iVBORw0KGgo=", "mimeType": "image/x-png"},
            {"type": "image", "data": "AA==", "mimeType": "image/png"},
            {"type": "resource", "resource": {"uri": "file:///a", "text": "inner"}},
            {"type": "resource_link", "uri": "https://example.com/b", "name": "b"},
            {"type": "hologram"},
        ]}));
        assert!(is_error);
        assert_eq!(content.len(), 6);
        assert_eq!(content[0].as_text(), Some("rows"));
        assert!(matches!(
            &content[1],
            ContentBlock::Image { source: Source::Base64 { media_type, .. } } if media_type == "image/png"
        ));
        assert!(content[2].as_text().is_some(), "these bytes are no image");
        assert_eq!(content[3].as_text(), Some("file:///a\ninner"));
        assert_eq!(content[4].as_text(), Some("b https://example.com/b"));
    }

    #[test]
    fn structured_content_comes_along_unless_the_texts_have_it() {
        let texts = |texts: &[&str], structured: Value| {
            let parts: Vec<Value> = texts
                .iter()
                .map(|text| json!({"type": "text", "text": text}))
                .collect();
            let (content, _) =
                tool_result(json!({"content": parts, "structuredContent": structured}));
            let said = content.iter().filter_map(ContentBlock::as_text);
            said.map(str::to_owned).collect::<Vec<_>>()
        };
        assert_eq!(
            texts(&["Found 3 rows."], json!({"rows": 3})),
            ["Found 3 rows.", "{\"rows\":3}"]
        );
        for (said, structured) in [
            (vec!["{\n  \"rows\": 3\n}"], json!({"rows": 3})),
            (vec!["plain"], json!({"result": "plain"})),
            (vec!["1", "{\"a\": 2}"], json!({"result": [1, {"a": 2}]})),
        ] {
            assert_eq!(texts(&said, structured), said);
        }
    }

    #[test]
    fn structured_content_stands_in_for_missing_text() {
        let (content, is_error) = tool_result(json!({"structuredContent": {"rows": 3}}));
        assert!(!is_error);
        assert_eq!(content[0].as_text(), Some("{\"rows\":3}"));
        assert!(tool_result(json!("nonsense")).1);
    }
}
