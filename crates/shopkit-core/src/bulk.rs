//! Bulk operations: run a query or a mutation over many objects in the background, then
//! read the JSONL result line by line.
//!
//! Sources (read 2026-12-07):
//! - <https://shopify.dev/docs/api/usage/bulk-operations/queries> (`bulkOperationRunQuery`,
//!   `BulkOperation` fields, `bulkOperationCancel`, JSONL with `__parentId`)
//! - <https://shopify.dev/docs/api/usage/bulk-operations/imports> (`stagedUploadsCreate` with
//!   `BULK_MUTATION_VARIABLES`, multipart upload with `file` last, `bulkOperationRunMutation`
//!   with `stagedUploadPath`)
//!
//! Status is read with `node(id:)`, which works on every API version; `currentBulkOperation`
//! is deprecated from 2026-01, when up to five operations of each type may run at once.
//! Shopify's `bulk_operations/finish` webhook is the cheaper way to learn an operation
//! finished; [`AdminClient::wait_for_bulk_operation`] is for jobs that cannot wait for it.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::graphql::{AdminClient, GraphqlError};

/// The `status` of a bulk operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BulkStatus {
    /// Accepted, not started.
    Created,
    /// Running.
    Running,
    /// Finished; `url` holds the result (or `None` when there were no rows).
    Completed,
    /// A cancel was requested.
    Canceling,
    /// Cancelled.
    Canceled,
    /// Failed; see `error_code` and `partial_data_url`.
    Failed,
    /// The result expired.
    Expired,
    /// A status this version of ShopKit does not know.
    Other(String),
}

impl BulkStatus {
    fn parse(status: &str) -> Self {
        match status {
            "CREATED" => Self::Created,
            "RUNNING" => Self::Running,
            "COMPLETED" => Self::Completed,
            "CANCELING" => Self::Canceling,
            "CANCELED" => Self::Canceled,
            "FAILED" => Self::Failed,
            "EXPIRED" => Self::Expired,
            other => Self::Other(other.to_owned()),
        }
    }

    /// Whether the operation will not change any more.
    pub fn is_finished(&self) -> bool {
        matches!(self, Self::Completed | Self::Canceled | Self::Failed | Self::Expired)
    }
}

/// A bulk operation's state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BulkOperation {
    /// The operation's GID.
    pub id: String,
    /// Where it is.
    pub status: BulkStatus,
    /// Why it failed, such as `TIMEOUT` or `ACCESS_DENIED`.
    pub error_code: Option<String>,
    /// Objects processed so far.
    pub object_count: Option<u64>,
    /// Size of the result file in bytes.
    pub file_size: Option<u64>,
    /// The full JSONL result (expires after a week).
    pub url: Option<String>,
    /// What was produced before a failure.
    pub partial_data_url: Option<String>,
    /// When it was created.
    pub created_at: Option<String>,
    /// When it finished.
    pub completed_at: Option<String>,
}

impl BulkOperation {
    fn from_node(node: &Value) -> Option<Self> {
        let text = |field: &str| node[field].as_str().map(str::to_owned);
        // `UnsignedInt64` is sent as a string.
        let count = |field: &str| node[field].as_u64().or_else(|| node[field].as_str()?.parse().ok());
        Some(Self {
            id: text("id")?,
            status: BulkStatus::parse(node["status"].as_str()?),
            error_code: text("errorCode"),
            object_count: count("objectCount"),
            file_size: count("fileSize"),
            url: text("url"),
            partial_data_url: text("partialDataUrl"),
            created_at: text("createdAt"),
            completed_at: text("completedAt"),
        })
    }
}

fn user_errors_or(response: &crate::graphql::GraphqlResponse, field: &str) -> Result<(), GraphqlError> {
    let errors = response.user_errors(field);
    if errors.is_empty() { Ok(()) } else { Err(GraphqlError::Errors(Value::Array(errors))) }
}

/// Splits the next complete line off `buffer`.
fn take_line(buffer: &mut Vec<u8>) -> Option<Vec<u8>> {
    let end = buffer.iter().position(|b| *b == b'\n')?;
    let mut line: Vec<u8> = buffer.drain(..=end).collect();
    line.pop();
    Some(line)
}

/// A random multipart boundary.
fn boundary() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).unwrap_or_default();
    format!("shopkit-{}", hex::encode(bytes))
}

/// A bulk operation's JSONL result, read one line at a time so large files never sit in
/// memory whole. Child objects come as their own lines with `__parentId`, as Shopify
/// sends them.
#[derive(Debug)]
pub struct BulkLines {
    response: Option<reqwest::Response>,
    buffer: Vec<u8>,
}

