//! Shared IPC protocol between `rustfence.exe` and `rustfence-cli.exe`.
//!
//! The CLI sends one JSON request through `WM_COPYDATA` to the running app's hidden host
//! window. The app writes the JSON reply to a temporary file named in the request and the
//! CLI reads it. No server, named pipe or open port is needed, and the app adds no idle cost.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// `dwData` tag that marks a RustFence IPC request ("RFCL").
pub const IPC_MAGIC: usize = 0x5246_434C;

#[derive(Serialize, Deserialize)]
pub struct IpcRequest {
    pub cmd: String,
    #[serde(default)]
    pub args: Value,
    /// Path where the app writes its JSON reply.
    pub reply: String,
}
