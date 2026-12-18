//! Windows Explorer context-menu integration ("Transfer with HDM TurboCopy").
//!
//! Uses only per-user (HKCU) registry keys via `reg.exe` — no shell-extension DLL,
//! no kernel/driver, no admin rights, fully reversible.

const MENU_LABEL_DIR: &str = "HDM TurboCopy...";
const MENU_LABEL_PASTE: &str = "HDM TurboCopy: Dán vào đây";
const KEY_DIR: &str = r"Software\Classes\Directory\shell\HDMTurboCopy";
const KEY_BG: &str = r"Software\Classes\Directory\Background\shell\HDMTurboCopy";
const KEY_RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE_NAME: &str = "HDM";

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

/// Parsed IDM-compatible CLI command (`/d URL [/p path] [/f file] [/a] [/n] [/s]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdmCliCommand {
    pub url: Option<String>,
    pub save_dir: Option<String>,
    pub filename: Option<String>,
    pub add_only: bool,
    pub silent: bool,
    pub start_queue: bool,
}

/// Parses IDM-compatible CLI flags (`/d`, `/p`, `/f`, `/a`, `/n`, `/s`).
pub fn parse_idm_cli_args<I, S>(args: I) -> Option<IdmCliCommand>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let list: Vec<String> = args.into_iter().skip(1).map(|s| s.as_ref().to_string()).collect();
    let mut cmd = IdmCliCommand {
        url: None,
        save_dir: None,
        filename: None,
        add_only: false,
        silent: false,
        start_queue: false,
    };
    let mut i = 0;
    let mut matched = false;
    while i < list.len() {
        let a = list[i].trim();
        let lower = a.to_ascii_lowercase();
        match lower.as_str() {
            "/d" | "--url" => {
                if let Some(val) = list.get(i + 1) {
                    let v = val.trim().trim_matches('"').to_string();
                    if !v.is_empty() {
                        cmd.url = Some(v);
                        matched = true;
                    }
                    i += 2;
                    continue;
                }
            }
            "/p" | "--save-dir" => {
                if let Some(val) = list.get(i + 1) {
                    let v = val.trim().trim_matches('"').to_string();
                    if !v.is_empty() {
                        cmd.save_dir = Some(v);
                    }
                    i += 2;
                    continue;
                }
            }
            "/f" | "--filename" => {
                if let Some(val) = list.get(i + 1) {
                    let v = val.trim().trim_matches('"').to_string();
                    if !v.is_empty() {
                        cmd.filename = Some(v);
                    }
                    i += 2;
                    continue;
                }
            }
            "/a" => {
                cmd.add_only = true;
            }
            "/n" => {
                cmd.silent = true;
            }
            "/s" => {
                cmd.start_queue = true;
                matched = true;
            }
            _ => {}
        }
        i += 1;
    }
    if matched {
        Some(cmd)
    } else {
        None
    }
}

/// Extracts an existing `.ef2` (IDM Export File) path passed as a positional CLI argument
/// (e.g. when the user double-clicks a `.ef2` file associated with HDM in Windows Explorer).
pub fn parse_ef2_cli_arg<I, S>(args: I) -> Option<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    for arg in args.into_iter().skip(1) {
        let candidate = arg.as_ref().trim().trim_matches('"').trim();
        if candidate.is_empty()
            || candidate.starts_with('-')
            || candidate.starts_with("chrome-extension://")
            || candidate.starts_with("moz-extension://")
            || candidate.starts_with("extension://")
        {
            continue;
        }
        if candidate.to_ascii_lowercase().ends_with(".ef2")
            && std::path::Path::new(candidate).is_file()
        {
            return Some(candidate.to_string());
        }
    }
    None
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

    pub fn set_startup_at(run_key: &str, value_name: &str, enabled: bool) -> Result<bool, String> {
        let hk = format!(r"HKCU\{}", run_key);
        if enabled {
            let exe = std::env::current_exe()
                .map_err(|e| format!("Cannot resolve current exe: {}", e))?
                .to_string_lossy()
                .to_string();
            let command = format!("\"{}\" --background", exe);
            reg_ok(&["add", &hk, "/v", value_name, "/t", "REG_SZ", "/d", &command, "/f"])?;
        } else {
            let _ = reg(&["delete", &hk, "/v", value_name, "/f"]);
        }
        Ok(is_startup_enabled_at(run_key, value_name))
    }

    pub fn is_startup_enabled_at(run_key: &str, value_name: &str) -> bool {
        let hk = format!(r"HKCU\{}", run_key);
        reg(&["query", &hk, "/v", value_name])
            .map(|o| o.status.success())
            .unwrap_or(false)
    }

    #[allow(dead_code)]
    pub fn query_startup_at(run_key: &str, value_name: &str) -> Option<String> {
        let hk = format!(r"HKCU\{}", run_key);
        let out = reg(&["query", &hk, "/v", value_name]).ok()?;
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
    pub fn set_startup_at(_run_key: &str, _value_name: &str, _enabled: bool) -> Result<bool, String> {
        Ok(false)
    }
    pub fn is_startup_enabled_at(_run_key: &str, _value_name: &str) -> bool {
        false
    }
    #[allow(dead_code)]
    pub fn query_startup_at(_run_key: &str, _value_name: &str) -> Option<String> {
        None
    }
}

