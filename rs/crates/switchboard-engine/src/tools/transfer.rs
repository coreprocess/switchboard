//! `mcp_download` and `mcp_upload`: files between the sandbox and the agent's MCP servers. Switchboard carries
//! them, so the servers need not be reachable from the sandbox.

use serde::Deserialize;
use switchboard_core::environment::McpServer;
use url::Url;

use super::{ToolError, ToolResult, files::load, refused};
use crate::{
    calls::CallEnd,
    mcp::{McpError, McpHttp},
    workspace::Desk,
};

/// A file is held in memory on its way.
const MAX_TRANSFER_BYTES: usize = 30 * 1024 * 1024;

#[derive(Deserialize)]
pub(super) struct TransferInput {
    url: String,
    #[serde(alias = "path")]
    file_path: String,
}

pub(super) async fn download(
    desk: &Desk,
    http: &McpHttp,
    servers: &[McpServer],
    input: TransferInput,
) -> ToolResult {
    let url = link(servers, &input.url)?;
    let path = desk.absolute(&input.file_path);
    let file = http
        .download(&url, MAX_TRANSFER_BYTES)
        .await
        .map_err(|error| refused(format!("The file was not downloaded: {error}.")))?;
    desk.write_file(&path, &file.content).await?;
    let size = file.content.len();
    Ok(CallEnd::text(match file.media_type {
        Some(media_type) => format!("{path} was written ({size} bytes, {media_type})."),
        None => format!("{path} was written ({size} bytes)."),
    }))
}

pub(super) async fn upload(
    desk: &Desk,
    http: &McpHttp,
    servers: &[McpServer],
    input: TransferInput,
) -> ToolResult {
    let url = link(servers, &input.url)?;
    let path = desk.absolute(&input.file_path);
    let content = load(desk, &path, MAX_TRANSFER_BYTES).await?;
    let size = content.len();
    let said = http
        .upload(&url, content)
        .await
        .map_err(|error| match error {
            McpError::Refused(why) => refused(format!("The file was not uploaded: {why}.")),
            // the server may have the file although its answer never came
            error => refused(format!(
                "Whether the file arrived is unknown: {error}. Check before you send it again."
            )),
        })?;
    Ok(CallEnd::text(if said.is_empty() {
        format!("{path} was uploaded ({size} bytes).")
    } else {
        format!("{path} was uploaded ({size} bytes). The server answered:\n{said}")
    }))
}

/// The address, if it is one of a server of the agent: same scheme, host and port. Anything else Switchboard does
/// not call for an agent.
fn link(servers: &[McpServer], text: &str) -> Result<Url, ToolError> {
    let url = Url::parse(text.trim())
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
        .ok_or_else(|| refused(format!("'{text}' is not a web address.")))?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(refused("The address must not carry a user or a password."));
    }
    let origins: Vec<String> = servers
        .iter()
        .filter_map(|server| Url::parse(&server.url).ok())
        .map(|server| server.origin().ascii_serialization())
        .collect();
    if !origins.contains(&url.origin().ascii_serialization()) {
        let own = if origins.is_empty() {
            "you have none".to_owned()
        } else {
            origins.join(", ")
        };
        return Err(refused(format!(
            "The address belongs to none of your MCP servers ({own}). This tool moves files only to and from \
             them; for other addresses use the sandbox."
        )));
    }
    Ok(url)
}

#[cfg(test)]
mod tests {
    use switchboard_core::tool::ToolRules;

    use super::*;

    fn servers() -> Vec<McpServer> {
        [
            "https://data.example.com/mcp",
            "http://docs.example.com:8080/mcp",
        ]
        .iter()
        .map(|url| McpServer {
            name: "s".to_owned(),
            url: (*url).to_owned(),
            tools: ToolRules::default(),
        })
        .collect()
    }

    #[test]
    fn only_addresses_of_the_agents_servers_are_called() {
        let servers = servers();
        for good in [
            "https://data.example.com/r/token/file.parquet",
            "https://data.example.com:443/r/x?y=1",
            " http://docs.example.com:8080/u/token/scan.pdf ",
            "HTTPS://DATA.EXAMPLE.COM/r/x",
            // the rest after the backslash is a path on the server
            "https://data.example.com\\@other.example.com/r/x",
        ] {
            assert!(link(&servers, good).is_ok(), "{good}");
        }
        for bad in [
            "http://data.example.com/r/x",
            "https://data.example.com:8443/r/x",
            "https://data.example.com.other.example.com/r/x",
            "https://other.example.com/https://data.example.com/r/x",
            "https://other.example.com\\@data.example.com/r/x",
            "https://other.example.com#@data.example.com/r/x",
            "https://other.example.com?@data.example.com/r/x",
            "https://user:secret@data.example.com/r/x",
            "https://data.example.com@other.example.com/r/x",
            "https://data.example.com:443@other.example.com/r/x",
            "https://data.example.com./r/x",
            "http://docs.example.com/u/x",
            "http://169.254.169.254/metadata",
            "file:///etc/passwd",
            "data.example.com/r/x",
            "",
        ] {
            assert!(link(&servers, bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_refusal_names_the_servers() {
        let Err(ToolError::Refused(why)) = link(&servers(), "https://other.example.com/r/x") else {
            panic!("a refusal");
        };
        assert!(
            why.contains("(https://data.example.com, http://docs.example.com:8080)"),
            "{why}"
        );
        let Err(ToolError::Refused(why)) = link(&[], "https://data.example.com/r/x") else {
            panic!("a refusal");
        };
        assert!(why.contains("(you have none)"), "{why}");
    }
}
