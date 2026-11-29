use crate::State;
use crate::state::content_store::{
    FileContent, InstanceFileStatus, InstanceFileStorage, content_file_path,
    file_path_on_disk,
};
use crate::state::instances::adapters::{filesystem, sqlite};
use crate::state::instances::{ContentItem, Instance, InstanceFile};
use crate::state::libraries;
use crate::state::{
    CachedEntry, InstanceInstallStage, ProjectType, file_hash_cache_key,
};
use chrono::Utc;
use sha1_smol::Sha1;
use std::collections::{HashMap, HashSet};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};
use tokio::task::spawn_blocking;
use uuid::Uuid;

const CONTENT_CACHE_VERSION: &str = "v1";
const CONTENT_CACHE_FILE_NAME: &str = "content_cache.json";

/// Read buffer for streaming SHA1. Files are hashed incrementally rather than
/// slurped: a modpack instance can hold 500 MiB of jars, and `read_to_end` on
/// every one of them is both a memory spike and slower than a fixed buffer that
/// stays in cache.
const HASH_READ_BUFFER: usize = 512 * 1024;

/// Upper bound on concurrent hashing tasks. SHA1 of a large jar is CPU bound
/// once the bytes are in the page cache, so this scales with cores, but there is
/// no point saturating every core of a 32-thread machine for a background job.
const MAX_HASH_TASKS: usize = 8;

/// Minimum gap between two background refreshes of the same instance. Without
/// it, every navigation to an instance page (and every query the page fires)
/// kicks off its own full rescan of the same directory.
const BACKGROUND_REFRESH_INTERVAL: Duration = Duration::from_secs(60);

/// When each instance last had a background content refresh started.
static LAST_BACKGROUND_REFRESH: LazyLock<Mutex<HashMap<String, Instant>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Schema of the resolved-items side of the content cache. Bump when the shape
/// of `ContentItem` changes in a way that makes older entries wrong; a mismatch
/// is treated as a miss, never as an error.
const CONTENT_ITEMS_SCHEMA: u32 = 1;

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct ContentCacheFile {
    version: String,
    scanned_at: u64,
    files: Vec<ContentCacheEntry>,
    /// Set when the file list is known to be out of date but the recorded
    /// hashes are still worth keeping. Readers must rescan; hashers may still
    /// reuse `sha1` for files whose size and mtime are unchanged.
    #[serde(default)]
    stale: bool,
    /// Fully resolved content items for the file list in `files`, so a second
    /// open needs neither SQLite nor the network. Kept honest by a fingerprint
    /// rather than a timestamp — see [`load_cached_content_items`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    items: Option<ContentItemsCache>,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct ContentItemsCache {
    schema: u32,
    /// Fingerprint of the file list these items were derived from. The items are
    /// only reusable while it still matches the cached file list.
    files_fingerprint: String,
    items: Vec<ContentItem>,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct ContentCacheEntry {
    relative_path: String,
    file_name: String,
    enabled: bool,
    size: u64,
    hash_cache_key: String,
    sha1: String,
}

/// Whether a content sync may answer from the on-disk cache.
///
/// The cache lives next to the instance and is only consulted for JSON-backed
/// instances. `Bypass` is required whenever the caller must observe writes that
/// just happened — reading the cache would hand back the pre-write file list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ContentSyncFreshness {
    UseCache,
    Bypass,
}

impl ContentSyncFreshness {
    /// `MustRevalidate` means "ignore every cache", including this one.
    pub(crate) fn from_cache_behaviour(
        cache_behaviour: Option<crate::state::CacheBehaviour>,
    ) -> Self {
        if matches!(
            cache_behaviour,
            Some(crate::state::CacheBehaviour::MustRevalidate)
        ) {
            Self::Bypass
        } else {
            Self::UseCache
        }
    }
}
use super::content_mutation::{
    ContentChange, ContentChangeResult, InstanceContent,
};

pub(crate) async fn sync_content_files(
    instance_id: &str,
    state: &State,
) -> crate::Result<Vec<InstanceFile>> {
    sync_content_files_with_freshness(
        instance_id,
        ContentSyncFreshness::UseCache,
        state,
    )
    .await
}

/// Force a filesystem rescan of an instance, ignoring the on-disk cache.
///
/// The file watcher must use this: it fires *because* the directory changed, so
/// answering from the cache written before that change hands back the old list.
/// Rescanning is cheap now that unchanged files reuse their recorded SHA1.
pub(crate) async fn resync_content_files(
    instance_id: &str,
    state: &State,
) -> crate::Result<Vec<InstanceFile>> {
    sync_content_files_with_freshness(
        instance_id,
        ContentSyncFreshness::Bypass,
        state,
    )
    .await
}

async fn sync_content_files_with_freshness(
    instance_id: &str,
    freshness: ContentSyncFreshness,
    state: &State,
) -> crate::Result<Vec<InstanceFile>> {
    tracing::info!("sync_content_files called for instance '{}'", instance_id);
    let instance =
        sqlite::instance_rows::get_instance_by_id(instance_id, &state.pool)
            .await?;

    let instance = match instance {
        Some(inst) => inst,
        None => {
            // JSON-backed instances: find the Instance struct and sync it directly
            let json_instances =
                libraries::list_instances_from_json(state).await?;
            if let Some(inst) = json_instances
                .into_iter()
                .find(|i| i.id == instance_id)
            {
                tracing::info!(
                    "sync_content_files: found JSON instance, syncing {} files",
                    inst.id
                );
                return sync_instance_content_files_with_freshness(
                    &inst, freshness, state,
                )
                .await;
            }
            tracing::warn!(
                "sync_content_files: instance '{}' not found in DB or JSON",
                instance_id
            );
            return Err(
                crate::ErrorKind::InputError("Unknown instance".to_string())
                    .into(),
            );
        }
    };

    sync_instance_content_files_with_freshness(&instance, freshness, state).await
}

