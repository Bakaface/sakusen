//! A stand-in for a test process, used by the harness's own tests. The mode
//! argument selects how it fails.

use conformance::harness::setup_fail;
use conformance::prelude::*;

/// Starts a daemon and prints the root so the driving test can watch it.
fn sandbox() -> H {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();
    println!("CONFORMANCE-FIXTURE-ROOT={}", h.root);
    h
}

fn main() {
    let mode = std::env::args().nth(1).unwrap_or_default();
    match mode.as_str() {
        "panic" => {
            let _h = sandbox();
            panic!("unmarked panic from the crash fixture");
        }
        "wait-for-kill" => {
            let _h = sandbox();
            loop {
                std::thread::sleep(Duration::from_secs(1));
            }
        }
        "setup" => {
            let h = H::new();
            h.must_git(&["no-such-git-command"]);
        }
        "assertion" => {
            let h = H::new();
            errorf!(h, "soft assertion from the crash fixture");
        }
        "fatal" => {
            let h = H::new();
            fatalf!(h, "fatal assertion from the crash fixture");
        }
        "tui-wait-timeout" => {
            let h = H::new();
            h.write_config(&simple_workflow_yaml(&h));
            h.start_daemon();
            h.tui().wait_for("text that never appears");
        }
        "setup-direct" => setup_fail("direct setup failure from the crash fixture"),
        other => {
            eprintln!("unknown mode {other:?}");
            std::process::exit(2);
        }
    }
}
