//! Theseus directory information
pub(crate) mod move_app_directory;
use crate::ErrorKind;
use crate::state::{Settings, State};
use crate::util::fetch::IoSemaphore;
use anyhow::Context;
use std::path::{Path, PathBuf};
use tokio::fs;

pub const CACHES_FOLDER_NAME: &str = "caches";
pub const LAUNCHER_LOGS_FOLDER_NAME: &str = "launcher_logs";
pub const INSTANCES_FOLDER_NAME: &str = "profiles";
pub const METADATA_FOLDER_NAME: &str = "meta";
pub const ICONS_FOLDER_NAME: &str = "icons";
pub const SYNCED_OPTIONS_FOLDER_NAME: &str = "synced-options";
pub const STORE_FOLDER_NAME: &str = "store";

pub(crate) fn is_pristine_install(settings_dir: &Path) -> bool {
    match std::fs::read_dir(settings_dir) {
        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
        Ok(entries) => entries.into_iter().all(|entry| entry.is_ok_and(|entry| {
            matches!(entry.file_name().to_str(), Some("launcher_logs" | "store.lock"))
        })),
    }
}

#[derive(Clone, Debug)]
pub struct DirectoryInfo {
    pub settings_dir: PathBuf, // Base settings directory- app database
    pub config_dir: PathBuf, // Base config directory- instances, minecraft downloads, etc. Changeable as a setting.
    pub app_identifier: String,
}

impl DirectoryInfo {
    pub fn global_handle_if_ready() -> Option<Self> {
        State::get_if_initialized().map(|state| state.directories.clone())
    }

    pub fn get_initial_settings_dir(&self) -> Option<PathBuf> {
        Self::initial_settings_dir_path(&self.app_identifier)
    }

    pub fn default_config_dir_path() -> Option<PathBuf> {
        #[cfg(all(debug_assertions, feature = "test-automation"))]
        return crate::automation::session().ok().map(|session| session.game_dir.clone());
        #[cfg(not(all(debug_assertions, feature = "test-automation")))]
        {
            let directory_name = if cfg!(debug_assertions) {
                "Celestial - dev"
            } else {
                "Celestial"
            };
            Some(dirs::home_dir()?.join("Minecraft").join(directory_name))
        }
    }

    /// Resolves settings without initializing state; automation has no host fallback.
    pub fn initial_settings_dir_path(app_identifier: &str) -> Option<PathBuf> {
        #[cfg(all(debug_assertions, feature = "test-automation"))]
        {
            crate::automation::ensure_initialized(app_identifier).ok()?;
            return Some(crate::automation::session().ok()?.settings_dir.clone());
        }
        #[cfg(not(all(debug_assertions, feature = "test-automation")))]
        {
            Self::env_path("THESEUS_CONFIG_DIR").or_else(|| {
                let directory_name = if cfg!(debug_assertions) {
                    format!("{app_identifier} - dev")
                } else {
                    app_identifier.to_owned()
                };
                Some(dirs::data_dir()?.join(directory_name))
            })
        }
    }

    /// Get all paths needed for Theseus to operate properly
    #[tracing::instrument]
    pub async fn init(
        config_dir: Option<String>,
        app_identifier: &str,
    ) -> crate::Result<Self> {
        crate::automation::ensure_initialized(app_identifier)?;
        #[cfg(all(debug_assertions, feature = "test-automation"))]
        crate::automation::validate_game_path(
            config_dir.as_deref().ok_or_else(|| anyhow::anyhow!("Automation game directory is missing"))?,
        )?;
        let settings_dir = Self::initial_settings_dir_path(app_identifier)
            .ok_or(ErrorKind::FSError(
                "could not find valid settings dir".to_string(),
            ))?;

        fs::create_dir_all(&settings_dir)
            .await
            .context(ErrorKind::FSError(
                "error creating Theseus config directory".to_string(),
            ))?;

        let config_dir =
            config_dir.map_or_else(|| settings_dir.clone(), PathBuf::from);

        Ok(Self {
            settings_dir,
            config_dir,
            app_identifier: app_identifier.to_owned(),
        })
    }

    pub fn store_dir(&self) -> PathBuf {
        self.config_dir.join(STORE_FOLDER_NAME)
    }

    pub fn content_store_dir(&self) -> PathBuf {
        self.store_dir().join("content")
    }

    pub fn store_staging_dir(&self) -> PathBuf {
        self.store_dir().join("staging")
    }

