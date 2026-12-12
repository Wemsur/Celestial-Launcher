//! Downloader for Minecraft data
use crate::launcher::profile::{
    ResolvedVersion as GameVersionInfo, merge_partial_version,
};

use super::download_sources::{FileRole, MinecraftDownloadSources, content_kind, fetch_metadata};
use crate::util::minecraft_download::types::{ContentKind, Integrity};
use crate::install::{
    InstallErrorContext, InstallPhaseDetails, InstallPhaseId, InstallProgress,
    InstallProgressReporter,
};
use crate::instance::QuickPlayType;
use crate::launcher::library::LibraryExt;
use crate::launcher::parse_rules;
use crate::{
    ErrorKind,
    event::{
        LoadingBarId,
        emit::{emit_loading, loading_try_for_each_concurrent},
    },
    state::State,
    util::{fetch::*, io},
};
use anyhow::{Context, bail};
use futures::prelude::*;
use minecraft_meta_manifest::minecraft::{LoggingConfiguration, LoggingSide};
use minecraft_meta_manifest::{
    self as d,
    fabriclike::LoaderVersion,
    minecraft::{Asset, AssetsIndex, Library, Version as GameVersion},
};
use std::{
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};
use tokio::sync::OnceCell;

const MINECRAFT_DOWNLOAD_CONCURRENCY: usize = 64;

const MINECRAFT_DOWNLOAD_PROGRESS_MIN_BYTES: u64 = 256 * 1024;

#[derive(Clone, Debug)]
pub struct MinecraftDownloadProgress {
    reporter: InstallProgressReporter,
    details: InstallPhaseDetails,
    current: Arc<AtomicU64>,
    total: Arc<AtomicU64>,
    last_reported: Arc<AtomicU64>,
}

impl MinecraftDownloadProgress {
    async fn new(
        reporter: InstallProgressReporter,
        details: InstallPhaseDetails,
        total: u64,
    ) -> crate::Result<Self> {
        let progress = Self {
            reporter,
            details,
            current: Arc::new(AtomicU64::new(0)),
            total: Arc::new(AtomicU64::new(total)),
            last_reported: Arc::new(AtomicU64::new(0)),
        };

        if total > 0 {
            progress.emit_progress(0, total).await?;
        }

        Ok(progress)
    }

    async fn add_total(&self, total: u64) -> crate::Result<()> {
        if total == 0 {
            return Ok(());
        }

        let total = self.total.fetch_add(total, Ordering::Relaxed) + total;
        self.emit_if_needed(self.current.load(Ordering::Relaxed), total, true)
            .await
    }

    async fn retract_optional_library_budget(&self, budget: u64, credited: u64) -> crate::Result<()> {
        let withdrawn = uncovered_optional_library_budget(budget, credited);
        if withdrawn == 0 {
            return Ok(());
        }
        self.total.fetch_sub(withdrawn, Ordering::Relaxed);
        self.emit_progress(self.current.load(Ordering::Relaxed), self.total.load(Ordering::Relaxed)).await
    }
    async fn add_bytes(&self, bytes: u64) -> crate::Result<()> {
        if bytes == 0 {
            return Ok(());
        }

        let current = self.current.fetch_add(bytes, Ordering::Relaxed) + bytes;
        let total = self.total.load(Ordering::Relaxed);
        self.emit_if_needed(current, total, false).await
    }

    async fn emit_if_needed(
        &self,
        current: u64,
        total: u64,
        force: bool,
    ) -> crate::Result<()> {
        if total == 0 {
            return Ok(());
        }

        let min_delta =
            (total / 200).max(MINECRAFT_DOWNLOAD_PROGRESS_MIN_BYTES);
        let last_reported = self.last_reported.load(Ordering::Relaxed);
        if !force
            && current < total
            && current.saturating_sub(last_reported) < min_delta
        {
            return Ok(());
        }

        self.last_reported.store(current, Ordering::Relaxed);
        self.emit_progress(current, total).await
    }

    async fn emit_progress(
        &self,
        current: u64,
        total: u64,
    ) -> crate::Result<()> {
        self.reporter
            .update(
                InstallPhaseId::DownloadingMinecraft,
                Some(InstallProgress {
                    current: current.min(total),
                    total,
                    secondary: None,
                }),
                self.details.clone(),
            )
            .await
    }

    async fn set_context(
        &self,
        context: InstallErrorContext,
    ) -> crate::Result<()> {
        self.reporter.set_transient_context(context).await
    }

    async fn persist_failure_context(&self, context: InstallErrorContext) {
        self.reporter.persist_failure_context(context).await;
    }
}

fn advance_file_progress(high_water: &AtomicU64, downloaded: u64, expected_size: Option<u64>) -> u64 {
	let covered = expected_size.filter(|size| *size > 0).map_or(downloaded, |size| downloaded.min(size));
	covered.saturating_sub(high_water.fetch_max(covered, Ordering::Relaxed))
}

fn uncovered_optional_library_budget(budget: u64, credited: u64) -> u64 {
    budget.saturating_sub(credited)
}

#[derive(Debug)]
struct FileProgressCredit(u64);

impl std::fmt::Display for FileProgressCredit {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{} logical download bytes credited", self.0)
    }
}

#[derive(Debug)]
struct FileFailureContext(InstallErrorContext);

impl std::fmt::Display for FileFailureContext {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}", self.0.operation)
    }
}

async fn finish_download<T>(
    result: crate::Result<T>,
    progress: Option<&MinecraftDownloadProgress>,
) -> crate::Result<T> {
    if let Err(error) = &result
        && let Some(progress) = progress
        && let Some(context) = error.downcast_ref::<FileFailureContext>()
    {
        progress.persist_failure_context(context.0.clone()).await;
    }
    result
}

fn optional_library_missing(error: &crate::Error) -> bool {
    crate::error::error_code(error) == "download_not_found"
}

