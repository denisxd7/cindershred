//! The shredding engine. No UI code lives here.

use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::platform;

/// Write size per system call. A multiple of both 4096 (unbuffered I/O) and
/// 3 (Gutmann's three-byte patterns stay in phase across chunks).
const CHUNK: usize = 3 * 1024 * 1024;
const SECTOR: u64 = 4096;
/// Files below this size are shredded in parallel; bigger ones one at a time
/// so a hard drive is not forced to seek between them.
const LARGE: u64 = 1024 * 1024;
const SMALL_FILE_WORKERS: usize = 8;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Method {
    Zeros,
    Random,
    Dod3,
    Dod7,
    Gutmann,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pass {
    Byte(u8),
    Triple([u8; 3]),
    Random,
}

impl Method {
    pub const ALL: [Method; 5] = [
        Method::Zeros,
        Method::Random,
        Method::Dod3,
        Method::Dod7,
        Method::Gutmann,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Method::Zeros => "All 0's (fast)",
            Method::Random => "Random data",
            Method::Dod3 => "DOD 3 pass (strong)",
            Method::Dod7 => "DOD 7 pass (very strong)",
            Method::Gutmann => "Gutmann 35 pass (overkill)",
        }
    }

    pub fn passes(self) -> Vec<Pass> {
        use Pass::{Byte, Random, Triple};
        match self {
            Method::Zeros => vec![Byte(0)],
            Method::Random => vec![Random],
            Method::Dod3 => vec![Byte(0x00), Byte(0xFF), Random],
            Method::Dod7 => vec![
                Byte(0x00),
                Byte(0xFF),
                Random,
                Random,
                Byte(0x00),
                Byte(0xFF),
                Random,
            ],
            Method::Gutmann => {
                let rotations = [[0x92, 0x49, 0x24], [0x49, 0x24, 0x92], [0x24, 0x92, 0x49]];
                let mut p = vec![Random; 4];
                p.extend([Byte(0x55), Byte(0xAA)]);
                p.extend(rotations.map(Triple));
                p.extend((0..16u8).map(|n| Byte(n * 0x11)));
                p.extend(rotations.map(Triple));
                p.extend([[0x6D, 0xB6, 0xDB], [0xB6, 0xDB, 0x6D], [0xDB, 0x6D, 0xB6]].map(Triple));
                p.extend([Random; 4]);
                p
            }
        }
    }
}

// ---------------------------------------------------------------- random data

/// Several xoshiro256++ generators side by side, which the compiler turns into
/// vector instructions. The data only has to be unrelated to the old contents,
/// so speed matters more than secrecy.
struct Rng {
    s: [[u64; LANES]; 4],
}

const LANES: usize = 8;

impl Rng {
    fn new() -> Self {
        let mut seed = [0u8; LANES * 32];
        getrandom::fill(&mut seed).expect("the operating system has no random source");
        let mut s = [[0u64; LANES]; 4];
        for (i, word) in seed.chunks_exact(8).enumerate() {
            s[i / LANES][i % LANES] = u64::from_le_bytes(word.try_into().unwrap());
        }
        Rng { s }
    }

    fn fill(&mut self, buf: &mut [u8]) {
        // Working on a local copy lets the state stay in registers.
        let mut s = self.s;
        for block in buf.chunks_mut(LANES * 8) {
            let mut out = [0u64; LANES];
            for l in 0..LANES {
                out[l] = s[0][l]
                    .wrapping_add(s[3][l])
                    .rotate_left(23)
                    .wrapping_add(s[0][l]);
                let t = s[1][l] << 17;
                s[2][l] ^= s[0][l];
                s[3][l] ^= s[1][l];
                s[1][l] ^= s[2][l];
                s[0][l] ^= s[3][l];
                s[2][l] ^= t;
                s[3][l] = s[3][l].rotate_left(45);
            }
            let mut bytes = [0u8; LANES * 8];
            for (dst, w) in bytes.chunks_exact_mut(8).zip(out) {
                dst.copy_from_slice(&w.to_le_bytes());
            }
            block.copy_from_slice(&bytes[..block.len()]);
        }
        self.s = s;
    }

