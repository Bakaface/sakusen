//! A command writing to a closed stdout dies by SIGPIPE, silently
//! (`sakusen daemon status | head -1`).
#![cfg(unix)]

use std::os::unix::process::ExitStatusExt;
use std::process::Stdio;
use tokio::process::Command;

#[tokio::test]
async fn closed_stdout_ends_by_sigpipe_without_noise() {
    let home = tempfile::tempdir().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_sakusen"))
        .args(["daemon", "status"])
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path().join("config"))
        .current_dir(home.path())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // The reader goes away before the command's first write.
    drop(child.stdout.take());
    let out = child.wait_with_output().await.unwrap();
    assert_eq!(out.status.signal(), Some(13), "status = {:?}", out.status);
    assert!(out.stderr.is_empty(), "stderr = {}", String::from_utf8_lossy(&out.stderr));
}