async fn fetch_minecraft_file(
    st: &State,
    sources: &MinecraftDownloadSources,
    role: FileRole,
    url: &str,
    integrity: &Integrity,
    progress: Option<MinecraftDownloadProgress>,
    context: InstallErrorContext,
) -> crate::Result<DownloadedFile> {
    let mut context = context;
    context.expected_hash = integrity.sha1.clone();
    context.expected_size = integrity.size;
    context.urls = vec![url.to_string()];
    let high_water = Arc::new(AtomicU64::new(0));
    let result = async {
        context.urls = sources.candidate_urls_typed(url, role, integrity)?;
        if let Some(progress) = &progress {
            progress.set_context(context.clone()).await?;
        }
        let Some(progress) = progress else {
            return sources.fetch_typed(st, url, role, integrity, None).await;
        };
        let mut progress_fn = {
            let progress = progress.clone();
            let high_water = high_water.clone();
            move |downloaded: u64, _total: u64| -> Pin<Box<dyn Future<Output = crate::Result<()>> + Send>> {
                let delta = advance_file_progress(&high_water, downloaded, integrity.size);
                let progress = progress.clone();
                Box::pin(async move { progress.add_bytes(delta).await })
            }
        };
        let bytes = sources.fetch_typed(
            st, url, role, integrity,
            Some(&mut progress_fn as &mut FetchProgressFn<'_>),
        ).await?;
        progress.add_bytes(advance_file_progress(&high_water, bytes.size, integrity.size)).await?;
        Ok(bytes)
    }.await;
    result.map_err(|error: crate::Error| error.context(FileProgressCredit(high_water.load(Ordering::Relaxed))).context(FileFailureContext(context)))
}

async fn cached_file_valid(
    st: &State,
    path: &Path,
    integrity: &Integrity,
    force: bool,
) -> crate::Result<bool> {
    if force {
        return Ok(false);
    }
    let _permit = crate::install::control::download_step(st.io_semaphore.0.acquire()).await?
        .map_err(|_| ErrorKind::FSError("Runtime cache I/O budget is closed".into()))?;
    let metadata = match crate::install::control::download_step(tokio::fs::symlink_metadata(path)).await? {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Ok(false);
    }
    crate::util::minecraft_download::validate_cached_file(path, integrity).await
}

/// Installed instances can outlive files in the shared runtime cache. Include
/// processor-generated libraries so recovery also reruns the loader installer.
pub(super) fn missing_runtime_file(
    st: &State,
    version: &GameVersionInfo,
    java_arch: &str,
    minecraft_updated: bool,
) -> crate::Result<Option<std::path::PathBuf>> {
    let client_path = st
        .directories
        .version_dir(&version.id)
        .join(format!("{}.jar", version.id));
    if !client_path.try_exists()? {
        return Ok(Some(client_path));
    }

    for library in &version.libraries {
        if let Some(rules) = &library.rules
            && !parse_rules(
                rules,
                java_arch,
                &QuickPlayType::None,
                minecraft_updated,
            )
        {
            continue;
        }
        if !library.include_in_classpath
            || library.native_classifier(java_arch).is_some()
        {
            continue;
        }
        let path = st
            .directories
            .libraries_dir()
            .join(d::util::get_path_from_artifact(&library.name)?);
        if !path.try_exists()? {
            return Ok(Some(path));
        }
    }

    Ok(None)
}

fn file_integrity(kind: ContentKind, sha1: Option<String>, size: Option<u64>) -> Integrity {
    Integrity { kind, sha1, size }
}

fn asset_paths(root: &Path, name: &str, hash: &str) -> (PathBuf, PathBuf) {
    (
        root.join("objects").join(&hash[..2]).join(hash),
        root.join("virtual").join("legacy").join(name),
    )
}

fn assets_root(st: &State, instance_assets_dir: Option<&Path>) -> PathBuf {
    instance_assets_dir.map(Path::to_path_buf).unwrap_or_else(|| st.directories.assets_dir())
}

fn runtime_asset_paths(st: &State, instance_assets_dir: Option<&Path>, name: &str, hash: &str) -> (PathBuf, PathBuf) {
    let (object, legacy) = asset_paths(&assets_root(st, instance_assets_dir), name, hash);
    (object, if instance_assets_dir.is_some() { legacy } else { st.directories.legacy_assets_dir().join(name) })
}

struct LibraryDownloadPlan {
    path: PathBuf,
    url: String,
    integrity: Integrity,
    native: bool,
    optional: bool,
}

fn library_download_plan(
    library: &Library,
    root: &Path,
    java_arch: &str,
    minecraft_updated: bool,
) -> crate::Result<Option<LibraryDownloadPlan>> {
    if !library.downloadable
        || library.rules.as_ref().is_some_and(|rules| !parse_rules(rules, java_arch, &QuickPlayType::None, minecraft_updated))
        || library.is_native() && library.native_classifier(java_arch).is_none()
    {
        return Ok(None);
    }
    let mut coordinate: d::util::MavenCoordinate = library.name.parse()?;
    let native = library.native_classifier(java_arch);
    let metadata = if let Some(classifier) = &native {
        library.downloads.as_ref().and_then(|downloads| downloads.classifiers.as_ref()).and_then(|classifiers| classifiers.get(classifier))
    } else {
        library.downloads.as_ref().and_then(|downloads| downloads.artifact.as_ref())
    };
    if let Some(classifier) = &native {
        coordinate.classifier = Some(classifier.parse()?);
    }
    let maven_path = coordinate.to_maven_path();
    let maven_path = maven_path.strip_prefix("maven/").unwrap_or(&maven_path);
    let metadata_path = metadata.and_then(|download| download.path.as_deref());
    let relative = PathBuf::from(maven_path);
    let relative_url = relative.to_string_lossy().replace('\\', "/");
    let url = if let Some(download) = metadata.and_then(|download| download.url.as_ref()) {
        download.to_string()
    } else {
        format!("{}/{relative_url}", library.url.as_deref().filter(|url| !url.is_empty()).unwrap_or("https://libraries.minecraft.net/").trim_end_matches('/'))
    };
    let sha1 = metadata.map(|download| download.sha1.to_string()).or_else(|| {
        if native.is_some() { return None; }
        library.checksums.as_ref()?.iter().find(|hash| hash.len() == 40 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())).cloned()
    });
    let url_has_extension = reqwest::Url::parse(&url).ok().is_some_and(|url| Path::new(url.path()).extension().is_some());
    let kind_path = if coordinate.extension.is_some() {
        Some(relative_url.as_str())
    } else if metadata_path.is_some() {
        metadata_path
    } else if !url_has_extension {
        Some(relative_url.as_str())
    } else {
        None
    };
    Ok(Some(LibraryDownloadPlan {
        path: root.join(relative),
        integrity: file_integrity(content_kind(kind_path, &url), sha1, metadata.map(|download| download.size as u64)),
        url,
        native: native.is_some(),
        optional: native.is_none() && metadata.and_then(|download| download.url.as_ref()).is_none(),
    }))
}

fn budget_cache_result(
    result: crate::Result<bool>,
    path: &Path,
    integrity: &Integrity,
    mut context: InstallErrorContext,
) -> crate::Result<bool> {
    context.target_path = Some(path.display().to_string());
    context.expected_hash = integrity.sha1.clone();
    context.expected_size = integrity.size;
    result.map_err(|error| error.context(FileFailureContext(context)))
}

async fn budget_cache_valid(
    st: &State,
    path: &Path,
    integrity: &Integrity,
    force: bool,
    context: InstallErrorContext,
) -> crate::Result<bool> {
    budget_cache_result(cached_file_valid(st, path, integrity, force).await, path, integrity, context)
}