    fn name(&mut self, len: usize) -> String {
        const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
        let mut raw = vec![0u8; len];
        self.fill(&mut raw);
        raw.iter()
            .map(|b| CHARS[*b as usize % CHARS.len()] as char)
            .collect()
    }
}

// --------------------------------------------------------------------- buffer

#[derive(Clone, Copy)]
#[repr(C, align(4096))]
struct Block([u8; SECTOR as usize]);

struct Buffer(Vec<Block>);

impl Buffer {
    fn new() -> Self {
        Buffer(vec![Block([0; SECTOR as usize]); CHUNK / SECTOR as usize])
    }

    fn bytes(&mut self) -> &mut [u8] {
        // SAFETY: Block is a plain byte array whose size equals its alignment,
        // so the vector is one contiguous, padding-free run of bytes.
        unsafe { std::slice::from_raw_parts_mut(self.0.as_mut_ptr().cast::<u8>(), CHUNK) }
    }
}

// ------------------------------------------------------------------- progress

#[derive(Default)]
pub struct Progress {
    pub bytes_done: AtomicU64,
    pub bytes_total: AtomicU64,
    pub files_done: AtomicUsize,
    pub files_total: AtomicUsize,
    pub cancel: AtomicBool,
    pub current: Mutex<String>,
}

#[derive(Default)]
pub struct Report {
    pub shredded: usize,
    pub failed: Vec<(PathBuf, String)>,
    pub warnings: Vec<(PathBuf, String)>,
    pub cancelled: bool,
    pub elapsed: Duration,
}

// ------------------------------------------------------------------- planning

#[derive(Default)]
pub struct Tree {
    pub files: Vec<(PathBuf, u64)>,
    /// Symlinks and junctions. Only the link is removed, never its target.
    pub links: Vec<PathBuf>,
    /// Parents always come before their children.
    pub dirs: Vec<PathBuf>,
    pub errors: Vec<(PathBuf, String)>,
}

impl Tree {
    pub fn size(&self) -> u64 {
        self.files.iter().map(|f| f.1).sum()
    }
}

/// Walks the given paths without ever following a link.
pub fn scan(roots: &[PathBuf]) -> Tree {
    let mut tree = Tree::default();
    let mut seen = HashSet::new();
    let mut stack: Vec<PathBuf> = roots.iter().rev().cloned().collect();
    while let Some(path) = stack.pop() {
        if !seen.insert(path.clone()) {
            continue;
        }
        let meta = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(e) => {
                tree.errors.push((path, e.to_string()));
                continue;
            }
        };
        if meta.file_type().is_symlink() {
            tree.links.push(path);
        } else if meta.is_dir() {
            match fs::read_dir(&path) {
                Ok(entries) => {
                    for entry in entries {
                        match entry {
                            Ok(e) => stack.push(e.path()),
                            Err(e) => tree.errors.push((path.clone(), e.to_string())),
                        }
                    }
                    tree.dirs.push(path);
                }
                Err(e) => tree.errors.push((path, e.to_string())),
            }
        } else if meta.is_file() {
            tree.files.push((path, meta.len()));
        } else {
            tree.errors.push((path, "Not a regular file".into()));
        }
    }
    // Selecting both a folder and something inside it can reorder parents.
    tree.dirs.sort_by_key(|d| d.components().count());
    tree
}

/// Returns why a path must not be shredded, if it is a system location.
pub fn protected_reason(path: &Path) -> Option<&'static str> {
    // A link is only unlinked, so where it points does not matter.
    if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return None;
    }
    let full = platform::comparable(path);
    if full.parent().is_none() {
        return Some("Whole drives can't be shredded");
    }
    for dir in platform::system_trees() {
        let dir = platform::comparable(&dir);
        if full.starts_with(&dir) || dir.starts_with(&full) {
            return Some("This is part of Windows or your installed programs");
        }
    }
    for dir in platform::keep_dirs() {
        if platform::comparable(&dir).starts_with(&full) {
            return Some("This folder holds your whole user profile or app data");
        }
    }
    None
}

// ------------------------------------------------------------------ shredding

enum Failure {
    Cancelled,
    Error(String),
}

