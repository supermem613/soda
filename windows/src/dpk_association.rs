use std::path::{Path, PathBuf};

pub const DPK_EXTENSION: &str = ".dpk";
pub const DPK_PROG_ID: &str = "Soda.Dpk";
pub const DPK_FRIENDLY_TYPE_NAME: &str = "Soda Diff Package";
pub const DPK_APPLICATION_NAME: &str = "Soda vdiff";

#[cfg(windows)]
const HKCU_CLASSES_ROOT: &str = r"Software\Classes";
#[cfg(windows)]
const HKCU_USER_CHOICE_SUBKEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\.dpk\UserChoice";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DpkAssociationStatus {
    pub action: &'static str,
    pub registered: bool,
    pub extension: String,
    pub prog_id: String,
    pub command: Option<String>,
    pub icon: Option<String>,
    pub user_choice_prog_id: Option<String>,
    pub user_choice_conflict: bool,
    pub hint: Option<String>,
}

fn is_windows_absolute_path(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    let has_drive = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/');
    let has_unc = bytes.len() >= 4
        && matches!(bytes[0], b'\\' | b'/')
        && matches!(bytes[1], b'\\' | b'/')
        && !matches!(bytes[2], b'\\' | b'/');
    has_drive || has_unc
}

/// Validates and normalizes the executable path written to HKCU shell open commands.
/// Rejects relative paths and shell-template metacharacters so Explorer cannot resolve
/// a binary from an untrusted directory or interpret embedded quotes or `%` substitutions.
pub fn validate_executable_path(executable: &Path) -> Result<PathBuf, String> {
    let raw = executable
        .to_str()
        .ok_or_else(|| "executable path must be valid UTF-8".to_owned())?;
    if raw.is_empty() {
        return Err("executable path must not be empty".to_owned());
    }
    let normalized = raw
        .strip_prefix(r"\\?\")
        .filter(|rest| {
            let bytes = rest.as_bytes();
            bytes.len() >= 3
                && bytes[0].is_ascii_alphabetic()
                && bytes[1] == b':'
                && bytes[2] == b'\\'
        })
        .unwrap_or(raw);
    if normalized
        .chars()
        .any(|ch| matches!(ch, '"' | '%' | '\0' | '\r' | '\n'))
    {
        return Err(
            "executable path contains characters unsafe for Windows shell registration".to_owned(),
        );
    }
    if !is_windows_absolute_path(normalized) {
        return Err("executable path must be absolute for Windows shell registration".to_owned());
    }
    Ok(PathBuf::from(normalized))
}

pub fn format_open_command(executable: &Path) -> String {
    format!("\"{}\" vdiff -- \"%1\"", executable.display())
}

pub fn format_default_icon(executable: &Path) -> String {
    format!("\"{}\",0", executable.display())
}

pub fn user_choice_conflict_hint(current_prog_id: &str) -> String {
    format!(
        "Windows UserChoice currently assigns {DPK_EXTENSION} to {current_prog_id}. Right-click a {DPK_EXTENSION} file, select Open with > Choose another app > {DPK_APPLICATION_NAME} > Always."
    )
}

#[cfg(windows)]
pub fn register_dpk(executable: &Path) -> Result<DpkAssociationStatus, String> {
    register_dpk_under(HKCU_CLASSES_ROOT, HKCU_USER_CHOICE_SUBKEY, executable, true)
}

#[cfg(windows)]
pub fn unregister_dpk() -> Result<DpkAssociationStatus, String> {
    unregister_dpk_under(HKCU_CLASSES_ROOT, HKCU_USER_CHOICE_SUBKEY, true)
}

#[cfg(windows)]
pub fn executable_has_embedded_icon(executable: &Path) -> Result<bool, String> {
    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::ExtractIconExW;

    let path_wide = to_wide_null(&executable.to_string_lossy());
    // SAFETY: `path_wide` is NUL-terminated; index -1 with null icon outputs counts icons only.
    let count = unsafe { ExtractIconExW(PCWSTR(path_wide.as_ptr()), -1, None, None, 0) };
    Ok(count > 0)
}

#[cfg(windows)]
fn register_dpk_under(
    classes_root: &str,
    user_choice_subkey: &str,
    executable: &Path,
    notify_shell: bool,
) -> Result<DpkAssociationStatus, String> {
    let executable = validate_executable_path(executable)?;
    let command = format_open_command(&executable);
    let icon = format_default_icon(&executable);

    let ext_key = format!(r"{classes_root}\{DPK_EXTENSION}");
    let open_with_key = format!(r"{ext_key}\OpenWithProgids");
    let prog_id_key = format!(r"{classes_root}\{DPK_PROG_ID}");
    let default_icon_key = format!(r"{prog_id_key}\DefaultIcon");
    let app_key = format!(r"{prog_id_key}\Application");
    let open_verb_key = format!(r"{prog_id_key}\shell\open");
    let command_key = format!(r"{open_verb_key}\command");

    set_sz_value(&ext_key, None, DPK_PROG_ID)?;
    set_sz_value(&open_with_key, Some(DPK_PROG_ID), "")?;
    set_sz_value(&prog_id_key, None, DPK_FRIENDLY_TYPE_NAME)?;
    set_sz_value(&default_icon_key, None, &icon)?;
    set_sz_value(&app_key, Some("ApplicationName"), DPK_APPLICATION_NAME)?;
    set_sz_value(&app_key, Some("ApplicationIcon"), &icon)?;
    set_sz_value(
        &open_verb_key,
        Some("FriendlyAppName"),
        DPK_APPLICATION_NAME,
    )?;
    set_sz_value(&command_key, None, &command)?;

    if notify_shell {
        notify_shell_association_changed();
    }

    let user_choice_prog_id = read_sz_value(user_choice_subkey, Some("ProgId"))?;
    let user_choice_conflict = user_choice_prog_id
        .as_deref()
        .is_some_and(|current| !current.eq_ignore_ascii_case(DPK_PROG_ID));
    let hint = if user_choice_conflict {
        user_choice_prog_id
            .as_deref()
            .map(user_choice_conflict_hint)
    } else {
        None
    };

    Ok(DpkAssociationStatus {
        action: "register",
        registered: true,
        extension: DPK_EXTENSION.to_owned(),
        prog_id: DPK_PROG_ID.to_owned(),
        command: Some(command),
        icon: Some(icon),
        user_choice_prog_id,
        user_choice_conflict,
        hint,
    })
}

#[cfg(windows)]
fn unregister_dpk_under(
    classes_root: &str,
    user_choice_subkey: &str,
    notify_shell: bool,
) -> Result<DpkAssociationStatus, String> {
    let ext_key = format!(r"{classes_root}\{DPK_EXTENSION}");
    let open_with_key = format!(r"{ext_key}\OpenWithProgids");
    let prog_id_key = format!(r"{classes_root}\{DPK_PROG_ID}");

    delete_tree_if_present(&prog_id_key)?;
    delete_value_if_present(&open_with_key, Some(DPK_PROG_ID))?;
    if read_sz_value(&ext_key, None)?
        .as_deref()
        .is_some_and(|current| current.eq_ignore_ascii_case(DPK_PROG_ID))
    {
        delete_value_if_present(&ext_key, None)?;
    }

    if notify_shell {
        notify_shell_association_changed();
    }

    let user_choice_prog_id = read_sz_value(user_choice_subkey, Some("ProgId"))?;
    let hint = if user_choice_prog_id
        .as_deref()
        .is_some_and(|current| current.eq_ignore_ascii_case(DPK_PROG_ID))
    {
        Some(format!(
            "Windows UserChoice still points to {DPK_PROG_ID}. Select another app with Open with > Choose another app > Always if you want a different default."
        ))
    } else {
        None
    };

    Ok(DpkAssociationStatus {
        action: "unregister",
        registered: false,
        extension: DPK_EXTENSION.to_owned(),
        prog_id: DPK_PROG_ID.to_owned(),
        command: None,
        icon: None,
        user_choice_prog_id,
        user_choice_conflict: false,
        hint,
    })
}

#[cfg(windows)]
fn to_wide_null(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
struct OwnedRegKey(windows::Win32::System::Registry::HKEY);

#[cfg(windows)]
impl Drop for OwnedRegKey {
    fn drop(&mut self) {
        // SAFETY: `self.0` is an owned HKEY opened by RegCreateKeyExW or RegOpenKeyExW.
        unsafe {
            let _ = windows::Win32::System::Registry::RegCloseKey(self.0);
        }
    }
}

#[cfg(windows)]
fn set_sz_value(subkey: &str, value_name: Option<&str>, value: &str) -> Result<(), String> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{
        RegCreateKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE,
        REG_OPTION_NON_VOLATILE, REG_SZ,
    };

    let subkey_wide = to_wide_null(subkey);
    let mut raw_key = HKEY::default();
    // SAFETY: `subkey_wide` is NUL-terminated and `raw_key` is a valid stack out-pointer.
    let create_status = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey_wide.as_ptr()),
            None,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut raw_key,
            None,
        )
    };
    if create_status != ERROR_SUCCESS {
        return Err(format!(
            "cannot open registry key HKCU\\{subkey}: Win32 error {}",
            create_status.0
        ));
    }
    let key = OwnedRegKey(raw_key);

    let name_wide = value_name.map(to_wide_null);
    let name_ptr = match name_wide.as_deref() {
        Some(wide) => PCWSTR(wide.as_ptr()),
        None => PCWSTR::null(),
    };
    let data_wide = to_wide_null(value);
    let data_bytes: Vec<u8> = data_wide
        .iter()
        .flat_map(|unit| unit.to_le_bytes())
        .collect();
    // SAFETY: `key.0` is open, `name_ptr` is null or NUL-terminated, and `data_bytes` is UTF-16LE REG_SZ.
    let set_status = unsafe { RegSetValueExW(key.0, name_ptr, None, REG_SZ, Some(&data_bytes)) };
    if set_status != ERROR_SUCCESS {
        return Err(format!(
            "cannot write registry value {} under HKCU\\{subkey}: Win32 error {}",
            value_name.unwrap_or("(Default)"),
            set_status.0
        ));
    }
    Ok(())
}

