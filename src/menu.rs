//! The Explorer right-click menu, stored under the current user's registry so
//! no administrator rights are needed.

use std::path::Path;

use crate::shred::Method;

pub const SUPPORTED: bool = cfg!(windows);

/// Covers both files and folders, including a selection that mixes them.
#[cfg_attr(not(windows), allow(dead_code))]
const ROOT: &str = r"Software\Classes\AllFilesystemObjects\shell\CinderShred";

#[cfg_attr(not(windows), allow(dead_code))]
pub struct Value {
    pub key: String,
    /// Empty means the key's default value.
    pub name: &'static str,
    pub data: String,
}

/// Every registry value that makes up the menu.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn values(exe: &Path) -> Vec<Value> {
    let value = |key: &str, name, data: &str| Value {
        key: key.to_owned(),
        name,
        data: data.to_owned(),
    };
    let mut out = vec![
        value(ROOT, "MUIVerb", "Shred with CinderShred"),
        // The first icon inside the .exe, shown next to the menu entry.
        value(ROOT, "Icon", &format!(r#""{}",0"#, exe.display())),
        // An empty SubCommands makes Explorer build a submenu from `shell`.
        value(ROOT, "SubCommands", ""),
        // Without this, the entry disappears above 15 selected items.
        value(ROOT, "MultiSelectModel", "Player"),
    ];
    for (i, method) in Method::ALL.into_iter().enumerate() {
        // Explorer sorts the submenu by key name, hence the number.
        let verb = format!(r"{ROOT}\shell\{}{}", i + 1, id(method));
        out.push(value(&verb, "MUIVerb", method.label()));
        out.push(value(&verb, "MultiSelectModel", "Player"));
        let command = format!(r#""{}" --shred {} "%1""#, exe.display(), id(method));
        out.push(value(&format!(r"{verb}\command"), "", &command));
    }
    out
}

/// The name of a method on the command line.
pub fn id(method: Method) -> &'static str {
    match method {
        Method::Zeros => "zeros",
        Method::Random => "random",
        Method::Dod3 => "dod3",
        Method::Dod7 => "dod7",
        Method::Gutmann => "gutmann",
    }
}

pub fn from_id(text: &str) -> Option<Method> {
    Method::ALL.into_iter().find(|m| id(*m) == text)
}

/// True only if the whole menu is present and points at this copy of the app.
#[cfg(windows)]
pub fn is_enabled() -> bool {
    use windows_registry::CURRENT_USER;
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    values(&exe).iter().all(|v| {
        CURRENT_USER
            .open(&v.key)
            .and_then(|k| k.get_string(v.name))
            .is_ok_and(|data| data == v.data)
    })
}

#[cfg(windows)]
fn text(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[cfg(windows)]
pub fn set_enabled(on: bool) -> Result<(), String> {
    use windows_registry::CURRENT_USER;
    // Start clean so nothing from an older copy is left behind.
    if CURRENT_USER.open(ROOT).is_ok() {
        CURRENT_USER.remove_tree(ROOT).map_err(text)?;
    }
    if on {
        let exe = std::env::current_exe().map_err(text)?;
        for v in values(&exe) {
            let key = CURRENT_USER.create(&v.key).map_err(text)?;
            key.set_string(v.name, &v.data).map_err(text)?;
        }
    }
    Ok(())
}

/// Removes the menu, then deletes the .exe once the app has closed. If the
/// menu can't be removed, the .exe is kept so you can try again.
#[cfg(windows)]
pub fn uninstall() -> Result<(), String> {
    set_enabled(false)?;
    // The right-click menu's working folder. It may not exist.
    let _ = std::fs::remove_dir_all(std::env::temp_dir().join(crate::handoff::FOLDER));
    self_replace::self_delete().map_err(|e| format!("the menu was removed, but not the .exe: {e}"))
}

#[cfg(not(windows))]
pub fn uninstall() -> Result<(), String> {
    Err("Uninstall is only available on Windows".into())
}

#[cfg(not(windows))]
pub fn is_enabled() -> bool {
    false
}

#[cfg(not(windows))]
pub fn set_enabled(_on: bool) -> Result<(), String> {
    Err("The right-click menu is only available on Windows".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_method_gets_a_quoted_command_in_menu_order() {
        let all = values(Path::new(r"C:\My Tools\cindershred.exe"));
        let commands: Vec<_> = all.iter().filter(|v| v.key.ends_with("command")).collect();
        assert_eq!(commands.len(), 5);
        assert_eq!(
            commands[1].data,
            r#""C:\My Tools\cindershred.exe" --shred random "%1""#
        );
        let keys: Vec<_> = commands.iter().map(|v| &v.key).collect();
        assert!(keys.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn method_ids_round_trip() {
        for method in Method::ALL {
            assert_eq!(from_id(id(method)), Some(method));
        }
        assert_eq!(from_id("--help"), None);
    }
}
