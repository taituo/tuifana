//! `tuifana-agent` — Unix socket server, thin CLI client, and MCP stdio bridge.
//!
//! Full socket/MCP implementation lands in M5; M0 establishes the typed JSON-RPC wire contract.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Newline-delimited JSON request envelope shared by socket, CLI, and MCP.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentRequest {
    pub id: Value,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

/// Newline-delimited JSON response envelope.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentResponse {
    pub id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<AgentError>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentError {
    pub code: i32,
    pub message: String,
}
