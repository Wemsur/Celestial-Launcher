//! Theseus state management system
use crate::ErrorKind;
use crate::util::fetch::{FetchSemaphore, IoSemaphore};
use anyhow::{Context, anyhow};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, LazyLock};
use tokio::sync::watch::Sender;
use tokio::sync::{Mutex, OnceCell, Semaphore};

use crate::state::instances::watcher::FileWatcher;
use sqlx::SqlitePool;

// Submodules
mod dirs;
pub use self::dirs::*;

mod instance_types;
pub use self::instance_types::*;

pub(crate) mod instances;
pub use self::instances::*;
pub(crate) use self::instances::{StoredOption, StoredPreference};
pub(crate) use self::instances::{
    game_options_sync_is_enabled, load_game_option_preferences,
    load_game_options_sync_state, load_shared_game_options,
    shared_game_options_exist,
};

mod settings;
pub use self::settings::*;

mod onboarding_checklist;
pub use self::onboarding_checklist::*;

mod process;
pub use self::process::*;

mod java_globals;
pub use self::java_globals::*;

mod discord;
pub use self::discord::*;

mod minecraft_auth;
pub use self::minecraft_auth::*;

pub mod minecraft_skins;

mod cache;
pub use self::cache::*;

pub mod content_store;
pub(crate) mod runtime_cache;

mod friends;
pub use self::friends::*;

mod installs;
pub(crate) use self::installs::Installs;

mod instance_locks;
pub(crate) use self::instance_locks::InstanceLocks;

mod presence;
pub use self::presence::Presence;

mod synced_options;
pub(crate) use self::synced_options::SyncedOptions;

mod tunnel;
pub use self::tunnel::*;

pub(crate) mod app_analytics;

pub mod db;
pub(crate) mod db_backup;
mod mr_auth;

pub use self::mr_auth::*;

mod legacy_converter;
pub mod instance_groups;
pub mod libraries;

pub mod attached_world_data;
pub mod hidden_instances;
pub mod server_join_log;

pub mod celestial_db;

// Global state
// RwLock on state only has concurrent reads, except for config dir change which takes control of the State
static STORAGE_READY: OnceCell<()> = OnceCell::const_new();
const MAX_CONCURRENT_INSTALL_JOBS: usize = 3;
enum StartupPhase {
    Pending,
    Ready,
    Failed(String),
}

static LAUNCHER_STATE: OnceCell<Arc<State>> = OnceCell::const_new();
static STATE_STARTUP: LazyLock<Sender<StartupPhase>> =
    LazyLock::new(|| Sender::new(StartupPhase::Pending));
static STATE_STARTUP_LOCK: Mutex<()> = Mutex::const_new(());
pub struct State {
    startup_complete: AtomicBool,
    /// Information on the location of files used in the launcher
    pub directories: DirectoryInfo,
    pub content_store: content_store::ContentStore,

    /// Semaphore used to limit concurrent network requests and avoid errors
    pub fetch_semaphore: FetchSemaphore,
    /// Semaphore used to limit concurrent I/O and avoid errors
    pub io_semaphore: IoSemaphore,
    /// Semaphore to limit concurrent API requests. This is separate from the fetch semaphore
    /// to keep API functionality while the app is performing intensive tasks.
    pub api_semaphore: FetchSemaphore,
    pub(crate) installs: Installs,
    pub(crate) instance_locks: InstanceLocks,
    pub(crate) synced_options: SyncedOptions,

    pub presence: Presence,

    /// App analytics client, `None` on platforms analytics don't support or
    /// when it failed to start.
    pub analytics: Option<modrinth_app_analytics_sdk::AppAnalytics>,

    /// Process manager
    pub process_manager: ProcessManager,

    // NOTE: we explicitly must NOT store the app identifier in the state object,
    // because creating the state object is fallible (e.g. database missing),
    // but we rely on the app identifier to create the state (data dir).
    //
    // /// App identifier string (like com.modrinth.ModrinthApp)
    // pub app_identifier: String,
    pub restart_after_pending_update: AtomicBool,

    pub(crate) pool: SqlitePool,

    /// The Celestial fork's own storage (celestial.db), separate from app.db.
    pub celestial: Arc<celestial_db::CelestialDb>,

    pub(crate) file_watcher: FileWatcher,
}