    /// Get the Minecraft instance metadata directory
    #[inline]
    pub fn metadata_dir(&self) -> PathBuf {
        self.config_dir.join(METADATA_FOLDER_NAME)
    }

    pub fn install_backups_dir(&self) -> PathBuf {
        self.metadata_dir().join("install_job_backups")
    }

    /// Get the Minecraft java versions metadata directory
    #[inline]
    pub fn java_versions_dir(&self) -> PathBuf {
        self.metadata_dir().join("java_versions")
    }

    /// Get the Minecraft versions metadata directory
    #[inline]
    pub fn versions_dir(&self) -> PathBuf {
        self.metadata_dir().join("versions")
    }

    /// Get the metadata directory for a given version
    #[inline]
    pub fn version_dir(&self, version: &str) -> PathBuf {
        self.versions_dir().join(version)
    }

    /// Get the Minecraft libraries metadata directory
    #[inline]
    pub fn libraries_dir(&self) -> PathBuf {
        self.metadata_dir().join("libraries")
    }

    /// Get the Minecraft assets metadata directory
    #[inline]
    pub fn assets_dir(&self) -> PathBuf {
        self.metadata_dir().join("assets")
    }

    /// Get the assets index directory
    #[inline]
    pub fn assets_index_dir(&self) -> PathBuf {
        self.assets_dir().join("indexes")
    }

    /// Get the assets objects directory
    #[inline]
    pub fn objects_dir(&self) -> PathBuf {
        self.assets_dir().join("objects")
    }

    /// Get the directory for a specific object
    #[inline]
    pub fn object_dir(&self, hash: &str) -> PathBuf {
        self.objects_dir().join(&hash[..2]).join(hash)
    }

    /// Get the Minecraft log config's directory
    #[inline]
    pub fn log_configs_dir(&self) -> PathBuf {
        self.metadata_dir().join("log_configs")
    }

    /// Get the Minecraft legacy assets metadata directory
    #[inline]
    pub fn legacy_assets_dir(&self) -> PathBuf {
        self.metadata_dir().join("resources")
    }

    /// Get the Minecraft legacy assets metadata directory
    #[inline]
    pub fn natives_dir(&self) -> PathBuf {
        self.metadata_dir().join("natives")
    }

    /// Get the natives directory for a version of Minecraft
    #[inline]
    pub fn version_natives_dir(&self, version: &str) -> PathBuf {
        self.natives_dir().join(version)
    }

    /// Get the directory containing instance icons
    #[inline]
    pub fn icon_dir(&self) -> PathBuf {
        self.config_dir.join(ICONS_FOLDER_NAME)
    }

    /// Get the instances directory
    #[inline]
    pub fn instances_dir(&self) -> PathBuf {
        self.config_dir.join(INSTANCES_FOLDER_NAME)
    }

    #[inline]
    pub fn synced_options_dir(&self) -> PathBuf {
        self.config_dir.join(SYNCED_OPTIONS_FOLDER_NAME)
    }

    /// Gets the logs dir for a given instance path.
    /// For absolute paths (multi-library instances), resolves relative to the
    /// instance directory directly. For relative paths (legacy), joins with
    /// the default instances directory.
    #[inline]
    pub fn instance_logs_dir(&self, instance_path: &str) -> PathBuf {
        let instance_dir = if Path::new(instance_path).is_absolute() {
            PathBuf::from(instance_path)
        } else {
            self.instances_dir().join(instance_path)
        };
        instance_dir.join("logs")
    }

    /// Gets the crash reports dir for a given instance path.
    #[inline]
    pub fn crash_reports_dir(&self, instance_path: &str) -> PathBuf {
        let instance_dir = if Path::new(instance_path).is_absolute() {
            PathBuf::from(instance_path)
        } else {
            self.instances_dir().join(instance_path)
        };
        instance_dir.join("crash-reports")
    }

    #[inline]
    pub fn launcher_logs_dir(&self) -> Option<PathBuf> {
        self.get_initial_settings_dir()
            .map(|d| d.join(LAUNCHER_LOGS_FOLDER_NAME))
    }

    #[inline]
    pub fn launcher_logs_dir_path(app_identifier: &str) -> Option<PathBuf> {
        Self::initial_settings_dir_path(app_identifier)
            .map(|d| d.join(LAUNCHER_LOGS_FOLDER_NAME))
    }