pub(crate) async fn sync_instance_content_files_with_freshness(
    instance: &Instance,
    freshness: ContentSyncFreshness,
    state: &State,
) -> crate::Result<Vec<InstanceFile>> {
    if instance.is_json_backed() {
        sync_json_instance_content_files(instance, freshness, state).await
    } else {
        sync_db_instance_content_files(instance, state).await
    }
}

/// Path of the JSON-backed content cache for an instance.
fn content_cache_path(instance: &Instance, state: &State) -> PathBuf {
    libraries::resolve_instance_dir(state, &instance.path)
        .join(CONTENT_CACHE_FILE_NAME)
}

/// Mark the cached content list as out of date so the next sync rescans.
///
/// Every code path that adds, removes, or renames a content file must call this,
/// otherwise readers keep seeing the pre-write list until a background refresh
/// happens to land.
///
/// The file is flagged rather than deleted. Deleting it would also throw away
/// every recorded SHA1, so installing a single mod would force a full re-hash of
/// the whole instance on the next open; keeping the entries lets the rescan reuse
/// the hashes of the files that did not change. The resolved item list is
/// dropped, since it describes a file list that no longer exists.
pub(crate) async fn invalidate_content_cache(
    instance: &Instance,
    state: &State,
) {
    if !instance.is_json_backed() {
        return;
    }
    forget_background_refresh(&instance.id);
    let path = content_cache_path(instance, state);
    match load_content_cache(&path) {
        Ok(Some(mut cache)) => {
            cache.stale = true;
            cache.items = None;
            if let Err(error) = write_content_cache(&path, &cache) {
                tracing::warn!(
                    "Failed to flag content cache at '{}' as stale: {error}",
                    path.display(),
                );
            }
        }
        // Nothing cached, or a cache we cannot parse: removing it is the
        // desired end state either way.
        Ok(None) | Err(_) => match tokio::fs::remove_file(&path).await {
            Ok(()) => {}
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => tracing::warn!(
                "Failed to invalidate content cache at '{}': {error}",
                path.display(),
            ),
        },
    }
}

// ─── Resolved item cache (skips SQLite and the network on a second open) ──────

/// Fingerprint of a synced file list.
///
/// Identifies *what* the resolved items were derived from, rather than *when* —
/// a timestamp would have to be matched against a snapshot that a background
/// refresh can replace at any moment, whereas this compares the lists
/// themselves. Order-insensitive; covers everything that can change an item.
pub(crate) fn instance_files_fingerprint(files: &[InstanceFile]) -> String {
    fingerprint(files.iter().filter(|file| !file.missing).map(|file| {
        (file.relative_path.as_str(), file.sha1.as_str(), file.enabled)
    }))
}

fn fingerprint<'a>(
    entries: impl Iterator<Item = (&'a str, &'a str, bool)>,
) -> String {
    let mut keys = entries.collect::<Vec<_>>();
    keys.sort_unstable();
    let mut hasher = Sha1::new();
    for (path, sha1, enabled) in keys {
        hasher.update(path.as_bytes());
        hasher.update(b"\0");
        hasher.update(sha1.as_bytes());
        hasher.update(if enabled { b"\x01" } else { b"\x00" });
    }
    hasher.digest().to_string()
}

fn cache_files_fingerprint(entries: &[ContentCacheEntry]) -> String {
    fingerprint(entries.iter().map(|entry| {
        (
            entry.relative_path.as_str(),
            entry.sha1.as_str(),
            entry.enabled,
        )
    }))
}

/// Resolved items for the file list currently on disk, if a previous run stored
/// them for exactly that list.
pub(crate) fn load_cached_content_items(
    instance: &Instance,
    state: &State,
) -> Option<Vec<ContentItem>> {
    if !instance.is_json_backed() {
        return None;
    }
    let cache =
        load_content_cache(&content_cache_path(instance, state)).ok()??;
    if cache.stale {
        return None;
    }
    let expected = cache_files_fingerprint(&cache.files);
    let items = cache.items?;
    (items.schema == CONTENT_ITEMS_SCHEMA
        && items.files_fingerprint == expected)
        .then_some(items.items)
}

/// Content SHA1s straight from the on-disk cache — no scan, no hashing, no SQL.
///
/// `None` for DB-backed instances (their files live in `instance_files`) and when
/// no cache has been written yet. A stale cache is still returned: for questions
/// like "is this project already installed here" a slightly old file list beats no
/// answer, and the alternative is a full rescan of every instance.
pub(crate) fn cached_content_hashes(
    instance: &Instance,
    state: &State,
) -> Option<Vec<String>> {
    if !instance.is_json_backed() {
        return None;
    }
    let cache =
        load_content_cache(&content_cache_path(instance, state)).ok()??;
    Some(cache.files.into_iter().map(|entry| entry.sha1).collect())
}

