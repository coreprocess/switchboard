//! Configuring an MCP server through the page it brings (`spec/mcp-configuration.md`). Every step opens a connection
//! of its own and keeps nothing: any pod can take the next one, and a server may not rely on a session between them.

use std::{sync::Arc, time::Duration};

use base64::{Engine as _, prelude::BASE64_STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, value::RawValue};
use switchboard_core::{
    Error,
    credential::Credential,
    mcp_configuration::{Declaration, MAX_PAGE_BYTES, PAGE_MIME_TYPE, check_result},
};

use super::{McpConnection, McpError, McpHttp, McpTool, Sends};

/// A person waits in front of the page, and what a tool of a page does is quick. A step ends before the minute
/// after which a proxy in front of Switchboard may give up (`README.md`).
const STEP_TIMEOUT: Duration = Duration::from_secs(45);
const PAGE_SCHEME: &str = "ui://";

/// What a person needs to configure a server.
#[derive(Debug, Clone)]
pub struct ConfigurationPage {
    pub declaration: Declaration,
    /// The page: one HTML document. It comes from the server and is shown only where it can reach nothing.
    pub html: String,
    /// What the tool that tells what can be configured was called with: the stored configuration as its server wrote
    /// it, or none.
    pub arguments: Box<RawValue>,
    /// What the tool answered, as the server wrote it.
    pub result: Box<RawValue>,
}

/// What a tool answered that the page called.
#[derive(Debug, Clone)]
pub struct PageCall {
    /// The result as the server wrote it. Nothing here reads it.
    pub result: Box<RawValue>,
    /// The tool is the one that checks a configuration: a result that is no error holds one to keep.
    pub is_check: bool,
}

/// The input of the tool that tells what can be configured.
#[derive(Serialize)]
struct Stored<'a> {
    configuration: Option<&'a RawValue>,
}

#[derive(Deserialize)]
struct Resource {
    contents: Vec<Content>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Content {
    mime_type: Option<String>,
    text: Option<String>,
    blob: Option<String>,
}

impl McpHttp {
    /// What the server declares about its configuration; none when it does not know the extension.
    pub async fn configuration_offer(
        &self,
        url: &str,
        credential: Option<Credential>,
    ) -> Result<Option<Declaration>, Error> {
        let connection = in_time(self.connect(url, credential)).await?;
        let declared = connection.declared_configuration();
        declared.as_ref().map(Declaration::read).transpose()
    }

    /// Fetches the server's configuration page and what can be configured. `stored` is the configuration the
    /// workspace keeps, as text.
    pub async fn configuration_page(
        &self,
        url: &str,
        credential: Option<Credential>,
        stored: Option<&str>,
    ) -> Result<ConfigurationPage, Error> {
        let configuration = stored
            .map(serde_json::from_str)
            .transpose()
            .map_err(Error::internal)?;
        let arguments =
            serde_json::value::to_raw_value(&Stored { configuration }).map_err(Error::internal)?;
        in_time(async {
            let (connection, declaration) = self.configuring(url, credential).await?;
            let tools = connection.tools().await?;
            let tool = page_tool(&tools, &declaration.options)?;
            let uri = tool.page_uri().filter(|uri| uri.starts_with(PAGE_SCHEME));
            let uri = uri.ok_or_else(|| {
                refused("the tool that tells what can be configured names no page")
            })?;
            let html = read_page(connection.read_resource(uri).await?)?;
            let result = call(&connection, &declaration.options, &arguments, None).await?;
            Ok((declaration, html, result))
        })
        .await
        .map(|(declaration, html, result)| ConfigurationPage {
            declaration,
            html,
            arguments,
            result,
        })
    }

    /// Calls a tool for the page. Only the tools the server lists while somebody configures can be called.
    pub async fn call_for_page(
        &self,
        url: &str,
        credential: Option<Credential>,
        tool: &str,
        arguments: &Map<String, Value>,
    ) -> Result<PageCall, Error> {
        in_time(async {
            let (connection, declaration) = self.configuring(url, credential).await?;
            let tools = connection.tools().await?;
            page_tool(&tools, tool)?;
            let arguments = Value::Object(arguments.clone());
            let account = connection.account_in(&arguments);
            let result = call(&connection, tool, &arguments, account).await?;
            Ok(PageCall {
                result,
                is_check: tool == declaration.validate,
            })
        })
        .await
    }

