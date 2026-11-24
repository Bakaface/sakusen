//! Cleans up a test's root when the test process dies by any exit. Stdin is the
//! read end of a lifeline pipe held only by the test; EOF means it is gone.

use std::io::Read;
use std::path::Path;

use conformance::harness::sweep;

fn main() {
    let root = std::env::var("CONF_REAPER_ROOT").unwrap_or_default();
    let tmux_socket = std::env::var("CONF_REAPER_TMUX").unwrap_or_default();
    let keep = std::env::var("CONF_KEEP").as_deref() == Ok("1");
    if root.is_empty() {
        return;
    }

    let mut buf = [0u8; 16];
    let mut stdin = std::io::stdin();
    while matches!(stdin.read(&mut buf), Ok(n) if n > 0) {}

    if !Path::new(&root).exists() {
        return;
    }
    let patterns: Vec<&str> = [root.as_str(), tmux_socket.as_str()]
        .into_iter()
        .filter(|p| !p.is_empty())
        .collect();
    sweep(&patterns);
    if !keep {
        let _ = std::fs::remove_dir_all(&root);
    }
}