impl State {
    pub async fn init(app_identifier: String) -> crate::Result<()> {
        let _startup = STATE_STARTUP_LOCK.lock().await;
        let result = LAUNCHER_STATE
            .get_or_try_init(|| async {
                STATE_STARTUP.send_replace(StartupPhase::Pending);
                Self::initialize_state(app_identifier).await
            })
            .await;
        STATE_STARTUP.send_replace(match &result {
            Ok(_) => StartupPhase::Ready,
            Err(error) => StartupPhase::Failed(format!("{error:#}")),
        });
        let state = result?;

        if state
            .startup_complete
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return Ok(());
        }
		STORAGE_READY.get_or_try_init(|| async {
			libraries::ensure_migration_done(state).await?;
			instance_groups::ensure_imported(state).await?;
			Ok::<(), crate::Error>(())
		}).await?;
        state.content_store.recover(None).await?;
        crate::install::recovery::recover_interrupted_jobs(state).await?;
        content_store::migrate(state).await?;
        state
            .startup_complete
            .store(true, std::sync::atomic::Ordering::Release);
        tokio::spawn(async move {
            loop {
                if let Err(error) =
                    content_store::migrate_instance_copies(state).await
                {
                    tracing::warn!("Content copy migration deferred: {error}");
                }
                tokio::time::sleep(std::time::Duration::from_secs(10)).await;
            }
        });
        tokio::spawn(async move {
            let mut interval =
                tokio::time::interval(std::time::Duration::from_secs(600));
            interval.set_missed_tick_behavior(
                tokio::time::MissedTickBehavior::Skip,
            );
            loop {
                interval.tick().await;
                if let Err(error) =
                    crate::api::instance::synced_packs::migrate_store(state)
                        .await
                {
                    tracing::warn!("Synced-pack migration deferred: {error}");
                }
                if let Err(error) =
                    CachedEntry::purge_long_expired(&state.pool).await
                {
                    tracing::warn!("Expired cache cleanup deferred: {error}");
                }
                if let Err(error) =
                    state.content_store.cleanup(state, false).await
                {
                    tracing::debug!(
                        "Shared content cache cleanup deferred: {error}"
                    );
                }
            }
        });

        tokio::task::spawn(async move {
            crate::api::instance::start_game_locale_indexer(Arc::clone(state));
            instances::watcher::watch_instances_init(
                &state.file_watcher,
                &state.directories,
                &state.pool,
            )
            .await;

            if let Err(error) =
                crate::api::instance::monitor_persisted_processes().await
            {
                tracing::error!(
                    "Failed to monitor persisted Minecraft processes: {error}"
                );
            }

            if let Err(error) =
                crate::api::instance::reconcile_all_synced_options().await
            {
                tracing::error!(
                    "Failed to reconcile instance synced options during startup: {error}"
                );
            }

            if let Err(e) = crate::api::instance::migrate_legacy_icons().await {
                tracing::error!("Error migrating legacy instance icons: {e}");
            }

            tokio::spawn(async move {
                if let Err(error) =
                    crate::launcher::refresh_installed_version_info(state).await
                {
                    tracing::error!("Failed to refresh version info: {error}");
                }
            });

            let res = tokio::try_join!(
                state.presence.discord_rpc.clear_to_default(
                    true,
                    &state.pool,
                    &state.process_manager,
                ),
                refresh_all_instances(state),
                Settings::migrate(&state.pool),
                ModrinthCredentials::refresh_all(
                    &state.pool,
                    &state.fetch_semaphore,
                ),
            );

            if let Err(e) = res {
                tracing::error!("Error running discord RPC: {e}");
            }

            let _ = state
                .presence
                .friends_socket
                .connect(
                    &state.pool,
                    &state.api_semaphore,
                    &state.process_manager,
                )
                .await;
            let _ = FriendsSocket::socket_loop(Arc::clone(state)).await;
        });

