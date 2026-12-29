//! Changes that are not saved yet, kept apart from the files so that a crash
//! takes nothing with it.

use std::{
    fs::{self, DirBuilder, OpenOptions},
    io::{self, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::PathBuf,
};

use serde::{Deserialize, Serialize};

use crate::file::{Format, Stamp};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    /// Nothing for a text that never had a file.
    pub path: Option<PathBuf>,
    /// The file as it was when the changes began.
    pub stamp: Option<Stamp>,
    pub format: Format,
    pub text: String,
    pub cursor: usize,
}

pub struct Drafts {
    folder: PathBuf,
}

impl Drafts {
    /// Only for the user: drafts may hold what the files keep private.
    pub fn open(folder: PathBuf) -> io::Result<Self> {
        DirBuilder::new().recursive(true).mode(0o700).create(&folder)?;
        Ok(Self { folder })
    }

    fn place(&self, id: u64) -> PathBuf {
        self.folder.join(format!("{id}.json"))
    }

    pub fn keep(&self, id: u64, draft: &Draft) -> io::Result<()> {
        let new = self.folder.join(format!("{id}.new"));
        let text = serde_json::to_vec(draft)?;
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&new)?;
        file.write_all(&text)?;
        file.sync_all()?;
        fs::rename(new, self.place(id))
    }

    /// It was saved, or thrown away on purpose.
    pub fn forget(&self, id: u64) -> io::Result<()> {
        match fs::remove_file(self.place(id)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    /// A number that no draft has, not even one that cannot be read.
    pub fn next(&self) -> io::Result<u64> {
        let mut next = 1;
        for entry in fs::read_dir(&self.folder)? {
            let path = entry?.path();
            let id = path
                .file_stem()
                .and_then(|n| n.to_str())
                .and_then(|n| n.parse::<u64>().ok());
            next = next.max(id.map_or(0, |id| id.saturating_add(1)));
        }
        Ok(next)
    }

    /// Everything that was left. One that cannot be read stays where it is.
    pub fn all(&self) -> io::Result<Vec<(u64, Draft)>> {
        let mut found = Vec::new();
        for entry in fs::read_dir(&self.folder)? {
            let path = entry?.path();
            if path.extension().is_none_or(|e| e != "json") {
                continue;
            }
            let id = path
                .file_stem()
                .and_then(|n| n.to_str())
                .and_then(|n| n.parse().ok());
            let draft = fs::read(&path).ok().and_then(|t| serde_json::from_slice(&t).ok());
            found.extend(id.zip(draft));
        }
        found.sort_by_key(|(id, _)| *id);
        Ok(found)
    }
}