    /// A connection whose requests say that somebody configures, to a server that declares the extension.
    async fn configuring(
        &self,
        url: &str,
        credential: Option<Credential>,
    ) -> Result<(Arc<McpConnection>, Declaration), McpError> {
        let connection = self
            .connect_with(url, credential, Sends::Configuring)
            .await?;
        let declared = connection.declared_configuration();
        let declared =
            declared.ok_or_else(|| refused("the server brings no configuration page"))?;
        let declaration =
            Declaration::read(&declared).map_err(|error| refused(&error.to_string()))?;
        Ok((connection, declaration))
    }
}

/// Calls a tool for a page and takes only a result a page can get, as the server wrote it. Whoever gives up waiting
/// drops the call, and the server is told.
async fn call<A: Serialize + Sync>(
    connection: &Arc<McpConnection>,
    tool: &str,
    arguments: &A,
    account: Option<&str>,
) -> Result<Box<RawValue>, McpError> {
    let result = connection.call_unread(tool, arguments, account).await?;
    check_result(&result).map_err(|error| refused(&error.to_string()))?;
    Ok(result)
}

/// Runs a step and says in words for people what went wrong with the server.
async fn in_time<T>(step: impl Future<Output = Result<T, McpError>>) -> Result<T, Error> {
    let done = tokio::time::timeout(STEP_TIMEOUT, step).await;
    let done = done.unwrap_or_else(|_| Err(McpError::too_slow()));
    done.map_err(|error| Error::invalid(format!("The MCP server did not do it: {error}")))
}

fn refused(reason: &str) -> McpError {
    McpError::Refused(reason.to_owned())
}

/// The tool of that name, if the server lists it for its pages and for nobody else.
fn page_tool<'a>(tools: &'a [McpTool], name: &str) -> Result<&'a McpTool, McpError> {
    let tool = tools.iter().find(|tool| tool.name == name);
    tool.filter(|tool| tool.is_for_pages_only())
        .ok_or_else(|| refused("the server offers no such tool to its configuration page"))
}