fn initial_library_budget(plan: &LibraryDownloadPlan, cache_valid: bool) -> u64 {
    if cache_valid || plan.optional { 0 } else { plan.integrity.size.unwrap_or_default() }
}

async fn missing_client_bytes(
    st: &State,
    version: &GameVersionInfo,
    force: bool,
) -> crate::Result<u64> {
    let download = version.downloads.get(&d::minecraft::DownloadType::Client)
        .ok_or_else(|| ErrorKind::LauncherError(format!("no client downloads exist for version {}", version.id)))?;
    let path = st.directories.version_dir(&version.id).join(format!("{}.jar", version.id));
    let integrity = file_integrity(ContentKind::Jar, Some(download.sha1.to_string()), Some(download.size as u64));
    let context = InstallErrorContext::new("check Minecraft client cache")
        .minecraft_version(version.id.to_string()).file_path(format!("{}.jar", version.id))
        .urls(vec![download.url.to_string()]).build();
    Ok(if budget_cache_valid(st, &path, &integrity, force, context).await? { 0 } else { download.size as u64 })
}

async fn missing_assets_index_bytes(
    st: &State,
    version: &GameVersionInfo,
    force: bool,
    instance_assets_dir: Option<&Path>,
) -> crate::Result<u64> {
    let path = assets_root(st, instance_assets_dir).join("indexes").join(format!("{}.json", version.asset_index.id));
    let integrity = file_integrity(ContentKind::Json, Some(version.asset_index.sha1.to_string()), Some(version.asset_index.size as u64));
    let context = InstallErrorContext::new("check Minecraft assets index cache")
        .minecraft_version(version.id.to_string()).file_path(format!("{}.json", version.asset_index.id))
        .urls(vec![version.asset_index.url.to_string()]).build();
    Ok(if budget_cache_valid(st, &path, &integrity, force, context).await? { 0 } else { version.asset_index.size as u64 })
}

async fn missing_log_config_bytes(st: &State, version: &GameVersionInfo, force: bool) -> crate::Result<u64> {
    let Some(LoggingConfiguration::Log4j2Xml { file: download, .. }) = version.logging.as_ref().and_then(|logging| logging.get(&LoggingSide::Client)) else {
        return Ok(0);
    };
    let path = st.directories.log_configs_dir().join(&download.id);
    let integrity = file_integrity(ContentKind::Binary, Some(download.sha1.to_string()), Some(download.size as u64));
    let context = InstallErrorContext::new("check Minecraft log config cache")
        .minecraft_version(version.id.to_string()).file_path(download.id.clone())
        .urls(vec![download.url.to_string()]).build();
    Ok(if budget_cache_valid(st, &path, &integrity, force, context).await? { 0 } else { download.size as u64 })
}

async fn missing_asset_bytes(
    st: &State,
    with_legacy: bool,
    index: &AssetsIndex,
    force: bool,
    instance_assets_dir: Option<&Path>,
) -> crate::Result<u64> {
    let mut total = 0;
    for (name, asset) in &index.objects {
        let hash = asset.hash.to_string();
        let (object_path, legacy_path) = runtime_asset_paths(st, instance_assets_dir, name, &hash);
        let context = InstallErrorContext::new("check Minecraft asset cache")
            .file_path(name.clone())
            .urls(vec![format!("https://resources.download.minecraft.net/{}/{}", &hash[..2], hash)]).build();
        let integrity = file_integrity(ContentKind::Binary, Some(hash), Some(asset.size as u64));
        let object_missing = !budget_cache_valid(st, &object_path, &integrity, force, context.clone()).await?;
        let legacy_missing = with_legacy && !budget_cache_valid(st, &legacy_path, &integrity, force, context).await?;
        if object_missing || legacy_missing {
            total += asset.size as u64;
        }
    }
    Ok(total)
}

async fn missing_library_bytes(
    st: &State,
    libraries: &[Library],
    java_arch: &str,
    force: bool,
    minecraft_updated: bool,
    libraries_dir: Option<&Path>,
) -> crate::Result<u64> {
    let root = libraries_dir.map(Path::to_path_buf).unwrap_or_else(|| st.directories.libraries_dir());
    let mut total = 0;
    for library in libraries {
        if let Some(plan) = library_download_plan(library, &root, java_arch, minecraft_updated)? {
            let context = InstallErrorContext::new(if plan.native { "check Minecraft native library cache" } else { "check Minecraft library cache" })
                .file_path(library.name.clone()).urls(vec![plan.url.clone()]).build();
            let cache_valid = budget_cache_valid(st, &plan.path, &plan.integrity, force, context).await?;
            total += initial_library_budget(&plan, cache_valid);
        }
    }
    Ok(total)
}

async fn missing_initial_minecraft_bytes(
    st: &State,
    version: &GameVersionInfo,
    java_arch: &str,
    force: bool,
    minecraft_updated: bool,
    instance_assets_dir: Option<&Path>,
    libraries_dir: Option<&Path>,
) -> crate::Result<u64> {
    Ok(missing_client_bytes(st, version, force).await?
        + missing_assets_index_bytes(st, version, force, instance_assets_dir).await?
        + missing_log_config_bytes(st, version, force).await?
        + missing_library_bytes(st, &version.libraries, java_arch, force, minecraft_updated, libraries_dir).await?)
}

#[allow(clippy::too_many_arguments)]
pub fn download_minecraft<'a>(
    st: &'a State,
    version: &'a GameVersionInfo,
    loading_bar: Option<&'a LoadingBarId>,
    java_arch: &'a str,
    force: bool,
    minecraft_updated: bool,
    reporter: Option<InstallProgressReporter>,
    phase_details: InstallPhaseDetails,
    instance_dir: Option<&'a PathBuf>,
    instance_version_id: Option<&'a str>,
    libraries_dir: Option<PathBuf>,
    instance_assets_dir: Option<PathBuf>,
) -> impl Future<Output = crate::Result<()>> + Send + 'a {
	Box::pin(async move {
		crate::install::control::download_step(download_minecraft_inner(
			st,
			version,
			loading_bar,
			java_arch,
			force,
			minecraft_updated,
			reporter,
			phase_details,
			instance_dir,
			instance_version_id,
			libraries_dir,
			instance_assets_dir,
		)).await?
	})
}