/// Store resolved items against the file list they were derived from.
///
/// Awaited rather than fire-and-forget: a background completion pass notifies the
/// frontend as soon as it finishes, and the refetch that follows reads this cache.
/// Returning before the write landed would hand back the very data the pass just
/// replaced. A no-op when the cached file list has moved on, so a slow resolve can
/// never publish items for a list that has already been replaced.
pub(crate) async fn store_cached_content_items(
    instance: &Instance,
    state: &State,
    files_fingerprint: String,
    items: Vec<ContentItem>,
) {
    if !instance.is_json_backed() {
        return;
    }
    let path = content_cache_path(instance, state);
    let write = tokio::task::spawn_blocking(move || {
        let Ok(Some(mut cache)) = load_content_cache(&path) else {
            return;
        };
        if cache.stale
            || cache_files_fingerprint(&cache.files) != files_fingerprint
        {
            return;
        }
        cache.items = Some(ContentItemsCache {
            schema: CONTENT_ITEMS_SCHEMA,
            files_fingerprint,
            items,
        });
        if let Err(error) = write_content_cache(&path, &cache) {
            tracing::warn!(
                "Failed to store resolved content items at '{}': {error}",
                path.display(),
            );
        }
    })
    .await;
    if let Err(error) = write {
        tracing::warn!("Content item cache write task failed: {error}");
    }
}

/// Kick the throttled background rescan for an instance whose file list was not
/// read through [`sync_instance_content_files_with_freshness`].
///
/// The resolved-item fast path returns before the sync runs, so it has to
/// arrange the revalidation itself — otherwise an instance that always hits the
/// item cache would never notice a file appearing on disk.
pub(crate) fn spawn_content_refresh_for_instance(
    instance: &Instance,
    state: &State,
) {
    if !instance.is_json_backed() {
        return;
    }
    let path = content_cache_path(instance, state);
    let Ok(Some(cache)) = load_content_cache(&path) else {
        return;
    };
    if cache.stale {
        return;
    }
    spawn_content_refresh(instance.id.clone(), path, cache.scanned_at);
}

// ─── JSON-backed path: file-based cache ──────────────────────────────────────

/// Loads content for a JSON-backed instance from its local JSON cache, falling
/// back to a full filesystem scan if the cache is absent or bypassed.
async fn sync_json_instance_content_files(
    instance: &Instance,
    freshness: ContentSyncFreshness,
    state: &State,
) -> crate::Result<Vec<InstanceFile>> {
    let cache_path = content_cache_path(instance, state);

    // Try loading cached data first — this is near-instant.
    if freshness == ContentSyncFreshness::UseCache
        && let Some(cache) = load_content_cache(&cache_path)?
        && !cache.stale
    {
        let scanned_at = cache.scanned_at;
        let instance_files: Vec<InstanceFile> = cache
            .files
            .into_iter()
            .map(|entry| InstanceFile {
                id: cache_instance_file_id(&entry),
                instance_id: instance.id.clone(),
                relative_path: entry.relative_path,
                file_name: entry.file_name,
                enabled: entry.enabled,
                sha1: entry.sha1,
                size: entry.size,
                missing: false,
                added_at: Utc::now(),
                modified_at: Utc::now(),
            })
            .collect();

        // Fire-and-forget background refresh so subsequent calls get fresh
        // data without blocking the UI. Throttled: several queries can ask for
        // the same instance's content within a second of each other.
        spawn_content_refresh(instance.id.clone(), cache_path, scanned_at);
        return Ok(instance_files);
    }

    // Full filesystem scan (slow path, result is cached for next time).
    sync_json_instance_content_files_internal(instance, state, cache_path, None)
        .await
}

/// Whether a background refresh for this instance may start now.
///
/// Records the start time on success, so concurrent callers cannot both pass.
fn claim_background_refresh(instance_id: &str) -> bool {
    let Ok(mut last) = LAST_BACKGROUND_REFRESH.lock() else {
        // A poisoned lock only means some earlier task panicked; skipping the
        // refresh is the safe reading.
        return false;
    };
    let now = Instant::now();
    let recent = last.get(instance_id).is_some_and(|previous| {
        now.duration_since(*previous) < BACKGROUND_REFRESH_INTERVAL
    });
    if recent {
        return false;
    }
    last.insert(instance_id.to_string(), now);
    true
}

/// Clear the throttle so the next read refreshes immediately. Called when the
/// content is known to have changed, where waiting out the interval would mean
/// serving a list we already know is wrong.
fn forget_background_refresh(instance_id: &str) {
    if let Ok(mut last) = LAST_BACKGROUND_REFRESH.lock() {
        last.remove(instance_id);
    }
}

/// Background task: re-scan the filesystem and overwrite the cache.
///
/// `expected_scanned_at` is the stamp of the cache this refresh was started
/// from; the rescan is only published if that cache is still the current one.
fn spawn_content_refresh(
    instance_id: String,
    cache_path: PathBuf,
    expected_scanned_at: u64,
) {
    if !claim_background_refresh(&instance_id) {
        return;
    }
    tokio::spawn(async move {
        let state = match State::get().await {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!(
                    "Background content refresh failed to get state for '{}': {}",
                    instance_id,
                    e
                );
                return;
            }
        };
        if let Err(e) = sync_json_instance_content_files_internal_from_id(
            &instance_id,
            &state,
            cache_path,
            Some(expected_scanned_at),
        )
        .await
        {
            tracing::warn!(
                "Background content refresh failed for '{}': {}",
                instance_id,
                e
            );
        }
    });
}