pub fn set_explorer_context_menu(enabled: bool) -> Result<bool, String> {
    imp::set_at(KEY_DIR, KEY_BG, enabled)
}

pub fn is_explorer_context_menu_enabled() -> bool {
    imp::is_enabled_at(KEY_DIR, KEY_BG)
}

pub fn is_launch_on_startup_enabled() -> bool {
    imp::is_startup_enabled_at(KEY_RUN, RUN_VALUE_NAME)
}

pub fn set_launch_on_startup(enabled: bool) -> Result<bool, String> {
    if !crate::native_host::is_production_hdm_exe() {
        return Ok(is_launch_on_startup_enabled());
    }
    imp::set_startup_at(KEY_RUN, RUN_VALUE_NAME, enabled)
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

    #[test]
    fn test_parse_ef2_cli_arg() {
        let dir = std::env::temp_dir().join(format!("hdm_ef2_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let ef2 = dir.join("batch.ef2");
        std::fs::write(&ef2, "<\nhttps://example.org/a.zip\n>\n").unwrap();
        let ef2_str = ef2.to_string_lossy().to_string();

        assert_eq!(
            parse_ef2_cli_arg(["hdm.exe", "--background", &ef2_str]),
            Some(ef2_str.clone())
        );
        assert_eq!(
            parse_ef2_cli_arg(["hdm.exe", &format!("\"{}\"", ef2_str)]),
            Some(ef2_str)
        );
        assert_eq!(
            parse_ef2_cli_arg(["hdm.exe", "--background", "chrome-extension://abc/"]),
            None
        );
        assert_eq!(
            parse_ef2_cli_arg(["hdm.exe", r"C:\does_not_exist\missing.ef2"]),
            None
        );

        let _ = std::fs::remove_dir_all(&dir);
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

    #[cfg(target_os = "windows")]
    #[test]
    fn test_autostart_registry_roundtrip_on_isolated_test_keys() {
        let id = uuid::Uuid::new_v4().simple().to_string();
        let run_key = format!(r"Software\HDMTest_{}\Run", id);
        let value_name = "HDM";

        assert!(!imp::is_startup_enabled_at(&run_key, value_name));
        let enabled = imp::set_startup_at(&run_key, value_name, true).unwrap();
        assert!(enabled, "startup value should exist after enabling");

        let val = imp::query_startup_at(&run_key, value_name).unwrap();
        assert!(val.contains("--background"), "got: {}", val);

        let after = imp::set_startup_at(&run_key, value_name, false).unwrap();
        assert!(!after, "startup value should be removed after disabling");
        assert!(!imp::set_startup_at(&run_key, value_name, false).unwrap());

        // Guard test: set_launch_on_startup in tests is a no-op
        assert!(set_launch_on_startup(true).is_ok());

        let _ = std::process::Command::new("reg")
            .args(["delete", &format!(r"HKCU\Software\HDMTest_{}", id), "/f"])
            .output();
    }

    #[test]
    fn test_v43_parse_idm_cli_args() {
        let cmd = parse_idm_cli_args([
            "hdm.exe",
            "/n",
            "/a",
            "/d",
            "https://example.com/archive.zip",
            "/p",
            "D:\\Downloads",
            "/f",
            "custom.zip",
            "/s",
        ])
        .expect("must parse IDM CLI flags");
        assert_eq!(cmd.url.as_deref(), Some("https://example.com/archive.zip"));
        assert_eq!(cmd.save_dir.as_deref(), Some("D:\\Downloads"));
        assert_eq!(cmd.filename.as_deref(), Some("custom.zip"));
        assert!(cmd.add_only);
        assert!(cmd.silent);
        assert!(cmd.start_queue);

        assert!(parse_idm_cli_args(["hdm.exe", "--background"]).is_none());
    }
}
