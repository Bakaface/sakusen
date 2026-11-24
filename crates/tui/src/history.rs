//! Session history of command and search input.

pub(crate) struct History {
    /// Oldest first.
    entries: Vec<String>,
    max: usize,
    /// Position while browsing; `None` is the draft line.
    cursor: Option<usize>,
    draft: String,
}

impl History {
    pub(crate) fn new(max: usize) -> History {
        History { entries: Vec::new(), max, cursor: None, draft: String::new() }
    }

    /// Records an entered line unless it is empty or repeats the latest.
    pub(crate) fn push(&mut self, entry: &str) {
        if entry.is_empty() {
            return;
        }
        self.cursor = None;
        if self.entries.last().is_some_and(|l| l == entry) {
            return;
        }
        self.entries.push(entry.to_owned());
        if self.entries.len() > self.max {
            let excess = self.entries.len() - self.max;
            self.entries.drain(..excess);
        }
    }

    /// An older entry, remembering `current` as the draft.
    pub(crate) fn up(&mut self, current: &str) -> Option<String> {
        if self.entries.is_empty() {
            return None;
        }
        let next = match self.cursor {
            None => {
                self.draft = current.to_owned();
                self.entries.len() - 1
            }
            Some(0) => return None,
            Some(c) => c - 1,
        };
        self.cursor = Some(next);
        self.entries.get(next).cloned()
    }

    /// A newer entry, then the draft.
    pub(crate) fn down(&mut self) -> Option<String> {
        let c = self.cursor? + 1;
        if c >= self.entries.len() {
            self.cursor = None;
            return Some(self.draft.clone());
        }
        self.cursor = Some(c);
        self.entries.get(c).cloned()
    }

    pub(crate) fn reset(&mut self) {
        self.cursor = None;
        self.draft.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browses_and_returns_to_draft() {
        let mut h = History::new(50);
        h.push("a");
        h.push("b");
        h.push("b");
        h.push("");
        assert_eq!(h.up("draft").as_deref(), Some("b"));
        assert_eq!(h.up("").as_deref(), Some("a"));
        assert_eq!(h.up(""), None);
        assert_eq!(h.down().as_deref(), Some("b"));
        assert_eq!(h.down().as_deref(), Some("draft"));
        assert_eq!(h.down(), None);
    }
}
