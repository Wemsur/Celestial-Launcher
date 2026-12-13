//! Fail-closed runtime contract for the optional desktop automation build.

#[cfg(all(feature = "test-automation", not(debug_assertions)))]
compile_error!("test-automation must never be enabled in a non-debug build");

pub fn is_active() -> bool {
    #[cfg(all(debug_assertions, feature = "test-automation"))]
    return enabled::SESSION.get().is_some();
    #[cfg(not(all(debug_assertions, feature = "test-automation")))]
    false
}

pub fn ensure_initialized(app_identifier: &str) -> crate::Result<()> {
    #[cfg(all(debug_assertions, feature = "test-automation"))]
    {
        anyhow::ensure!(app_identifier == IDENTIFIER, "Automation identifier mismatch");
        session()?;
    }
    #[cfg(not(all(debug_assertions, feature = "test-automation")))]
    let _ = app_identifier;
    Ok(())
}

pub fn ensure_updates_allowed() -> Result<(), String> {
    if is_active() {
        return Err("Self-updates are disabled during automation".to_owned());
    }
    Ok(())
}

#[cfg(all(debug_assertions, feature = "test-automation"))]
pub use enabled::{IDENTIFIER, Session, initialize, session, validate_game_path};

#[cfg(all(debug_assertions, feature = "test-automation"))]
mod enabled {
    use anyhow::{Context, ensure};
    use std::path::{Component, Path, PathBuf};
    use std::sync::OnceLock;

    pub const IDENTIFIER: &str = "CelestialLauncher.Automation";
    const BOX_NAME: &str = "Celestial_Automation";
    pub(super) static SESSION: OnceLock<Session> = OnceLock::new();

    #[derive(Clone, serde::Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Session {
        pub run_id: String,
        pub identifier: String,
        pub pid: u32,
        #[serde(rename = "box")]
        pub box_name: String,
        pub settings_dir: PathBuf,
        pub game_dir: PathBuf,
        pub backup_dir: PathBuf,
        pub webview_dir: PathBuf,
    }

    pub fn session() -> anyhow::Result<&'static Session> {
        SESSION.get().context("Automation was not validated before initialization")
    }

    pub fn initialize(identifier: &str) -> anyhow::Result<&'static Session> {
        ensure!(identifier == IDENTIFIER, "Use the automation Tauri config overlay");
        ensure!(required_env("CELESTIAL_AUTOMATION")? == "1", "Automation requires its dedicated launcher");
        let box_name = actual_box()?;
        ensure!(box_name == BOX_NAME, "Automation requires the Celestial_Automation sandbox");
        let run_id = required_env("CELESTIAL_MCP_RUN_ID")?;
        let run_uuid = uuid::Uuid::parse_str(&run_id).context("Invalid automation run ID")?;
        ensure!(!run_uuid.is_nil(), "Automation run ID must not be nil");
        let token = required_env("CELESTIAL_MCP_TOKEN")?;
        ensure!(token.len() == 64 && token.bytes().all(|byte| byte.is_ascii_hexdigit()), "Automation requires a 32-byte hexadecimal token");
        ensure!(required_env("CELESTIAL_MCP_PORT")? == "9323", "Automation requires port 9323");

        let base = dirs::data_dir().context("Cannot resolve roaming data directory")?
            .join("CelestialLauncher - dev").join("Automation");
        let game = dirs::home_dir().context("Cannot resolve user home")?
            .join("Minecraft").join("Modrinth").join("Automation");
        let validated = Session {
            run_id,
            identifier: identifier.to_owned(),
            pid: std::process::id(),
            box_name,
            settings_dir: validated_env_path("THESEUS_CONFIG_DIR", &base.join("settings"))?,
            backup_dir: validated_env_path("THESEUS_DB_BACKUP_DIR", &base.join("backups"))?,
            webview_dir: validated_env_path("WEBVIEW2_USER_DATA_FOLDER", &base.join("webview"))?,
            game_dir: validated_env_path("CELESTIAL_AUTOMATION_GAME_DIR", &game)?,
        };
        SESSION.set(validated).map_err(|_| anyhow::anyhow!("Automation already initialized"))?;
        session()
    }

    pub fn validate_game_path(path: &str) -> anyhow::Result<()> {
        validate_path(Path::new(path), &session()?.game_dir)?;
        Ok(())
    }

    fn required_env(name: &str) -> anyhow::Result<String> {
        std::env::var(name).with_context(|| format!("Missing required automation environment variable {name}"))
    }

    fn validated_env_path(name: &str, expected: &Path) -> anyhow::Result<PathBuf> {
        let path = std::env::var_os(name)
            .map(PathBuf::from)
            .with_context(|| format!("Missing required automation directory {name}"))?;
        validate_path(&path, expected).with_context(|| format!("Invalid automation directory {name}"))
    }

    fn validate_path(path: &Path, expected: &Path) -> anyhow::Result<PathBuf> {
        ensure!(path.is_absolute(), "Automation directories must be absolute");
        ensure!(!path.components().any(|part| matches!(part, Component::ParentDir | Component::CurDir)), "Automation directories must be normalized");
        ensure!(path.to_string_lossy().eq_ignore_ascii_case(&expected.to_string_lossy()), "Automation directory does not match its dedicated root");
        for ancestor in path.ancestors() {
            let metadata = std::fs::symlink_metadata(ancestor)
                .context("The launcher must create the automation directories before startup")?;
            ensure!(metadata.is_dir() && !metadata.file_type().is_symlink(), "Automation directories cannot contain symlinks");
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                ensure!(metadata.file_attributes() & 0x400 == 0, "Automation directories cannot contain reparse points");
            }
        }
        let canonical = dunce::canonicalize(path)?;
        ensure!(canonical.to_string_lossy().eq_ignore_ascii_case(&expected.to_string_lossy()), "Automation directory resolved outside its dedicated root");
        Ok(canonical)
    }

    #[cfg(not(windows))]
    fn actual_box() -> anyhow::Result<String> {
        anyhow::bail!("The automation launcher requires Windows Sandboxie")
    }

    #[cfg(windows)]
    fn actual_box() -> anyhow::Result<String> {
        use std::ffi::{c_char, c_void};
        type QueryProcess = unsafe extern "system" fn(
            *mut c_void, *mut u16, *mut u16, *mut u16, *mut u32,
        ) -> i32;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetModuleHandleW(name: *const u16) -> *mut c_void;
            fn GetProcAddress(module: *mut c_void, name: *const c_char) -> *mut c_void;
        }
        let module_name: Vec<u16> = "SbieDll.dll\0".encode_utf16().collect();
        // Only query the DLL already injected by Sandboxie, never load one from disk.
        let module = unsafe { GetModuleHandleW(module_name.as_ptr()) };
        ensure!(!module.is_null(), "Automation process is not running inside Sandboxie");
        let address = unsafe { GetProcAddress(module, c"SbieApi_QueryProcess".as_ptr()) };
        ensure!(!address.is_null(), "Sandboxie process identity API is unavailable");
        // The exported stdcall API takes a PID handle and caller-owned UTF-16 buffers.
        let query: QueryProcess = unsafe { std::mem::transmute(address) };
        let mut box_name = [0_u16; 128];
        let status = unsafe {
            query(std::process::id() as usize as *mut c_void, box_name.as_mut_ptr(),
                std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut())
        };
        ensure!(status == 0, "Sandboxie rejected process identity lookup");
        let length = box_name.iter().position(|value| *value == 0)
            .context("Sandboxie returned an unterminated box name")?;
        Ok(String::from_utf16(&box_name[..length])?)
    }
}
