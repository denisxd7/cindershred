//! Everything that differs between operating systems. Windows is the real
//! target; the Unix half exists so the engine can be tested elsewhere.

pub struct Info {
    pub len: u64,
    /// Number of names pointing at the same data.
    pub links: u64,
    pub online_only: bool,
    /// Set when overwriting in place may not reach the original disk space.
    pub warning: Option<&'static str>,
    #[cfg(windows)]
    reparse: bool,
}

#[cfg(windows)]
mod imp {
    use super::Info;
    use std::fs::{self, File, OpenOptions};
    use std::io;
    use std::os::windows::fs::{FileTypeExt, OpenOptionsExt};
    use std::os::windows::io::AsRawHandle;
    use std::path::{Path, PathBuf};
    use windows_sys::Win32::Storage::FileSystem::*;

    fn handle_info(file: &File) -> io::Result<BY_HANDLE_FILE_INFORMATION> {
        // SAFETY: the handle is open for the lifetime of `file`, and the
        // struct is plain data that the call fills in.
        unsafe {
            let mut info: BY_HANDLE_FILE_INFORMATION = std::mem::zeroed();
            if GetFileInformationByHandle(file.as_raw_handle() as _, &mut info) == 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(info)
            }
        }
    }

    pub fn inspect(path: &Path) -> io::Result<Info> {
        // Access mode 0 reads attributes only and works on read-only files.
        let file = OpenOptions::new()
            .access_mode(0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        let i = handle_info(&file)?;
        let a = i.dwFileAttributes;
        let reparse = a & FILE_ATTRIBUTE_REPARSE_POINT != 0;
        let odd = FILE_ATTRIBUTE_COMPRESSED | FILE_ATTRIBUTE_ENCRYPTED | FILE_ATTRIBUTE_SPARSE_FILE;
        let warning = if a & odd != 0 {
            Some("Compressed, encrypted or sparse file: Windows may have written to new disk space")
        } else if reparse {
            Some("Cloud-synced or special file: other copies may exist")
        } else {
            None
        };
        Ok(Info {
            len: (u64::from(i.nFileSizeHigh) << 32) | u64::from(i.nFileSizeLow),
            links: u64::from(i.nNumberOfLinks),
            online_only: a & (FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS) != 0,
            warning,
            reparse,
        })
    }

    pub fn configure(options: &mut OpenOptions, info: &Info, unbuffered: bool) {
        let mut flags = FILE_FLAG_SEQUENTIAL_SCAN;
        if unbuffered {
            flags |= FILE_FLAG_NO_BUFFERING;
        }
        // Cloud-synced files must be opened through their filter driver.
        if !info.reparse {
            flags |= FILE_FLAG_OPEN_REPARSE_POINT;
        }
        // Share mode 0: fail rather than shred a file another program has open.
        options.share_mode(0).custom_flags(flags);
    }

    pub fn verify(file: &File, expected: &Info) -> io::Result<()> {
        let i = handle_info(file)?;
        let reparse = i.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0;
        if i.nNumberOfLinks > 1 || (reparse && !expected.reparse) {
            return Err(io::Error::other(
                "The file changed while it was being opened",
            ));
        }
        Ok(())
    }

    pub fn explain(e: &io::Error) -> String {
        match e.raw_os_error() {
            Some(32 | 33) => "In use by another program. Close it and try again.".into(),
            Some(5) => "Access denied. You may need to run CinderShred as administrator.".into(),
            _ => e.to_string(),
        }
    }

    /// Clears the read-only attribute. Returns whether it was set.
    #[allow(clippy::permissions_set_readonly_false)]
    pub fn make_writable(path: &Path) -> io::Result<bool> {
        let mut p = fs::symlink_metadata(path)?.permissions();
        if !p.readonly() {
            return Ok(false);
        }
        p.set_readonly(false);
        fs::set_permissions(path, p)?;
        Ok(true)
    }

    pub fn make_readonly(path: &Path) {
        if let Ok(m) = fs::symlink_metadata(path) {
            let mut p = m.permissions();
            p.set_readonly(true);
            let _ = fs::set_permissions(path, p);
        }
    }

    pub fn remove_link(path: &Path) -> io::Result<()> {
        if fs::symlink_metadata(path)?.file_type().is_symlink_dir() {
            fs::remove_dir(path)
        } else {
            fs::remove_file(path)
        }
    }

    pub fn comparable(path: &Path) -> PathBuf {
        let full = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let text = full.to_string_lossy().to_lowercase();
        PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(&text))
    }

    fn env_dirs(names: &[&str]) -> Vec<PathBuf> {
        names
            .iter()
            .filter_map(std::env::var_os)
            .map(PathBuf::from)
            .collect()
    }

    /// Nothing at, above or below these may be shredded.
    pub fn system_trees() -> Vec<PathBuf> {
        env_dirs(&[
            "SystemRoot",
            "ProgramFiles",
            "ProgramFiles(x86)",
            "ProgramW6432",
        ])
    }

    /// These and their parents are refused, but their contents are allowed.
    pub fn keep_dirs() -> Vec<PathBuf> {
        env_dirs(&["USERPROFILE", "APPDATA", "LOCALAPPDATA", "ProgramData"])
    }
}

#[cfg(unix)]
mod imp {
    use super::Info;
    use std::fs::{self, File, OpenOptions};
    use std::io;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
    use std::path::{Path, PathBuf};

    pub fn inspect(path: &Path) -> io::Result<Info> {
        let m = fs::symlink_metadata(path)?;
        if !m.is_file() {
            return Err(io::Error::other("Not a regular file"));
        }
        Ok(Info {
            len: m.len(),
            links: m.nlink(),
            online_only: false,
            warning: None,
        })
    }

    pub fn configure(options: &mut OpenOptions, _info: &Info, _unbuffered: bool) {
        options.custom_flags(libc::O_NOFOLLOW);
    }

    pub fn verify(file: &File, _expected: &Info) -> io::Result<()> {
        if file.metadata()?.nlink() > 1 {
            return Err(io::Error::other(
                "The file changed while it was being opened",
            ));
        }
        Ok(())
    }

    pub fn explain(e: &io::Error) -> String {
        e.to_string()
    }

    pub fn make_writable(path: &Path) -> io::Result<bool> {
        let mode = fs::symlink_metadata(path)?.permissions().mode();
        if mode & 0o200 != 0 {
            return Ok(false);
        }
        fs::set_permissions(path, fs::Permissions::from_mode(mode | 0o200))?;
        Ok(true)
    }

    pub fn make_readonly(path: &Path) {
        if let Ok(m) = fs::symlink_metadata(path) {
            let mode = m.permissions().mode() & !0o200;
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode));
        }
    }

    pub fn remove_link(path: &Path) -> io::Result<()> {
        fs::remove_file(path)
    }

    pub fn comparable(path: &Path) -> PathBuf {
        fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
    }

    pub fn system_trees() -> Vec<PathBuf> {
        ["/bin", "/boot", "/etc", "/lib", "/sbin", "/usr"]
            .map(PathBuf::from)
            .to_vec()
    }

    pub fn keep_dirs() -> Vec<PathBuf> {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .into_iter()
            .collect()
    }
}

pub use imp::*;