async fn sync_json_instance_content_files_internal_from_id(
    instance_id: &str,
    state: &State,
    cache_path: PathBuf,
    expected_scanned_at: Option<u64>,
) -> crate::Result<Vec<InstanceFile>> {
    let json_instances = libraries::list_instances_from_json(state).await?;
    let instance = json_instances
        .into_iter()
        .find(|i| i.id == instance_id)
        .ok_or_else(|| {
            crate::ErrorKind::InputError(format!(
                "Instance '{}' not found for background refresh",
                instance_id
            ))
        })?;
    sync_json_instance_content_files_internal(
        &instance,
        state,
        cache_path,
        expected_scanned_at,
    )
    .await
}

async fn sync_json_instance_content_files_internal(
    instance: &Instance,
    state: &State,
    cache_path: PathBuf,
    expected_scanned_at: Option<u64>,
) -> crate::Result<Vec<InstanceFile>> {
    let _content_lock = state.instance_locks.lock_content(&instance.id).await;
    let instance_dir =
        libraries::resolve_instance_dir(state, &instance.path);
    tracing::info!(
        "sync_json_content_files: scanning directory '{}'",
        instance_dir.display()
    );
    let scanned = filesystem::scan_content_files(&instance_dir)?;

    // Hashes recorded by the previous scan. Reusable because the key embeds the
    // file's size and mtime, so a hit proves the bytes are unchanged.
    let previous = load_content_cache(&cache_path).ok().flatten();
    let known_hashes = previous
        .as_ref()
        .map(|cache| {
            cache
                .files
                .iter()
                .map(|entry| {
                    (entry.hash_cache_key.clone(), entry.sha1.clone())
                })
                .collect::<HashMap<_, _>>()
        })
        .unwrap_or_default();

    let hashes_by_key = hash_scanned_files(
        &instance_dir,
        &scanned,
        &known_hashes,
    )
    .await?;

    let now = Utc::now();
    let mut cache_entries = Vec::with_capacity(scanned.len());
    for file in scanned {
        // Owned, and the hash copied out, so nothing still borrows `file` when
        // its fields move into the entry below.
        let hash_key = hash_key_for(&file).to_string();
        let Some(sha1) = hashes_by_key.get(&hash_key).cloned() else {
            continue;
        };
        cache_entries.push(ContentCacheEntry {
            relative_path: file.relative_path,
            file_name: file.file_name,
            enabled: file.enabled,
            size: file.size,
            hash_cache_key: hash_key,
            sha1,
        });
    }

    // Persist cache so next open is instant. A background refresh must not
    // resurrect a list that was invalidated (or already replaced) while it was
    // scanning: it only publishes when the cache it started from is still there,
    // unflagged, and unchanged.
    let current = load_content_cache(&cache_path).ok().flatten();
    let may_publish = match expected_scanned_at {
        None => true,
        Some(expected) => current
            .as_ref()
            .is_some_and(|cache| !cache.stale && cache.scanned_at == expected),
    };
    if may_publish {
        // Resolved items survive a rescan only when the rescan found exactly the
        // same files; otherwise they describe a list that no longer exists.
        let new_fingerprint = cache_files_fingerprint(&cache_entries);
        let items = current.and_then(|cache| cache.items).filter(|items| {
            items.files_fingerprint == new_fingerprint
        });
        let cache = ContentCacheFile {
            version: CONTENT_CACHE_VERSION.to_string(),
            scanned_at: now.timestamp_millis() as u64,
            files: cache_entries.clone(),
            stale: false,
            items,
        };
        if let Err(e) = write_content_cache(&cache_path, &cache) {
            tracing::warn!(
                "sync_json_content_files: failed to write cache at '{}': {}",
                cache_path.display(),
                e
            );
        }
    } else {
        tracing::info!(
            "sync_json_content_files: dropping stale background refresh for '{}'",
            instance.id,
        );
    }

    let files = cache_entries
        .into_iter()
        .map(|entry| InstanceFile {
            id: cache_instance_file_id(&entry),
            instance_id: instance.id.clone(),
            relative_path: entry.relative_path,
            file_name: entry.file_name,
            enabled: entry.enabled,
            sha1: entry.sha1,
            size: entry.size,
            missing: false,
            added_at: now,
            modified_at: now,
        })
        .collect();

    Ok(files)
}

// ─── DB-backed path: keeps existing SQLite logic ─────────────────────────────

