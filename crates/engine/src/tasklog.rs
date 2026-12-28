//! The unified task log `<repo>/.sakusen/logs/<id>/task.log`: appended, never truncated, each
//! engine line stamped `[HH:MM:SS] `.

use std::path::PathBuf;
use tokio::io::AsyncWriteExt;

/// The local wall-clock stamp `[HH:MM:SS]`.
pub fn stamp() -> String {
    jiff::Zoned::now().strftime("[%H:%M:%S]").to_string()
}

/// An append-only handle to one task's log.
#[derive(Debug, Clone)]
pub struct TaskLog {
    pub path: PathBuf,
}

impl TaskLog {
    /// Appends raw lines. A write failure is reported, not fatal.
    pub async fn raw(&self, lines: &[String]) -> Result<(), String> {
        if let Some(dir) = self.path.parent() {
            tokio::fs::create_dir_all(dir).await.map_err(|e| e.to_string())?;
        }
        let mut file = tokio::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .await
            .map_err(|e| e.to_string())?;
        let mut text = String::new();
        for line in lines {
            text.push_str(line);
            text.push('\n');
        }
        file.write_all(text.as_bytes()).await.map_err(|e| e.to_string())?;
        // `write_all` can return before the bytes reach the file.
        file.flush().await.map_err(|e| e.to_string())
    }

    /// Appends one stamped line.
    pub async fn line(&self, text: &str) -> Result<(), String> {
        self.raw(&[format!("{} {text}", stamp())]).await
    }

    /// The current size, used to find this run's region later.
    pub async fn len(&self) -> u64 {
        tokio::fs::metadata(&self.path).await.map(|m| m.len()).unwrap_or(0)
    }

    /// The last `n` lines written at or after byte `from`.
    pub async fn tail_from(&self, from: u64, n: usize) -> Vec<String> {
        let Ok(bytes) = tokio::fs::read(&self.path).await else {
            return Vec::new();
        };
        let start = usize::try_from(from).unwrap_or(usize::MAX);
        let region = String::from_utf8_lossy(bytes.get(start..).unwrap_or_default()).into_owned();
        let lines: Vec<String> = region.lines().map(str::to_owned).collect();
        let skip = lines.len().saturating_sub(n);
        lines.into_iter().skip(skip).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn raw_lines_are_in_the_file_on_return() {
        let dir = tempfile::tempdir().unwrap();
        let log = TaskLog { path: dir.path().join("logs/task.log") };
        let line = "x".repeat(64 * 1024);
        for n in 1..=100 {
            log.raw(std::slice::from_ref(&line)).await.unwrap();
            assert_eq!(std::fs::metadata(&log.path).unwrap().len(), n * 65_537);
        }
    }
}
