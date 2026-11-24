//! Attached images: copied into the checkout on every workspace preparation and listed in prompts.

use domain::instance;
use std::path::{Component, Path, PathBuf};

/// The images directory under a checkout root.
fn images_dir(root: &Path) -> PathBuf {
    instance::repo_state_dir(root).join("images")
}

/// Copies each image to `<state dir>/images/<file name>` under `root` and
/// returns their paths relative to the agent's start directory `workdir`
/// (relative to `root`). A later image with the same file name wins.
pub(crate) async fn copy_into(root: &Path, workdir: &str, images: &[String]) -> Result<Vec<String>, String> {
    if images.is_empty() {
        return Ok(Vec::new());
    }
    let dir = images_dir(root);
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| format!("failed to create images dir: {e}"))?;
    let up = Path::new(workdir)
        .components()
        .filter(|c| matches!(c, Component::Normal(_)))
        .map(|_| "..")
        .collect::<PathBuf>();
    let rel_dir = up.join(images_dir(Path::new("")));
    let mut relative = Vec::with_capacity(images.len());
    for src in images {
        let name = Path::new(src).file_name().unwrap_or_default();
        let dst = dir.join(name);
        let data = tokio::fs::read(src)
            .await
            .map_err(|e| format!("failed to read image {src}: {e}"))?;
        tokio::fs::write(&dst, data)
            .await
            .map_err(|e| format!("failed to write image {}: {e}", dst.display()))?;
        relative.push(rel_dir.join(name).to_string_lossy().into_owned());
    }
    Ok(relative)
}

/// Appends the attached-images section to a resolved prompt; no images means no section.
pub(crate) fn append_section(prompt: String, relative: &[String]) -> String {
    if relative.is_empty() {
        return prompt;
    }
    let mut out = prompt;
    out.push_str("\n\n## Attached Images\n\n");
    out.push_str("The following images were attached to this task. Use your file reading tool to view them:\n\n");
    for path in relative {
        out.push_str(&format!("- `{path}`\n"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn section() {
        assert_eq!(append_section("p".into(), &[]), "p");
        assert!(append_section("p".into(), &["a".into()]).ends_with("view them:\n\n- `a`\n"));
    }

    #[tokio::test]
    async fn copies_relative_to_workdir() {
        let dir = std::env::temp_dir().join(format!("engine-images-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("pic.png");
        std::fs::write(&src, "x").unwrap();
        let root = dir.join("wt");
        let got = copy_into(&root, "sub/deeper", &[src.to_string_lossy().into_owned()]).await.unwrap();
        let state = images_dir(Path::new(""));
        assert_eq!(got, vec![Path::new("../..").join(&state).join("pic.png").to_string_lossy().into_owned()]);
        assert_eq!(std::fs::read_to_string(images_dir(&root).join("pic.png")).unwrap(), "x");
        assert!(copy_into(&root, "", &["/no/such.png".into()]).await.is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
