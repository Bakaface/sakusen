//! Git's unified diff text read into files, hunks and lines. The one place
//! that interprets diff output.

use proto::task::{DiffFile, DiffLine, FileStatus, Hunk, LineKind};
use std::collections::BTreeMap;

/// The most one file may show before it is marked too large: its hunks are
/// dropped and its counts kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FileCaps {
    pub(crate) lines: usize,
    pub(crate) bytes: usize,
}

impl Default for FileCaps {
    fn default() -> Self {
        FileCaps { lines: 5000, bytes: 1024 * 1024 }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unreadable diff output at line {line}")]
pub(crate) struct ParseError {
    pub(crate) line: usize,
}

/// A file being read, with what the final record cannot show.
struct Building {
    file: DiffFile,
    mode_change: bool,
    /// Lines and text bytes read so far, shown or not.
    lines: usize,
    bytes: usize,
}

impl Building {
    /// Counts `line` and keeps it while the file is within `caps`; past
    /// them the file is too large and no further line is stored.
    fn take(&mut self, line: DiffLine, caps: FileCaps) -> Option<()> {
        let f = &mut self.file;
        match line.kind {
            LineKind::Added => f.added += 1,
            LineKind::Removed => f.removed += 1,
            _ => {}
        }
        self.lines += 1;
        self.bytes += line.text.len();
        if self.lines > caps.lines || self.bytes > caps.bytes {
            f.too_large = true;
        }
        let hunk = f.hunks.last_mut()?;
        if !f.too_large {
            hunk.lines.push(line);
        }
        Some(())
    }
}

/// Where the current hunk is: lines still expected and the next numbers.
#[derive(Default)]
struct Cursor {
    old_left: u32,
    new_left: u32,
    old_no: u32,
    new_no: u32,
}

impl Cursor {
    fn open(&self) -> bool {
        self.old_left > 0 || self.new_left > 0
    }
}

pub(crate) fn parse(text: &str, caps: FileCaps) -> Result<Vec<DiffFile>, ParseError> {
    let mut files = Vec::new();
    let mut cur: Option<Building> = None;
    let mut at = Cursor::default();
    // The final newline ends the last line rather than starting an empty one.
    let body = text.strip_suffix('\n').unwrap_or(text);
    let lines = if body.is_empty() { Vec::new() } else { body.split('\n').collect() };
    for (i, line) in lines.iter().copied().enumerate() {
        let err = || ParseError { line: i + 1 };
        if at.open() {
            let l = hunk_line(&mut at, line).ok_or_else(err)?;
            cur.as_mut().and_then(|b| b.take(l, caps)).ok_or_else(err)?;
            continue;
        }
        if let Some(rest) = line.strip_prefix("diff --git ") {
            finish(&mut files, cur.take());
            cur = Some(start(rest));
            continue;
        }
        let Some(b) = cur.as_mut() else {
            if line.is_empty() {
                continue;
            }
            return Err(err());
        };
        if line.starts_with('\\') {
            let marker = DiffLine { kind: LineKind::NoNewline, old_no: None, new_no: None, text: String::new() };
            b.take(marker, caps).ok_or_else(err)?;
            continue;
        }
        let f = &mut b.file;
        // Once a file's hunks start, only another hunk or a marker may follow.
        if !f.hunks.is_empty() && !line.starts_with("@@ ") && !line.starts_with('\\') {
            return Err(err());
        }
        if line.starts_with("@@ ") {
            let hunk = hunk_header(line).ok_or_else(err)?;
            at = Cursor {
                old_left: hunk.old_count,
                new_left: hunk.new_count,
                old_no: hunk.old_start,
                new_no: hunk.new_start,
            };
            f.hunks.push(hunk);
        } else if line.starts_with("new file mode ") {
            f.status = FileStatus::Added;
        } else if line.starts_with("deleted file mode ") {
            f.status = FileStatus::Deleted;
        } else if line.starts_with("old mode ") || line.starts_with("new mode ") {
            b.mode_change = true;
        } else if let Some(p) = line.strip_prefix("rename from ") {
            f.old_path = Some(path_text(p));
            f.status = FileStatus::Renamed;
        } else if let Some(p) = line.strip_prefix("rename to ") {
            f.path = path_text(p);
            f.status = FileStatus::Renamed;
        } else if line.starts_with("Binary files ") {
            f.binary = true;
        } else if let Some(p) = line.strip_prefix("--- ") {
            if p == "/dev/null" {
                f.status = FileStatus::Added;
            } else if f.status == FileStatus::Renamed {
                f.old_path = Some(prefixed(p, "a/"));
            }
        } else if let Some(p) = line.strip_prefix("+++ ") {
            if p == "/dev/null" {
                f.status = FileStatus::Deleted;
            } else {
                f.path = prefixed(p, "b/");
            }
        }
        // Other extended headers (`index`, `similarity index`, ...) carry
        // nothing the record shows.
    }
    if at.open() {
        return Err(ParseError { line: lines.len() });
    }
    finish(&mut files, cur.take());
    Ok(files)
}

/// One line inside a hunk; `None` when it does not fit the hunk.
fn hunk_line(at: &mut Cursor, line: &str) -> Option<DiffLine> {
    let mut chars = line.chars();
    let (kind, text) = match chars.next() {
        // A blank context line can come without its space.
        None => (LineKind::Context, ""),
        Some(' ') => (LineKind::Context, chars.as_str()),
        Some('+') => (LineKind::Added, chars.as_str()),
        Some('-') => (LineKind::Removed, chars.as_str()),
        Some('\\') => (LineKind::NoNewline, ""),
        _ => return None,
    };
    let (old_no, new_no) = match kind {
        LineKind::Context => {
            at.old_left = at.old_left.checked_sub(1)?;
            at.new_left = at.new_left.checked_sub(1)?;
            (Some(at.old_no), Some(at.new_no))
        }
        LineKind::Removed => {
            at.old_left = at.old_left.checked_sub(1)?;
            (Some(at.old_no), None)
        }
        LineKind::Added => {
            at.new_left = at.new_left.checked_sub(1)?;
            (None, Some(at.new_no))
        }
        LineKind::NoNewline => (None, None),
    };
    if old_no.is_some() {
        at.old_no += 1;
    }
    if new_no.is_some() {
        at.new_no += 1;
    }
    Some(DiffLine { kind, old_no, new_no, text: text.to_owned() })
}

/// `@@ -a[,b] +c[,d] @@[ context]`; an omitted count is 1.
fn hunk_header(line: &str) -> Option<Hunk> {
    let rest = line.strip_prefix("@@ -")?;
    let (ranges, context) = rest.split_once(" @@")?;
    let (old, new) = ranges.split_once(" +")?;
    let range = |r: &str| -> Option<(u32, u32)> {
        match r.split_once(',') {
            Some((start, count)) => Some((start.parse().ok()?, count.parse().ok()?)),
            None => Some((r.parse().ok()?, 1)),
        }
    };
    let (old_start, old_count) = range(old)?;
    let (new_start, new_count) = range(new)?;
    Some(Hunk {
        old_start,
        old_count,
        new_start,
        new_count,
        context: context.strip_prefix(' ').unwrap_or(context).to_owned(),
        lines: Vec::new(),
    })
}

/// A file from the rest of its `diff --git` line. Both names are the same
/// unless the file is renamed, and a rename names itself again in
/// `rename from` and `rename to`.
fn start(rest: &str) -> Building {
    let path = header_new_path(rest).unwrap_or_default();
    Building {
        file: DiffFile { path, ..DiffFile::default() },
        mode_change: false,
        lines: 0,
        bytes: 0,
    }
}

fn header_new_path(rest: &str) -> Option<String> {
    if rest.starts_with('"') {
        let (_, after) = unquote(rest)?;
        return Some(prefixed(after.strip_prefix(' ')?, "b/"));
    }
    if let Some((_, b)) = rest.split_once(" \"") {
        return Some(prefixed(&format!("\"{b}"), "b/"));
    }
    // Unquoted names may hold spaces; equal names split the line in half.
    let n = rest.len();
    if n % 2 == 1 {
        let (a, b) = (rest.get(..n / 2)?, rest.get(n / 2 + 1..)?);
        if let (Some(a), Some(b)) = (a.strip_prefix("a/"), b.strip_prefix("b/"))
            && a == b
        {
            return Some(b.to_owned());
        }
    }
    rest.split_once(" b/").map(|(_, b)| b.to_owned())
}

/// A `---`/`+++` or `diff --git` name without its prefix. Git appends a tab
/// to a `---`/`+++` name that holds a space.
fn prefixed(p: &str, prefix: &str) -> String {
    let text = path_text(p.strip_suffix('\t').unwrap_or(p));
    match text.strip_prefix(prefix) {
        Some(rest) => rest.to_owned(),
        None => text,
    }
}

/// A path as git prints it, C-quoted or bare.
fn path_text(p: &str) -> String {
    match unquote(p) {
        Some((text, _)) if p.starts_with('"') => text,
        _ => p.to_owned(),
    }
}

/// A C-quoted string at the start of `s`, and what follows its closing
/// quote. Octal escapes are bytes, so a quoted UTF-8 name decodes whole.
pub(crate) fn unquote(s: &str) -> Option<(String, &str)> {
    let bytes = s.as_bytes();
    if bytes.first() != Some(&b'"') {
        return None;
    }
    let mut out = Vec::new();
    let mut i = 1;
    while let Some(&byte) = bytes.get(i) {
        match byte {
            b'"' => return Some((String::from_utf8_lossy(&out).into_owned(), s.get(i + 1..)?)),
            b'\\' => {
                let c = *bytes.get(i + 1)?;
                i += 2;
                out.push(match c {
                    b'a' => 7,
                    b'b' => 8,
                    b't' => b'\t',
                    b'n' => b'\n',
                    b'v' => 11,
                    b'f' => 12,
                    b'r' => b'\r',
                    b'0'..=b'7' => {
                        let digits = bytes.get(i - 1..i + 2)?;
                        i += 2;
                        let mut v: u32 = 0;
                        for d in digits {
                            if !(b'0'..=b'7').contains(d) {
                                return None;
                            }
                            v = v * 8 + u32::from(d - b'0');
                        }
                        u8::try_from(v).ok()?
                    }
                    other => other,
                });
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    None
}

/// Drops a too-large file's partial lines, and keeps the file unless it
/// shows nothing: a stat-only entry git prints when it does not refresh the
/// index.
fn finish(files: &mut Vec<DiffFile>, b: Option<Building>) {
    let Some(Building { mut file, mode_change, .. }) = b else {
        return;
    };
    if file.too_large {
        file.hunks.clear();
    }
    let empty = file.status == FileStatus::Modified && !file.binary && !file.too_large && file.hunks.is_empty() && !mode_change;
    if !empty {
        files.push(file);
    }
}

/// An untracked file from its `git diff --no-index -- /dev/null <path>`
/// text, named by the worktree-relative `path` it was read from.
pub(crate) fn untracked(text: &str, path: &str, caps: FileCaps) -> Result<DiffFile, ParseError> {
    let file = parse(text, caps)?.into_iter().next().unwrap_or_default();
    Ok(DiffFile { path: path.to_owned(), old_path: None, status: FileStatus::Added, ..file })
}

/// The files of `git diff --raw --numstat -z` with their status and counts
/// and no lines, in git's order. A binary file counts nothing. Numstat
/// records are matched to raw ones by path, and a raw entry numstat never
/// names is dropped: it is a stat-only entry git prints when it does not
/// refresh the index.
pub(crate) fn counts(text: &str) -> Vec<DiffFile> {
    let mut tokens = text.split('\0');
    let mut files: Vec<DiffFile> = Vec::new();
    let mut stats: BTreeMap<String, (bool, u32, u32)> = BTreeMap::new();
    while let Some(t) = tokens.next() {
        if let Some(raw) = t.strip_prefix(':') {
            let code = raw.rsplit(' ').next().unwrap_or("");
            let two = code.starts_with('R') || code.starts_with('C');
            let first = tokens.next().unwrap_or("").to_owned();
            let (path, old_path) = if two { (tokens.next().unwrap_or("").to_owned(), Some(first)) } else { (first, None) };
            let status = match code.chars().next() {
                Some('A') => FileStatus::Added,
                Some('D') => FileStatus::Deleted,
                Some('R') => FileStatus::Renamed,
                _ => FileStatus::Modified,
            };
            let old_path = old_path.filter(|_| status == FileStatus::Renamed);
            files.push(DiffFile { path, old_path, status, ..DiffFile::default() });
            continue;
        }
        let mut fields = t.splitn(3, '\t');
        let (Some(added), Some(removed), Some(path)) = (fields.next(), fields.next(), fields.next()) else {
            continue;
        };
        let path = if path.is_empty() {
            // A rename names both paths in the next two tokens.
            tokens.next();
            tokens.next().unwrap_or("")
        } else {
            path
        };
        stats.insert(path.to_owned(), (added == "-", added.parse().unwrap_or(0), removed.parse().unwrap_or(0)));
    }
    files
        .into_iter()
        .filter_map(|f| {
            let &(binary, added, removed) = stats.get(&f.path)?;
            Some(DiffFile { binary, added, removed, ..f })
        })
        .collect()
}

/// Line and byte size of a file's shown lines, for the total cap.
pub(crate) fn size(file: &DiffFile) -> (usize, usize) {
    file.hunks
        .iter()
        .flat_map(|h| &h.lines)
        .fold((0, 0), |(n, b), l| (n + 1, b + l.text.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(text: &str) -> Vec<DiffFile> {
        parse(text, FileCaps::default()).unwrap()
    }

    fn line(kind: LineKind, old_no: Option<u32>, new_no: Option<u32>, text: &str) -> DiffLine {
        DiffLine { kind, old_no, new_no, text: text.to_owned() }
    }

    #[test]
    fn empty_output_has_no_files() {
        assert_eq!(p(""), Vec::new());
        assert_eq!(p("\n"), Vec::new());
    }

    #[test]
    fn modified_file_with_two_hunks() {
        let text = [
            "diff --git a/src/a.rs b/src/a.rs",
            "index 1111111..2222222 100644",
            "--- a/src/a.rs",
            "+++ b/src/a.rs",
            "@@ -1,3 +1,3 @@ fn main() {",
            " one",
            "-two",
            "+TWO",
            " three",
            "@@ -10,2 +10,3 @@",
            " ten",
            "+ten and a half",
            " eleven",
            "",
        ]
        .join("\n");
        let files = p(&text);
        assert_eq!(files.len(), 1);
        let f = &files[0];
        assert_eq!((f.path.as_str(), f.old_path.as_deref(), f.status), ("src/a.rs", None, FileStatus::Modified));
        assert_eq!((f.binary, f.too_large, f.added, f.removed), (false, false, 2, 1));
        assert_eq!(f.hunks.len(), 2);
        let h = &f.hunks[0];
        assert_eq!((h.old_start, h.old_count, h.new_start, h.new_count), (1, 3, 1, 3));
        assert_eq!(h.context, "fn main() {");
        assert_eq!(
            h.lines,
            vec![
                line(LineKind::Context, Some(1), Some(1), "one"),
                line(LineKind::Removed, Some(2), None, "two"),
                line(LineKind::Added, None, Some(2), "TWO"),
                line(LineKind::Context, Some(3), Some(3), "three"),
            ]
        );
        let h = &f.hunks[1];
        assert_eq!((h.old_start, h.old_count, h.new_start, h.new_count, h.context.as_str()), (10, 2, 10, 3, ""));
        assert_eq!(h.lines[1], line(LineKind::Added, None, Some(11), "ten and a half"));
        assert_eq!(h.lines[2], line(LineKind::Context, Some(11), Some(12), "eleven"));
    }

    #[test]
    fn added_file() {
        let text = "diff --git a/new.txt b/new.txt\n\
new file mode 100644\n\
index 0000000..3b18e51\n\
--- /dev/null\n\
+++ b/new.txt\n\
@@ -0,0 +1,2 @@\n\
+hello\n\
+world\n";
        let f = &p(text)[0];
        assert_eq!((f.path.as_str(), f.status, f.added, f.removed), ("new.txt", FileStatus::Added, 2, 0));
        assert_eq!(f.hunks[0].lines[1], line(LineKind::Added, None, Some(2), "world"));
    }

    #[test]
    fn deleted_file() {
        let text = "diff --git a/old.txt b/old.txt\n\
deleted file mode 100644\n\
index 3b18e51..0000000\n\
--- a/old.txt\n\
+++ /dev/null\n\
@@ -1 +0,0 @@\n\
-bye\n";
        let f = &p(text)[0];
        assert_eq!((f.path.as_str(), f.status, f.added, f.removed), ("old.txt", FileStatus::Deleted, 0, 1));
        let h = &f.hunks[0];
        assert_eq!((h.old_start, h.old_count, h.new_start, h.new_count), (1, 1, 0, 0));
        assert_eq!(h.lines, vec![line(LineKind::Removed, Some(1), None, "bye")]);
    }

    #[test]
    fn renamed_file_with_and_without_changes() {
        let text = "diff --git a/a.txt b/b.txt\n\
similarity index 100%\n\
rename from a.txt\n\
rename to b.txt\n\
diff --git a/dir/c.txt b/dir/d.txt\n\
similarity index 80%\n\
rename from dir/c.txt\n\
rename to dir/d.txt\n\
index 1111111..2222222 100644\n\
--- a/dir/c.txt\n\
+++ b/dir/d.txt\n\
@@ -1 +1 @@\n\
-x\n\
+y\n";
        let files = p(text);
        assert_eq!(files.len(), 2);
        let f = &files[0];
        assert_eq!((f.path.as_str(), f.old_path.as_deref(), f.status), ("b.txt", Some("a.txt"), FileStatus::Renamed));
        assert!(f.hunks.is_empty());
        let f = &files[1];
        assert_eq!((f.path.as_str(), f.old_path.as_deref(), f.status), ("dir/d.txt", Some("dir/c.txt"), FileStatus::Renamed));
        assert_eq!((f.added, f.removed), (1, 1));
    }

    #[test]
    fn binary_file() {
        let text = "diff --git a/img.png b/img.png\n\
new file mode 100644\n\
index 0000000..1111111\n\
Binary files /dev/null and b/img.png differ\n";
        let f = &p(text)[0];
        assert_eq!((f.path.as_str(), f.status, f.binary, f.added, f.removed), ("img.png", FileStatus::Added, true, 0, 0));
        assert!(f.hunks.is_empty());
    }

    #[test]
    fn mode_only_change_is_kept() {
        let text = "diff --git a/run.sh b/run.sh\nold mode 100644\nnew mode 100755\n";
        let f = &p(text)[0];
        assert_eq!((f.path.as_str(), f.status), ("run.sh", FileStatus::Modified));
        assert!(f.hunks.is_empty());
    }

    #[test]
    fn raw_non_ascii_paths_are_kept() {
        let text = "diff --git a/ünï/файл.txt b/ünï/файл.txt\n\
--- a/ünï/файл.txt\n\
+++ b/ünï/файл.txt\n\
@@ -1 +1 @@\n\
-a\n\
+b\n";
        let f = &p(text)[0];
        assert_eq!((f.path.as_str(), f.old_path.as_deref(), f.status), ("ünï/файл.txt", None, FileStatus::Modified));
        assert_eq!((f.added, f.removed), (1, 1));
        let bare = "diff --git a/ünï/файл.txt b/ünï/файл.txt\nold mode 100644\nnew mode 100755\n";
        assert_eq!(p(bare)[0].path, "ünï/файл.txt");
    }

    #[test]
    fn mode_only_change_counts_nothing() {
        let f = &p("diff --git a/run.sh b/run.sh\nold mode 100644\nnew mode 100755\n")[0];
        assert_eq!((f.status, f.added, f.removed, f.binary, f.too_large), (FileStatus::Modified, 0, 0, false, false));
        assert!(f.hunks.is_empty());
    }

    #[test]
    fn empty_new_file_takes_its_path_from_the_header() {
        let files = p("diff --git a/dir/empty b/dir/empty\nnew file mode 100644\nindex 0000000..e69de29\n");
        assert_eq!(files.len(), 1);
        let f = &files[0];
        assert_eq!((f.path.as_str(), f.old_path.as_deref(), f.status), ("dir/empty", None, FileStatus::Added));
        assert_eq!((f.added, f.removed, f.binary, f.too_large), (0, 0, false, false));
        assert!(f.hunks.is_empty());
    }

    #[test]
    fn untracked_no_index_text_is_named_by_its_relative_path() {
        // As `git diff --no-index -- /dev/null sub/new.txt` prints it.
        let text = "diff --git a/sub/new.txt b/sub/new.txt\n\
new file mode 100644\n\
index 0000000..0e2f46c\n\
--- /dev/null\n\
+++ b/sub/new.txt\n\
@@ -0,0 +1,2 @@\n\
+hi\n\
+there\n";
        let f = untracked(text, "sub/new.txt", FileCaps::default()).unwrap();
        assert_eq!((f.path.as_str(), f.old_path.as_deref(), f.status), ("sub/new.txt", None, FileStatus::Added));
        assert_eq!((f.added, f.removed), (2, 0));
        assert!(!f.path.contains("/dev/null") && !f.path.starts_with('/'));
        assert_eq!(f.hunks[0].lines[1], line(LineKind::Added, None, Some(2), "there"));
        let empty = "diff --git a/sub/e b/sub/e\nnew file mode 100644\nindex 0000000..e69de29\n";
        let f = untracked(empty, "sub/e", FileCaps::default()).unwrap();
        assert_eq!((f.path.as_str(), f.status, f.added, f.removed), ("sub/e", FileStatus::Added, 0, 0));
    }

    #[test]
    fn stat_only_entry_is_dropped() {
        assert_eq!(p("diff --git a/same.txt b/same.txt\n"), Vec::new());
    }

    #[test]
    fn quoted_paths_are_unquoted() {
        let text = "diff --git \"a/caf\\303\\251 \\\"q\\\"\\ttab\" \"b/caf\\303\\251 \\\"q\\\"\\ttab\"\n\
new file mode 100644\n\
--- /dev/null\n\
+++ \"b/caf\\303\\251 \\\"q\\\"\\ttab\"\n\
@@ -0,0 +1 @@\n\
+x\n";
        assert_eq!(p(text)[0].path, "café \"q\"\ttab");
        let renamed = "diff --git \"a/x\\\\y\" b/z\nsimilarity index 100%\nrename from \"x\\\\y\"\nrename to z\n";
        let f = &p(renamed)[0];
        assert_eq!((f.path.as_str(), f.old_path.as_deref()), ("z", Some("x\\y")));
        let binary = "diff --git a/plain \"b/new\\nline\"\nnew file mode 100644\nBinary files /dev/null and \"b/new\\nline\" differ\n";
        assert_eq!(p(binary)[0].path, "new\nline");
    }

    #[test]
    fn unquoted_paths_with_spaces() {
        let text = "diff --git a/a b/c b/a b/c\nnew file mode 100644\nBinary files /dev/null and b/a b/c differ\n";
        assert_eq!(p(text)[0].path, "a b/c");
        let text = "diff --git a/my file.txt b/my file.txt\n\
--- a/my file.txt\t\n\
+++ b/my file.txt\t\n\
@@ -1 +1 @@\n\
-a\n\
+b\n";
        assert_eq!(p(text)[0].path, "my file.txt");
    }

    #[test]
    fn omitted_hunk_counts_are_one() {
        let text = "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -5 +5 @@ ctx\n-a\n+b\n";
        let h = &p(text)[0].hunks[0];
        assert_eq!((h.old_start, h.old_count, h.new_start, h.new_count, h.context.as_str()), (5, 1, 5, 1, "ctx"));
        assert_eq!(h.lines, vec![line(LineKind::Removed, Some(5), None, "a"), line(LineKind::Added, None, Some(5), "b")]);
    }

    #[test]
    fn no_newline_markers() {
        let text = "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1 +1 @@\n-a\n\\ No newline at end of file\n+b\n\\ No newline at end of file\n";
        let f = &p(text)[0];
        assert_eq!(
            f.hunks[0].lines,
            vec![
                line(LineKind::Removed, Some(1), None, "a"),
                line(LineKind::NoNewline, None, None, ""),
                line(LineKind::Added, None, Some(1), "b"),
                line(LineKind::NoNewline, None, None, ""),
            ]
        );
        assert_eq!((f.added, f.removed), (1, 1));
    }

    #[test]
    fn hunk_lines_that_look_like_headers_are_content() {
        let text = "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1,3 +1,1 @@\n--- a/x\n \n-diff --git a/q b/q\n";
        let lines = &p(text)[0].hunks[0].lines;
        assert_eq!(lines[0], line(LineKind::Removed, Some(1), None, "-- a/x"));
        assert_eq!(lines[1], line(LineKind::Context, Some(2), Some(1), ""));
        assert_eq!(lines[2], line(LineKind::Removed, Some(3), None, "diff --git a/q b/q"));
        let blank = "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1,2 +1,2 @@\n\n-a\n+b\n";
        assert_eq!(p(blank)[0].hunks[0].lines[0], line(LineKind::Context, Some(1), Some(1), ""));
    }

    #[test]
    fn counts_read_raw_and_numstat_records() {
        let records = [
            ":000000 100644 0000000 e69de29 A", "b",
            ":100644 000000 abadd0c 0000000 D", "d",
            ":100644 100644 1ec301f 1ec301f R100", "m", "m2",
            ":100644 100644 45b983b 0000000 M", "stat-only",
            ":100644 100644 422c2b7 6372083 M", "ü f",
            "-\t-\tb", "0\t1\td", "0\t0\t", "m", "m2", "2\t1\tü f", "",
        ];
        let text = records.join("\0");
        let got: Vec<_> = counts(&text)
            .into_iter()
            .map(|f| (f.path, f.old_path, f.status, f.binary, f.added, f.removed))
            .collect();
        assert_eq!(
            got,
            [
                ("b".into(), None, FileStatus::Added, true, 0, 0),
                ("d".into(), None, FileStatus::Deleted, false, 0, 1),
                ("m2".into(), Some("m".into()), FileStatus::Renamed, false, 0, 0),
                ("ü f".into(), None, FileStatus::Modified, false, 2, 1),
            ]
        );
    }

    #[test]
    fn per_file_cap_keeps_counts_and_drops_lines() {
        let text = "diff --git a/big b/big\n--- a/big\n+++ b/big\n@@ -1,2 +1,3 @@\n-a\n-b\n+c\n+d\n+e\n\
diff --git a/small b/small\n--- a/small\n+++ b/small\n@@ -1 +1 @@\n-a\n+b\n";
        let files = parse(text, FileCaps { lines: 4, bytes: 100 }).unwrap();
        assert_eq!((files[0].too_large, files[0].added, files[0].removed), (true, 3, 2));
        assert!(files[0].hunks.is_empty());
        assert!(!files[1].too_large);
        assert_eq!(files[1].hunks[0].lines.len(), 2);
        let files = parse(text, FileCaps { lines: 100, bytes: 4 }).unwrap();
        assert!(files[0].too_large, "byte cap");
    }

    #[test]
    fn malformed_input_is_an_error() {
        assert_eq!(parse("garbage\n", FileCaps::default()), Err(ParseError { line: 1 }));
        assert_eq!(parse("diff --git a/f b/f\n@@ -x +1 @@\n", FileCaps::default()), Err(ParseError { line: 2 }));
        let short = "diff --git a/f b/f\n@@ -1,2 +1,2 @@\n a\n";
        assert!(parse(short, FileCaps::default()).is_err(), "hunk ends early");
        let extra = "diff --git a/f b/f\n@@ -1 +1 @@\n-a\n+b\n+c\n";
        assert!(parse(extra, FileCaps::default()).is_err(), "more lines than counted");
        let wrong = "diff --git a/f b/f\n@@ -1 +1 @@\n*a\n";
        assert_eq!(parse(wrong, FileCaps::default()), Err(ParseError { line: 3 }));
        assert!(parse("diff --git \"a/unterminated", FileCaps::default()).is_ok());
    }

    #[test]
    fn unquote_handles_escapes_and_rejects_bad_input() {
        assert_eq!(unquote("\"a\\tb\" rest"), Some(("a\tb".to_owned(), " rest")));
        assert_eq!(unquote("\"\\303\\251\""), Some(("é".to_owned(), "")));
        assert_eq!(unquote("\"\\777\""), None);
        assert_eq!(unquote("\"\\3\""), None);
        assert_eq!(unquote("\"open"), None);
        assert_eq!(unquote("bare"), None);
    }
}
