//! Windows Explorer context-menu integration ("Transfer with HDM TurboCopy").
//!
//! Uses only per-user (HKCU) registry keys via `reg.exe` — no shell-extension DLL,
//! no kernel/driver, no admin rights, fully reversible.

const MENU_LABEL_DIR: &str = "HDM TurboCopy...";
const MENU_LABEL_PASTE: &str = "HDM TurboCopy: Dán vào đây";
const KEY_DIR: &str = r"Software\Classes\Directory\shell\HDMTurboCopy";
const KEY_BG: &str = r"Software\Classes\Directory\Background\shell\HDMTurboCopy";

/// Extracts the directory argument following `--turbocopy` from a CLI arg list.
pub fn parse_turbocopy_arg<I, S>(args: I) -> Option<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    parse_flag_arg(args, "--turbocopy")
}

/// Extracts the destination directory following `--turbocopy-paste` from a CLI arg list.
pub fn parse_turbocopy_paste_arg<I, S>(args: I) -> Option<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    parse_flag_arg(args, "--turbocopy-paste")
}

fn parse_flag_arg<I, S>(args: I, flag: &str) -> Option<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        if a.as_ref() == flag {
            let dir = it.next()?;
            let mut d = dir.as_ref().trim().trim_matches('"').to_string();
            if d.is_empty() {
                return None;
            }
            // Windows expands "%V" at a drive root to `"I:\"`, where `\"` escapes the quote
            // leaving `"I:"` after trimming. Normalize bare drive letters (`I:`) back to `I:\`.
            if d.len() == 2 && d.as_bytes()[0].is_ascii_alphabetic() && d.as_bytes()[1] == b':' {
                d.push('\\');
            }
            return Some(d);
        }
    }
    None
}

#[cfg(target_os = "windows")]
mod imp {
    use super::*;
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    fn reg(args: &[&str]) -> Result<std::process::Output, String> {
        Command::new("reg")
            .args(args)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| format!("Failed to run reg.exe: {}", e))
    }

    fn reg_ok(args: &[&str]) -> Result<(), String> {
        let out = reg(args)?;
        if out.status.success() {
            Ok(())
        } else {
            Err(format!(
                "reg.exe failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ))
        }
    }

    fn add_key(root: &str, label: &str, flag: &str, placeholder: &str, exe: &str) -> Result<(), String> {
        let hk = format!(r"HKCU\{}", root);
        let cmd_key = format!(r"{}\command", hk);
        let command = format!("\"{}\" {} \"{}\"", exe, flag, placeholder);
        let icon = format!("\"{}\",0", exe);
        reg_ok(&["add", &hk, "/ve", "/d", label, "/f"])?;
        reg_ok(&["add", &hk, "/v", "Icon", "/d", &icon, "/f"])?;
        reg_ok(&["add", &cmd_key, "/ve", "/d", &command, "/f"])
    }

    pub fn set_at(dir_key: &str, bg_key: &str, enabled: bool) -> Result<bool, String> {
        if enabled {
            let exe = std::env::current_exe()
                .map_err(|e| format!("Cannot resolve current exe: {}", e))?
                .to_string_lossy()
                .to_string();
            add_key(dir_key, MENU_LABEL_DIR, "--turbocopy", "%1", &exe)?;
            add_key(bg_key, MENU_LABEL_PASTE, "--turbocopy-paste", "%V", &exe)?;
        } else {
            for key in [dir_key, bg_key] {
                let hk = format!(r"HKCU\{}", key);
                // Ignore "not found" so disabling is idempotent.
                let _ = reg(&["delete", &hk, "/f"]);
            }
        }
        Ok(is_enabled_at(dir_key, bg_key))
    }

    pub fn is_enabled_at(dir_key: &str, bg_key: &str) -> bool {
        [dir_key, bg_key].iter().all(|k| {
            let hk = format!(r"HKCU\{}\command", k);
            reg(&["query", &hk, "/ve"])
                .map(|o| o.status.success())
                .unwrap_or(false)
        })
    }

    #[allow(dead_code)]
    pub fn query_command_at(key: &str) -> Option<String> {
        let hk = format!(r"HKCU\{}\command", key);
        let out = reg(&["query", &hk, "/ve"]).ok()?;
        if !out.status.success() {
            return None;
        }
        Some(String::from_utf8_lossy(&out.stdout).to_string())
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    pub fn set_at(_d: &str, _b: &str, _enabled: bool) -> Result<bool, String> {
        Err("Explorer context menu is only available on Windows".to_string())
    }
    pub fn is_enabled_at(_d: &str, _b: &str) -> bool {
        false
    }
    #[allow(dead_code)]
    pub fn query_command_at(_key: &str) -> Option<String> {
        None
    }
}

pub fn set_explorer_context_menu(enabled: bool) -> Result<bool, String> {
    imp::set_at(KEY_DIR, KEY_BG, enabled)
}

pub fn is_explorer_context_menu_enabled() -> bool {
    imp::is_enabled_at(KEY_DIR, KEY_BG)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_turbocopy_arg() {
        assert_eq!(
            parse_turbocopy_arg(["hdm.exe", "--turbocopy", r"C:\My Files\Photos"]),
            Some(r"C:\My Files\Photos".to_string())
        );
        assert_eq!(
            parse_turbocopy_arg(["hdm.exe", "--turbocopy", "\"D:\\x\""]),
            Some("D:\\x".to_string())
        );
        assert_eq!(parse_turbocopy_arg(["hdm.exe"]), None);
        assert_eq!(parse_turbocopy_arg(["hdm.exe", "--turbocopy"]), None);
        assert_eq!(parse_turbocopy_arg(["hdm.exe", "--turbocopy", "  "]), None);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn test_registry_roundtrip_on_isolated_test_keys() {
        // Isolated HKCU keys so the user's real context-menu setting is never touched.
        let id = uuid::Uuid::new_v4().simple().to_string();
        let dir_key = format!(r"Software\HDMTest_{}\Directory\shell\HDMTurboCopy", id);
        let bg_key = format!(r"Software\HDMTest_{}\Background\shell\HDMTurboCopy", id);

        assert!(!imp::is_enabled_at(&dir_key, &bg_key));
        let enabled = imp::set_at(&dir_key, &bg_key, true).unwrap();
        assert!(enabled, "keys should exist after enabling");

        let dir_cmd = imp::query_command_at(&dir_key).unwrap();
        assert!(dir_cmd.contains("--turbocopy"), "got: {}", dir_cmd);
        assert!(dir_cmd.contains("%1"), "got: {}", dir_cmd);
        let bg_cmd = imp::query_command_at(&bg_key).unwrap();
        assert!(bg_cmd.contains("%V"), "got: {}", bg_cmd);

        let after = imp::set_at(&dir_key, &bg_key, false).unwrap();
        assert!(!after, "keys should be removed after disabling");
        // Idempotent disable
        assert!(!imp::set_at(&dir_key, &bg_key, false).unwrap());

        // Remove the isolated parent key tree.
        let _ = std::process::Command::new("reg")
            .args(["delete", &format!(r"HKCU\Software\HDMTest_{}", id), "/f"])
            .output();
    }
}