impl BulkLines {
    /// The next line, or `None` at the end. Blank lines are skipped.
    pub async fn next(&mut self) -> Result<Option<Value>, GraphqlError> {
        loop {
            let line = match take_line(&mut self.buffer) {
                Some(line) => line,
                None => {
                    let chunk = match self.response.as_mut() {
                        Some(response) => {
                            response.chunk().await.map_err(|e| GraphqlError::Transport(e.without_url().to_string()))?
                        }
                        None => None,
                    };
                    match chunk {
                        Some(chunk) => {
                            self.buffer.extend_from_slice(&chunk);
                            continue;
                        }
                        // End of the body: whatever is left is the last line.
                        None => {
                            self.response = None;
                            if self.buffer.is_empty() {
                                return Ok(None);
                            }
                            std::mem::take(&mut self.buffer)
                        }
                    }
                }
            };
            if line.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            return serde_json::from_slice(&line).map(Some).map_err(|e| GraphqlError::Decode(e.to_string()));
        }
    }
}

impl AdminClient {
    /// Bulk-operation URLs point at Shopify's storage, never at the shop. They must be
    /// `https` (plain `http` is allowed only with `shop_base_override`, for tests).
    fn storage_url(&self, url: &str) -> Result<url::Url, GraphqlError> {
        let parsed = url::Url::parse(url).map_err(|_| GraphqlError::Transport("invalid bulk operation URL".into()))?;
        let test_mode = self.manager().config().shop_base_override.is_some();
        match parsed.scheme() {
            "https" => Ok(parsed),
            "http" if test_mode => Ok(parsed),
            _ => Err(GraphqlError::Transport("bulk operation URLs must use https".into())),
        }
    }

