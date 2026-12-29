//! There is one breadedit for each desktop. Another one hands over its files
//! and is done.

use std::{
    env,
    ffi::OsString,
    io::{Read, Write},
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        net::{UnixListener, UnixStream},
    },
    path::PathBuf,
    time::Duration,
};

fn place() -> Option<PathBuf> {
    let folder = PathBuf::from(env::var_os("XDG_RUNTIME_DIR")?);
    let mut name = OsString::from("breadedit-");
    name.push(env::var_os("WAYLAND_DISPLAY")?);
    name.push(".sock");
    Some(folder.join(name))
}

/// Returns whether there was one to take them.
pub fn hand_over(paths: &[PathBuf]) -> bool {
    let give = || {
        let mut stream = UnixStream::connect(place()?).ok()?;
        stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
        let all: Vec<&[u8]> = paths.iter().map(|p| p.as_os_str().as_bytes()).collect();
        stream.write_all(&all.join(&0)).ok()?;
        stream.shutdown(std::net::Shutdown::Write).ok()?;
        let mut said = [0];
        stream.read_exact(&mut said).ok()
    };
    give().is_some()
}

/// Call only by the one that has the lock, since it takes the place of an old
/// socket.
pub fn listen(open: impl Fn(Vec<PathBuf>) + Send + 'static) {
    let Some(place) = place() else { return };
    let _ = std::fs::remove_file(&place);
    let Ok(listener) = UnixListener::bind(place) else {
        return;
    };
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut all = Vec::new();
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            if stream.read_to_end(&mut all).is_ok() {
                let paths = all.split(|b| *b == 0).filter(|p| !p.is_empty());
                open(paths.map(|p| OsString::from_vec(p.to_vec()).into()).collect());
                let _ = stream.write_all(&[1]);
            }
        }
    });
}
