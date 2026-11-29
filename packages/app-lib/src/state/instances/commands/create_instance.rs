use crate::launcher::get_loader_version_from_profile;
use crate::state::libraries;
use crate::state::instances::{
    ContentSet, ContentSetStatus, ContentSourceKind, Instance,
    InstanceLaunchOverrides, InstanceLink,
    adapters::sqlite::{content_rows, instance_rows},
};
use crate::state::{
    IconConfig, InstanceInstallStage, LauncherFeatureVersion, ModLoader,
    ReleaseChannel, State,
};
use crate::util::fetch;
use crate::util::io;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use tracing::{info, trace};
use uuid::Uuid;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CreateInstance {
    pub name: String,
    pub path: Option<String>,
    pub game_version: String,
    pub loader: ModLoader,
    pub loader_version: Option<String>,
    pub icon_path: Option<String>,
    pub icon_config: Option<IconConfig>,
    pub link: InstanceLink,
    pub library_path: Option<String>,
    /// Explicit format from the frontend (overrides path-based detection).
    /// Accepts "modrinth", "minecraft", or null/missing (falls back to from_path).
    #[serde(default)]
    pub instance_format: Option<String>,
}

pub(crate) async fn create_instance(
    input: CreateInstance,
    state: &State,
) -> crate::Result<Instance> {
    trace!("Creating new instance. {}", input.name);

    // Instances are always JSON-backed and always live inside a registered
    // library — the number of libraries makes no difference. Callers that pass
    // no library (single-library UIs, older call sites) used to fall through to
    // the DB path at `config_dir/profiles/<name>`, which lands outside every
    // library; `find_json_instance` then cannot resolve the instance when the
    // install job completes, so `install_stage` stays at `*_installing` and the
    // card spins forever. Resolve the target library here instead.
    let mut input = input;
    if input.library_path.is_none() {
        if let Some((library_path, library_format)) =
            libraries::resolve_target_library(state).await?
        {
            trace!(
                "No library given for {}, using {library_path}",
                input.name
            );
            if input.instance_format.is_none() {
                input.instance_format =
                    Some(<&str>::from(library_format).to_string());
            }
            input.library_path = Some(library_path);
        }
    }

    let (path, full_path) =
        resolve_instance_path(&input.name, input.path.as_deref(), input.library_path.as_deref(), input.instance_format.as_deref())
            .await?;
    io::create_dir_all(&full_path).await?;

    // JSON-backed instances (multi-library): skip DB, write JSON sidecar only
    if input.library_path.is_some() {
        let loader_version = if input.loader != ModLoader::Vanilla {
            get_loader_version_from_profile(
                &input.game_version,
                input.loader,
                input.loader_version.as_deref(),
                &state.directories,
            )
            .await?
            .map(|value| value.id)
        } else {
            None
        };

        let icon_path =
            resolve_icon_path(input.icon_path.as_deref(), false, state).await?;
        let now = Utc::now();
        let abs_path_str = full_path.to_string_lossy().to_string();
        let instance_id = libraries::instance_id_from_path(&abs_path_str);
        let library_format = input
            .instance_format
            .as_ref()
            .map(|s| libraries::InstanceFormat::from(s.as_str()))
            .unwrap_or_else(|| {
                libraries::InstanceFormat::from_path(
                    input.library_path.as_deref().unwrap_or(""),
                )
            });

        let instance = Instance {
            id: instance_id.clone(),
            path: full_path.to_string_lossy().to_string(),
            applied_content_set_id: None,
            install_stage: InstanceInstallStage::NotInstalled,
            launcher_feature_version: LauncherFeatureVersion::MOST_RECENT,
            update_channel: ReleaseChannel::Release,
            name: input.name,
            icon_path,
            created: now,
            modified: now,
            last_played: None,
            submitted_time_played: 0,
            recent_time_played: 0,
            library_format: library_format.clone(),
        };

        // Write JSON sidecar so instance_list can read game_version/loader
        let instance_json = libraries::InstanceJson {
            name: Some(instance.name.clone()),
            icon_path: instance.icon_path.clone(),
            created: Some(instance.created),
            last_played: instance.last_played,
            game_version: Some(input.game_version.clone()),
            loader: Some(input.loader.as_str().to_string()),
            loader_version,
            link: Some(input.link.clone()),
            submitted_time_played: instance.submitted_time_played,
            recent_time_played: instance.recent_time_played,
            install_stage: InstanceInstallStage::NotInstalled.as_str().to_string(),
            quarantined: false,
            library_format: library_format,
            groups: vec![],
            update_channel: instance.update_channel,
            launch_overrides: None,
        };
        if let Err(e) = instance_json.write_to_dir(&full_path) {
            tracing::warn!(
                "Failed to write instance.json for {}: {e}",
                instance.id
            );
        }

        // Watch the actual directory (pass absolute path directly)
        crate::state::instances::watcher::watch_instance_folder(
            &instance.id,
            &full_path.to_string_lossy(),
            &state.file_watcher,
            &state.directories,
        )
        .await;

        return Ok(instance);
    }

    let result = async {
        info!(
            "Creating instance at path {}",
            &io::canonicalize(&full_path)?.display()
        );

        let loader_version = if input.loader != ModLoader::Vanilla {
            get_loader_version_from_profile(
                &input.game_version,
                input.loader,
                input.loader_version.as_deref(),
                &state.directories,
            )
            .await?
            .map(|value| value.id)
        } else {
            None
        };

        let icon_path =
            resolve_icon_path(input.icon_path.as_deref(), true, state).await?;
        let now = Utc::now();
        let abs_path_str = full_path.to_string_lossy().to_string();
        let instance_id = libraries::instance_id_from_path(&abs_path_str);
        let content_set_id = format!("content-set:{}", Uuid::new_v4());
        let instance = Instance {
            id: instance_id.clone(),
            path: path.clone(),
            applied_content_set_id: Some(content_set_id.clone()),
            install_stage: InstanceInstallStage::NotInstalled,
            launcher_feature_version: LauncherFeatureVersion::MOST_RECENT,
            update_channel: ReleaseChannel::Release,
            name: input.name,
            icon_path,
            created: now,
            modified: now,
            last_played: None,
            submitted_time_played: 0,
            recent_time_played: 0,
            library_format: libraries::InstanceFormat::default(),
        };
        let content_set = ContentSet {
            id: content_set_id,
            instance_id: instance_id.clone(),
            name: "Default".to_string(),
            source_kind: content_source_kind(&input.link),
            status: ContentSetStatus::Available,
            game_version: input.game_version,
            protocol_version: None,
            loader: input.loader,
            loader_version,
            created: now,
            modified: now,
        };
        let launch_overrides =
            InstanceLaunchOverrides::empty(instance_id.clone());

        let mut tx = state.pool.begin_with("BEGIN IMMEDIATE").await?;
        instance_rows::insert_instance(&instance, &mut tx).await?;
        instance_rows::insert_default_instance_sync_preferences(
            &instance_id,
            &mut tx,
        )
        .await?;
        if let Some(icon_config) = &input.icon_config {
            instance_rows::update_instance_icon_config(
                &instance_id,
                Some(icon_config),
                &mut tx,
            )
            .await?;
        }
        content_rows::insert_content_set(&content_set, &mut tx).await?;
        instance_rows::upsert_instance_link(&instance_id, &input.link, &mut tx)
            .await?;
        instance_rows::upsert_instance_launch_overrides(
            &launch_overrides,
            &mut tx,
        )
        .await?;
        tx.commit().await?;

        crate::state::instances::watcher::watch_instance_folder(
            &instance.id,
            &instance.path,
            &state.file_watcher,
            &state.directories,
        )
        .await;
        if let Err(error) =
            crate::api::instance::reconcile_instance_synced_options(
                &instance.id,
            )
            .await
        {
            tracing::warn!(
                "Failed to reconcile synced options for newly created instance {}: {error}",
                instance.id
            );
        }

        // Write JSON sidecar so instance_list can read game_version/loader
        // without relying on filesystem detection.
        let instance_json = libraries::InstanceJson {
            name: Some(instance.name.clone()),
            icon_path: instance.icon_path.clone(),
            created: Some(instance.created),
            last_played: instance.last_played,
            game_version: Some(content_set.game_version.clone()),
            loader: Some(input.loader.as_str().to_string()),
            loader_version: content_set.loader_version.clone(),
            link: Some(input.link.clone()),
            submitted_time_played: instance.submitted_time_played,
            recent_time_played: instance.recent_time_played,
            install_stage: crate::state::InstanceInstallStage::Installed.as_str().to_string(),
            quarantined: false,
            library_format: libraries::InstanceFormat::default(),
            groups: vec![],
            update_channel: instance.update_channel,
            launch_overrides: None,
        };
        if let Err(e) = instance_json.write_to_dir(&full_path) {
            tracing::warn!(
                "Failed to write instance.json for {}: {e}",
                instance.id
            );
        }

        Ok(instance)
    }
    .await;

    if result.is_err() {
        let _ = io::remove_dir_all(&full_path).await;
    }

    // Whether the create succeeded or was rolled back, the directory set moved.
    libraries::invalidate_instance_list_cache();

    result
}