impl From<io::Error> for Failure {
    fn from(e: io::Error) -> Self {
        Failure::Error(e.to_string())
    }
}

fn write_length(len: u64) -> u64 {
    // Round up to cover the slack after the last byte. Very small files may
    // live inside the NTFS file table, and growing them would move them out,
    // leaving the original bytes behind.
    if len >= SECTOR {
        len.next_multiple_of(SECTOR)
    } else {
        len
    }
}

fn overwrite(
    file: &mut File,
    len: u64,
    passes: &[Pass],
    buf: &mut Buffer,
    rng: &mut Rng,
    progress: &Progress,
) -> Result<(), Failure> {
    let total = write_length(len);
    if total == 0 {
        return Ok(());
    }
    for pass in passes {
        let buf = buf.bytes();
        let used = (total.min(CHUNK as u64)) as usize;
        match *pass {
            Pass::Byte(b) => buf[..used].fill(b),
            Pass::Triple(t) => buf[..used]
                .iter_mut()
                .enumerate()
                .for_each(|(i, x)| *x = t[i % 3]),
            Pass::Random => {}
        }
        file.seek(SeekFrom::Start(0))?;
        let mut left = total;
        while left > 0 {
            if progress.cancel.load(Relaxed) {
                return Err(Failure::Cancelled);
            }
            let n = left.min(CHUNK as u64) as usize;
            if *pass == Pass::Random {
                rng.fill(&mut buf[..n]);
            }
            file.write_all(&buf[..n])?;
            left -= n as u64;
            progress.bytes_done.fetch_add(n as u64, Relaxed);
        }
        // Without this, the next pass would just replace this one in the cache
        // and only the final pass would ever reach the disk.
        file.sync_data()?;
    }
    Ok(())
}

/// Renames to a random name that is not in use and returns the new path.
fn scramble_name(path: &Path, rng: &mut Rng) -> PathBuf {
    let mut current = path.to_path_buf();
    let len = path
        .file_name()
        .map_or(12, |n| n.to_string_lossy().chars().count())
        .clamp(12, 64);
    for _ in 0..3 {
        let next = current.with_file_name(rng.name(len));
        if fs::symlink_metadata(&next).is_ok() || fs::rename(&current, &next).is_err() {
            break;
        }
        current = next;
    }
    current
}

/// Overwrites, empties, renames and deletes one file.
fn shred_file(
    path: &Path,
    passes: &[Pass],
    buf: &mut Buffer,
    rng: &mut Rng,
    progress: &Progress,
) -> Result<Option<&'static str>, Failure> {
    let info = platform::inspect(path)?;
    if info.links > 1 {
        return Err(Failure::Error(
            "Has hard links: overwriting it would also destroy the other copies. Left untouched."
                .into(),
        ));
    }
    if info.online_only {
        return Err(Failure::Error(
            "Online-only cloud file. Download it first, and delete the cloud copy too.".into(),
        ));
    }

    let was_readonly = platform::make_writable(path)?;
    let unbuffered = info.len >= LARGE;
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    platform::configure(&mut options, &info, unbuffered);
    let mut file = match options.open(path) {
        Ok(f) => f,
        Err(e) => {
            if was_readonly {
                platform::make_readonly(path);
            }
            return Err(Failure::Error(platform::explain(&e)));
        }
    };
    // Guard against the path being swapped between the check and the open.
    platform::verify(&file, &info)?;
    let len = file.metadata()?.len();

    overwrite(&mut file, len, passes, buf, rng, progress)?;
    file.set_len(0)?;
    file.sync_all()?;
    drop(file);

    let renamed = scramble_name(path, rng);
    fs::remove_file(&renamed).map_err(|e| {
        Failure::Error(format!(
            "Contents destroyed, but it could not be deleted (now {}): {e}",
            renamed.display()
        ))
    })?;
    Ok(info.warning)
}

