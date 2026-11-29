//! Held text that crosses the socket. The protocol itself is free, but
//! these messages surface through the CLI and MCP.

/// A line that is not valid JSON.
pub const INVALID_MESSAGE_FORMAT: &str = "invalid message format";

/// A known request type whose payload does not decode.
pub const INVALID_PAYLOAD: &str = "invalid payload";

/// A request type the daemon does not know.
pub const UNKNOWN_MESSAGE_TYPE: &str = "unknown message type";

/// A request sent before the `hello` handshake.
pub const HELLO_REQUIRED: &str = "protocol handshake required";

/// A `hello` naming another protocol version or instance.
pub fn hello_mismatch(protocol: u32, instance: &str, want_protocol: u32, want_instance: &str) -> String {
    format!(
        "protocol mismatch: client speaks {protocol} for {instance:?}, daemon speaks {want_protocol} for {want_instance:?}; restart the daemon or the client (reconnect the MCP server) so both run the same build"
    )
}

/// A client line in the unversioned shape of a build before protocol 2.
pub fn legacy_client(want_protocol: u32, want_instance: &str) -> String {
    format!(
        "protocol mismatch: client speaks an unversioned protocol, {want_instance} daemon speaks protocol {want_protocol}; restart the client / reconnect the MCP server"
    )
}

/// A reply of the wrong type for its request.
pub const UNEXPECTED_REPLY: &str = "unexpected reply from daemon";
