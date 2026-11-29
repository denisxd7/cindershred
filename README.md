<div align="center">

<img src="assets/icon.svg" alt="CinderShred icon" width="128" height="128">

# CinderShred

A small, fast and privacy-focused file shredder for Windows.

[Download](../../releases/latest) | [How to use](#how-to-use) | [Privacy](#privacy) | [Build it yourself](#build-it-yourself)

</div>

> **Warning:** shredding can't be undone. Check the file list before you confirm, and try it on test files first.

## Features

- Shred files and folders, including by drag and drop
- Five methods: all zeros, random data, DOD 3 pass, DOD 7 pass and Gutmann 35 pass
- Optional right-click menu with icon, no administrator rights needed to add it
- Follows the Windows light or dark setting
- Refuses whole drives and key system and profile folders
- No telemetry, accounts or update checks
- Built-in uninstall button

## Download

1. Get `cindershred.exe` from the [latest release](../../releases/latest).
2. Put it in a folder where it will stay.
3. Run it. There is no installer.

The `.exe` is not code-signed, so Windows SmartScreen may warn you. You can also [build it yourself](#build-it-yourself).

## How to use

Add files or folders with the buttons, by dragging them onto the window, or by dropping them onto the `.exe`.
Ctrl-click and Shift-click select several rows. Delete removes them from the list without deleting the files.
**Shred Files** asks once, then overwrites and deletes. **Cancel** stops a running job, or closes the app.

### Right-click menu

1. Open CinderShred and tick **Explorer right-click menu** (bottom right).
2. Right-click a file or folder, choose **Shred with CinderShred**, then a method.
   On Windows 11 it is under **Show more options** (or use Shift + right-click).
3. A window lists what was selected. Nothing is touched until you press **Shred**.

You can select up to 100 items at once. For more, pick the folder instead.
If you move the `.exe`, open it and tick the box again. Untick it to remove the menu.

### Uninstall

Press **Uninstall** (bottom right). It removes the right-click menu and the app's temporary folder, then deletes the `.exe`.
If you delete the `.exe` by hand, the menu stays behind, so untick the box first.

## Privacy

- No telemetry, analytics, accounts or update checks. The app's source has no networking code.
- The app saves no settings, logs or shredding history. Reports are kept in memory only.

What it does write:

| What | When | Removal |
| --- | --- | --- |
| Right-click menu registry key (`HKCU\Software\Classes\AllFilesystemObjects\shell\CinderShred`), which includes the path to the `.exe` | You tick the menu box | Untick the box, or press **Uninstall** |
| `%TEMP%\CinderShred-requests` | You use the right-click menu. Selected paths pass through short-lived files, which are overwritten and deleted when read. A crash can leave one behind. Empty lock files and folders remain. | **Uninstall** deletes the folder |
| Temporary helper program | You press **Uninstall** | It is set to delete itself |

### What CinderShred does not erase

Windows and other software keep their own records. These can include:

- The NTFS change journal and file system records, which can hold original file names
- Recent items, jump lists and folder history, including from the **Add File** and **Add Folder** dialogs
- Records that CinderShred was run, such as Prefetch and Explorer usage history
- Thumbnails, the search index, antivirus logs and crash reports
- Backups, restore points and cloud copies

CinderShred is not an anti-forensics tool and does not make its use invisible.

## Build it yourself

You need:

- Windows
- [Git](https://git-scm.com/download/win), or the source downloaded as a ZIP
- [Rust](https://rustup.rs) 1.95 or newer
- Visual Studio Build Tools with the **Desktop development with C++** workload and a Windows SDK
- An internet connection for the first build

Run:

```powershell
git clone https://github.com/denisxd7/cindershred.git
cd cindershred
cargo build --release
```

The app is at `target\release\cindershred.exe`. This build may contain local paths from your PC.

To run the tests:

```powershell
cargo test --release
```

## How it works

- Writes in 3 MB aligned blocks, unbuffered for files of 1 MB and up.
- Shreds small files 8 at a time and large files one after another.
- Flushes each pass to disk before the next one starts.

## Safety rules

- Links and junctions are removed, never followed.
- Files with hard links, files in use and online-only cloud files are skipped.
- Whole drives, Windows, Program Files and your profile folder are refused.
- A cancelled or failed file is not deleted, but may already be partly overwritten.

## Limitations

- **SSDs and USB flash drives** move data around internally, so overwriting a file does not guarantee the old blocks are gone. Extra passes do not fix this. Use full-disk encryption (BitLocker or VeraCrypt), turned on before sensitive files are written.
- NTFS alternate data streams are deleted with the file but not overwritten.
- Compressed, encrypted and sparse files may be written to new disk space (you get a warning).
- On a modern hard drive, one pass of random data is enough. The DOD and Gutmann options take much longer. The DOD options have no read-back check and are not a certification.

## License

[MIT](LICENSE)
