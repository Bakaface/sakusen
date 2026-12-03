#![allow(non_snake_case)]
//! The task tree in the list: fanout children under their fanout parent and
//! follow-ups under their origin.
use conformance::prelude::*;

mod tui_support;
use tui_support::*;

fn row(screen: &Screen, needle: &str) -> Option<usize> {
    screen.lines().iter().position(|l| l.contains(needle))
}

fn must_row(h: &H, screen: &Screen, needle: &str) -> usize {
    match row(screen, needle) {
        Some(i) => i,
        None => fatalf!(h, "no row with {needle:?}:\n{}", screen.text()),
    }
}

fn row_text(h: &H, screen: &Screen, needle: &str) -> String {
    screen.lines()[must_row(h, screen, needle)].clone()
}

/// The row of a group heading, which holds only its label.
fn heading_row(h: &H, screen: &Screen, label: &str) -> usize {
    match screen.lines().iter().position(|l| l.trim() == label) {
        Some(i) => i,
        None => fatalf!(h, "no {label:?} heading:\n{}", screen.text()),
    }
}

/// How far `title`'s tree connector sits right of `other`'s, in cells: a
/// staircase shows only as this shift.
fn indent_step(h: &H, screen: &Screen, title: &str, other: &str) -> Option<isize> {
    let at = |t: &str| {
        let row = row_text(h, screen, t);
        let i = row.find(['├', '└'])?;
        isize::try_from(row[..i].chars().count()).ok()
    };
    Some(at(title)? - at(other)?)
}

fn want_nested_under(h: &H, screen: &Screen, child: &str, parent: &str) {
    if indent_step(h, screen, child, parent) != Some(2) {
        errorf!(h, "{child}: want its connector one level right of {parent}'s:\n{}", screen.text());
    }
}

/// The foreground colour drawn on the first `glyph` in `title`'s row.
fn glyph_has_colour(h: &H, screen: &Screen, title: &str, glyph: char, rgb: Rgb) -> bool {
    let index = must_row(h, screen, title);
    let Some(line) = screen.styled().lines().nth(index) else { return false };
    let Some(at) = line.find(glyph) else { return false };
    let before = &line[..at];
    // The last colour set before the glyph is the one it is drawn in.
    let last = before.rfind("\x1b[38;2;").map(|i| &before[i..]);
    last.is_some_and(|seq| {
        let end = seq.find('m').map_or(seq.len(), |e| e + 1);
        has_colour(&seq[..end], 38, rgb)
    })
}

/// Rows `titles` are adjacent, top to bottom.
fn want_adjacent(h: &H, screen: &Screen, titles: &[&str]) {
    let rows: Vec<usize> = titles.iter().map(|t| must_row(h, screen, t)).collect();
    if !rows.windows(2).all(|w| w[1] == w[0] + 1) {
        errorf!(h, "want adjacent {titles:?}:\n{}", screen.text());
    }
}

fn want_in_row(h: &H, screen: &Screen, title: &str, want: &str) {
    let row = row_text(h, screen, title);
    if !row.contains(want) {
        errorf!(h, "{title}: want {want:?} in {row:?}");
    }
}

fn set_option(tui: &Tui<'_>, option: &str) {
    tui.keys(&[":"]);
    tui.wait_for_re(r"(?m)^\s*:");
    let typed = format!("set {option}");
    tui_type(tui, &typed);
    tui.wait_for(&typed);
    tui.keys(&["Enter"]);
    tui.wait_gone(&typed);
}

/// The plain text of the highlighted task row, below the title bar.
fn selected_row(screen: &Screen) -> Option<String> {
    let index = screen
        .styled()
        .lines()
        .enumerate()
        .skip(1)
        .find(|(_, line)| has_colour(line, 48, SELECT_BG))?
        .0;
    screen.lines().get(index).cloned()
}

fn wait_selected(tui: &Tui<'_>, what: &str, title: &str) -> Screen {
    tui.wait_until(what, |s| selected_row(s).is_some_and(|r| r.contains(title)))
}

/// The tree-parent's children, ID descending: the order they list in.
fn children_in_order(h: &H) -> Vec<&'static str> {
    let mut kids: Vec<(i64, &'static str)> = ["fan-a", "fan-b", "fan-mid"]
        .into_iter()
        .map(|t| (tui_id_of(h, t), t))
        .collect();
    kids.sort_by_key(|(id, _)| std::cmp::Reverse(*id));
    kids.into_iter().map(|(_, t)| t).collect()
}

