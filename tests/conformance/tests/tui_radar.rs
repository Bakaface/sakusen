#![allow(non_snake_case)]
use conformance::prelude::*;

mod tui_support;
use tui_support::*;

const HELP_ROW: &str = "q quit";
const TITLE: &str = "· radar";
const TOO_SMALL: &str = "terminal too small for the radar";

fn is_ring(c: char) -> bool {
    ('\u{2801}'..='\u{28FF}').contains(&c)
}

#[test]
fn TestTUIRadar_OpensAndCloses() {
    let h = H::new();
    tui_start(&h);
    let id = tui_running(&h, "row");
    let tui = h.tui();
    tui.wait_for("row");

    tui_palette(&tui, "radar");
    tui.wait_for(TITLE);
    tui.wait_for("CONTACTS");
    let screen = tui.wait_for("1 running · 0 waiting");
    // The panel row: glyph, ID, then the step and its progress after a two-space gap.
    let row = format!("◆ {id}  ");
    let in_panel = screen.text().lines().any(|l| {
        l.split_once(&row).is_some_and(|(_, rest)| {
            let rest = rest.trim_end();
            !rest.is_empty() && (rest.ends_with('-') || rest.ends_with(|c: char| c.is_ascii_digit()))
        })
    });
    if !in_panel {
        errorf!(h, "task {id} is not a CONTACTS row:\n{}", screen.text());
    }

    tui.keys(&["Escape"]);
    tui.wait_gone(TITLE);
    tui.wait_for(HELP_ROW);
    tui.wait_for("row");

    tui_palette(&tui, "radar");
    tui.wait_for(TITLE);
    tui.keys(&["q"]);
    tui.wait_gone(TITLE);
    tui.wait_for(HELP_ROW);
    tui.consistently("still running", Duration::from_millis(300), |s| s.contains(HELP_ROW));
    tui_release_hold(&h);
}

#[test]
fn TestTUIRadar_TooSmallShowsContactsOnly() {
    let h = H::new();
    tui_start(&h);
    let id = tui_running(&h, "row");
    let tui = h.tui_with(TuiOpts::default().size(50, 16));
    tui.wait_for("row");

    tui_palette(&tui, "radar");
    tui.wait_for(TOO_SMALL);
    let screen = tui.wait_for("CONTACTS");
    tui_expect(&h, &screen, &format!("◆ {id}"));
    if screen.text().chars().any(is_ring) {
        errorf!(h, "the too-small radar drew braille:\n{}", screen.text());
    }
    tui_release_hold(&h);
}

#[test]
fn TestTUIRadar_EmptySaysNoContacts() {
    let h = H::new();
    tui_start(&h);
    let tui = h.tui();
    tui.wait_for(HELP_ROW);

    tui_palette(&tui, "radar");
    tui.wait_for("no contacts");
    tui.wait_for("0 running · 0 waiting");

    tui.keys(&["Escape"]);
    tui.wait_gone(TITLE);
    tui.wait_for(HELP_ROW);
}
