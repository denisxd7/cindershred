//! Explorer starts one copy of the app for every selected item. The copies
//! meet in a temporary folder: whichever locks it shows the window, and the
//! others leave their path there and exit.

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime};

/// The folder in the temp directory where the copies meet.
pub const FOLDER: &str = "CinderShred-requests";

/// A request older than this was left by a run that crashed. It must never be
/// picked up later, because it would add files nobody just selected.
const STALE: Duration = Duration::from_secs(30);
const GIVE_UP: Duration = Duration::from_secs(20);

/// Held by the one process that is collecting the selection.
pub struct Inbox {
    dir: PathBuf,
    _lock: File,
}

/// Hands `paths` over for shredding with one method.
///
/// Returns the inbox if this process should show the window, or None once
/// another process has taken the paths.
pub fn submit(base: &Path, method: &str, paths: &[PathBuf]) -> io::Result<Option<Inbox>> {
    let dir = base.join(method);
    fs::create_dir_all(&dir)?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join("lock"))?;

    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let name = format!("{}-{nanos}", std::process::id());
    let draft = dir.join(format!("{name}.tmp"));
    let mine = dir.join(format!("{name}.req"));
    File::create(&draft)?.write_all(&encode(paths))?;
    // Renaming makes the request appear complete or not at all.
    fs::rename(&draft, &mine)?;

    let started = Instant::now();
    loop {
        // An error here can just mean the file is being removed, so wait.
        if matches!(mine.try_exists(), Ok(false)) {
            return Ok(None);
        }
        if lock.try_lock().is_ok() {
            // It may have been collected just before the lock came free.
            let waiting = mine.try_exists()?;
            return Ok(waiting.then_some(Inbox { dir, _lock: lock }));
        }
        if started.elapsed() > GIVE_UP {
            wipe(&mine)?;
            return Err(io::Error::other("Another CinderShred window did not respond"));
        }
        sleep(Duration::from_millis(30));
    }
}

impl Inbox {
    /// Removes and returns every path waiting to be collected.
    pub fn take(&self) -> Vec<PathBuf> {
        let mut found = Vec::new();
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return found;
        };
        for file in entries.flatten().map(|e| e.path()) {
            if file.extension().is_none_or(|x| x != "req") {
                continue;
            }
            // Renaming claims the request, so it can only be used once.
            let claimed = file.with_extension("taken");
            if fs::rename(&file, &claimed).is_err() {
                continue;
            }
            let fresh = fs::metadata(&claimed)
                .and_then(|m| m.modified())
                .is_ok_and(|t| t.elapsed().map_or(true, |age| age < STALE));
            let data = fs::read(&claimed);
            let _ = wipe(&claimed);
            if let (true, Ok(data)) = (fresh, data) {
                found.extend(decode(&data));
            }
        }
        found.sort();
        found
    }
}

/// Blanks a request before deleting it so file names do not linger on disk.
fn wipe(file: &Path) -> io::Result<()> {
    if let Ok(meta) = fs::metadata(file) {
        if let Ok(mut f) = OpenOptions::new().write(true).open(file) {
            let _ = f.write_all(&vec![0; meta.len() as usize]);
            let _ = f.sync_data();
        }
    }
    fs::remove_file(file)
}

// Paths are stored exactly, including names that are not valid Unicode.
// Each one ends with a zero unit.

#[cfg(windows)]
fn encode(paths: &[PathBuf]) -> Vec<u8> {
    use std::os::windows::ffi::OsStrExt;
    paths
        .iter()
        .flat_map(|p| p.as_os_str().encode_wide().chain([0]))
        .flat_map(u16::to_le_bytes)
        .collect()
}

#[cfg(windows)]
fn decode(data: &[u8]) -> Vec<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    let wide: Vec<u16> = data
        .chunks_exact(2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .collect();
    wide.split_inclusive(|c| *c == 0)
        // A path without its ending was cut short: never act on it.
        .filter_map(|part| part.strip_suffix(&[0]))
        .filter(|part| !part.is_empty())
        .map(|part| OsString::from_wide(part).into())
        .collect()
}

#[cfg(unix)]
fn encode(paths: &[PathBuf]) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    paths
        .iter()
        .flat_map(|p| p.as_os_str().as_bytes().iter().copied().chain([0]))
        .collect()
}

#[cfg(unix)]
fn decode(data: &[u8]) -> Vec<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    data.split_inclusive(|c| *c == 0)
        // A path without its ending was cut short: never act on it.
        .filter_map(|part| part.strip_suffix(&[0]))
        .filter(|part| !part.is_empty())
        .map(|part| OsString::from_vec(part.to_vec()).into())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    #[test]
    fn many_senders_end_up_with_one_collector() {
        let base = tempfile::tempdir().unwrap();
        let (tx, rx) = channel();
        std::thread::scope(|s| {
            for i in 0..40 {
                let (tx, base) = (tx.clone(), base.path());
                s.spawn(move || {
                    let path = PathBuf::from(format!("/some folder/file {i}"));
                    if let Some(inbox) = submit(base, "random", &[path]).unwrap() {
                        tx.send(inbox).unwrap();
                    }
                });
            }
            let inbox = rx.recv().unwrap();
            let mut got = Vec::new();
            while got.len() < 40 {
                got.extend(inbox.take());
                sleep(Duration::from_millis(5));
            }
            got.sort();
            got.dedup();
            assert_eq!(got.len(), 40);
        });
        assert!(rx.try_recv().is_err(), "a second window would have opened");
    }

    #[test]
    fn methods_do_not_mix() {
        let base = tempfile::tempdir().unwrap();
        let a = submit(base.path(), "zeros", &["/a".into()])
            .unwrap()
            .unwrap();
        let b = submit(base.path(), "dod3", &["/b".into()])
            .unwrap()
            .unwrap();
        assert_eq!(a.take(), [PathBuf::from("/a")]);
        assert_eq!(b.take(), [PathBuf::from("/b")]);
    }

    #[test]
    fn leftovers_from_a_crash_are_discarded() {
        let base = tempfile::tempdir().unwrap();
        let dir = base.path().join("random");
        fs::create_dir_all(&dir).unwrap();
        let old = dir.join("1-1.req");
        fs::write(&old, encode(&["/forgotten".into()])).unwrap();
        let past = SystemTime::now() - STALE * 2;
        File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(past)
            .unwrap();
        let inbox = submit(base.path(), "random", &["/wanted".into()])
            .unwrap()
            .unwrap();
        assert_eq!(inbox.take(), [PathBuf::from("/wanted")]);
        assert!(!old.exists());
    }

    #[test]
    fn cut_off_paths_are_ignored() {
        let mut data = encode(&["/whole".into(), "/folder/file".into()]);
        data.truncate(data.len() - 6);
        assert_eq!(decode(&data), [PathBuf::from("/whole")]);
    }
}
