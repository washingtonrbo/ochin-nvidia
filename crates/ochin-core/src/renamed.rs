//! What a PC keeps from before the project was renamed: until v2026.12.01 the program was
//! `victory.exe`, its settings began `VICTORY_` and its folder was `%LOCALAPPDATA%\victory`.
//! [`carry_over`] runs once at the very start so a player's settings, saves and shader cache
//! are found under the new names, and so scripts that still set the old names keep working.

use std::path::{Path, PathBuf};

const OLD_PREFIX: &str = "VICTORY_";
const NEW_PREFIX: &str = "OCHIN_";
const OLD_NAME: &str = "victory";
const NEW_NAME: &str = "darner";

/// `text` (a settings file) with every line that sets an old name setting the new one.
pub fn new_names(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 64);
    for line in text.split_inclusive('\n') {
        let indent = line.len() - line.trim_start().len();
        match line[indent..].strip_prefix(OLD_PREFIX) {
            Some(rest) => {
                out.push_str(&line[..indent]);
                out.push_str(NEW_PREFIX);
                out.push_str(rest);
            }
            None => out.push_str(line),
        }
    }
    out
}

/// The old names of this start, given their new ones:
/// - every `VICTORY_X` in the environment is also `OCHIN_X`, unless that is set;
/// - `%LOCALAPPDATA%\victory` becomes `%LOCALAPPDATA%\darner` (moved whole, never copied, and
///   the old name is left as a link to it so an older exe still finds its files); when the
///   folder cannot be moved, the new name is made a link to the old folder instead;
/// - `victory-settings.txt` is copied to `ochin-settings.txt` with its names changed (the
///   old file stays for an older exe).
///
/// Call before any other thread is started and before anything reads a setting.
pub fn carry_over() {
    carry_over_with(true);
}

/// [`carry_over`], with the folder move only when `move_folder` (codeberg #171: `--help` and
/// `--version` moved `%LOCALAPPDATA%\victory` before the arguments were read). The old
/// `VICTORY_` names are copied either way.
pub fn carry_over_with(move_folder: bool) {
    let old: Vec<(String, std::ffi::OsString)> = std::env::vars_os()
        .filter_map(|(k, v)| {
            let rest = k.to_str()?.strip_prefix(OLD_PREFIX)?.to_owned();
            Some((format!("{NEW_PREFIX}{rest}"), v))
        })
        .collect();
    for (name, value) in old {
        if std::env::var_os(&name).is_none() {
            // SAFETY: called before any other thread is started.
            unsafe { std::env::set_var(name, value) };
        }
    }
    let home = match crate::config::home_override() {
        Some(home) => home,
        None => {
            let Some(base) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) else { return };
            if !move_folder {
                return;
            }
            move_home(&base.join(OLD_NAME), &base.join(NEW_NAME));
            base.join(NEW_NAME)
        }
    };
    carry_settings(&home);
}

fn move_home(old: &Path, new: &Path) {
    if new.exists() || !old.is_dir() {
        return;
    }
    if std::fs::rename(old, new).is_ok() {
        link(old, new);
    } else {
        link(new, old);
    }
}

/// `at` made a folder link (a junction, which needs no rights) to `to`. Best effort.
fn link(at: &Path, to: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let _ = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(at)
            .arg(to)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .status();
    }
    #[cfg(not(windows))]
    let _ = (at, to);
}

fn carry_settings(home: &Path) {
    let old = home.join(format!("{OLD_NAME}-settings.txt"));
    let new = home.join(format!("{NEW_NAME}-settings.txt"));
    if new.exists() {
        return;
    }
    if let Ok(text) = std::fs::read_to_string(&old) {
        let _ = std::fs::write(&new, new_names(&text));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_setting_names_become_the_new_ones() {
        let text = "VICTORY_MENU_RES=1440\r\n  VICTORY_TEX_PARK=1\n# VICTORY_NOTE\nOTHER=VICTORY_X\nOCHIN_A=2";
        assert_eq!(
            new_names(text),
            "OCHIN_MENU_RES=1440\r\n  OCHIN_TEX_PARK=1\n# VICTORY_NOTE\nOTHER=VICTORY_X\nOCHIN_A=2"
        );
    }

    #[test]
    fn an_old_settings_file_is_copied_once_and_kept() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("victory-settings.txt");
        let new = dir.path().join("ochin-settings.txt");
        std::fs::write(&old, "VICTORY_MENU_RES=4k\n").unwrap();
        carry_settings(dir.path());
        assert_eq!(std::fs::read_to_string(&new).unwrap(), "OCHIN_MENU_RES=4k\n");
        assert!(old.is_file());
        std::fs::write(&new, "OCHIN_MENU_RES=1440\n").unwrap();
        carry_settings(dir.path());
        assert_eq!(std::fs::read_to_string(&new).unwrap(), "OCHIN_MENU_RES=1440\n");
    }

    #[test]
    fn the_old_folder_is_moved_whole_and_only_when_there_is_no_new_one() {
        let dir = tempfile::tempdir().unwrap();
        let (old, new) = (dir.path().join("victory"), dir.path().join("ochin-nvidia"));
        std::fs::create_dir_all(old.join("data")).unwrap();
        std::fs::write(old.join("data").join("save"), b"1").unwrap();
        move_home(&old, &new);
        assert_eq!(std::fs::read(new.join("data").join("save")).unwrap(), b"1");
        // A second start changes nothing.
        move_home(&old, &new);
        assert_eq!(std::fs::read(new.join("data").join("save")).unwrap(), b"1");
    }
}
