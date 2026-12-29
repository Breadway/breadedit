//! Reading a file, and writing it back the way it was: the same encoding, the
//! same line endings, and never half of it.

use std::{
    fmt,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt, fchown},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Encoding {
    #[default]
    Utf8,
    /// With a mark at the start that says so.
    Utf8Marked,
    Utf16Le,
    Utf16Be,
    /// Old western files, when it is not Unicode.
    Windows1252,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Ending {
    #[default]
    Unix,
    /// Every line ends the Windows way. In a mixed file they are left as they are.
    Windows,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Format {
    pub encoding: Encoding,
    pub ending: Ending,
}

/// Which file it was, and how it was. Another one means somebody wrote to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp {
    device: u64,
    number: u64,
    size: u64,
    changed: (i64, i64),
}

impl Stamp {
    fn from(about: &fs::Metadata) -> Self {
        Self {
            device: about.dev(),
            number: about.ino(),
            size: about.size(),
            changed: (about.mtime(), about.mtime_nsec()),
        }
    }

    /// Of the file there now, or nothing if there is none.
    pub fn of(path: &Path) -> io::Result<Option<Self>> {
        match fs::metadata(path) {
            Ok(about) => Ok(Some(Self::from(&about))),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }
}

#[derive(Debug)]
pub struct Loaded {
    pub text: String,
    pub format: Format,
    pub stamp: Stamp,
}

#[derive(Debug)]
pub enum Problem {
    /// It is not text, so saving it could only damage it.
    NotText,
    NotAFile,
    /// Another program wrote to it, or removed it, since it was read.
    Changed,
    /// The file's encoding has no such character.
    CannotWrite(char),
    Io(io::Error),
}

impl From<io::Error> for Problem {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotText => write!(f, "This is not a text file"),
            Self::NotAFile => write!(f, "This is not a file"),
            Self::Changed => write!(f, "Another program has changed this file"),
            Self::CannotWrite(c) => write!(f, "The encoding of this file has no \"{c}\""),
            Self::Io(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for Problem {}

fn decode(bytes: &[u8]) -> Option<(String, Encoding)> {
    let wide = |rest: &[u8], unit: fn([u8; 2]) -> u16| {
        let (pairs, odd) = rest.as_chunks::<2>();
        let units: Vec<u16> = pairs.iter().map(|two| unit(*two)).collect();
        String::from_utf16(&units).ok().filter(|_| odd.is_empty())
    };
    if let Some(rest) = bytes.strip_prefix(b"\xEF\xBB\xBF") {
        let text = std::str::from_utf8(rest).ok()?;
        return Some((text.into(), Encoding::Utf8Marked));
    }
    if let Some(rest) = bytes.strip_prefix(b"\xFF\xFE") {
        return Some((wide(rest, u16::from_le_bytes)?, Encoding::Utf16Le));
    }
    if let Some(rest) = bytes.strip_prefix(b"\xFE\xFF") {
        return Some((wide(rest, u16::from_be_bytes)?, Encoding::Utf16Be));
    }
    // No text has these, and nearly everything else does.
    if bytes.contains(&0) {
        return None;
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        return Some((text.into(), Encoding::Utf8));
    }
    let (text, _) = encoding_rs::WINDOWS_1252.decode_without_bom_handling(bytes);
    Some((text.into_owned(), Encoding::Windows1252))
}

fn encode(text: &str, encoding: Encoding) -> Result<Vec<u8>, Problem> {
    let wide = |mark: [u8; 2], bytes: fn(u16) -> [u8; 2]| {
        let units = text.encode_utf16().flat_map(bytes);
        mark.into_iter().chain(units).collect()
    };
    Ok(match encoding {
        Encoding::Utf8 => text.into(),
        Encoding::Utf8Marked => [b"\xEF\xBB\xBF", text.as_bytes()].concat(),
        Encoding::Utf16Le => wide([0xFF, 0xFE], u16::to_le_bytes),
        Encoding::Utf16Be => wide([0xFE, 0xFF], u16::to_be_bytes),
        Encoding::Windows1252 => {
            let has = |c: char| !encoding_rs::WINDOWS_1252.encode(c.encode_utf8(&mut [0; 4])).2;
            if let Some(c) = text.chars().find(|c| !c.is_ascii() && !has(*c)) {
                return Err(Problem::CannotWrite(c));
            }
            encoding_rs::WINDOWS_1252.encode(text).0.into_owned()
        }
    })
}

/// The text with plain line endings, if all of them are Windows'.
fn plain_endings(text: String) -> (String, Ending) {
    let windows = text.matches("\r\n").count();
    let same = |c: char| text.matches(c).count() == windows;
    if windows == 0 || !same('\n') || !same('\r') {
        return (text, Ending::Unix);
    }
    (text.replace("\r\n", "\n"), Ending::Windows)
}

pub fn load(path: &Path) -> Result<Loaded, Problem> {
    // Opening a pipe would wait for somebody to write to it.
    if !fs::metadata(path)?.is_file() {
        return Err(Problem::NotAFile);
    }
    for _ in 0..5 {
        let mut file = File::open(path)?;
        let stamp = Stamp::from(&file.metadata()?);
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        // Read again if it was being written to.
        if Stamp::from(&file.metadata()?) != stamp || bytes.len() as u64 != stamp.size {
            continue;
        }
        let (text, encoding) = decode(&bytes).ok_or(Problem::NotText)?;
        let (text, ending) = plain_endings(text);
        return Ok(Loaded {
            text,
            format: Format { encoding, ending },
            stamp,
        });
    }
    Err(Problem::Changed)
}

/// Next to `path`, so that it can take its place in one step.
fn beside(path: &Path) -> io::Result<(PathBuf, File)> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let name: String = name.chars().take(60).collect();
    for n in 0..100 {
        let new = path.with_file_name(format!(".{name}.{}-{n}.new", std::process::id()));
        let made = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&new);
        match made {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            made => return Ok((new, made?)),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

/// Write a new file and let it take the place of the old one. Returns false,
/// with nothing changed, where that would lose something about the old one.
fn swap(path: &Path, bytes: &[u8], old: Option<&fs::Metadata>) -> io::Result<bool> {
    if old.is_some_and(|o| o.nlink() > 1) {
        return Ok(false);
    }
    let (new, mut file) = match beside(path) {
        Ok(made) => made,
        // A folder that cannot be written to may hold a file that can.
        Err(_) if old.is_some() => return Ok(false),
        Err(error) => return Err(error),
    };
    let done = (|| {
        if let Some(old) = old {
            let made = file.metadata()?;
            let same = (made.uid(), made.gid()) == (old.uid(), old.gid());
            if !same && fchown(&file, Some(old.uid()), Some(old.gid())).is_err() {
                return Ok(false);
            }
            file.set_permissions(fs::Permissions::from_mode(old.mode() & 0o7777))?;
        } else {
            // As any other new file would have.
            let usual =
                path.with_file_name(format!("{}.mode", new.file_name().unwrap_or_default().display()));
            let mode = File::create_new(&usual)?.metadata()?.permissions();
            fs::remove_file(&usual)?;
            file.set_permissions(mode)?;
        }
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&new, path)?;
        Ok(true)
    })();
    if !matches!(done, Ok(true)) {
        let _ = fs::remove_file(&new);
    }
    if let (Ok(true), Some(folder)) = (&done, path.parent()) {
        // The name has to last through a power cut too. Not every disk can.
        let _ = File::open(folder).and_then(|f| f.sync_all());
    }
    done
}

/// Write `text` to `path`. `known` is the file as it was last seen, or nothing
/// if there should be none.
pub fn save(path: &Path, text: &str, format: Format, known: Option<&Stamp>) -> Result<Stamp, Problem> {
    // Through a link, not over it.
    let path = match fs::canonicalize(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound && known.is_none() && !path.is_symlink() => {
            path.to_owned()
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Err(Problem::Changed),
        found => found?,
    };
    let bytes = match format.ending {
        Ending::Unix => encode(text, format.encoding)?,
        Ending::Windows => encode(&text.replace("\r\n", "\n").replace('\n', "\r\n"), format.encoding)?,
    };
    let old = match fs::metadata(&path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        found => Some(found?),
    };
    if old.as_ref().is_some_and(|o| !o.is_file()) {
        return Err(Problem::NotAFile);
    }
    if old.as_ref().map(Stamp::from).as_ref() != known {
        return Err(Problem::Changed);
    }
    // Renaming over it would get round the permission to write.
    if old.is_some() {
        OpenOptions::new().write(true).open(&path)?;
    }
    if !swap(&path, &bytes, old.as_ref())? {
        let mut file = OpenOptions::new().write(true).truncate(true).open(&path)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
    }
    Stamp::of(&path)?.ok_or(Problem::Changed)
}
