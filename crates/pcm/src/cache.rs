//! The `Name.dubfit.cache/` folder. Everything in it can be
//! regenerated and is keyed by input hash, so deleting it is safe.
//!
//! Entries are produced atomically: the producer writes a `.partial` file
//! that is renamed into place only on success.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::error::{PcmError, io_err};

#[derive(Debug, Clone)]
pub struct CacheDir {
    root: PathBuf,
}

impl CacheDir {
    pub fn new(root: impl Into<PathBuf>) -> Result<Self, PcmError> {
        let root = root.into();
        std::fs::create_dir_all(&root).map_err(io_err(&root))?;
        Ok(Self { root })
    }

    /// The folder as it is, not created (a project only looked at).
    pub fn existing(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `root/kind/name` (the `kind` folder is created).
    pub fn path(&self, kind: &str, name: &str) -> Result<PathBuf, PcmError> {
        let dir = self.root.join(kind);
        std::fs::create_dir_all(&dir).map_err(io_err(&dir))?;
        Ok(dir.join(name))
    }

    /// The entry if it exists.
    pub fn get(&self, kind: &str, name: &str) -> Option<PathBuf> {
        let p = self.root.join(kind).join(name);
        p.is_file().then_some(p)
    }

    /// Returns the cached entry, or runs `produce(tmp_path)` and renames
    /// `tmp_path` into place. `tmp_path` keeps the entry's extension
    /// (`x.partial-<n>.rf64`) because some tools pick the format from it.
    /// The bool is true when the entry came from the cache.
    pub fn get_or_produce<F, E>(
        &self,
        kind: &str,
        name: &str,
        produce: F,
    ) -> Result<(PathBuf, bool), E>
    where
        F: FnOnce(&Path) -> Result<(), E>,
        E: From<PcmError>,
    {
        let final_path = self.path(kind, name)?;
        if final_path.is_file() {
            return Ok((final_path, true));
        }
        let tmp = partial_path(&final_path);
        let _ = std::fs::remove_file(&tmp);
        let res = produce(&tmp);
        if let Err(e) = res {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
        if !tmp.is_file() {
            return Err(PcmError::NoOutput {
                tool: "producer".into(),
                path: tmp,
            }
            .into());
        }
        std::fs::rename(&tmp, &final_path).map_err(io_err(&final_path))?;
        Ok((final_path, false))
    }

    /// A fresh scratch folder under `root/tmp/` (for tools that drop extra
    /// files, like eac3to's log). The caller removes it.
    pub fn scratch_dir(&self, label: &str) -> Result<PathBuf, PcmError> {
        static N: AtomicU64 = AtomicU64::new(0);
        let d = self.root.join("tmp").join(format!(
            "{label}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&d).map_err(io_err(&d))?;
        Ok(d)
    }
}

fn partial_path(p: &Path) -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let n = format!(
        "{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    );
    let stem = p
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = match p.extension() {
        Some(ext) => format!("{stem}.partial-{n}.{}", ext.to_string_lossy()),
        None => format!("{stem}.partial-{n}"),
    };
    p.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn produce_once_then_hit() {
        let tmp = tempfile::tempdir().unwrap();
        let c = CacheDir::new(tmp.path().join("cache")).unwrap();
        let mut calls = 0;
        let (p, hit) = c
            .get_or_produce("pcm", "x.rf64", |t| {
                calls += 1;
                assert!(t.to_string_lossy().ends_with(".rf64"));
                std::fs::write(t, b"data").map_err(io_err(t))
            })
            .unwrap();
        assert!(!hit);
        assert_eq!(std::fs::read(&p).unwrap(), b"data");
        let (p2, hit) = c
            .get_or_produce::<_, PcmError>("pcm", "x.rf64", |_| unreachable!())
            .unwrap();
        assert!(hit && p2 == p);
        assert_eq!(calls, 1);

        // A failing producer leaves nothing behind.
        let e = c.get_or_produce::<_, PcmError>("pcm", "y.rf64", |t| {
            std::fs::write(t, b"half").unwrap();
            Err(crate::error::format_err(t, "boom"))
        });
        assert!(e.is_err());
        assert_eq!(
            std::fs::read_dir(tmp.path().join("cache/pcm"))
                .unwrap()
                .count(),
            1
        );
    }
}