    /// Get the cache directory for Theseus
    #[inline]
    pub fn caches_dir(&self) -> PathBuf {
        self.config_dir.join(CACHES_FOLDER_NAME)
    }

    /// Get path from environment variable
    #[cfg(not(all(debug_assertions, feature = "test-automation")))]
    #[inline]
    fn env_path(name: &str) -> Option<PathBuf> {
        std::env::var_os(name).map(PathBuf::from)
    }

    #[tracing::instrument(skip(settings, pool, _io_semaphore))]
    pub async fn move_launcher_directory(
        settings: &mut Settings,
        pool: &sqlx::SqlitePool,
        _io_semaphore: &IoSemaphore,
        app_identifier: &str,
    ) -> crate::Result<()> {
        Self::try_move_launcher_directory(settings, pool, app_identifier)
            .await
            .context(ErrorKind::DirectoryMoveFailed)
    }

    async fn try_move_launcher_directory(
        settings: &mut Settings,
        pool: &sqlx::SqlitePool,
        app_identifier: &str,
    ) -> crate::Result<()> {
        #[cfg(all(debug_assertions, feature = "test-automation"))]
        {
            crate::automation::ensure_initialized(app_identifier)?;
            for path in settings.custom_dir.iter().chain(settings.prev_custom_dir.iter()) {
                crate::automation::validate_game_path(path)?;
            }
        }
        let initial = DirectoryInfo::initial_settings_dir_path(app_identifier)
            .ok_or(ErrorKind::FSError(
                "could not find the app directory".to_string(),
            ))?;
        let destination = settings
            .custom_dir
            .as_ref()
            .map(PathBuf::from)
            .unwrap_or_else(|| initial.clone());
        let previous = settings.prev_custom_dir.as_ref().map(PathBuf::from);
        let previous_root = match &previous {
            Some(previous) => Some(fs::canonicalize(previous).await?),
            None => None,
        };
        fs::create_dir_all(&destination).await?;
        let destination_root = fs::canonicalize(&destination).await?;
        let moving = previous_root
            .as_ref()
            .is_some_and(|root| root != &destination_root);
        let pending_move =
            super::content_store::setting(pool, "store_directory_move")
                .await?
                .filter(|checkpoint| !checkpoint.is_empty())
                .map(|checkpoint| {
                    serde_json::from_str::<(PathBuf, PathBuf)>(&checkpoint)
                })
                .transpose()?;
        let settings_root = fs::canonicalize(&initial).await?;
        let mut locked_roots = std::collections::HashSet::from([settings_root]);
        let mut move_locks = Vec::new();
        let pending_roots = pending_move
            .as_ref()
            .into_iter()
            .flat_map(|(from, to)| [from, to]);
        for root in previous
            .iter()
            .chain(std::iter::once(&destination))
            .chain(pending_roots)
        {
            let root = fs::canonicalize(root).await?;
            if locked_roots.insert(root.clone()) {
                move_locks.push(
                    super::content_store::ContentStore::lock_process(&root)
                        .await?,
                );
            }
        }
        if let Some(previous) = &previous
            && moving
        {
            move_app_directory::move_app_directory(
                previous,
                &destination,
                pool,
            )
            .await?;
        }
        if !moving {
            move_app_directory::resume_completed_move(&destination, pool)
                .await?;
        }
        settings.custom_dir = Some(destination.to_string_lossy().into_owned());
        settings.prev_custom_dir.clone_from(&settings.custom_dir);
        settings.update(pool).await?;
        if let Some(previous) = &previous
            && moving
        {
            move_app_directory::finish_app_directory_move(
                previous,
                &destination,
                pool,
            )
            .await?;
        }
        drop(move_locks);
        Ok(())
    }
}

#[cfg(test)]
mod pristine_install_tests {
    use super::*;

    #[test]
    fn only_absent_or_startup_only_settings_roots_are_pristine() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings");
        assert!(is_pristine_install(&path));
        std::fs::create_dir_all(path.join("launcher_logs")).unwrap();
        std::fs::write(path.join("store.lock"), b"").unwrap();
        assert!(is_pristine_install(&path));
        for name in ["app.db", "app.db-wal", "celestial.db", "libraries.json", "settings.json", "profiles", "unknown-legacy-data"] {
            let marker = path.join(name);
            std::fs::write(&marker, b"existing installation").unwrap();
            assert!(!is_pristine_install(&path), "{name}");
            std::fs::remove_file(marker).unwrap();
        }
    }
}