#[tracing::instrument(skip_all, fields(version = version.id.as_str(), java_arch, force))]
async fn download_minecraft_inner(
    st: &State,
    version: &GameVersionInfo,
    loading_bar: Option<&LoadingBarId>,
    java_arch: &str,
    force: bool,
    minecraft_updated: bool,
    reporter: Option<InstallProgressReporter>,
    phase_details: InstallPhaseDetails,
    instance_dir: Option<&PathBuf>,
    instance_version_id: Option<&str>,
    libraries_dir: Option<PathBuf>,
    instance_assets_dir: Option<PathBuf>,
) -> crate::Result<()> {
    tracing::info!("Downloading Minecraft version {}", version.id);
	let sources = MinecraftDownloadSources::load(st).await?;
    let progress = if let Some(reporter) = reporter {
        let initial_budget = missing_initial_minecraft_bytes(
            st,
            version,
            java_arch,
            force,
            minecraft_updated,
            instance_assets_dir.as_deref(),
            libraries_dir.as_deref(),
        ).await;
        let total = match initial_budget {
            Ok(total) => total,
            Err(error) => {
                if let Some(context) = error.downcast_ref::<FileFailureContext>() {
                    reporter.persist_failure_context(context.0.clone()).await;
                }
                return Err(error);
            }
        };
        Some(MinecraftDownloadProgress::new(reporter, phase_details, total).await?)
    } else {
        None
    };

    // 5
    let assets_index = download_assets_index_with_sources(
        st,
		&sources,
        version,
        loading_bar,
        force,
        progress.clone(),
        instance_assets_dir.as_deref(),
    )
    .await
    .context("downloading assets index");
	if assets_index.is_err() { sources.log_summary(st, false).await; }
    let assets_index = finish_download(assets_index.map_err(Into::into), progress.as_ref()).await?;
    if let Some(progress) = &progress {
        let asset_budget = missing_asset_bytes(
            st,
            version.assets == "legacy",
            &assets_index,
            force,
            instance_assets_dir.as_deref(),
        ).await;
        let total = finish_download(asset_budget, Some(progress)).await?;
        progress.add_total(total).await?;
    }

    let amount = if version.processors.as_ref().is_some_and(|x| !x.is_empty()) {
        25.0
    } else {
        40.0
    };

    let (client, log_config, assets, libraries) = tokio::join! {
        // Total loading sums to 90/60
        download_client_with_sources(st, &sources, version, loading_bar, force, progress.clone(), instance_dir, instance_version_id), // 9
        download_log_config_with_sources(st, &sources, version, loading_bar, force, progress.clone()),
        download_assets_with_sources(st, &sources, version.assets == "legacy", &assets_index, loading_bar, amount, force, progress.clone(), instance_assets_dir.as_deref()), // 40
        download_libraries_with_sources(st, &sources, version.libraries.as_slice(), &version.id, loading_bar, amount, java_arch, force, minecraft_updated, progress.clone(), libraries_dir) // 40
    };
	sources.log_summary(st, client.is_ok() && log_config.is_ok() && assets.is_ok() && libraries.is_ok()).await;
    let result = client.and(log_config.map(|_| ())).and(assets).and(libraries);
    finish_download(result, progress.as_ref()).await?;

    tracing::info!("Done downloading Minecraft!");
    Ok(())
}

#[tracing::instrument(skip_all, fields(version = version.id.as_str(), loader = ?loader))]

pub async fn download_version_info(
    st: &State,
    version: &GameVersion,
    loader: Option<&LoaderVersion>,
    force: Option<bool>,
    loading_bar: Option<&LoadingBarId>,
    reporter: Option<&InstallProgressReporter>,
    instance_dir: Option<&PathBuf>,
    instance_version_id: Option<&str>,
) -> crate::Result<GameVersionInfo> {
    let version_id = loader
        .map_or(version.id.to_string(), |it| format!("{}-{}", version.id, it.id));
    // For .minecraft format, the instance directory may use a different ID
    // (the instance dir name). Use it as the primary key so cache and
    // instance-dir writes are consistent.
    let effective_id = instance_version_id.unwrap_or(&version_id);
    tracing::debug!(
        "Loading version info for Minecraft {effective_id} (cache id: {version_id})",
    );
    let path = st
        .directories
        .version_dir(effective_id)
        .join(format!("{effective_id}.json"));

    if let Some(loader) =
        loader.filter(|loader| super::is_locally_installed_loader(loader))
        && !path.exists()
    {
        bail!(ErrorKind::LauncherError(format!(
            "loader version {} for Minecraft {} is no longer available",
            loader.id, version.id
        )));
    }

	let removed_loader = loader.is_some_and(super::is_locally_installed_loader);
	let cached = if path.exists() && (!force.unwrap_or(false) || removed_loader) {
		let bytes = io::read(&path).await?;
		serde_json::from_slice::<GameVersionInfo>(&bytes).ok().filter(|info| {
			info.id.as_str() == effective_id && !info.main_class.is_empty()
				&& info.downloads.contains_key(&d::minecraft::DownloadType::Client)
		})
	} else { None };
	if removed_loader && cached.is_none() {
		bail!(ErrorKind::LauncherError("locally installed loader metadata is missing or invalid".into()));
	}
	let res = if let Some(cached) = cached {
		Ok::<_, crate::Error>(cached)
	} else {
		tracing::info!(version = %version.id, "Downloading and validating Minecraft version metadata");
        if let Some(reporter) = reporter {
            reporter
                .set_context(
                    InstallErrorContext::new(
                        "download Minecraft version metadata",
                    )
                    .minecraft_version(version.id.to_string())
                    .urls(vec![version.url.to_string()])
                    .target_path(path.display().to_string())
                    .build(),
                )
                .await?;
        }
		let mut info: GameVersionInfo = fetch_metadata(
			&st.pool, &st.api_semaphore, version.url.as_str(), FileRole::Metadata,
			Some(&version.sha1.to_string()), &|info: &GameVersionInfo| {
				info.id == version.id && !info.main_class.is_empty()
					&& info.downloads.contains_key(&d::minecraft::DownloadType::Client)
			},
		).await.context(format!("fetching Minecraft {} version info", version.id))?;

        if let Some(loader) = loader {
            if let Some(reporter) = reporter {
                reporter
                    .set_context(
                        InstallErrorContext::new(
                            "download loader version metadata",
                        )
                        .minecraft_version(version.id.to_string())
                        .urls(vec![loader.url.to_string()])
                        .target_path(path.display().to_string())
                        .build(),
                    )
                    .await?;
            }
			let partial: d::profile::ProfileMetadata = fetch_metadata(
				&st.pool, &st.api_semaphore, loader.url.as_str(), FileRole::Loader,
				None, &|profile: &d::profile::ProfileMetadata| !profile.id.is_empty(),
			).await.context(format!("fetching loader {} version info", loader.id))?;
            info = merge_partial_version(partial, info);
        }

        info.id.0 = effective_id.to_string();

        let json_bytes = serde_json::to_vec(&info)?;
        write_atomic(&path, &json_bytes, &st.io_semaphore).await?;

        // For .minecraft format, also write to the instance directory
        if let Some(inst_dir) = instance_dir {
            if let Err(e) =
                crate::state::libraries::write_version_info_to_instance_dir(
                    inst_dir,
                    effective_id,
                    &serde_json::from_slice(&json_bytes)?,
                )
                .await
            {
                tracing::warn!(
                    "Failed to write version info to instance dir {}: {e}",
                    inst_dir.display()
                );
            }
        }

        Ok(info)
    }?;

    if let Some(loading_bar) = loading_bar {
        emit_loading(loading_bar, 5.0, None)?;
    }

    tracing::debug!("Loaded version info for Minecraft {version_id}");
    Ok(res)
}

