//! Word wrap for viewer bodies: lines break at spaces, and a word longer
//! than the width is cut. Leading indentation is kept. Width is counted in
//! characters.

pub(crate) fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut out = Vec::new();
    for line in text.split('\n') {
        wrap_line(line.trim_end_matches('\r'), width, &mut out);
    }
    out
}

fn wrap_line(line: &str, width: usize, out: &mut Vec<String>) {
    let mut cur = String::new();
    let mut len = 0usize;
    let mut first = true;
    for word in line.split(' ') {
        let wlen = word.chars().count();
        let need = if first { wlen } else { len + 1 + wlen };
        if need <= width {
            if !first {
                cur.push(' ');
            }
            cur.push_str(word);
            len = need;
            first = false;
            continue;
        }
        if !first {
            out.push(std::mem::take(&mut cur));
        }
        len = 0;
        for c in word.chars() {
            if len == width {
                out.push(std::mem::take(&mut cur));
                len = 0;
            }
            cur.push(c);
            len += 1;
        }
        first = false;
    }
    out.push(cur);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_indentation_and_blank_lines() {
        assert_eq!(wrap("steps:\n\n  - name: a", 40), vec!["steps:", "", "  - name: a"]);
    }

    #[test]
    fn breaks_at_spaces_and_cuts_long_words() {
        assert_eq!(wrap("aaa bbb ccc", 7), vec!["aaa bbb", "ccc"]);
        assert_eq!(wrap("abcdefgh", 3), vec!["abc", "def", "gh"]);
    }
}