async fn resolve_instance_path(
    name: &str,
    path: Option<&str>,
    library_path: Option<&str>,
    instance_format: Option<&str>,
) -> crate::Result<(String, std::path::PathBuf)> {
    let base_path = path
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| sanitize_instance_name(name));
    crate::state::content_store::validate_relative(&base_path)?;
    let mut path = base_path.clone();
    let state = State::get().await?;
    let library_format = if let Some(lib) = library_path {
        instance_format
            .map(libraries::InstanceFormat::from)
            .unwrap_or_else(|| libraries::InstanceFormat::from_path(lib))
    } else {
        libraries::InstanceFormat::default()
    };
    let full_path = if let Some(lib) = library_path {
        let lib_path = std::path::Path::new(lib);
        libraries::resolve_instance_dir_for_library(lib_path, &path, &library_format)
    } else {
        libraries::resolve_instance_dir(&state, &path)
    };

    if path_available(&path, &full_path, &state.pool).await? {
        return Ok((path, full_path));
    }

    let mut which = 1;
    loop {
        path = format!("{base_path} ({which})");
        let full_path = if let Some(lib) = library_path {
            let lib_path = std::path::Path::new(lib);
            libraries::resolve_instance_dir_for_library(lib_path, &path, &library_format)
        } else {
            libraries::resolve_instance_dir(&state, &path)
        };

        if path_available(&path, &full_path, &state.pool).await? {
            return Ok((path, full_path));
        }

        which += 1;
    }
}

