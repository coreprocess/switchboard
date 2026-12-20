//! Files behind the links an MCP server hands out. Switchboard moves them itself, as it makes the server's calls
//! itself: a sandbox often cannot reach the server.

use std::time::Duration;

use futures::StreamExt;
use reqwest::{Response, StatusCode, header};
use url::Url;

use super::{McpError, McpHttp, describe};

/// Large files take minutes.
const TRANSFER_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// How much of the server's own words about a transfer is passed on.
const MAX_REPLY_BYTES: usize = 2_000;

pub(crate) struct Download {
    pub content: Vec<u8>,
    pub media_type: Option<String>,
}

impl McpHttp {
    /// Fetches the file behind a link. No credential goes along: the link carries what its server asks for.
    pub(crate) async fn download(&self, url: &Url, limit: usize) -> Result<Download, McpError> {
        let transfer = async {
            let response = self.http.get(url.clone()).send().await;
            let response = accepted(response.map_err(|error| failed(&error))?).await?;
            // an answer such as "accepted" or "no content" is no file
            if response.status() != StatusCode::OK {
                let code = response.status().as_u16();
                return Err(McpError::Refused(format!(
                    "the server answered with status {code} in place of the file"
                )));
            }
            if response
                .content_length()
                .is_some_and(|length| length > limit as u64)
            {
                return Err(too_large(limit));
            }
            let media_type = response
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned);
            let content = read(response, limit)
                .await?
                .ok_or_else(|| too_large(limit))?;
            Ok(Download {
                content,
                media_type,
            })
        };
        in_time(transfer).await
    }

    /// Sends a file to a link with `PUT` and returns what the server says to it. No credential goes along.
    pub(crate) async fn upload(&self, url: &Url, content: Vec<u8>) -> Result<String, McpError> {
        let transfer = async {
            let request = self
                .http
                .put(url.clone())
                .header(header::CONTENT_TYPE, "application/octet-stream")
                .body(content);
            let response = request.send().await.map_err(|error| failed(&error))?;
            Ok(reply(accepted(response).await?).await)
        };
        in_time(transfer).await
    }
}

async fn in_time<T>(transfer: impl Future<Output = Result<T, McpError>>) -> Result<T, McpError> {
    tokio::time::timeout(TRANSFER_TIMEOUT, transfer)
        .await
        .map_err(|_| McpError::Failed("the transfer took too long".to_owned()))?
}

fn failed(error: &reqwest::Error) -> McpError {
    McpError::Failed(describe(error))
}

fn too_large(limit: usize) -> McpError {
    let megabytes = limit / (1024 * 1024);
    McpError::Refused(format!("the file has more than {megabytes} MB"))
}

/// The response, unless the server refuses. A redirect counts as a refusal: it may lead anywhere.
async fn accepted(response: Response) -> Result<Response, McpError> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let code = status.as_u16();
    if status.is_redirection() {
        return Err(McpError::Refused(format!(
            "the server answered with a redirect ({code}), which is not followed"
        )));
    }
    let said = reply(response).await;
    Err(McpError::Refused(if said.is_empty() {
        format!("the server answered with status {code}")
    } else {
        format!("the server answered with status {code}: {said}")
    }))
}

/// The body, or nothing when it has more than `limit` bytes.
async fn read(response: Response, limit: usize) -> Result<Option<Vec<u8>>, McpError> {
    let mut content = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|error| failed(&error))?;
        if content.len() + chunk.len() > limit {
            return Ok(None);
        }
        content.extend_from_slice(&chunk);
    }
    Ok(Some(content))
}

/// The beginning of what the server wrote, as text.
async fn reply(response: Response) -> String {
    let mut text = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(Ok(chunk)) = stream.next().await {
        let rest = MAX_REPLY_BYTES - text.len();
        text.extend_from_slice(&chunk[..chunk.len().min(rest)]);
        if text.len() == MAX_REPLY_BYTES {
            break;
        }
    }
    String::from_utf8_lossy(&text).trim().to_owned()
}