async fn sync_db_instance_content_files(
    instance: &Instance,
    state: &State,
) -> crate::Result<Vec<InstanceFile>> {
    let (snapshot, known_files, known_bindings) = {
        let instance_content =
            InstanceContent::lock(&instance.id, state).await?;
        let instance = instance_content.instance();
        if matches!(
            instance.install_stage,
            InstanceInstallStage::MinecraftInstalling
                | InstanceInstallStage::PackInstalling
        ) {
            return sqlite::content_rows::get_instance_files(
                &instance.id,
                &state.pool,
            )
            .await;
        }
        let snapshot = filesystem::scan_content_files(&libraries::resolve_instance_dir(state, &instance.path))?
        .into_iter()
        .map(|file| (file.relative_path.clone(), file))
        .collect::<HashMap<_, _>>();
        let known_files =
            sqlite::content_rows::get_instance_files(&instance.id, &state.pool)
                .await?;
        let known_bindings = crate::state::content_store::instance_storage(
            &state.pool,
            &instance.id,
        )
        .await?
        .into_iter()
        .map(|binding| (binding.file_id.clone(), binding))
        .collect::<HashMap<_, _>>();
        (snapshot, known_files, known_bindings)
    };

    // Warm hashes without the store lock; their stamps are checked again below.
    let mut changed_outside = HashSet::new();
    for file in &known_files {
        if let Some(binding) = known_bindings.get(&file.id)
            && changed_outside_app(instance, file, binding, state)
                .await
                .unwrap_or(false)
        {
            changed_outside.insert(file.id.clone());
        }
    }

    let managed_paths = known_files
        .iter()
        .filter(|file| {
            known_bindings.contains_key(&file.id)
                && !changed_outside.contains(&file.id)
        })
        .map(|file| file.relative_path.trim_end_matches(".disabled"))
        .collect::<HashSet<_>>();
    let cache_keys = snapshot
        .values()
        .filter(|file| {
            !managed_paths
                .contains(file.relative_path.trim_end_matches(".disabled"))
        })
        .map(|file| file.hash_cache_key.as_str())
        .collect::<Vec<_>>();
    let hashes = CachedEntry::get_file_hash_many(
        &cache_keys,
        None,
        &state.pool,
        &state.api_semaphore,
    )
    .await?;
    let hashes_by_key = hashes
        .into_iter()
        .map(|hash| {
            (
                file_hash_cache_key(
                    hash.size,
                    hash.modified_at_ns,
                    hash.path.trim_end_matches(".disabled"),
                ),
                hash,
            )
        })
        .collect::<HashMap<_, _>>();

    let instance_content = InstanceContent::lock(&instance.id, state).await?;
    let instance = instance_content.instance();
    if matches!(
        instance.install_stage,
        InstanceInstallStage::MinecraftInstalling
            | InstanceInstallStage::PackInstalling
    ) {
        return sqlite::content_rows::get_instance_files(
            &instance.id,
            &state.pool,
        )
        .await;
    }
    let running =
        crate::state::instance_has_running_process(&instance.id, state).await?;
    let renamed =
        !running && reconcile_instance_renames(instance, state).await?;
    let mut existing =
        sqlite::content_rows::get_instance_files(&instance.id, &state.pool)
            .await?;
    let mut bindings = crate::state::content_store::instance_storage(
        &state.pool,
        &instance.id,
    )
    .await?
    .into_iter()
    .map(|binding| (binding.file_id.clone(), binding))
    .collect::<HashMap<_, _>>();
    let scanned = filesystem::scan_content_files(&libraries::resolve_instance_dir(state, &instance.path))?;
    let normalized = normalize_legacy_content_files(
        instance, &existing, &bindings, &scanned, state,
    )
    .await?;
    if normalized {
        existing =
            sqlite::content_rows::get_instance_files(&instance.id, &state.pool)
                .await?;
    }
    let mut unbound = HashSet::new();
    for file in &existing {
        if changed_outside.contains(&file.id)
            && let Some(binding) = bindings.get(&file.id)
            && changed_outside_app(instance, file, binding, state).await?
        {
            unbound.insert(file.id.clone());
        }
    }
    bindings.retain(|file_id, _| !unbound.contains(file_id));
    let existing_by_path = existing
        .iter()
        .map(|file| (file.relative_path.as_str(), file))
        .collect::<HashMap<_, _>>();
    let existing_by_id = existing
        .iter()
        .map(|file| (file.id.as_str(), file))
        .collect::<HashMap<_, _>>();
    let managed_by_path = existing
        .iter()
        .filter(|file| bindings.contains_key(&file.id))
        .map(|file| (file.relative_path.trim_end_matches(".disabled"), file))
        .collect::<HashMap<_, _>>();
    let mut canonical_paths = HashSet::new();
    let mut duplicate_paths = HashSet::new();
    for file in &scanned {
        let canonical = file.relative_path.trim_end_matches(".disabled");
        if !canonical_paths.insert(canonical) {
            duplicate_paths.insert(canonical);
        }
    }
    let mut files = Vec::new();
    let mut saved_files = HashSet::new();
    for previous in &existing {
        let Some(binding) = bindings.get(&previous.id) else {
            continue;
        };
        let mut file = previous.clone();
        let content = state.content_store.file_content(previous).await?;
        let stored = matches!(content, FileContent::Stored { .. });
        let file_status = state
            .content_store
            .check_instance_file_cached(instance, previous, binding)
            .await?;
        file.missing = !stored || file_status != InstanceFileStatus::Healthy;
        if !file.enabled
            && file.missing
            && stored
            && file_status == InstanceFileStatus::Missing
            && !running
        {
            file = match instance_content
                .apply_change(ContentChange::Toggle {
                    project_path: &file.relative_path,
                    desired_enabled: Some(false),
                })
                .await?
            {
                ContentChangeResult::File(file) => file,
                _ => unreachable!("repair mutations return a content file"),
            };
            saved_files.insert(file.id.clone());
        }
        if file.missing != previous.missing {
            file.modified_at = Utc::now();
        }
        files.push(file);
    }
    for scanned in &scanned {
        let canonical_path =
            scanned.relative_path.trim_end_matches(".disabled");
        let previous = existing_by_path
            .get(scanned.relative_path.as_str())
            .or_else(|| {
                (!duplicate_paths.contains(canonical_path))
                    .then(|| existing_by_path.get(canonical_path))
                    .flatten()
            })
            .copied();
        if let Some(file) = managed_by_path.get(canonical_path) {
            if content_file_path(file) != scanned.relative_path {
                tracing::warn!(
                    instance_id = %instance.id,
                    path = %scanned.relative_path,
                    "Ignoring content at the inactive form of a managed path"
                );
            }
            continue;
        }
        let Some(hash) = hashes_by_key
            .get(scanned.hash_cache_key.trim_end_matches(".disabled"))
            .filter(|_| {
                snapshot
                    .get(&scanned.relative_path)
                    .is_some_and(|previous| {
                        previous.hash_cache_key == scanned.hash_cache_key
                            && previous.is_symlink == scanned.is_symlink
                            && previous.has_linked_parent
                                == scanned.has_linked_parent
                    })
            })
        else {
            if let Some(previous) = previous {
                let mut file = previous.clone();
                file.missing = false;
                files.push(file);
            }
            continue;
        };
        let mut file = InstanceFile {
            id: previous
                .map(|file| file.id.clone())
                .unwrap_or_else(instance_file_id),
            instance_id: instance.id.clone(),
            relative_path: scanned.relative_path.clone(),
            file_name: scanned.file_name.clone(),
            enabled: scanned.enabled,
            sha1: hash.hash.clone(),
            size: scanned.size,
            missing: false,
            added_at: previous
                .map(|file| file.added_at)
                .unwrap_or_else(Utc::now),
            modified_at: Utc::now(),
        };
        if let Some(previous) = previous {
            file.relative_path.clone_from(&previous.relative_path);
            file.file_name.clone_from(&previous.file_name);
            if is_content_unchanged(&file, previous) {
                file.modified_at = previous.modified_at;
            }
        } else if !duplicate_paths.contains(canonical_path) {
            file.relative_path = canonical_path.to_string();
            file.file_name =
                scanned.file_name.trim_end_matches(".disabled").to_string();
        }
        files.push(file);
    }
    let present_ids = files
        .iter()
        .map(|file| file.id.as_str())
        .collect::<HashSet<_>>();
    let missing = existing
        .iter()
        .filter(|file| !present_ids.contains(file.id.as_str()) && !file.missing)
        .collect::<Vec<_>>();
    let changed = renamed
        || normalized
        || !unbound.is_empty()
        || !missing.is_empty()
        || files.iter().any(|file| {
            existing
                .iter()
                .find(|previous| previous.id == file.id)
                .is_none_or(|previous| {
                    previous.missing != file.missing
                        || previous.enabled != file.enabled
                        || previous.sha1 != file.sha1
                        || previous.relative_path != file.relative_path
                })
        });
    let mut tx = state.pool.begin_with("BEGIN IMMEDIATE").await?;
    for file_id in &unbound {
        crate::state::content_store::remove_file_storage(&mut tx, file_id)
            .await?;
    }
    for file in missing {
        sqlite::content_rows::set_instance_file_missing(
            &file.id, true, &mut tx,
        )
        .await?;
    }
    let mut stored = Vec::new();
    for file in files {
        if saved_files.contains(&file.id)
            || existing_by_id
                .get(file.id.as_str())
                .is_some_and(|previous| {
                    is_content_unchanged(&file, previous)
                        && file.modified_at.timestamp()
                            == previous.modified_at.timestamp()
                })
        {
            stored.push(file);
        } else {
            stored.push(
                sqlite::content_rows::upsert_instance_file(&file, &mut tx)
                    .await?,
            );
        }
    }
    tx.commit().await?;
    if changed {
        super::mark_shared_instance_stale(&instance.id, &state.pool).await?;
        crate::api::instance::queue_game_locale_index();
    }
    Ok(stored)
}

