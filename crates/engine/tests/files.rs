use std::{
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt, symlink},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering},
};

use breadedit_engine::{Draft, Drafts, Encoding, Ending, Format, Problem, Stamp, load, save};

/// A folder of its own, gone afterwards.
struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("breadedit-test-{}-{n}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn file(&self, name: &str, bytes: impl AsRef<[u8]>) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, bytes).unwrap();
        path
    }

    fn names(&self) -> Vec<String> {
        let all = fs::read_dir(&self.0).unwrap();
        let mut names: Vec<_> = all
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o700));
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn again(path: &Path) {
    let file = load(path).unwrap();
    save(path, &file.text, file.format, Some(&file.stamp)).unwrap();
}

#[test]
fn every_kind_of_file_comes_back_byte_for_byte() {
    let folder = Folder::new();
    let wide = |mark: [u8; 2], bytes: fn(u16) -> [u8; 2]| -> Vec<u8> {
        mark.into_iter()
            .chain("pão 🍞\r\n".encode_utf16().flat_map(bytes))
            .collect()
    };
    let every_byte: Vec<u8> = (1..=255).collect();
    let files: [(&str, Vec<u8>); 10] = [
        ("empty", vec![]),
        ("plain", "pão 🍞\nno end".into()),
        ("windows", "a\r\nb\r\n".into()),
        ("mixed", "a\r\nb\nc\r\n".into()),
        ("old-mac", "a\rb\r".into()),
        ("marked", b"\xEF\xBB\xBFa\n".into()),
        ("utf16le", wide([0xFF, 0xFE], u16::to_le_bytes)),
        ("utf16be", wide([0xFE, 0xFF], u16::to_be_bytes)),
        ("western", b"caf\xE9 \x80\r\n".into()),
        ("every-byte", every_byte),
    ];
    for (name, bytes) in files {
        let path = folder.file(name, &bytes);
        again(&path);
        assert_eq!(fs::read(&path).unwrap(), bytes, "{name}");
    }
    let windows = load(&folder.0.join("windows")).unwrap();
    assert_eq!(
        (windows.text.as_str(), windows.format.ending),
        ("a\nb\n", Ending::Windows)
    );
    assert_eq!(load(&folder.0.join("western")).unwrap().text, "café €\n");
    // Nothing is left lying about.
    assert_eq!(folder.names().len(), 10);
}

#[test]
fn what_is_not_text_is_not_opened() {
    let folder = Folder::new();
    for (name, bytes) in [
        ("nul", &b"PK\0\0"[..]),
        ("half", b"\xFF\xFEa"),
        ("bad", b"\xEF\xBB\xBF\xFF"),
    ] {
        assert!(
            matches!(load(&folder.file(name, bytes)), Err(Problem::NotText)),
            "{name}"
        );
    }
    assert!(matches!(load(&folder.0), Err(Problem::NotAFile)));
}

#[test]
fn a_file_somebody_else_changed_is_left_alone() {
    let folder = Folder::new();
    let path = folder.file("a", "mine");
    let mine = load(&path).unwrap();
    fs::write(&path, "theirs, longer").unwrap();
    let said = save(&path, "mine again", mine.format, Some(&mine.stamp));
    assert!(matches!(said, Err(Problem::Changed)));
    assert_eq!(fs::read(&path).unwrap(), b"theirs, longer");

    // Gone, or there when it should not be.
    fs::remove_file(&path).unwrap();
    assert!(matches!(
        save(&path, "x", mine.format, Some(&mine.stamp)),
        Err(Problem::Changed)
    ));
    assert!(!path.exists());
    let new = folder.file("new", "already");
    assert!(matches!(
        save(&new, "x", Format::default(), None),
        Err(Problem::Changed)
    ));

    // Meant this time.
    let now = Stamp::of(&new).unwrap();
    let stamp = save(&new, "x", Format::default(), now.as_ref()).unwrap();
    assert_eq!(fs::read(&new).unwrap(), b"x");
    save(&new, "y", Format::default(), Some(&stamp)).unwrap();
}

#[test]
fn links_and_permissions_stay() {
    let folder = Folder::new();
    let real = folder.file("real", "one");
    fs::set_permissions(&real, fs::Permissions::from_mode(0o751)).unwrap();
    let link = folder.0.join("link");
    symlink("real", &link).unwrap();
    let file = load(&link).unwrap();
    save(&link, "two", file.format, Some(&file.stamp)).unwrap();
    assert!(link.is_symlink());
    assert_eq!(fs::read(&real).unwrap(), b"two");
    assert_eq!(fs::metadata(&real).unwrap().mode() & 0o7777, 0o751);

    let other = folder.0.join("other");
    fs::hard_link(&real, &other).unwrap();
    let file = load(&real).unwrap();
    save(&real, "three", file.format, Some(&file.stamp)).unwrap();
    assert_eq!(fs::read(&other).unwrap(), b"three");
}

#[test]
fn read_only_files_and_folders() {
    let folder = Folder::new();
    let path = folder.file("a", "one");
    let set = |path: &Path, mode| fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    set(&path, 0o444);
    // An administrator may write to it anyway.
    if fs::OpenOptions::new().write(true).open(&path).is_ok() {
        return;
    }
    let file = load(&path).unwrap();
    assert!(matches!(
        save(&path, "two", file.format, Some(&file.stamp)),
        Err(Problem::Io(_))
    ));
    assert_eq!(fs::read(&path).unwrap(), b"one");
    // The file can be written to, but nothing can be made beside it.
    set(&path, 0o644);
    set(&folder.0, 0o555);
    again(&path);
    let file = load(&path).unwrap();
    save(&path, "two", file.format, Some(&file.stamp)).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"two");
}

#[test]
fn a_character_the_encoding_has_not_is_not_lost() {
    let folder = Folder::new();
    let path = folder.file("a", b"caf\xE9");
    let file = load(&path).unwrap();
    let said = save(&path, "café 🍞", file.format, Some(&file.stamp));
    assert!(matches!(said, Err(Problem::CannotWrite('🍞'))));
    assert_eq!(fs::read(&path).unwrap(), b"caf\xE9");
    let format = Format {
        encoding: Encoding::Utf8,
        ..file.format
    };
    save(&path, "café 🍞", format, Some(&file.stamp)).unwrap();
    assert_eq!(load(&path).unwrap().text, "café 🍞");
}

#[test]
fn drafts_come_back_and_are_private() {
    let folder = Folder::new();
    let place = folder.0.join("drafts");
    let drafts = Drafts::open(place.clone()).unwrap();
    let draft = |text: &str| Draft {
        path: None,
        stamp: None,
        format: Format::default(),
        text: text.into(),
        cursor: 2,
    };
    drafts.keep(1, &draft("one")).unwrap();
    drafts.keep(2, &draft("two")).unwrap();
    drafts.keep(1, &draft("one more")).unwrap();
    fs::write(place.join("3.json"), "{ half").unwrap();
    let found = Drafts::open(place.clone()).unwrap().all().unwrap();
    assert_eq!(found, [(1, draft("one more")), (2, draft("two"))]);
    let mode = |path: &Path| fs::metadata(path).unwrap().mode() & 0o777;
    assert_eq!((mode(&place), mode(&place.join("1.json"))), (0o700, 0o600));
    assert_eq!(drafts.next().unwrap(), 4);
    drafts.forget(1).unwrap();
    drafts.forget(1).unwrap();
    assert_eq!(drafts.all().unwrap().len(), 1);
    assert!(place.join("3.json").exists());
}