/// The page out of the result of `resources/read`: one HTML document of the type of MCP Apps, as text or encoded.
fn read_page(result: Value) -> Result<String, McpError> {
    let resource: Resource = serde_json::from_value(result)
        .map_err(|_| refused("the configuration page is not readable"))?;
    let [content] = resource.contents.as_slice() else {
        return Err(refused("the configuration page is not one document"));
    };
    let kind = content.mime_type.as_deref().unwrap_or_default();
    let kind: String = kind
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect();
    if !kind.eq_ignore_ascii_case(PAGE_MIME_TYPE) {
        return Err(refused(&format!(
            "the configuration page is not of the type {PAGE_MIME_TYPE}"
        )));
    }
    let too_large = || {
        refused(&format!(
            "the configuration page is larger than {} MB",
            MAX_PAGE_BYTES / 1_000_000
        ))
    };
    let html = match (&content.text, &content.blob) {
        (Some(text), _) => text.clone(),
        // four characters stand for three bytes
        (None, Some(blob)) if blob.len() / 4 * 3 > MAX_PAGE_BYTES + 3 => return Err(too_large()),
        (None, Some(blob)) => {
            let bytes = BASE64_STANDARD.decode(blob).ok();
            let text = bytes.and_then(|bytes| String::from_utf8(bytes).ok());
            text.ok_or_else(|| refused("the configuration page is not text"))?
        }
        (None, None) => return Err(refused("the configuration page is empty")),
    };
    if html.len() > MAX_PAGE_BYTES {
        return Err(too_large());
    }
    if html.trim().is_empty() {
        return Err(refused("the configuration page is empty"));
    }
    Ok(html)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn tool(meta: Value) -> McpTool {
        let tool = json!({"name": "check", "inputSchema": {"type": "object"}, "_meta": meta});
        serde_json::from_value(tool).expect("a tool")
    }

    #[test]
    fn a_page_calls_only_the_tools_kept_for_pages() {
        let of_page = tool(json!({"ui": {"visibility": ["app"], "resourceUri": "ui://demo/page"}}));
        assert_eq!(
            page_tool(std::slice::from_ref(&of_page), "check"),
            Ok(&of_page)
        );
        assert_eq!(of_page.page_uri(), Some("ui://demo/page"));
        assert!(page_tool(&[of_page], "other").is_err());
        for meta in [
            json!({}),
            json!({"ui": {}}),
            json!({"ui": {"visibility": ["model", "app"]}}),
            json!({"ui": {"visibility": ["model"]}}),
            json!({"ui": {"visibility": []}}),
            json!({"ui": {"visibility": "app"}}),
            json!({"ui": {"visibility": ["app", "everyone"]}}),
        ] {
            assert!(page_tool(&[tool(meta.clone())], "check").is_err(), "{meta}");
        }
    }

    #[test]
    fn models_see_no_tool_that_is_not_for_them() {
        let for_models = |meta: Value| tool(meta).is_for_models();
        assert!(for_models(json!({})));
        assert!(for_models(json!({"ui": {"resourceUri": "ui://demo/page"}})));
        assert!(for_models(json!({"ui": {"visibility": ["model"]}})));
        assert!(for_models(json!({"ui": {"visibility": ["app", "model"]}})));
        assert!(!for_models(json!({"ui": {"visibility": ["app"]}})));
        assert!(!for_models(json!({"ui": {"visibility": []}})));
        // what cannot be read is shown to nobody
        assert!(!for_models(json!({"ui": {"visibility": "model"}})));
        assert!(!for_models(json!({"ui": {"visibility": ["model", 1]}})));
        assert!(!for_models(json!({"ui": {"visibility": null}})));
        let plain = serde_json::from_value::<McpTool>(json!({"name": "x", "inputSchema": {}}));
        assert!(plain.expect("a tool").is_for_models());
    }

    #[test]
    fn a_page_is_one_html_document() {
        let page = |content: Value| read_page(json!({"contents": [content]}));
        let text =
            json!({"uri": "ui://demo/page", "mimeType": PAGE_MIME_TYPE, "text": "<p>Hello</p>"});
        assert_eq!(page(text.clone()).as_deref(), Ok("<p>Hello</p>"));
        let spaced = json!({"mimeType": "text/html; profile=mcp-app", "text": "<p>Hello</p>"});
        assert!(page(spaced).is_ok());
        let encoded =
            json!({"mimeType": PAGE_MIME_TYPE, "blob": BASE64_STANDARD.encode("<p>Größe</p>")});
        assert_eq!(page(encoded).as_deref(), Ok("<p>Größe</p>"));

        let refusals = [
            json!({"mimeType": "text/html", "text": "<p>Hello</p>"}),
            json!({"text": "<p>Hello</p>"}),
            json!({"mimeType": PAGE_MIME_TYPE}),
            json!({"mimeType": PAGE_MIME_TYPE, "text": "  "}),
            json!({"mimeType": PAGE_MIME_TYPE, "blob": "not base64"}),
            json!({"mimeType": PAGE_MIME_TYPE, "blob": BASE64_STANDARD.encode([0xff, 0xfe])}),
            json!({"mimeType": PAGE_MIME_TYPE, "text": "x".repeat(MAX_PAGE_BYTES + 1)}),
            json!({"mimeType": PAGE_MIME_TYPE, "blob": BASE64_STANDARD.encode("x".repeat(MAX_PAGE_BYTES + 1))}),
        ];
        for refused in refusals {
            assert!(page(refused).is_err());
        }
        assert!(read_page(json!({"contents": [text.clone(), text]})).is_err());
        assert!(read_page(json!({"contents": []})).is_err());
        assert!(read_page(json!({})).is_err());
    }
}