async fn changed_outside_app(
    instance: &Instance,
    file: &InstanceFile,
    binding: &InstanceFileStorage,
    state: &State,
) -> crate::Result<bool> {
    Ok(
        match state
            .content_store
            .check_instance_file_cached(instance, file, binding)
            .await?
        {
            InstanceFileStatus::Conflict => true,
            InstanceFileStatus::Missing => false,
            InstanceFileStatus::Healthy => !matches!(
                state
                    .content_store
                    .file_content_with_binding(file, binding.clone())
                    .await?,
                FileContent::Stored { .. }
            ),
        },
    )
}

/// Call only while holding both the instance content lock and the content store lock.
/// Minecraft must not be running for this instance.
pub(crate) async fn reconcile_instance_renames(
    instance: &Instance,
    state: &State,
) -> crate::Result<bool> {
    let files =
        sqlite::content_rows::get_instance_files(&instance.id, &state.pool)
            .await?;
    let bindings = crate::state::content_store::instance_storage(
        &state.pool,
        &instance.id,
    )
    .await?
    .into_iter()
    .map(|binding| (binding.file_id.clone(), binding))
    .collect::<HashMap<_, _>>();
    let mut missing = Vec::new();
    for file in &files {
        if let Some(binding) = bindings.get(&file.id) {
            let path = state
                .content_store
                .instance_path(&instance.path, &content_file_path(file))
                .await?;
            match tokio::fs::symlink_metadata(path).await {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    missing.push((file, binding));
                }
                Err(error) => return Err(error.into()),
                Ok(_) => {}
            }
        }
    }
    if missing.is_empty() {
        return Ok(false);
    }
    let scanned = filesystem::scan_content_files(&libraries::resolve_instance_dir(state, &instance.path))?;
    let mut renames = Vec::new();
    for candidate in &scanned {
        if candidate.is_symlink
            || candidate.has_linked_parent
            || !crate::state::content_store::is_managed_content_path(
                &candidate.relative_path,
            )
        {
            continue;
        }
        let canonical = candidate.relative_path.trim_end_matches(".disabled");
        let target = files.iter().find(|file| {
            file.relative_path == canonical
                || file.relative_path == candidate.relative_path
        });
        if target.is_some_and(|file| file.relative_path != canonical) {
            continue;
        }
        let possible = missing
            .iter()
            .filter(|(file, _)| {
                file.size == candidate.size
                    && file.enabled == candidate.enabled
                    && project_type_for_file(file)
                        == filesystem::project_type_from_relative_path(
                            &candidate.relative_path,
                        )
            })
            .collect::<Vec<_>>();
        if possible.is_empty() {
            continue;
        }
        let path = state
            .content_store
            .instance_path(&instance.path, &candidate.relative_path)
            .await?;
        let hash = crate::state::content_store::hash_file(&path).await?.sha512;
        let matches = possible
            .into_iter()
            .filter(|(_, binding)| binding.blob_sha512 == hash)
            .collect::<Vec<_>>();
        if matches.len() != 1 {
            continue;
        }
        let (source, binding) = *matches[0];
        if target.is_some_and(|target| bindings.contains_key(&target.id)) {
            continue;
        }
        renames.push((source, binding, candidate));
    }
    let mut changed = false;
    for (source, binding, candidate) in &renames {
        if renames
            .iter()
            .filter(|(file, _, _)| file.id == source.id)
            .count()
            != 1
        {
            continue;
        }
        let canonical = candidate.relative_path.trim_end_matches(".disabled");
        let mut renamed = (*source).clone();
        renamed.relative_path = canonical.to_string();
        if state
            .content_store
            .check_instance_file(instance, source, binding)
            .await?
            != InstanceFileStatus::Missing
            || state
                .content_store
                .check_instance_file(instance, &renamed, binding)
                .await?
                != InstanceFileStatus::Healthy
        {
            continue;
        }
        let mut tx = state.pool.begin_with("BEGIN IMMEDIATE").await?;
        sqlite::content_rows::rename_instance_file(
            &instance.id,
            &source.relative_path,
            canonical,
            candidate.file_name.trim_end_matches(".disabled"),
            source.enabled,
            &mut tx,
        )
        .await?;
        tx.commit().await?;
        changed = true;
    }
    if changed {
        super::mark_shared_instance_stale(&instance.id, &state.pool).await?;
    }
    Ok(changed)
}