#[cfg(windows)]
fn read_sz_value(subkey: &str, value_name: Option<&str>) -> Result<Option<String>, String> {
    use std::ffi::c_void;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS};
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};

    let subkey_wide = to_wide_null(subkey);
    let name_wide = value_name.map(to_wide_null);
    let name_ptr = match name_wide.as_deref() {
        Some(wide) => PCWSTR(wide.as_ptr()),
        None => PCWSTR::null(),
    };

    let mut byte_len: u32 = 0;
    // SAFETY: Passing a null data pointer queries the required buffer size for the REG_SZ value.
    let probe_status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey_wide.as_ptr()),
            name_ptr,
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut byte_len),
        )
    };
    if probe_status == ERROR_FILE_NOT_FOUND || probe_status == ERROR_PATH_NOT_FOUND {
        return Ok(None);
    }
    if probe_status != ERROR_SUCCESS {
        return Err(format!(
            "cannot query registry value {} under HKCU\\{subkey}: Win32 error {}",
            value_name.unwrap_or("(Default)"),
            probe_status.0
        ));
    }
    if byte_len == 0 {
        return Ok(Some(String::new()));
    }

    let mut buffer = vec![0u16; (byte_len as usize).div_ceil(2)];
    let mut read_bytes = (buffer.len() * 2) as u32;
    // SAFETY: `buffer` holds `read_bytes` writable bytes and is properly aligned for UTF-16 data.
    let read_status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey_wide.as_ptr()),
            name_ptr,
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast::<c_void>()),
            Some(&mut read_bytes),
        )
    };
    if read_status == ERROR_FILE_NOT_FOUND || read_status == ERROR_PATH_NOT_FOUND {
        return Ok(None);
    }
    if read_status != ERROR_SUCCESS {
        return Err(format!(
            "cannot read registry value {} under HKCU\\{subkey}: Win32 error {}",
            value_name.unwrap_or("(Default)"),
            read_status.0
        ));
    }

    let units = (read_bytes as usize) / 2;
    let slice = &buffer[..units.min(buffer.len())];
    let trimmed = slice.strip_suffix(&[0]).unwrap_or(slice);
    Ok(Some(String::from_utf16_lossy(trimmed)))
}