#[tracing::instrument(skip_all)]

async fn download_client_with_sources(
    st: &State,
	sources: &MinecraftDownloadSources,
    version_info: &GameVersionInfo,
    loading_bar: Option<&LoadingBarId>,
    force: bool,
    progress: Option<MinecraftDownloadProgress>,
    instance_dir: Option<&PathBuf>,
    instance_version_id: Option<&str>,
) -> crate::Result<()> {
    let cache_version = &version_info.id;
    let version = instance_version_id.unwrap_or(cache_version);
    tracing::debug!("Locating client for version {version}");
    let client_download = version_info
        .downloads
        .get(&d::minecraft::DownloadType::Client)
        .ok_or(ErrorKind::LauncherError(format!(
            "no client downloads exist for version {version}"
        )))?;
    let path = st
        .directories
        .version_dir(cache_version)
        .join(format!("{cache_version}.jar"));

    let context = InstallErrorContext::new("download Minecraft client")
        .minecraft_version(version.to_string()).file_path(format!("{version}.jar"))
        .target_path(path.display().to_string()).build();
    let integrity = file_integrity(ContentKind::Jar, Some(client_download.sha1.to_string()), Some(client_download.size as u64));
    if !cached_file_valid(st, &path, &integrity, force).await.map_err(|error| error.context(FileFailureContext(context.clone())))? {
        let bytes = fetch_minecraft_file(
            st,
			sources,
			FileRole::Launcher,
            client_download.url.as_str(),
            &integrity,
            progress,
            context.clone(),
        )
        .await?;
        bytes.copy_to(&path, &st.io_semaphore).await.map_err(|error| error.context(FileFailureContext(context)))?;

        // For .minecraft format, also write to the instance directory
        if let Some(inst_dir) = instance_dir {
            match io::read(bytes.path()).await {
                Ok(jar_bytes) => {
                    if let Err(e) =
                        crate::state::libraries::write_version_jar_to_instance_dir(
                            inst_dir,
                            version,
                            &jar_bytes,
                        )
                        .await
                    {
                        tracing::warn!(
                            "Failed to write client jar to instance dir {}: {e}",
                            inst_dir.display()
                        );
                    }
                }
                Err(e) => {
                    tracing::warn!(
                        "Failed to read client jar for instance dir {}: {e}",
                        inst_dir.display()
                    );
                }
            }
        }

        tracing::trace!("Fetched client version {version}");
    }
    if let Some(loading_bar) = loading_bar {
        emit_loading(loading_bar, 9.0, None)?;
    }

    tracing::debug!("Client loaded for version {version}!");
    Ok(())
}

#[tracing::instrument(skip_all)]

async fn download_assets_index_with_sources(
    st: &State,
	sources: &MinecraftDownloadSources,
    version: &GameVersionInfo,
    loading_bar: Option<&LoadingBarId>,
    force: bool,
    progress: Option<MinecraftDownloadProgress>,
    instance_assets_dir: Option<&Path>,
) -> crate::Result<AssetsIndex> {
    tracing::debug!("Loading assets index");
    let path = assets_root(st, instance_assets_dir).join("indexes").join(format!("{}.json", version.asset_index.id));
    let integrity = file_integrity(ContentKind::Json, Some(version.asset_index.sha1.to_string()), Some(version.asset_index.size as u64));

    let context = InstallErrorContext::new("download Minecraft assets index")
        .minecraft_version(version.id.to_string()).file_path(format!("{}.json", version.asset_index.id))
        .target_path(path.display().to_string()).build();
    let result = async {
    let res = if cached_file_valid(st, &path, &integrity, force).await? {
        io::read(&path)
            .err_into::<crate::Error>()
            .await
            .and_then(|ref it| {
                serde_json::from_slice(it).context(format!(
                    "parsing assets index from {}",
                    path.display()
                ))
            })
    } else {
        let index = fetch_minecraft_file(
            st,
			sources,
			FileRole::Launcher,
            version.asset_index.url.as_str(),
            &integrity,
            progress,
            InstallErrorContext::new("download Minecraft assets index")
                .minecraft_version(version.id.to_string())
                .file_path(format!("{}.json", version.asset_index.id))
                .target_path(path.display().to_string())
                .build(),
        )
        .await?;
		let parsed: AssetsIndex = read_json(index.path(), &st.io_semaphore)
			.await.context("parsing downloaded assets index")?;
		index.copy_to(&path, &st.io_semaphore).await
			.context(format!("writing assets index to {}", path.display()))?;
		tracing::info!(objects = parsed.objects.len(), "Fetched and verified assets index");
		Ok(parsed)
    }?;

    if let Some(loading_bar) = loading_bar {
        emit_loading(loading_bar, 5.0, None)?;
    }
    tracing::debug!("Assets index successfully loaded!");
    Ok::<_, crate::Error>(res)
    }.await;
    result.map_err(|error| {
        if error.downcast_ref::<FileFailureContext>().is_some() { error } else { error.context(FileFailureContext(context)) }
    })
}

#[tracing::instrument(skip_all, fields(with_legacy, force))]

