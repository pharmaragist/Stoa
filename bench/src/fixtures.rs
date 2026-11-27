use std::fs;
use std::path::{Path, PathBuf};

use tempfile::TempDir;

pub struct Fixtures {
    root: TempDir,
    pub dir_10k: PathBuf,
    pub dir_100k: PathBuf,
}

impl Fixtures {
    pub fn generate() -> Result<Self, String> {
        let root = TempDir::with_prefix("stoa-bench-")
            .map_err(|error| format!("create fixture temp dir: {error}"))?;
        let dir_10k = create_entries(&root, "10k", 10_000)?;
        let dir_100k = create_entries(&root, "100k", 100_000)?;
        Ok(Self {
            root,
            dir_10k,
            dir_100k,
        })
    }

    pub fn root(&self) -> &Path {
        self.root.path()
    }
}

fn create_entries(root: &TempDir, name: &str, count: usize) -> Result<PathBuf, String> {
    let directory = root.path().join(name);
    fs::create_dir(&directory)
        .map_err(|error| format!("create {}: {error}", directory.display()))?;
    for index in 0..count {
        let entry = directory.join(format!("item_{index:06}.dat"));
        fs::write(&entry, b"").map_err(|error| format!("create {}: {error}", entry.display()))?;
    }
    Ok(directory)
}