#[test]
fn TestTUIListTree_FanoutChildrenNestUnderParent() {
    let h = H::new();
    tui_start_tree(&h);
    let parent = tui_fanout_tree(&h, "tree-root");
    // Newer than every fanout child, yet listed after them: children group
    // by edge kind before ID.
    tui_follow_up(&h, "fu-of-root", "gated", parent);
    let kids = children_in_order(&h);

    let tui = h.tui_with(TuiOpts::default().env("COLORTERM", "truecolor"));
    tui.wait_for("fan-deep");
    let screen = tui.wait_for("fu-of-root");
    let mut order = vec!["tree-root"];
    for kid in &kids {
        order.push(kid);
        if *kid == "fan-mid" {
            order.push("fan-deep");
        }
    }
    order.push("fu-of-root");
    want_adjacent(&h, &screen, &order);
    if row_text(&h, &screen, "tree-root").contains(['├', '└']) {
        errorf!(h, "a root draws a connector:\n{}", screen.text());
    }
    for kid in &kids {
        want_in_row(&h, &screen, kid, &format!("├═{kid}"));
    }
    want_in_row(&h, &screen, "fu-of-root", "└┄fu-of-root");
    want_in_row(&h, &screen, "fan-deep", "│ └═fan-deep");
    want_nested_under(&h, &screen, "fan-deep", "fan-mid");

    // The cursor starts on the root, so these rows are drawn unselected.
    for (title, glyph, colour, name) in
        [("fan-a", '═', ACCENT, "accent"), ("fu-of-root", '┄', ACTIVE, "active"), ("fan-deep", '│', SUBTLE, "subtle")]
    {
        if !glyph_has_colour(&h, &screen, title, glyph, colour) {
            errorf!(h, "{title}: want its {glyph:?} connector in the {name} colour:\n{}", screen.styled());
        }
    }

    wait_selected(&tui, "cursor on the parent", "tree-root");
    tui.keys(&["j"]);
    wait_selected(&tui, "down selects the first child", kids[0]);
}

#[test]
fn TestTUIListTree_FollowUpChainStaircase() {
    let h = H::new();
    tui_start(&h);
    let origin = tui_completed(&h, "fu-origin");
    let one = tui_follow_up(&h, "fu-one", "gated", origin);
    h.wait_status(one, "awaiting-approval");
    let two = tui_follow_up(&h, "fu-two", "gated", one);
    h.wait_status(two, "pending");
    tui_pending(&h, "lone");

    let tui = h.tui();
    let screen = tui.wait_for("fu-two");
    // The follow-ups are unfinished but stay with their finished origin.
    let active = heading_row(&h, &screen, "active");
    let finished = heading_row(&h, &screen, "finished");
    let lone = must_row(&h, &screen, "lone");
    if !(active < lone && lone < finished && finished + 1 == must_row(&h, &screen, "fu-origin")) {
        errorf!(h, "want active, lone, finished, fu-origin:\n{}", screen.text());
    }
    want_adjacent(&h, &screen, &["fu-origin", "fu-one", "fu-two"]);
    if row_text(&h, &screen, "fu-origin").contains(['├', '└']) {
        errorf!(h, "a root draws a connector:\n{}", screen.text());
    }
    want_in_row(&h, &screen, "fu-one", "└┄fu-one");
    want_in_row(&h, &screen, "fu-two", "└┄fu-two");
    want_nested_under(&h, &screen, "fu-two", "fu-one");

    set_option(&tui, "nofinished");
    let screen = tui.wait_gone("fu-origin");
    if row_text(&h, &screen, "fu-one").contains(['├', '└']) {
        errorf!(h, "a follow-up of a hidden origin keeps a connector:\n{}", screen.text());
    }
    want_in_row(&h, &screen, "fu-two", "└┄fu-two");
    want_adjacent(&h, &screen, &["fu-one", "fu-two"]);
}

#[test]
fn TestTUIListTree_BranchViewShowsRelationConnectors() {
    let h = H::new();
    tui_start_tree(&h);
    // Seeded first: the running leaves hold the worker slots.
    let origin = tui_awaiting_approval(&h, "fu-origin");
    let next = tui_follow_up(&h, "fu-next", "gated", origin);
    h.wait_status(next, "pending");
    let after = tui_follow_up(&h, "fu-after", "gated", next);
    h.wait_status(after, "pending");
    tui_fanout_tree(&h, "tree-root");

    let tui = h.tui();
    tui.wait_for("fu-after");
    tui.keys(&["M-b"]);
    let tree = tui.wait_until("the Branch column", |s| {
        s.lines().iter().any(|l| l.contains("Branch") && l.contains("Title"))
    });
    // The connector leads the branch name, and the title draws none.
    for (task, glyph) in [("fan-a", '═'), ("fan-deep", '═'), ("fu-next", '┄'), ("fu-after", '┄')] {
        let row = row_text(&h, &tree, task);
        if !row.contains(&format!("{glyph}sakusen/")) || row.contains(&format!("{glyph}{task}")) {
            errorf!(h, "{task}: want {glyph:?} before its branch, not its title:\n{}", tree.text());
        }
    }
    want_nested_under(&h, &tree, "fan-deep", "fan-mid");
    want_nested_under(&h, &tree, "fu-after", "fu-next");
    want_adjacent(&h, &tree, &["fu-origin", "fu-next", "fu-after"]);
}