async fn download_assets_with_sources(
    st: &State,
	sources: &MinecraftDownloadSources,
    with_legacy: bool,
    index: &AssetsIndex,
    loading_bar: Option<&LoadingBarId>,
    loading_amount: f64,
    force: bool,
    progress: Option<MinecraftDownloadProgress>,
    instance_assets_dir: Option<&Path>,
) -> crate::Result<()> {
    tracing::debug!("Loading assets");
    let num_futs = index.objects.len();
    let assets = stream::iter(index.objects.iter())
        .map(Ok::<(&String, &Asset), crate::Error>);

    loading_try_for_each_concurrent(assets,
			Some(MINECRAFT_DOWNLOAD_CONCURRENCY),
            loading_bar,
            loading_amount,
            num_futs,
            None,
            |(name, asset)| {
                let progress = progress.clone();
                async move {
                let hash = asset.hash.to_string();
                let (resource_path, legacy_resource_path) = runtime_asset_paths(st, instance_assets_dir, name, &hash);
                let context = InstallErrorContext::new("download Minecraft asset")
                    .file_path(name.clone()).target_path(resource_path.display().to_string()).build();
                let result = async {
                let integrity = file_integrity(ContentKind::Binary, Some(hash.clone()), Some(asset.size as u64));
				let should_fetch_object = !cached_file_valid(st, &resource_path, &integrity, force).await?;
				let should_fetch_legacy = with_legacy && !cached_file_valid(st, &legacy_resource_path, &integrity, force).await?;
                let fetch_progress = if should_fetch_object || should_fetch_legacy {
                    progress.clone()
                } else {
                    None
                };
                let url = format!(
                    "https://resources.download.minecraft.net/{sub_hash}/{hash}",
                    sub_hash = &hash[..2]
                );

				let fetch_cell = OnceCell::<DownloadedFile>::new();
                tokio::try_join! {
                    async {
                        if should_fetch_object {
                            let resource = fetch_cell
                                .get_or_try_init(|| fetch_minecraft_file(
                                    st,
									sources,
									FileRole::Asset,
                                    &url,
                                    &integrity,
                                    fetch_progress.clone(),
                                    InstallErrorContext::new("download Minecraft asset")
                                        .file_path(name.clone())
                                        .target_path(resource_path.display().to_string())
                                        .build(),
                                ))
                                .await?;
                            resource.copy_to(&resource_path, &st.io_semaphore).await?;
                            tracing::trace!("Fetched asset with hash {hash}");
                        }
                        Ok::<_, crate::Error>(())
                    },
                    async {
                        if should_fetch_legacy {
                            let resource = fetch_cell
                                .get_or_try_init(|| fetch_minecraft_file(
                                    st,
									sources,
									FileRole::Asset,
                                    &url,
                                    &integrity,
                                    fetch_progress.clone(),
                                    InstallErrorContext::new("download Minecraft asset")
                                        .file_path(name.clone())
                                        .target_path(legacy_resource_path.display().to_string())
                                        .build(),
                                ))
                                .await?;
                            resource.copy_to(&legacy_resource_path, &st.io_semaphore).await.map_err(|error| {
                                let mut context = context.clone();
                                context.target_path = Some(legacy_resource_path.display().to_string());
                                error.context(FileFailureContext(context))
                            })?;
                            tracing::trace!("Fetched legacy asset with hash {hash}");
                        }
                        Ok::<_, crate::Error>(())
                    },
                }?;

                tracing::trace!("Loaded asset with hash {hash}");
                Ok::<_, crate::Error>(())
                }.await;
                result.map_err(|error| {
                    if error.downcast_ref::<FileFailureContext>().is_some() { error } else { error.context(FileFailureContext(context)) }
                })
                }
            }).await?;
    tracing::debug!("Done loading assets!");
    Ok(())
}

#[tracing::instrument(skip_all, fields(version, java_arch, force))]
#[allow(clippy::too_many_arguments)]
async fn download_libraries_with_sources(
    st: &State,
	sources: &MinecraftDownloadSources,
    libraries: &[Library],
    version: &str,
    loading_bar: Option<&LoadingBarId>,
    loading_amount: f64,
    java_arch: &str,
    force: bool,
    minecraft_updated: bool,
    progress: Option<MinecraftDownloadProgress>,
    libraries_dir: Option<PathBuf>,
) -> crate::Result<()> {
    tracing::debug!("Loading libraries");

    let lib_dir = libraries_dir.unwrap_or_else(|| st.directories.libraries_dir());
    let natives_dir = st.directories.version_natives_dir(version);

    tokio::try_join! {
        io::create_dir_all(&lib_dir),
        io::create_dir_all(&natives_dir),
    }?;
    let num_files = libraries.len();
    loading_try_for_each_concurrent(
        stream::iter(libraries.iter()).map(Ok::<&Library, crate::Error>),
		Some(MINECRAFT_DOWNLOAD_CONCURRENCY),
        loading_bar,
        loading_amount,
        num_files,
        None,
        |library| {
            let progress = progress.clone();
            let lib_dir = lib_dir.clone();
            let natives_dir = natives_dir.clone();
            async move {
            let Some(plan) = library_download_plan(library, &lib_dir, java_arch, minecraft_updated)? else {
                return Ok(());
            };
            let context = InstallErrorContext::new(if plan.native { "download Minecraft native library" } else { "download Minecraft library" })
                .minecraft_version(version.to_string()).file_path(library.name.clone())
                .target_path(plan.path.display().to_string()).build();
            let result = async {
                if !cached_file_valid(st, &plan.path, &plan.integrity, force).await? {
                    let optional_budget = if plan.optional { plan.integrity.size.unwrap_or_default() } else { 0 };
                    if let Some(progress) = &progress {
                        progress.add_total(optional_budget).await?;
                    }
                    match fetch_minecraft_file(st, sources, FileRole::Library, &plan.url, &plan.integrity, progress.clone(), context.clone()).await {
                        Ok(bytes) => bytes.copy_to(&plan.path, &st.io_semaphore).await?,
                        Err(error) if plan.optional && optional_library_missing(&error) => {
                            if let Some(progress) = &progress {
                                let credited = error.downcast_ref::<FileProgressCredit>().map_or(0, |credit| credit.0);
                                progress.retract_optional_library_budget(optional_budget, credited).await?;
                            }
                            tracing::debug!(library = library.name, "Optional legacy Minecraft library unavailable");
                            return Ok(());
                        }
                        Err(error) => return Err(error),
                    }
                }
                if plan.native {
                    static EXTRACTIONS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
                    let permit = crate::install::control::download_step(EXTRACTIONS.acquire()).await??;
                    let native_path = plan.path;
                    let extraction = tokio::task::spawn_blocking(move || -> crate::Result<()> {
                        let _permit = permit;
                        let mut archive = zip::ZipArchive::new(std::fs::File::open(native_path)?)?;
                        archive.extract(&natives_dir)?;
                        Ok(())
                    });
                    crate::install::control::download_step(extraction).await???;
                }
                Ok::<_, crate::Error>(())
            }.await;
            result.map_err(|error| {
                if error.downcast_ref::<FileFailureContext>().is_some() { error } else { error.context(FileFailureContext(context)) }
            })?;

            tracing::debug!("Loaded library {}", library.name);
            Ok(())
            }
        },
    )
    .await?;

    tracing::debug!("Done loading libraries!");
    Ok(())
}