        Ok(())
    }

    /// Get the current launcher state, waiting for initialization.
    pub async fn get() -> crate::Result<Arc<Self>> {
        if let Some(state) = LAUNCHER_STATE.get() {
            return Ok(Arc::clone(state));
        }

        let mut phases = STATE_STARTUP.subscribe();
        let phase = phases
            .wait_for(|phase| !matches!(phase, StartupPhase::Pending))
            .await
            .expect("the startup sender is static and never dropped");
        match &*phase {
            StartupPhase::Ready => Ok(Arc::clone(
                LAUNCHER_STATE
                    .get()
                    .expect("state is set before startup is marked ready"),
            )),
            StartupPhase::Failed(message) => Err(anyhow!("{message}")),
            StartupPhase::Pending => {
                unreachable!(
                    "wait_for returns only once the phase has left Pending"
                )
            }
        }
    }

    pub fn initialized() -> bool {
        LAUNCHER_STATE.initialized()
    }

    pub fn get_if_initialized() -> Option<Arc<Self>> {
        LAUNCHER_STATE.get().map(Arc::clone)
    }

    #[tracing::instrument]
    async fn initialize_state(
        app_identifier: String,
    ) -> crate::Result<Arc<Self>> {
        crate::automation::ensure_initialized(&app_identifier)?;
        tracing::info!("Connecting to app database");
        let settings_dir = DirectoryInfo::initial_settings_dir_path(
            &app_identifier,
        )
        .ok_or(ErrorKind::FSError(
            "could not find the application directory".to_string(),
        ))?;
        let first_run = dirs::is_pristine_install(&settings_dir)
            && !legacy_converter::has_legacy_installation();
        let store_lock =
            content_store::ContentStore::lock_process(&settings_dir).await?;
        let pool = db::connect(&app_identifier).await?;

        legacy_converter::migrate_legacy_data(&pool).await?;

        tracing::info!("Fetching app settings");
        let mut settings = Settings::get(&pool).await?;
        #[cfg(all(debug_assertions, feature = "test-automation"))]
        {
            let session = crate::automation::session()?;
            for path in settings.custom_dir.iter().chain(settings.prev_custom_dir.iter()) {
                crate::automation::validate_game_path(path)?;
            }
            for key in [crate::api::settings::PENDING_ADOPTION_KEY, "store_directory_move", "store_directory_move_copied"] {
                anyhow::ensure!(content_store::setting(&pool, key).await?.is_none_or(|value| value.is_empty()), "Automation refuses pending directory moves or adoption");
            }
            settings.custom_dir = Some(session.game_dir.to_string_lossy().into_owned());
            settings.prev_custom_dir.clone_from(&settings.custom_dir);
            settings.update(&pool).await?;
            crate::util::io::write(
                session.settings_dir.join("plugins.json"),
                br#"{"plugins":[],"plugins_enabled":false,"hot_reload":false}"#,
            ).await?;
        }
        if first_run
            && !settings.migrated
            && settings.custom_dir.is_none()
            && settings.prev_custom_dir.is_none()
            && let Some(config_dir) = DirectoryInfo::default_config_dir_path()
        {
            settings.custom_dir = Some(config_dir.to_string_lossy().into_owned());
            settings.update(&pool).await?;
        }

        let fetch_semaphore =
            FetchSemaphore(Semaphore::new(settings.max_concurrent_downloads));
        let io_semaphore =
            IoSemaphore(Semaphore::new(settings.max_concurrent_writes));
        let api_semaphore =
            FetchSemaphore(Semaphore::new(settings.max_concurrent_downloads));

        tracing::info!("Initializing directories");
        let pending_adoption = content_store::setting(&pool, crate::api::settings::PENDING_ADOPTION_KEY).await?
            .filter(|value| !value.is_empty());
        let adopted_content_lock = if let Some(pending) = pending_adoption {
            let adoption: crate::Result<_> = async {
                let (old, target): (String, String) = serde_json::from_str(&pending)?;
                let current = settings.custom_dir.as_ref().map(std::path::PathBuf::from).unwrap_or_else(|| settings_dir.clone());
                anyhow::ensure!(dunce::canonicalize(&current)? == dunce::canonicalize(&old)?, "接管前的目录状态已改变，请取消待接管操作");
                anyhow::ensure!(settings.custom_dir == settings.prev_custom_dir, "接管与目录搬迁冲突，请取消待接管操作");
                let target = libraries::validate_game_data_root(std::path::Path::new(&target))?;
                let settings_root = dunce::canonicalize(&settings_dir)?;
                anyhow::ensure!(!target.starts_with(&settings_root) && !settings_root.starts_with(&target), "接管根不能包含数据库目录");
                let _old_content_lock = if dunce::canonicalize(&current)? != settings_root {
                    Some(content_store::ContentStore::lock_process(&current).await?)
                } else {
                    None
                };
                let target_lock = content_store::ContentStore::lock_process(&target).await?;
                crate::api::settings::validate_adoption_state(&pool, &current, &target).await?;
                settings.custom_dir = Some(target.to_string_lossy().into_owned());
                settings.prev_custom_dir.clone_from(&settings.custom_dir);
                let mut tx = pool.begin().await?;
                sqlx::query("UPDATE settings SET custom_dir = ?, prev_custom_dir = ? WHERE id = 0")
                    .bind(&settings.custom_dir).bind(&settings.prev_custom_dir).execute(&mut *tx).await?;
                content_store::set_setting(&mut *tx, crate::api::settings::PENDING_ADOPTION_KEY, "").await?;
                tx.commit().await?;
                Ok(target_lock)
            }.await;
            Some(adoption.context(ErrorKind::DirectoryMoveFailed)?)
        } else {
            DirectoryInfo::move_launcher_directory(
                &mut settings, &pool, &io_semaphore, &app_identifier,
            ).await?;
            None
        };

        let directories =
            DirectoryInfo::init(settings.custom_dir, &app_identifier).await?;
        let content_store = content_store::ContentStore::new(
            &directories,
            pool.clone(),
            store_lock,
            adopted_content_lock,
        )
        .await?;

        tracing::info!("Connecting to celestial database");
        let celestial = Arc::new(
            celestial_db::CelestialDb::connect(&directories.settings_dir)
                .await?,
        );

        let presence = Presence::init()?;

        let analytics = None;

        tracing::info!("Initializing file watcher");
        let file_watcher = instances::watcher::init_watcher().await?;

        let process_manager = ProcessManager::new();

        let state = Arc::new(Self {
            startup_complete: AtomicBool::new(false),
            directories,
            content_store,
            fetch_semaphore,
            io_semaphore,
            api_semaphore,
            installs: Installs::new(),
            instance_locks: InstanceLocks::default(),
            synced_options: SyncedOptions::default(),
            presence,
            analytics,
            process_manager,
            restart_after_pending_update: AtomicBool::new(false),
            pool,
            celestial,
            file_watcher,
            // app_identifier,
        });
		// Import before publishing State so early IPC readers cannot observe empty tables.
		celestial_db::ensure_imported(&state).await?;
		Ok(state)
    }
}
