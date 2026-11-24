//! Held client text: every user-visible string the client emits lives here.

/// A request whose connection broke, not resent.
pub fn send_failed(kind: &str, cause: &str) -> String {
    format!("send {kind} failed: {cause}")
}

/// A read whose resend could not reconnect.
pub fn reconnect_failed(kind: &str, cause: &str, reconnect: &str) -> String {
    format!("send {kind} failed: {cause} (reconnect also failed: {reconnect})")
}

/// A request on a client whose connection actor has stopped.
pub const CLIENT_CLOSED: &str = "client is closed";