#[cfg(windows)]
fn delete_value_if_present(subkey: &str, value_name: Option<&str>) -> Result<(), String> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS};
    use windows::Win32::System::Registry::{
        RegDeleteValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE,
    };

    let subkey_wide = to_wide_null(subkey);
    let mut raw_key = HKEY::default();
    // SAFETY: `subkey_wide` is NUL-terminated and `raw_key` is a valid stack out-pointer.
    let open_status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey_wide.as_ptr()),
            None,
            KEY_SET_VALUE,
            &mut raw_key,
        )
    };
    if open_status == ERROR_FILE_NOT_FOUND || open_status == ERROR_PATH_NOT_FOUND {
        return Ok(());
    }
    if open_status != ERROR_SUCCESS {
        return Err(format!(
            "cannot open registry key HKCU\\{subkey}: Win32 error {}",
            open_status.0
        ));
    }
    let key = OwnedRegKey(raw_key);

    let name_wide = value_name.map(to_wide_null);
    let name_ptr = match name_wide.as_deref() {
        Some(wide) => PCWSTR(wide.as_ptr()),
        None => PCWSTR::null(),
    };
    // SAFETY: `key.0` is a valid open HKEY and `name_ptr` is null or NUL-terminated.
    let delete_status = unsafe { RegDeleteValueW(key.0, name_ptr) };
    if delete_status == ERROR_SUCCESS || delete_status == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    Err(format!(
        "cannot delete registry value {} under HKCU\\{subkey}: Win32 error {}",
        value_name.unwrap_or("(Default)"),
        delete_status.0
    ))
}