    /// Starts a bulk query and returns the bulk operation's ID. Shopify sends the
    /// `bulk_operations/finish` webhook when it is done; then call
    /// [`AdminClient::bulk_operation`] or [`AdminClient::bulk_result_url`].
    pub async fn start_bulk_query(&self, query: &str) -> Result<String, GraphqlError> {
        let mutation = r#"mutation Bulk($query: String!) {
  bulkOperationRunQuery(query: $query) {
    bulkOperation { id status }
    userErrors { field message }
  }
}"#;
        let response = self.graphql(mutation).variables(json!({ "query": query })).send().await?;
        user_errors_or(&response, "bulkOperationRunQuery")?;
        response.data["bulkOperationRunQuery"]["bulkOperation"]["id"]
            .as_str()
            .map(str::to_owned)
            .ok_or(GraphqlError::BadResponse)
    }

    /// Runs `mutation` once per entry of `variables` as a bulk operation and returns its
    /// ID. The variables are uploaded as a JSONL file through `stagedUploadsCreate`
    /// (the access token is never sent to the upload target), then
    /// `bulkOperationRunMutation` starts the run. The result has one line per input line,
    /// with `__lineNumber`.
    pub async fn start_bulk_mutation(&self, mutation: &str, variables: &[Value]) -> Result<String, GraphqlError> {
        let stage = r#"mutation ShopKitStageBulkVariables($input: [StagedUploadInput!]!) {
  stagedUploadsCreate(input: $input) {
    stagedTargets { url resourceUrl parameters { name value } }
    userErrors { field message }
  }
}"#;
        let input = json!([{
            "resource": "BULK_MUTATION_VARIABLES",
            "filename": "shopkit_bulk_variables.jsonl",
            "mimeType": "text/jsonl",
            "httpMethod": "POST",
        }]);
        let response = self.graphql(stage).variables(json!({ "input": input })).send().await?;
        user_errors_or(&response, "stagedUploadsCreate")?;
        let target = &response.data["stagedUploadsCreate"]["stagedTargets"][0];
        let url = self.storage_url(target["url"].as_str().ok_or(GraphqlError::BadResponse)?)?;
        let parameters: Vec<(&str, &str)> = target["parameters"]
            .as_array()
            .ok_or(GraphqlError::BadResponse)?
            .iter()
            .filter_map(|p| Some((p["name"].as_str()?, p["value"].as_str()?)))
            .collect();
        let key = parameters.iter().find(|(name, _)| *name == "key").map(|(_, value)| (*value).to_owned());
        let key = key.ok_or(GraphqlError::BadResponse)?;

        // multipart/form-data by hand: every parameter in order, then `file` last.
        let boundary = boundary();
        let mut body = Vec::new();
        for (name, value) in &parameters {
            let name = name.replace(['"', '\r', '\n'], "");
            body.extend(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n").as_bytes());
            body.extend(value.as_bytes());
            body.extend(b"\r\n");
        }
        body.extend(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"shopkit_bulk_variables.jsonl\"\r\nContent-Type: text/jsonl\r\n\r\n"
            )
            .as_bytes(),
        );
        for line in variables {
            body.extend(line.to_string().as_bytes());
            body.push(b'\n');
        }
        body.extend(format!("\r\n--{boundary}--\r\n").as_bytes());
        let upload = self
            .http()
            .post(url)
            .header("content-type", format!("multipart/form-data; boundary={boundary}"))
            .body(body)
            .send()
            .await
            .map_err(|e| GraphqlError::Transport(e.without_url().to_string()))?;
        if !upload.status().is_success() {
            return Err(GraphqlError::Http(upload.status().as_u16()));
        }

        let run = r#"mutation ShopKitBulkMutation($mutation: String!, $stagedUploadPath: String!) {
  bulkOperationRunMutation(mutation: $mutation, stagedUploadPath: $stagedUploadPath) {
    bulkOperation { id status }
    userErrors { field message }
  }
}"#;
        let response =
            self.graphql(run).variables(json!({ "mutation": mutation, "stagedUploadPath": key })).send().await?;
        user_errors_or(&response, "bulkOperationRunMutation")?;
        response.data["bulkOperationRunMutation"]["bulkOperation"]["id"]
            .as_str()
            .map(str::to_owned)
            .ok_or(GraphqlError::BadResponse)
    }

    /// A bulk operation's current state, or `None` when Shopify does not know the ID.
    pub async fn bulk_operation(&self, operation_id: &str) -> Result<Option<BulkOperation>, GraphqlError> {
        let query = r#"query ShopKitBulkStatus($id: ID!) {
  node(id: $id) {
    ... on BulkOperation {
      id status errorCode objectCount fileSize url partialDataUrl createdAt completedAt
    }
  }
}"#;
        let response = self.graphql(query).variables(json!({ "id": operation_id })).send().await?;
        let node = &response.data["node"];
        if node.is_null() {
            return Ok(None);
        }
        BulkOperation::from_node(node).map(Some).ok_or(GraphqlError::BadResponse)
    }

    /// The JSONL download URL of a finished bulk operation, or `None` while it is still
    /// running or when it produced no rows. Use [`AdminClient::bulk_operation`] for
    /// `partialDataUrl` and the error code.
    pub async fn bulk_result_url(&self, operation_id: &str) -> Result<Option<String>, GraphqlError> {
        Ok(self
            .bulk_operation(operation_id)
            .await?
            .filter(|op| op.status == BulkStatus::Completed)
            .and_then(|op| op.url))
    }

    /// Polls every `every` until the operation finishes or `timeout` passes, and returns
    /// the last state seen (check [`BulkStatus::is_finished`]).
    pub async fn wait_for_bulk_operation(
        &self,
        operation_id: &str,
        every: Duration,
        timeout: Duration,
    ) -> Result<BulkOperation, GraphqlError> {
        let deadline = Instant::now() + timeout;
        loop {
            let operation = self.bulk_operation(operation_id).await?.ok_or(GraphqlError::BadResponse)?;
            if operation.status.is_finished() || Instant::now() + every > deadline {
                return Ok(operation);
            }
            tokio::time::sleep(every).await;
        }
    }

    /// Asks Shopify to cancel a bulk operation and returns its new status (usually
    /// `Canceling`).
    pub async fn cancel_bulk_operation(&self, operation_id: &str) -> Result<BulkStatus, GraphqlError> {
        let mutation = r#"mutation ShopKitBulkCancel($id: ID!) {
  bulkOperationCancel(id: $id) {
    bulkOperation { status }
    userErrors { field message }
  }
}"#;
        let response = self.graphql(mutation).variables(json!({ "id": operation_id })).send().await?;
        user_errors_or(&response, "bulkOperationCancel")?;
        response.data["bulkOperationCancel"]["bulkOperation"]["status"]
            .as_str()
            .map(BulkStatus::parse)
            .ok_or(GraphqlError::BadResponse)
    }

    /// Opens a bulk operation's result (`url` or `partial_data_url`) for reading line by
    /// line. The URL is signed by Shopify, so no access token is sent with it.
    pub async fn bulk_results(&self, url: &str) -> Result<BulkLines, GraphqlError> {
        let url = self.storage_url(url)?;
        let response =
            self.http().get(url).send().await.map_err(|e| GraphqlError::Transport(e.without_url().to_string()))?;
        if !response.status().is_success() {
            return Err(GraphqlError::Http(response.status().as_u16()));
        }
        Ok(BulkLines { response: Some(response), buffer: Vec::new() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_split_across_chunks() {
        let mut buffer = b"{\"a\":1}\n{\"b\"".to_vec();
        assert_eq!(take_line(&mut buffer).as_deref(), Some(&b"{\"a\":1}"[..]));
        assert_eq!(take_line(&mut buffer), None);
        buffer.extend_from_slice(b":2}\n");
        assert_eq!(take_line(&mut buffer).as_deref(), Some(&b"{\"b\":2}"[..]));
        assert!(buffer.is_empty());
    }

    #[test]
    fn statuses_parse() {
        assert_eq!(BulkStatus::parse("CANCELING"), BulkStatus::Canceling);
        assert!(!BulkStatus::parse("RUNNING").is_finished());
        assert!(BulkStatus::parse("EXPIRED").is_finished());
        assert_eq!(BulkStatus::parse("PAUSED"), BulkStatus::Other("PAUSED".into()));
    }
}
