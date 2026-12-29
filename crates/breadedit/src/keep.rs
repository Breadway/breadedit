//! What is still there the next time: the settings, the open files and the
//! drafts. Drafts are written by a thread of their own, so typing never waits.

use std::{
    env,
    fs::{self, DirBuilder, File},
    io,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, Sender, channel},
    thread::JoinHandle,
};

use breadedit_engine::{Draft, Drafts};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub wrap: bool,
    pub numbers: bool,
    pub spaces: bool,
    pub tab: usize,
    pub size: u32,
    pub spelling: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            wrap: true,
            numbers: true,
            spaces: true,
            tab: 4,
            size: 14,
            spelling: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Open {
    pub path: Option<PathBuf>,
    pub draft: Option<u64>,
    pub cursor: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub open: Vec<Open>,
    pub current: usize,
}

/// `$name/breadedit`, or the same under the home folder.
pub fn folder(name: &str, home: &str) -> Option<PathBuf> {
    let absolute = |name| env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute());
    let base = absolute(name).or_else(|| Some(absolute("HOME")?.join(home)))?;
    Some(base.join("breadedit"))
}

fn read<T: DeserializeOwned + Default>(path: &Path) -> T {
    let text = fs::read(path).ok();
    text.and_then(|t| serde_json::from_slice(&t).ok())
        .unwrap_or_default()
}

/// Replaces the file in one step, so a crash leaves the old or the new one.
fn write<T: Serialize>(path: &Path, what: &T) -> io::Result<()> {
    let new = path.with_extension("new");
    fs::write(&new, serde_json::to_vec_pretty(what)?)?;
    fs::rename(new, path)
}

pub enum Task {
    Keep(u64, Box<dyn FnOnce() -> Draft + Send>),
    Forget(u64),
    /// Answer once everything before this is on the disk.
    Tell(Sender<bool>),
}

pub struct Kept {
    settings: PathBuf,
    session: PathBuf,
    drafts: PathBuf,
    tasks: Option<Sender<Task>>,
    thread: Option<JoinHandle<()>>,
    /// Held for as long as the program runs.
    _lock: File,
}

fn work(drafts: &Drafts, tasks: &Receiver<Task>, failed: &dyn Fn(String)) {
    let mut lost = std::collections::HashSet::new();
    for task in tasks {
        match task {
            Task::Keep(id, draft) => match drafts.keep(id, &draft()) {
                Ok(()) => drop(lost.remove(&id)),
                Err(error) => {
                    lost.insert(id);
                    failed(format!("Unsaved changes cannot be kept: {error}"));
                }
            },
            Task::Forget(id) => {
                lost.remove(&id);
                if let Err(error) = drafts.forget(id) {
                    failed(format!("An old draft could not be removed: {error}"));
                }
            }
            Task::Tell(to) => drop(to.send(lost.is_empty())),
        }
    }
}

impl Kept {
    /// Returns nothing if another breadedit has them open.
    pub fn open(
        config: &Path,
        state: &Path,
        failed: impl Fn(String) + Send + 'static,
    ) -> io::Result<Option<Self>> {
        fs::create_dir_all(config)?;
        DirBuilder::new().recursive(true).mode(0o700).create(state)?;
        let lock = File::create(state.join("lock"))?;
        match lock.try_lock() {
            Err(fs::TryLockError::WouldBlock) => return Ok(None),
            Err(fs::TryLockError::Error(error)) => return Err(error),
            Ok(()) => {}
        }
        let folder = state.join("drafts");
        let drafts = Drafts::open(folder.clone())?;
        let (tasks, todo) = channel();
        let thread = std::thread::spawn(move || work(&drafts, &todo, &failed));
        Ok(Some(Self {
            settings: config.join("settings.json"),
            session: state.join("session.json"),
            drafts: folder,
            tasks: Some(tasks),
            thread: Some(thread),
            _lock: lock,
        }))
    }

    /// The words that the user added to the dictionary.
    pub fn words(&self) -> PathBuf {
        self.settings.with_file_name("words.txt")
    }

    pub fn settings(&self) -> Settings {
        let mut settings: Settings = read(&self.settings);
        settings.tab = settings.tab.clamp(1, 16);
        settings.size = settings.size.clamp(8, 48);
        settings
    }

    pub fn save_settings(&self, settings: &Settings) -> io::Result<()> {
        write(&self.settings, settings)
    }

    pub fn session(&self) -> Session {
        read(&self.session)
    }

    pub fn save_session(&self, session: &Session) -> io::Result<()> {
        write(&self.session, session)
    }

    /// Every draft, and a number that is free.
    pub fn drafts(&self) -> io::Result<(Vec<(u64, Draft)>, u64)> {
        let drafts = Drafts::open(self.drafts.clone())?;
        Ok((drafts.all()?, drafts.next()?))
    }

    pub fn give(&self, task: Task) {
        if let Some(tasks) = &self.tasks {
            let _ = tasks.send(task);
        }
    }

    /// Wait for the drafts. Returns whether all of them are safe.
    pub fn finish(&self) -> bool {
        let (tell, told) = channel();
        self.give(Task::Tell(tell));
        told.recv().unwrap_or(false)
    }
}

impl Drop for Kept {
    fn drop(&mut self) {
        self.tasks = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_at_a_time_and_drafts_are_waited_for() {
        let base = env::temp_dir().join(format!("breadedit-keep-{}", std::process::id()));
        let (config, state) = (base.join("config"), base.join("state"));
        let open = || Kept::open(&config, &state, |why| panic!("{why}")).unwrap();
        let kept = open().unwrap();
        assert!(open().is_none());
        assert_eq!(kept.settings(), Settings::default());
        let draft = Draft {
            path: None,
            stamp: None,
            format: Default::default(),
            text: "bread".into(),
            cursor: 0,
        };
        let same = draft.clone();
        kept.give(Task::Keep(4, Box::new(move || same)));
        assert!(kept.finish());
        assert_eq!(kept.drafts().unwrap(), (vec![(4, draft)], 5));
        drop(kept);
        assert!(open().is_some());
        fs::remove_dir_all(base).unwrap();
    }
}
