//! Project type detection for `sakusen init`.

use serde_json::Value;
use std::collections::BTreeSet;
use std::path::Path;

/// A detected project type and the commands that go with it. Empty
/// commands were not detected.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DetectedProject {
    pub kind: &'static str,
    pub test: String,
    pub lint: String,
    pub build: String,
}

/// Detects the type of the project in `dir` (that directory only): the
/// first of node, go, ruby, python and rust that matches, else `unknown`.
pub fn detect_project(dir: &Path) -> DetectedProject {
    detect_node(dir)
        .or_else(|| detect_go(dir))
        .or_else(|| detect_ruby(dir))
        .or_else(|| detect_python(dir))
        .or_else(|| detect_rust(dir))
        .unwrap_or(DetectedProject {
            kind: "unknown",
            ..DetectedProject::default()
        })
}

fn detected(kind: &'static str, test: &str, lint: &str, build: &str) -> DetectedProject {
    DetectedProject {
        kind,
        test: test.to_owned(),
        lint: lint.to_owned(),
        build: build.to_owned(),
    }
}

/// The script names of a `package.json`, or `None` when it does not decode
/// as an object whose `scripts` map holds only strings.
fn package_scripts(data: &[u8]) -> Option<BTreeSet<String>> {
    let scripts = match serde_json::from_slice(data).ok()? {
        Value::Null => return Some(BTreeSet::new()),
        Value::Object(mut obj) => obj.remove("scripts").unwrap_or(Value::Null),
        _ => return None,
    };
    match scripts {
        Value::Null => Some(BTreeSet::new()),
        Value::Object(map) => map
            .into_iter()
            .map(|(name, v)| v.is_string().then_some(name))
            .collect(),
        _ => None,
    }
}

/// Node needs a `package.json` that parses; each command is set only when
/// its script is declared. With `bun.lockb`, bun runs the declared script
/// (a `lint:fix`-only project gets `bun run lint:fix`).
fn detect_node(dir: &Path) -> Option<DetectedProject> {
    let data = std::fs::read(dir.join("package.json")).ok()?;
    let scripts = package_scripts(&data)?;
    let has = |name: &str| scripts.contains(name);
    let bun = dir.join("bun.lockb").exists();
    let run = |script: &str| {
        if bun {
            format!("bun run {script}")
        } else {
            format!("npm run {script}")
        }
    };
    let mut p = detected("node", "", "", "");
    if has("test") {
        p.test = if bun { "bun test" } else { "npm test" }.to_owned();
    }
    if has("lint") {
        p.lint = run("lint");
    } else if has("lint:fix") {
        p.lint = run("lint:fix");
    }
    if has("build") {
        p.build = run("build");
    }
    Some(p)
}

fn detect_go(dir: &Path) -> Option<DetectedProject> {
    dir.join("go.mod")
        .exists()
        .then(|| detected("go", "go test ./...", "golangci-lint run --fix", ""))
}

fn detect_ruby(dir: &Path) -> Option<DetectedProject> {
    if !dir.join("Gemfile").exists() {
        return None;
    }
    let test = if dir.join("bin").join("rails").exists() {
        "bin/rails test"
    } else if dir.join("spec").exists() {
        "bundle exec rspec"
    } else {
        "bundle exec rake test"
    };
    Some(detected("ruby", test, "bundle exec rubocop -A", ""))
}

fn detect_python(dir: &Path) -> Option<DetectedProject> {
    ["pyproject.toml", "setup.py", "requirements.txt"]
        .iter()
        .any(|f| dir.join(f).exists())
        .then(|| detected("python", "pytest", "ruff check --fix .", ""))
}

fn detect_rust(dir: &Path) -> Option<DetectedProject> {
    dir.join("Cargo.toml")
        .exists()
        .then(|| detected("rust", "cargo test", "cargo clippy --fix --allow-dirty", "cargo build"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir_with(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (name, body) in files {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, body).unwrap();
        }
        dir
    }

    #[test]
    fn order_and_fallthrough() {
        let d = dir_with(&[("package.json", "{bad"), ("go.mod", "module x"), ("Cargo.toml", "")]);
        assert_eq!(detect_project(d.path()).kind, "go");
        let d = dir_with(&[("Gemfile", ""), ("spec/x", "")]);
        assert_eq!(detect_project(d.path()).test, "bundle exec rspec");
        let d = dir_with(&[]);
        assert_eq!(detect_project(d.path()), detected("unknown", "", "", ""));
    }

    #[test]
    fn node_scripts_and_bun() {
        let d = dir_with(&[("package.json", r#"{"scripts":{"test":"x","lint:fix":"y"}}"#)]);
        assert_eq!(detect_project(d.path()), detected("node", "npm test", "npm run lint:fix", ""));
        let d = dir_with(&[
            ("package.json", r#"{"scripts":{"lint:fix":"y","build":"b"}}"#),
            ("bun.lockb", ""),
        ]);
        assert_eq!(detect_project(d.path()), detected("node", "", "bun run lint:fix", "bun run build"));
    }
}