#[cfg(windows)]
fn delete_tree_if_present(subkey: &str) -> Result<(), String> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS};
    use windows::Win32::System::Registry::{RegDeleteTreeW, HKEY_CURRENT_USER};

    let subkey_wide = to_wide_null(subkey);
    // SAFETY: `subkey_wide` is NUL-terminated and `HKEY_CURRENT_USER` is a predefined root handle.
    let status = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(subkey_wide.as_ptr())) };
    if status == ERROR_SUCCESS || status == ERROR_FILE_NOT_FOUND || status == ERROR_PATH_NOT_FOUND {
        return Ok(());
    }
    Err(format!(
        "cannot delete registry key HKCU\\{subkey}: Win32 error {}",
        status.0
    ))
}

#[cfg(windows)]
fn notify_shell_association_changed() {
    use windows::Win32::UI::Shell::{SHChangeNotify, SHCNE_ASSOCCHANGED, SHCNF_IDLIST};

    // SAFETY: SHCNE_ASSOCCHANGED with SHCNF_IDLIST accepts null item pointers.
    unsafe {
        SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_open_command_and_icon_strings() {
        let exe = Path::new(r"C:\Users\marcusm\.cargo\bin\sd.exe");
        assert_eq!(
            format_open_command(exe),
            r#""C:\Users\marcusm\.cargo\bin\sd.exe" vdiff -- "%1""#
        );
        assert_eq!(
            format_default_icon(exe),
            r#""C:\Users\marcusm\.cargo\bin\sd.exe",0"#
        );
    }

    #[test]
    fn validate_executable_path_rejects_relative_and_shell_metacharacters() {
        assert_eq!(
            validate_executable_path(Path::new(r"\\?\C:\tools\soda\sd.exe")).unwrap(),
            PathBuf::from(r"C:\tools\soda\sd.exe")
        );
        assert_eq!(
            validate_executable_path(Path::new(r"\\server\share\soda\sd.exe")).unwrap(),
            PathBuf::from(r"\\server\share\soda\sd.exe")
        );
        for bad in [
            r"sd.exe",
            r".\sd.exe",
            r"C:sd.exe",
            r"\sd.exe",
            "/usr/bin/sd",
            r#"C:\tools\a"b\sd.exe"#,
            r"C:\tools\a%1\sd.exe",
            "C:\\tools\\bad\n\\sd.exe",
        ] {
            assert!(
                validate_executable_path(Path::new(bad)).is_err(),
                "expected validate_executable_path to reject {bad:?}"
            );
        }
    }

    #[cfg(windows)]
    struct TestRegistrySandbox {
        root: String,
    }

    #[cfg(windows)]
    impl TestRegistrySandbox {
        fn new(label: &str) -> Self {
            use std::sync::atomic::{AtomicU64, Ordering};
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            Self {
                root: format!(
                    r"Software\SodaTest\dpk-assoc-{}-{}-{id}",
                    label,
                    std::process::id()
                ),
            }
        }

        fn classes_root(&self) -> String {
            format!(r"{}\Classes", self.root)
        }

        fn user_choice_subkey(&self) -> String {
            format!(r"{}\UserChoice", self.root)
        }
    }

    #[cfg(windows)]
    impl Drop for TestRegistrySandbox {
        fn drop(&mut self) {
            let _ = delete_tree_if_present(&self.root);
        }
    }

    #[cfg(windows)]
    #[test]
    fn register_and_unregister_dpk_in_isolated_hkcu_subtree() {
        let sandbox = TestRegistrySandbox::new("roundtrip");
        let classes = sandbox.classes_root();
        let user_choice = sandbox.user_choice_subkey();
        let exe = Path::new(r"C:\tools\soda\sd.exe");

        let registered =
            register_dpk_under(&classes, &user_choice, exe, false).expect("register .dpk");
        assert_eq!(registered.action, "register");
        assert!(registered.registered);
        assert_eq!(registered.extension, ".dpk");
        assert_eq!(registered.prog_id, "Soda.Dpk");
        assert_eq!(
            registered.command.as_deref(),
            Some(r#""C:\tools\soda\sd.exe" vdiff -- "%1""#)
        );
        assert_eq!(
            registered.icon.as_deref(),
            Some(r#""C:\tools\soda\sd.exe",0"#)
        );
        assert!(!registered.user_choice_conflict);
        assert_eq!(registered.user_choice_prog_id, None);
        assert_eq!(registered.hint, None);

        assert_eq!(
            read_sz_value(&format!(r"{classes}\.dpk"), None).expect("read .dpk default"),
            Some("Soda.Dpk".to_owned())
        );
        assert_eq!(
            read_sz_value(
                &format!(r"{classes}\.dpk\OpenWithProgids"),
                Some("Soda.Dpk")
            )
            .expect("read OpenWithProgids"),
            Some(String::new())
        );
        assert_eq!(
            read_sz_value(&format!(r"{classes}\Soda.Dpk"), None).expect("read ProgId default"),
            Some("Soda Diff Package".to_owned())
        );
        assert_eq!(
            read_sz_value(&format!(r"{classes}\Soda.Dpk\DefaultIcon"), None)
                .expect("read DefaultIcon"),
            Some(r#""C:\tools\soda\sd.exe",0"#.to_owned())
        );
        assert_eq!(
            read_sz_value(
                &format!(r"{classes}\Soda.Dpk\Application"),
                Some("ApplicationName")
            )
            .expect("read ApplicationName"),
            Some("Soda vdiff".to_owned())
        );
        assert_eq!(
            read_sz_value(&format!(r"{classes}\Soda.Dpk\shell\open\command"), None)
                .expect("read open command"),
            Some(r#""C:\tools\soda\sd.exe" vdiff -- "%1""#.to_owned())
        );

        let unregistered =
            unregister_dpk_under(&classes, &user_choice, false).expect("unregister .dpk");
        assert_eq!(unregistered.action, "unregister");
        assert!(!unregistered.registered);
        assert_eq!(unregistered.command, None);
        assert_eq!(unregistered.icon, None);
        assert_eq!(
            read_sz_value(&format!(r"{classes}\Soda.Dpk\shell\open\command"), None)
                .expect("verify ProgId removed"),
            None
        );
        assert_eq!(
            read_sz_value(
                &format!(r"{classes}\.dpk\OpenWithProgids"),
                Some("Soda.Dpk")
            )
            .expect("verify OpenWithProgids removed"),
            None
        );
        assert_eq!(
            read_sz_value(&format!(r"{classes}\.dpk"), None).expect("verify .dpk default cleared"),
            None
        );
    }

    #[cfg(windows)]
    #[test]
    fn register_reports_user_choice_conflict_and_unregister_preserves_other_default() {
        let sandbox = TestRegistrySandbox::new("conflict");
        let classes = sandbox.classes_root();
        let user_choice = sandbox.user_choice_subkey();
        let exe = Path::new(r"C:\tools\soda\sd.exe");

        set_sz_value(&user_choice, Some("ProgId"), "OtherApp.Dpk")
            .expect("seed UserChoice conflict");

        let registered =
            register_dpk_under(&classes, &user_choice, exe, false).expect("register with conflict");
        assert!(registered.registered);
        assert!(registered.user_choice_conflict);
        assert_eq!(
            registered.user_choice_prog_id.as_deref(),
            Some("OtherApp.Dpk")
        );
        let hint = registered.hint.as_deref().expect("conflict hint");
        assert!(hint.contains("OtherApp.Dpk"), "{hint}");
        assert!(hint.contains("Open with"), "{hint}");
        assert!(hint.contains("Soda vdiff"), "{hint}");

        set_sz_value(&format!(r"{classes}\.dpk"), None, "OtherApp.Dpk")
            .expect("seed other default ProgId");
        let unregistered = unregister_dpk_under(&classes, &user_choice, false)
            .expect("unregister preserving other default");
        assert!(!unregistered.registered);
        assert_eq!(
            read_sz_value(&format!(r"{classes}\.dpk"), None).expect("read preserved .dpk default"),
            Some("OtherApp.Dpk".to_owned())
        );
        assert_eq!(
            read_sz_value(&format!(r"{classes}\Soda.Dpk"), None).expect("verify Soda.Dpk removed"),
            None
        );
    }

    #[cfg(windows)]
    #[test]
    fn register_with_matching_user_choice_reports_no_conflict() {
        let sandbox = TestRegistrySandbox::new("matching");
        let classes = sandbox.classes_root();
        let user_choice = sandbox.user_choice_subkey();
        let exe = Path::new(r"C:\tools\soda\sd.exe");

        set_sz_value(&user_choice, Some("ProgId"), "Soda.Dpk").expect("seed matching UserChoice");
        let registered = register_dpk_under(&classes, &user_choice, exe, false)
            .expect("register with matching UserChoice");
        assert!(!registered.user_choice_conflict);
        assert_eq!(registered.user_choice_prog_id.as_deref(), Some("Soda.Dpk"));
        assert_eq!(registered.hint, None);
    }
}