#[tracing::instrument(skip_all)]
async fn download_log_config_with_sources(
    st: &State,
	sources: &MinecraftDownloadSources,
    version_info: &GameVersionInfo,
    loading_bar: Option<&LoadingBarId>,
    force: bool,
    progress: Option<MinecraftDownloadProgress>,
) -> crate::Result<bool> {
    let log_download = version_info
        .logging
        .as_ref()
        .and_then(|x| x.get(&LoggingSide::Client));
    let Some(LoggingConfiguration::Log4j2Xml {
        file: log_download, ..
    }) = log_download
    else {
        if let Some(loading_bar) = loading_bar {
            emit_loading(loading_bar, 1.0, None)?;
        }
        return Ok(false);
    };

    let path = st.directories.log_configs_dir().join(&log_download.id);

    let context = InstallErrorContext::new("download Minecraft log config")
        .minecraft_version(version_info.id.to_string()).file_path(log_download.id.clone())
        .target_path(path.display().to_string()).build();
    let result = async {
    let integrity = file_integrity(ContentKind::Binary, Some(log_download.sha1.to_string()), Some(log_download.size as u64));
    if !cached_file_valid(st, &path, &integrity, force).await? {
        let bytes = fetch_minecraft_file(
            st,
			sources,
			FileRole::Launcher,
            log_download.url.as_str(),
            &integrity,
            progress,
            InstallErrorContext::new("download Minecraft log config")
                .minecraft_version(version_info.id.to_string())
                .file_path(log_download.id.clone())
                .target_path(path.display().to_string())
                .build(),
        )
        .await?;
        bytes
            .copy_to(&path, &st.io_semaphore)
            .await
            .context(format!("writing log config to {}", path.display()))?;
        tracing::trace!("Fetched log config {}", log_download.id);
    }
    if let Some(loading_bar) = loading_bar {
        emit_loading(loading_bar, 1.0, None)?;
    }

    tracing::debug!("Log config {} loaded", log_download.id);
    Ok::<_, crate::Error>(true)
    }.await;
    result.map_err(|error| {
        if error.downcast_ref::<FileFailureContext>().is_some() { error } else { error.context(FileFailureContext(context)) }
    })
}

/// Standalone transfers keep the existing public API and read one preference snapshot.
pub async fn download_client(
	st: &State,
	version_info: &GameVersionInfo,
	loading_bar: Option<&LoadingBarId>,
	force: bool,
	progress: Option<MinecraftDownloadProgress>,
	instance_dir: Option<&PathBuf>,
	instance_version_id: Option<&str>,
) -> crate::Result<()> {
	let sources = MinecraftDownloadSources::load(st).await?;
    let result = download_client_with_sources(st, &sources, version_info, loading_bar, force, progress.clone(), instance_dir, instance_version_id).await;
    finish_download(result, progress.as_ref()).await
}

pub async fn download_assets_index(
	st: &State,
	version: &GameVersionInfo,
	loading_bar: Option<&LoadingBarId>,
	force: bool,
	progress: Option<MinecraftDownloadProgress>,
	instance_assets_dir: Option<&Path>,
) -> crate::Result<AssetsIndex> {
	let sources = MinecraftDownloadSources::load(st).await?;
    let result = download_assets_index_with_sources(st, &sources, version, loading_bar, force, progress.clone(), instance_assets_dir).await;
    finish_download(result, progress.as_ref()).await
}

pub async fn download_assets(
	st: &State,
	with_legacy: bool,
	index: &AssetsIndex,
	loading_bar: Option<&LoadingBarId>,
	loading_amount: f64,
	force: bool,
	progress: Option<MinecraftDownloadProgress>,
	instance_assets_dir: Option<&Path>,
) -> crate::Result<()> {
	let sources = MinecraftDownloadSources::load(st).await?;
    let result = download_assets_with_sources(st, &sources, with_legacy, index, loading_bar, loading_amount, force, progress.clone(), instance_assets_dir).await;
    finish_download(result, progress.as_ref()).await
}

#[allow(clippy::too_many_arguments)]
pub async fn download_libraries(
	st: &State,
	libraries: &[Library],
	version: &str,
	loading_bar: Option<&LoadingBarId>,
	loading_amount: f64,
	java_arch: &str,
	force: bool,
	minecraft_updated: bool,
	progress: Option<MinecraftDownloadProgress>,
	libraries_dir: Option<PathBuf>,
) -> crate::Result<()> {
	let sources = MinecraftDownloadSources::load(st).await?;
    let result = download_libraries_with_sources(st, &sources, libraries, version, loading_bar, loading_amount, java_arch, force, minecraft_updated, progress.clone(), libraries_dir).await;
    finish_download(result, progress.as_ref()).await
}

pub async fn download_log_config(
	st: &State,
	version_info: &GameVersionInfo,
	loading_bar: Option<&LoadingBarId>,
	force: bool,
	progress: Option<MinecraftDownloadProgress>,
) -> crate::Result<bool> {
	let sources = MinecraftDownloadSources::load(st).await?;
    let result = download_log_config_with_sources(st, &sources, version_info, loading_bar, force, progress.clone()).await;
    finish_download(result, progress.as_ref()).await
}

#[cfg(test)]
mod source_progress_tests {
	use super::*;

	#[test]
	fn library_decision_uses_custom_root_and_maven_extension() {
		let library: Library = serde_json::from_value(serde_json::json!({
			"name": "net.example:installer:1@lzma",
			"downloads": { "artifact": {
				"url": "https://example.test/payload.jar", "size": 7,
				"sha1": "0123456789abcdef0123456789abcdef01234567"
			} }
		})).unwrap();
		let root = Path::new("custom-libraries");
		let plan = library_download_plan(&library, root, "x86_64", true).unwrap().unwrap();
		assert_eq!(plan.path, root.join("net/example/installer/1/installer-1.lzma"));
		assert_eq!(plan.integrity.kind, ContentKind::Binary);
		assert_eq!(plan.integrity.size, Some(7));
		assert!(plan.integrity.sha1.is_some());
		assert!(!plan.optional);
	}

	#[test]
	fn library_decision_uses_metadata_kind_without_moving_maven_target() {
		let mut library: Library = serde_json::from_value(serde_json::json!({
			"name": "net.example:installer:1", "downloads": { "artifact": {
				"path": "net/example/payload.json", "url": "https://example.test/download",
				"size": 2, "sha1": "0123456789abcdef0123456789abcdef01234567"
			} }
		})).unwrap();
		let root = Path::new("custom-libraries");
		let plan = library_download_plan(&library, root, "x86_64", true).unwrap().unwrap();
		assert_eq!(plan.path, root.join("net/example/installer/1/installer-1.jar"));
		assert_eq!(plan.integrity.kind, ContentKind::Json);
		library.downloadable = false;
		assert!(library_download_plan(&library, root, "x86_64", true).unwrap().is_none());
	}

	#[test]
	fn asset_paths_use_the_same_custom_root_for_budget_and_transfer() {
		let root = Path::new("custom-assets");
		let hash = "0123456789abcdef0123456789abcdef01234567";
		let (object, legacy) = asset_paths(root, "sounds/test.ogg", hash);
		assert_eq!(object, root.join("objects/01").join(hash));
		assert_eq!(legacy, root.join("virtual/legacy/sounds/test.ogg"));
	}

	#[tokio::test]
	async fn corrupt_hashless_jar_is_not_a_cache_hit() {
		let temporary = tempfile::tempdir().unwrap();
		let path = temporary.path().join("library.jar");
		tokio::fs::write(&path, b"not a jar").await.unwrap();
		let integrity = Integrity { sha1: None, size: None, kind: ContentKind::Jar };
		assert!(!crate::util::minecraft_download::validate_cached_file(&path, &integrity).await.unwrap());
	}