/// Whether a rescanned file matches what is already stored, ignoring
/// `modified_at` — which records when the file last actually changed, not when
/// it was last looked at.
fn is_content_unchanged(
    candidate: &InstanceFile,
    previous: &InstanceFile,
) -> bool {
    candidate.relative_path == previous.relative_path
        && candidate.file_name == previous.file_name
        && candidate.enabled == previous.enabled
        && candidate.sha1 == previous.sha1
        && candidate.size == previous.size
        && candidate.missing == previous.missing
}

pub(super) async fn normalize_legacy_content_files(
    instance: &Instance,
    existing: &[InstanceFile],
    bindings: &HashMap<
        String,
        crate::state::content_store::InstanceFileStorage,
    >,
    scanned: &[filesystem::ScannedContentFile],
    state: &State,
) -> crate::Result<bool> {
    let mut renames = Vec::new();
    for scanned in scanned {
        let canonical = scanned.relative_path.trim_end_matches(".disabled");
        let disabled = format!("{canonical}.disabled");
        let source =
            existing.iter().find(|file| file.relative_path == disabled);
        let target =
            existing.iter().find(|file| file.relative_path == canonical);
        let Some(source) = source.or(target) else {
            continue;
        };
        if bindings.contains_key(&source.id)
            || target.is_some_and(|file| bindings.contains_key(&file.id))
            || source.relative_path == canonical
                && source.enabled == scanned.enabled
        {
            continue;
        }
        let opposite = file_path_on_disk(canonical, !scanned.enabled);
        let opposite = state
            .directories
            .instances_dir()
            .join(&instance.path)
            .join(opposite);
        match tokio::fs::symlink_metadata(opposite).await {
            Ok(_) => continue,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        renames.push((
            source,
            canonical,
            scanned.file_name.trim_end_matches(".disabled"),
            scanned.enabled,
        ));
    }
    if renames.is_empty() {
        return Ok(false);
    }
    let mut tx = state.pool.begin_with("BEGIN IMMEDIATE").await?;
    for (source, canonical, file_name, enabled) in renames {
        if let Some(file) = sqlite::content_rows::rename_instance_file(
            &instance.id,
            &source.relative_path,
            canonical,
            file_name,
            enabled,
            &mut tx,
        )
        .await?
            && let Some(content_set_id) = &instance.applied_content_set_id
        {
            sqlite::content_rows::set_content_entry_enabled_for_file(
                content_set_id,
                &file.id,
                enabled,
                &mut tx,
            )
            .await?;
        }
    }
    tx.commit().await?;
    Ok(true)
}

// ─── Helpers ─────────────────────────────────────────────────────────────────

/// Key a scanned file's SHA1 is stored under.
///
/// `hash_cache_key` is `v2-{size}-{mtime_ns}-{relative_path}`, so dropping the
/// `.disabled` suffix makes a mod hash the same whether it is enabled or not —
/// toggling only renames the file, it does not change its bytes.
///
/// Both the insert and the lookup must use this form. They used not to, which is
/// why every `.disabled` file was silently dropped from the content list.
fn hash_key_for(file: &filesystem::ScannedContentFile) -> &str {
    file.hash_cache_key.trim_end_matches(".disabled")
}

/// SHA1 for every scanned file, keyed by [`hash_key_for`].
///
/// Files whose key is already in `known` are not read at all: the key embeds
/// size and mtime, so a hit proves the contents are unchanged. The rest are
/// hashed across several blocking tasks, streaming through a fixed buffer.
async fn hash_scanned_files(
    instance_dir: &Path,
    scanned: &[filesystem::ScannedContentFile],
    known: &HashMap<String, String>,
) -> crate::Result<HashMap<String, String>> {
    let mut hashes: HashMap<String, String> =
        HashMap::with_capacity(scanned.len());
    let mut pending: Vec<(String, PathBuf)> = Vec::new();

    for file in scanned {
        let key = hash_key_for(file);
        if hashes.contains_key(key) {
            continue;
        }
        if let Some(sha1) = known.get(key) {
            hashes.insert(key.to_string(), sha1.clone());
            continue;
        }
        pending.push((
            key.to_string(),
            instance_dir.join(&file.relative_path),
        ));
    }

    if pending.is_empty() {
        return Ok(hashes);
    }

    let tasks = std::thread::available_parallelism()
        .map(|value| value.get())
        .unwrap_or(2)
        .clamp(1, MAX_HASH_TASKS)
        .min(pending.len());
    // Round-robin rather than contiguous chunks: the scan is ordered by folder,
    // so contiguous chunks would put all the big jars in one task.
    let mut buckets: Vec<Vec<(String, PathBuf)>> = vec![Vec::new(); tasks];
    for (index, entry) in pending.into_iter().enumerate() {
        buckets[index % tasks].push(entry);
    }

    let handles = buckets
        .into_iter()
        .map(|bucket| {
            spawn_blocking(move || {
                let mut buffer = vec![0u8; HASH_READ_BUFFER];
                let mut out = Vec::with_capacity(bucket.len());
                for (key, path) in bucket {
                    match hash_file(&path, &mut buffer) {
                        Ok(sha1) => out.push((key, sha1)),
                        Err(error) => tracing::warn!(
                            "sync: failed to hash file: {} ({})",
                            path.display(),
                            error
                        ),
                    }
                }
                out
            })
        })
        .collect::<Vec<_>>();

    for handle in handles {
        for (key, sha1) in handle.await? {
            hashes.insert(key, sha1);
        }
    }

    Ok(hashes)
}

/// Streaming SHA1 of one file, reusing the caller's buffer.
fn hash_file(path: &Path, buffer: &mut [u8]) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha1::new();
    loop {
        let read = file.read(buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher.digest().to_string())
}

fn write_content_cache(
    path: &Path,
    cache: &ContentCacheFile,
) -> crate::Result<()> {
    let json = serde_json::to_string_pretty(cache).map_err(|e| {
        anyhow::anyhow!(format!(
            "Failed to serialize content cache: {e}"
        ))
    })?;
    std::fs::write(path, json).map_err(|e| {
        anyhow::anyhow!(format!(
            "Failed to write content cache at '{}': {e}",
            path.display()
        ))
    })?;
    Ok(())
}

fn load_content_cache(
    path: &std::path::Path,
) -> crate::Result<Option<ContentCacheFile>> {
    if !path.exists() {
        return Ok(None);
    }
    let content = std::fs::read_to_string(path)
        .map_err(|e| {
            anyhow::anyhow!(format!(
                "Failed to read content cache at '{}': {}",
                path.display(),
                e
            ))
        })?;
    let cache: ContentCacheFile = serde_json::from_str(&content)
        .map_err(|e| {
            anyhow::anyhow!(format!(
                "Failed to parse content cache at '{}': {}",
                path.display(),
                e
            ))
        })?;
    if cache.version != CONTENT_CACHE_VERSION {
        tracing::info!(
            "content cache at '{}' has incompatible version '{}', ignoring",
            path.display(),
            cache.version,
        );
        return Ok(None);
    }
    Ok(Some(cache))
}

/// Stable per-file ID derived from relative path so the frontend always sees
/// the same entry for the same file.
fn cache_instance_file_id(entry: &ContentCacheEntry) -> String {
    let mut hasher = sha1_smol::Sha1::new();
    hasher.update(entry.relative_path.as_bytes());
    format!(
        "json-instance-file:{}",
        hasher.digest().to_string()
    )
}

pub(super) fn instance_file_id() -> String {
    format!("instance-file:{}", Uuid::new_v4())
}

pub(crate) fn project_type_for_file(
    file: &InstanceFile,
) -> Option<ProjectType> {
    filesystem::project_type_from_relative_path(&file.relative_path)
}
