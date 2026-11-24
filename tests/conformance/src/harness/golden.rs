//! Golden-file comparison of normalized command output.

use std::fs;
use std::sync::OnceLock;

use regex::Regex;

use super::H;

fn patterns() -> &'static (Regex, Regex, Regex) {
    static PATTERNS: OnceLock<(Regex, Regex, Regex)> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        (
            Regex::new(r"\b\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}:\d{2}(\.\d+)?(Z|[+-]\d{2}:\d{2})?")
                .expect("valid time regex"),
            Regex::new(r"\b\d+(\.\d+)?(ns|µs|us|ms|s|m|h)(\d+(\.\d+)?(ns|µs|us|ms|s|m|h))*\b")
                .expect("valid duration regex"),
            Regex::new(r"#\d+").expect("valid id regex"),
        )
    })
}

impl H {
    /// Masks the per-run parts of command output.
    pub fn normalize(&self, s: &str) -> String {
        let mut out = s.to_string();
        for (needle, token) in [
            (&self.project_dir, "<PROJECT>"),
            (&self.home, "<HOME>"),
            (&self.root, "<ROOT>"),
        ] {
            out = out.replace(needle.as_str(), token);
        }
        let (time, duration, id) = patterns();
        let out = time.replace_all(&out, "<TIME>");
        let out = duration.replace_all(&out, "<DURATION>");
        id.replace_all(&out, "#<ID>").into_owned()
    }

    /// Compares normalized output with `goldens/<name>`.
    /// `CONF_UPDATE_GOLDENS=1` records it instead.
    pub fn golden(&self, name: &str, actual: &str) {
        let got = self.normalize(actual);
        let path = format!("{}/goldens/{name}", env!("CARGO_MANIFEST_DIR"));
        if std::env::var("CONF_UPDATE_GOLDENS").as_deref() == Ok("1") {
            self.write_at(&path, &got);
            return;
        }
        match fs::read_to_string(&path) {
            Err(e) => self.fatal(format!(
                "golden {name}: {e} (record it with CONF_UPDATE_GOLDENS=1)"
            )),
            Ok(want) if want != got => self.errorf(format!(
                "golden {name} differs\n--- want\n{want}\n--- got\n{got}"
            )),
            Ok(_) => {}
        }
    }
}