	#[test]
	fn failure_context_keeps_the_selected_error_and_chain() {
		let error: crate::Error = ErrorKind::HashError("actual".into(), "expected".into()).into();
		let context = InstallErrorContext::new("selected download").file_path("selected.jar").build();
		let error = error.context(FileFailureContext(context)).context("downloading libraries");
		let other: crate::Error = ErrorKind::FSError("other concurrent failure".into()).into();
		let other = other.context(FileFailureContext(InstallErrorContext::new("other download").file_path("other.jar").build()));
		let first: crate::Result<()> = Err(error);
		let second: crate::Result<()> = Err(other);
		let error = first.and(second).unwrap_err();
		assert_eq!(crate::error::error_code(&error), "hash_error");
		assert_eq!(error.downcast_ref::<FileFailureContext>().unwrap().0.file_path.as_deref(), Some("selected.jar"));
		assert!(!optional_library_missing(&error));
		let local: crate::Error = std::io::Error::new(std::io::ErrorKind::NotFound, "local file missing").into();
		assert!(!optional_library_missing(&local));
	}

	#[test]
	fn only_aggregate_download_not_found_is_optional() {
		use crate::error::{DownloadError, DownloadErrorKind};
		for kind in [DownloadErrorKind::Network, DownloadErrorKind::Protocol, DownloadErrorKind::Integrity, DownloadErrorKind::Policy, DownloadErrorKind::NotFound] {
			let error: crate::Error = ErrorKind::Download(DownloadError { kind, message: "download failed".into() }).into();
			let error = error.context(FileFailureContext(InstallErrorContext::new("optional library").build()));
			assert_eq!(optional_library_missing(&error), kind == DownloadErrorKind::NotFound);
		}
	}

		#[test]
		fn skipped_optional_library_retracts_only_its_uncovered_budget() {
			let high_water = AtomicU64::new(0);
			let other_file_bytes = 250;
			let current = AtomicU64::new(other_file_bytes);
			current.fetch_add(advance_file_progress(&high_water, 30, Some(100)), Ordering::Relaxed);
			assert_eq!(advance_file_progress(&high_water, 10, Some(100)), 0);
			let withdrawn = uncovered_optional_library_budget(100, high_water.load(Ordering::Relaxed));
			assert_eq!(withdrawn, 70);
			assert_eq!(other_file_bytes + 100 - withdrawn, current.load(Ordering::Relaxed));
			assert_eq!(current.load(Ordering::Relaxed), 280);
		}

		#[test]
		fn skipped_optional_library_handles_empty_body_and_high_water() {
			for (size, credited, withdrawn) in [(100, 0, 100), (100, 100, 0), (100, 120, 0), (0, 0, 0), (0, 30, 0)] {
				assert_eq!(uncovered_optional_library_budget(size, credited), withdrawn);
			}
		}

		#[test]
		fn optional_library_budget_is_deferred_across_cache_changes() {
			let mut plan = LibraryDownloadPlan {
				path: PathBuf::from("custom-libraries/optional.jar"),
				url: "https://example.test/optional.jar".into(),
				integrity: file_integrity(ContentKind::Jar, None, Some(100)),
				native: false,
				optional: true,
			};
			for cache_valid in [false, true] {
				assert_eq!(initial_library_budget(&plan, cache_valid), 0);
				for execution_cache_valid in [false, true] {
					let added = if execution_cache_valid { 0 } else { plan.integrity.size.unwrap_or_default() };
					assert_eq!(added - uncovered_optional_library_budget(added, 0), 0);
				}
			}
			plan.optional = false;
			assert_eq!(initial_library_budget(&plan, false), 100);
			assert_eq!(initial_library_budget(&plan, true), 0);
		}

		#[test]
		fn budget_validation_errors_preserve_actual_file_context_and_classification() {
			let integrity = file_integrity(ContentKind::Binary, Some("0123456789abcdef0123456789abcdef01234567".into()), Some(100));
			for (operation, file, target) in [
				("check Minecraft client cache", "1.jar", "versions/1/1.jar"),
				("check Minecraft assets index cache", "1.json", "custom-assets/indexes/1.json"),
				("check Minecraft log config cache", "client.xml", "log-configs/client.xml"),
				("check Minecraft library cache", "example:library:1", "custom-libraries/library.jar"),
				("check Minecraft native library cache", "example:native:1", "custom-libraries/native.jar"),
				("check Minecraft asset cache", "sounds/test.ogg", "custom-assets/objects/01/hash"),
				("check Minecraft asset cache", "sounds/test.ogg", "separate-legacy-root/sounds/test.ogg"),
			] {
				let path = Path::new(target);
				let context = InstallErrorContext::new(operation).file_path(file).build();
				let failed: crate::Result<bool> = Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "cache access denied").into());
				let error = budget_cache_result(failed, path, &integrity, context).unwrap_err().context("Minecraft download budget");
				let selected = &error.downcast_ref::<FileFailureContext>().unwrap().0;
				assert_eq!(selected.operation, operation);
				assert_eq!(selected.file_path.as_deref(), Some(file));
				assert_eq!(selected.target_path.as_deref(), Some(target));
				assert_eq!(selected.expected_hash, integrity.sha1);
				assert_eq!(selected.expected_size, integrity.size);
				assert_eq!(crate::error::error_code(&error), "permission_denied");
				assert!(!optional_library_missing(&error));
			}
		}

		#[tokio::test]
		async fn budget_failure_without_reporter_keeps_the_selected_error() {
			let integrity = file_integrity(ContentKind::Binary, None, Some(100));
			let failed: crate::Result<bool> = Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "cache access denied").into());
			let result = budget_cache_result(failed, Path::new("custom-assets/legacy/test.ogg"), &integrity,
				InstallErrorContext::new("check Minecraft asset cache").file_path("test.ogg").build());
			let error = finish_download(result, None).await.unwrap_err();
			assert_eq!(crate::error::error_code(&error), "permission_denied");
			assert_eq!(error.downcast_ref::<FileFailureContext>().unwrap().0.target_path.as_deref(), Some("custom-assets/legacy/test.ogg"));
		}

	#[test]
	fn retries_only_add_new_logical_bytes() {
		let high_water = AtomicU64::new(0);
		assert_eq!(advance_file_progress(&high_water, 10, Some(20)), 10);
		assert_eq!(advance_file_progress(&high_water, 5, Some(20)), 0);
		assert_eq!(advance_file_progress(&high_water, 10, Some(20)), 0);
		assert_eq!(advance_file_progress(&high_water, 30, Some(20)), 10);
		assert_eq!(advance_file_progress(&high_water, 20, Some(20)), 0);
		assert_eq!(high_water.load(Ordering::Relaxed), 20);
	}
}