async fn path_available(
    path: &str,
    full_path: &std::path::Path,
    pool: &SqlitePool,
) -> crate::Result<bool> {
    if full_path.exists() {
        return Ok(false);
    }

    Ok(instance_rows::get_instance_by_path(path, pool)
        .await?
        .is_none())
}

pub(crate) async fn resolve_icon_path(
    icon_path: Option<&str>,
    ignore_remote_icon_errors: bool,
    state: &State,
) -> crate::Result<Option<String>> {
    let Some(icon) = icon_path else {
        return Ok(None);
    };

    let file = if icon.starts_with("https://") || icon.starts_with("http://") {
        let cached = async {
            let bytes = fetch::fetch(
                icon,
                None,
                None,
                None,
                &state.fetch_semaphore,
                &state.pool,
            )
            .await?;
            crate::api::instance::cache_icon(bytes, state).await
        }
        .await;
        match cached {
            Ok(file) => file,
            Err(error) if ignore_remote_icon_errors => {
                tracing::warn!(
                    icon,
                    "Error while getting instance icon: {error}"
                );
                return Ok(None);
            }
            Err(error) => return Err(error),
        }
    } else {
        crate::api::instance::cache_icon_from_path(
            &state.directories.caches_dir().join(icon),
            state,
        )
        .await?
    };

    Ok(Some(file.to_string_lossy().to_string()))
}

fn content_source_kind(link: &InstanceLink) -> ContentSourceKind {
    match link {
        InstanceLink::Unmanaged => ContentSourceKind::Local,
        InstanceLink::ModrinthModpack { .. } => {
            ContentSourceKind::ModrinthModpack
        }
        InstanceLink::ServerProject { .. }
        | InstanceLink::ServerProjectModpack { .. } => {
            ContentSourceKind::ServerProject
        }
        InstanceLink::ModrinthHosting { .. } => {
            ContentSourceKind::ModrinthHosting
        }
        InstanceLink::ImportedModpack { .. } => {
            ContentSourceKind::ImportedModpack
        }
        InstanceLink::SharedInstance { .. } => {
            ContentSourceKind::SharedInstance
        }
    }
}

/// Turn a user-supplied instance name into a safe directory name.
///
/// Separators and characters Windows forbids are replaced, but that alone is
/// not enough: a name of `..` (or `.`) contains none of those and would resolve
/// to the library's parent directory, so `instance.json` would be written
/// outside the library. A name that is entirely dots is therefore replaced too,
/// and the result is never empty.
fn sanitize_instance_name(input: &str) -> String {
    let replaced = input.replace(
        ['/', '\\', '?', '*', ':', '\'', '\"', '|', '<', '>', '!'],
        "_",
    );
    let trimmed = replaced.trim().trim_end_matches('.');
    if trimmed.is_empty() {
        "Instance".to_string()
    } else {
        trimmed.to_string()
    }
}