/// Shreds everything under `roots`. Blocks until finished or cancelled.
pub fn run(roots: &[PathBuf], method: Method, progress: &Progress) -> Report {
    let started = Instant::now();
    let report = Mutex::new(Report::default());

    let mut allowed = Vec::new();
    for root in roots {
        match protected_reason(root) {
            Some(why) => report
                .lock()
                .unwrap()
                .failed
                .push((root.clone(), why.into())),
            None => allowed.push(root.clone()),
        }
    }

    *progress.current.lock().unwrap() = "Scanning…".into();
    let tree = scan(&allowed);
    report.lock().unwrap().failed.extend(tree.errors);

    let passes = method.passes();
    let bytes: u64 = tree.files.iter().map(|f| write_length(f.1)).sum();
    progress
        .bytes_total
        .store(bytes * passes.len() as u64, Relaxed);
    progress.files_total.store(tree.files.len(), Relaxed);

    let (small, large): (Vec<_>, Vec<_>) = tree.files.iter().partition(|f| f.1 < LARGE);

    let work = |queue: &[&(PathBuf, u64)], next: &AtomicUsize| {
        let mut buf = Buffer::new();
        let mut rng = Rng::new();
        while !progress.cancel.load(Relaxed) {
            let Some((path, _)) = queue.get(next.fetch_add(1, Relaxed)) else {
                break;
            };
            *progress.current.lock().unwrap() = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            match shred_file(path, &passes, &mut buf, &mut rng, progress) {
                Ok(warning) => {
                    let mut r = report.lock().unwrap();
                    r.shredded += 1;
                    if let Some(w) = warning {
                        r.warnings.push((path.clone(), w.into()));
                    }
                }
                Err(Failure::Cancelled) => report.lock().unwrap().failed.push((
                    path.clone(),
                    "Cancelled part-way: contents are partly overwritten".into(),
                )),
                Err(Failure::Error(e)) => report.lock().unwrap().failed.push((path.clone(), e)),
            }
            progress.files_done.fetch_add(1, Relaxed);
        }
    };

    let next_small = AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..SMALL_FILE_WORKERS.min(small.len()) {
            s.spawn(|| work(&small, &next_small));
        }
    });
    work(&large, &AtomicUsize::new(0));

    let mut report = report.into_inner().unwrap();
    report.cancelled = progress.cancel.load(Relaxed);

    if !report.cancelled {
        let mut rng = Rng::new();
        for link in &tree.links {
            if let Err(e) = platform::remove_link(link) {
                report.failed.push((link.clone(), e.to_string()));
            }
        }
        // Deepest first. A folder that still holds something is left alone.
        for dir in tree.dirs.iter().rev() {
            let empty = fs::read_dir(dir).is_ok_and(|mut d| d.next().is_none());
            if !empty {
                // Say so, unless a failure inside it already explains why.
                if !report.failed.iter().any(|(p, _)| p.starts_with(dir)) {
                    let why = "Folder is not empty, so it was left in place";
                    report.failed.push((dir.clone(), why.into()));
                }
                continue;
            }
            let _ = platform::make_writable(dir);
            let renamed = scramble_name(dir, &mut rng);
            if let Err(e) = fs::remove_dir(&renamed) {
                report.failed.push((renamed, e.to_string()));
            }
        }
    }

    report.elapsed = started.elapsed();
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make(dir: &Path, name: &str, len: usize) -> PathBuf {
        let p = dir.join(name);
        fs::write(&p, vec![b'S'; len]).unwrap();
        p
    }

    #[test]
    fn pass_counts() {
        let counts: Vec<_> = Method::ALL.iter().map(|m| m.passes().len()).collect();
        assert_eq!(counts, [1, 1, 3, 7, 35]);
    }

    #[test]
    fn overwrite_replaces_every_byte_and_covers_slack() {
        for len in [1usize, 700, 4096, 5000, CHUNK + 17] {
            for pass in [Pass::Byte(0), Pass::Triple([1, 2, 3]), Pass::Random] {
                let dir = tempfile::tempdir().unwrap();
                let p = make(dir.path(), "f", len);
                let mut f = OpenOptions::new().write(true).open(&p).unwrap();
                let progress = Progress::default();
                assert!(overwrite(
                    &mut f,
                    len as u64,
                    &[pass],
                    &mut Buffer::new(),
                    &mut Rng::new(),
                    &progress
                )
                .is_ok());
                let data = fs::read(&p).unwrap();
                assert_eq!(data.len() as u64, write_length(len as u64));
                match pass {
                    Pass::Byte(b) => assert!(data.iter().all(|x| *x == b)),
                    Pass::Triple(t) => {
                        assert!(data.iter().enumerate().all(|(i, x)| *x == t[i % 3]))
                    }
                    Pass::Random if len > 64 => {
                        let old = data.iter().filter(|x| **x == b'S').count();
                        assert!(old < data.len() / 50);
                    }
                    Pass::Random => {}
                }
            }
        }
    }

    #[test]
    fn shreds_a_whole_folder_with_every_method() {
        for method in Method::ALL {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().join("victim");
            fs::create_dir_all(root.join("a/b")).unwrap();
            make(&root, "empty", 0);
            make(&root.join("a"), "small", 10);
            make(&root.join("a/b"), "big", LARGE as usize + 5);
            let progress = Progress::default();
            let report = run(std::slice::from_ref(&root), method, &progress);
            assert!(report.failed.is_empty(), "{:?}", report.failed);
            assert_eq!(report.shredded, 3);
            assert!(!root.exists());
            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
            assert_eq!(
                progress.bytes_done.load(Relaxed),
                progress.bytes_total.load(Relaxed)
            );
        }
    }

    #[test]
    fn overlapping_selection_counts_each_file_once() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("r");
        fs::create_dir(&root).unwrap();
        let f = make(&root, "f", 10);
        let report = run(
            &[f, root.clone(), root.clone()],
            Method::Zeros,
            &Progress::default(),
        );
        assert!(report.failed.is_empty(), "{:?}", report.failed);
        assert_eq!(report.shredded, 1);
        assert!(!root.exists());
    }

    #[test]
    fn cancel_deletes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let f = make(dir.path(), "f", 100);
        let progress = Progress::default();
        progress.cancel.store(true, Relaxed);
        let report = run(std::slice::from_ref(&f), Method::Random, &progress);
        assert!(report.cancelled);
        assert_eq!(fs::read(&f).unwrap(), vec![b'S'; 100]);
    }

    #[cfg(unix)]
    #[test]
    fn links_are_removed_but_targets_survive() {
        let dir = tempfile::tempdir().unwrap();
        let keep = dir.path().join("keep");
        fs::create_dir(&keep).unwrap();
        let safe = make(&keep, "safe", 100);
        let root = dir.path().join("r");
        fs::create_dir(&root).unwrap();
        std::os::unix::fs::symlink(&keep, root.join("dirlink")).unwrap();
        std::os::unix::fs::symlink(&safe, root.join("filelink")).unwrap();
        let report = run(
            std::slice::from_ref(&root),
            Method::Random,
            &Progress::default(),
        );
        assert!(report.failed.is_empty(), "{:?}", report.failed);
        assert!(!root.exists());
        assert_eq!(fs::read(&safe).unwrap(), vec![b'S'; 100]);
    }

    #[cfg(unix)]
    #[test]
    fn hard_linked_files_are_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let a = make(dir.path(), "a", 100);
        let b = dir.path().join("b");
        fs::hard_link(&a, &b).unwrap();
        let report = run(
            std::slice::from_ref(&a),
            Method::Random,
            &Progress::default(),
        );
        assert_eq!(report.failed.len(), 1);
        assert_eq!(fs::read(&b).unwrap(), vec![b'S'; 100]);
    }

    #[test]
    fn drive_root_is_protected() {
        let root = if cfg!(windows) { "C:\\" } else { "/" };
        assert!(protected_reason(Path::new(root)).is_some());
    }

    #[test]
    #[ignore = "benchmark: cargo test --release -- --ignored --nocapture"]
    fn bench_random_generator() {
        let mut rng = Rng::new();
        let mut buf = Buffer::new();
        let t = Instant::now();
        for _ in 0..1000 {
            rng.fill(buf.bytes());
            std::hint::black_box(buf.bytes());
        }
        println!(
            "random data: {:.1} GB/s",
            (1000 * CHUNK) as f64 / 1e9 / t.elapsed().as_secs_f64()
        );
    }
}
