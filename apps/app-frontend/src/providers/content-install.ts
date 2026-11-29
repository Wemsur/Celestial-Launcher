import type { Labrinth } from '@modrinth/api-client'
import {
	type ContentInstallInstance,
	type ContentInstallLibrary,
	type ContentInstallProjectInfo,
	type ContentItem,
	createContext,
	defineMessage,
	getLatestMatchingInstallVersion,
	newestVersionForChannel,
	useVIntl,
} from '@modrinth/ui'
import { openUrl } from '@tauri-apps/plugin-opener'
import dayjs from 'dayjs'
import { nextTick, type Ref, ref } from 'vue'
import type { Router } from 'vue-router'

import { useAppSettings } from '@/composables/use-app-settings.ts'
import { trackEvent } from '@/helpers/analytics'
import { sourceProvider } from '@/content-sources/registry'
import { listInstalledSourceContent, sourceStageModpack } from '@/content-sources/ipc'
import { toVersionRow } from '@/content-sources/adapter'
import type { ContentVersion } from '@/content-sources/types'
import type { ContentModpackPlan } from '@/content-sources/types'
import {
	get_organization,
	get_project,
	get_project_many,
	get_team,
	get_version_many,
} from '@/helpers/cache.js'
import {
	install_create_instance,
	install_create_modpack_instance,
	installJobInstanceId,
	wait_for_install_job,
} from '@/helpers/install'
import {
	add_project_from_version,
	get,
	get_install_candidates,
	get_projects,
	getInstanceIconUrl,
	install_project_with_dependencies,
	list,
	remove_project,
	type ResolveContentPlan,
} from '@/helpers/instance'
import { library_default_path, library_list, libraryDisplayLabel } from '@/helpers/library'
import { get_game_versions } from '@/helpers/tags'
import type { GameInstance, InstanceLoader } from '@/helpers/types'
import type { AppEvents } from '@/providers/app-events'
import { pickInstallLibrary } from '@/providers/library-picker'
interface ModalRef {
	show: (initialVersionId?: string) => void
	hide: () => void
}

interface ModpackAlreadyInstalledModalRef {
	show: (instanceName: string, instanceId: string) => void
}

export type ContentInstallCallback = (versionId?: string, installedProjectIds?: string[]) => void
type InstallingProjectDisplay = {
	id?: string
	slug?: string | null
	title?: string
	name?: string
	icon_url?: string | null
	project_type?: string
	type?: string
	organization?: string | null
	team?: string
}
const LOADER_ORDER = ['vanilla', 'fabric', 'quilt', 'neoforge', 'forge']
const SUPPORTED_LOADERS: Set<string> = new Set(['vanilla', 'forge', 'fabric', 'quilt', 'neoforge'])
const VANILLA_COMPATIBLE_LOADERS: Set<string> = new Set(['minecraft', 'datapack'])
const noCompatibleVersionsMessage = defineMessage({
	id: 'app.content-install.no-compatible-versions',
	defaultMessage:
		'No available versions match {compatibilityLabel}. Select a version to install anyway. Dependencies will not be installed automatically.',
})

const RESOLVABLE_PROJECT_TYPES = new Set<Labrinth.Content.v3.ContentType>([
	'mod',
	'plugin',
	'datapack',
	'resourcepack',
	'shader',
	'modpack',
])

function resolveContentType(projectType?: Labrinth.Projects.v2.ProjectType) {
	return projectType && RESOLVABLE_PROJECT_TYPES.has(projectType) ? projectType : 'mod'
}

function isVersionCompatible(
	version: Labrinth.Versions.v2.Version,
	project: Labrinth.Projects.v2.Project,
	instance: Pick<GameInstance, 'game_version' | 'loader'>,
) {
	return (
		version.game_versions.includes(instance.game_version) &&
		(project.project_type === 'mod'
			? version.loaders.includes(instance.loader) || version.loaders.includes('datapack')
			: true)
	)
}

function findPreferredVersion(
	versions: Labrinth.Versions.v2.Version[],
	project: Labrinth.Projects.v2.Project,
	instance: Pick<GameInstance, 'game_version' | 'loader' | 'update_channel'>,
) {
	const projectType = project.project_type ?? 'mod'

	return (
		newestVersionForChannel(
			versions.filter(
				(v) =>
					v.game_versions.includes(instance.game_version) &&
					(projectType === 'mod' ? v.loaders.includes(instance.loader) : true),
			),
			instance.update_channel,
		) ??
		newestVersionForChannel(
			versions.filter((v) => isVersionCompatible(v, project, instance)),
			instance.update_channel,
		)
	)
}

function sortLoaders(loaders: string[]): string[] {
	return loaders.slice().sort((a, b) => {
		const aIdx = LOADER_ORDER.indexOf(a)
		const bIdx = LOADER_ORDER.indexOf(b)
		if (aIdx === -1 && bIdx === -1) return a.localeCompare(b)
		if (aIdx === -1) return 1
		if (bIdx === -1) return -1
		return aIdx - bIdx
	})
}

type InstallTargetInstance = Pick<
	GameInstance,
	'id' | 'name' | 'icon_path' | 'game_version' | 'loader' | 'update_channel'
> & { library_path?: string | null }

/**
 * The registered library an instance directory belongs to, matched by the
 * longest library path that prefixes it — the same rule the backend applies, so
 * a nested library is not shadowed by its parent. `null` for an instance under
 * no registered library.
 */
function libraryPathForInstance(
	instancePath: string | null | undefined,
	libraries: ContentInstallLibrary[],
): string | null {
	if (!instancePath) return null
	const normalized = instancePath.replace(/\\/g, '/').toLowerCase().replace(/\/+$/, '')
	let best: ContentInstallLibrary | null = null
	for (const library of libraries) {
		const root = library.path.replace(/\\/g, '/').toLowerCase().replace(/\/+$/, '')
		if (normalized === root || normalized.startsWith(`${root}/`)) {
			if (!best || library.path.length > best.path.length) best = library
		}
	}
	return best?.path ?? null
}

export interface ContentInstallContext {
	instances: Ref<ContentInstallInstance[]>
	compatibleLoaders: Ref<string[]>
	gameVersions: Ref<string[]>
	loading: Ref<boolean>
	defaultTab: Ref<'existing' | 'new'>
	preferredLoader: Ref<string | null>
	preferredGameVersion: Ref<string | null>
	releaseGameVersions: Ref<Set<string>>
	projectInfo: Ref<ContentInstallProjectInfo | null>
	/**
	 * Registered libraries, so the picker can offer a per-library filter once
	 * more than one exists. Empty until `library_list` answers, which the modal
	 * treats as "one library" and hides the filter for.
	 */
	libraries: Ref<ContentInstallLibrary[]>
	handleInstallToInstance: (instance: ContentInstallInstance) => Promise<void>
	handleCreateAndInstall: (data: {
		name: string
		iconPath: string | null
		iconPreviewUrl: string | null
		loader: string
		gameVersion: string
	}) => Promise<void>
	prepareNewInstance: (projectId: string) => Promise<void>
	/**
	 * Open the instance picker for a content source's project, which has no
	 * Modrinth project behind it: `install` runs once the user picks an instance.
	 */
	showSourceInstallModal: (
		install: (instanceId: string) => Promise<void>,
		info?: { title: string; iconUrl?: string; link?: string },
	) => Promise<void>
	/** A content source's modpack: stage, resolve, pick a library, create. */
	showSourceModpackInstall: (options: {
		sourceId: string
		projectId: string
		versionId?: string
		title: string
		iconUrl?: string
		callback?: ContentInstallCallback
		createInstanceCallback?: (instanceId: string) => void
	}) => Promise<boolean>
	handleNavigate: (instance: ContentInstallInstance) => void
	handleCancel: () => void
	setContentInstallModal: (ref: ModalRef) => void
	setModpackAlreadyInstalledModal: (ref: ModpackAlreadyInstalledModalRef) => void
	handleModpackDuplicateCreateAnyway: () => Promise<void>
	handleModpackDuplicateGoToInstance: (instanceId: string) => void
	setIncompatibilityWarningModal: (ref: ModalRef) => void
	incompatibilityWarningVersions: Ref<Labrinth.Versions.v2.Version[]>
	incompatibilityWarningCurrentGameVersion: Ref<string>
	incompatibilityWarningCurrentLoader: Ref<string>
	incompatibilityWarningProjectType: Ref<string | undefined>
	incompatibilityWarningProjectIconUrl: Ref<string | undefined>
	incompatibilityWarningProjectName: Ref<string | undefined>
	incompatibilityWarningMessage: Ref<string | undefined>
	incompatibilityWarningInstalling: Ref<boolean>
	handleIncompatibilityWarningInstall: (version: Labrinth.Versions.v2.Version) => Promise<void>
	handleIncompatibilityWarningCancel: () => void
	install: (
		projectId: string,
		versionId?: string | null,
		instanceId?: string | null,
		source?: string,
		callback?: ContentInstallCallback,
		createInstanceCallback?: (instanceId: string) => void,
		hints?: { preferredLoader?: string; preferredGameVersion?: string; showProjectInfo?: boolean },
	) => Promise<void>
	installingItems: Ref<Map<string, ContentItem[]>>
	installRevisionByInstance: Ref<Map<string, number>>
	installFailureRevisionByInstance: Ref<Map<string, number>>
}

export const [injectContentInstall, provideContentInstall] = createContext<ContentInstallContext>(
	'root',
	'contentInstall',
)

export function createContentInstall(opts: {
	router: Router
	handleError: (err: unknown) => void
	appEvents: AppEvents
}): ContentInstallContext {
	const { formatMessage } = useVIntl()
	const appSettings = useAppSettings()
	const instances = ref<ContentInstallInstance[]>([])
	const compatibleLoaders = ref<string[]>([])
	const gameVersions = ref<string[]>([])
	const loading = ref(false)
	const defaultTab = ref<'existing' | 'new'>('existing')
	const preferredLoader = ref<string | null>(null)
	const preferredGameVersion = ref<string | null>(null)
	const releaseGameVersions = ref<Set<string>>(new Set())
	const libraries = ref<ContentInstallLibrary[]>([])

	/**
	 * Read the library list for the picker's filter. Best-effort: a failure just
	 * leaves the list empty, which the modal reads as "one library" and shows no
	 * filter for — the install itself still resolves its library the usual way.
	 */
	async function refreshLibraries() {
		try {
			const [config, defaultPath] = await Promise.all([
				library_list(),
				library_default_path().catch(() => null),
			])
			libraries.value = (config.libraries ?? []).map((library) => ({
				path: library.path,
				label: libraryDisplayLabel(library, defaultPath),
			}))
		} catch {
			libraries.value = []
		}
	}

	const projectInfo = ref<ContentInstallProjectInfo | null>(null)
	const installingItems = ref<Map<string, ContentItem[]>>(new Map())
	const installRevisionByInstance = ref<Map<string, number>>(new Map())
	const installFailureRevisionByInstance = ref<Map<string, number>>(new Map())
	const incompatibilityWarningVersions = ref<Labrinth.Versions.v2.Version[]>([])
	const incompatibilityWarningCurrentGameVersion = ref('')
	const incompatibilityWarningCurrentLoader = ref('')
	const incompatibilityWarningProjectType = ref<string | undefined>(undefined)
	const incompatibilityWarningProjectIconUrl = ref<string | undefined>(undefined)
	const incompatibilityWarningProjectName = ref<string | undefined>(undefined)
	const incompatibilityWarningMessage = ref<string | undefined>(undefined)
	const incompatibilityWarningInstalling = ref(false)

	function addInstallingItem(
		instanceId: string,
		project: {
			id: string
			slug?: string | null
			title: string
			icon_url?: string | null
			project_type?: string
			organization?: string | null
			team?: string
		},
		version?: Labrinth.Versions.v2.Version,
	) {
		const primaryFile = version?.files?.find((f) => f.primary) ?? version?.files?.[0]
		const placeholder: ContentItem = {
			id: `__installing_${project.id}`,
			file_name: `__installing_${project.id}`,
			project: {
				id: project.id,
				slug: project.slug ?? '',
				title: project.title,
				icon_url: project.icon_url ?? undefined,
			},
			version: version
				? {
						id: version.id,
						version_number: version.version_number,
						file_name: primaryFile?.filename ?? '',
					}
				: undefined,
			project_type: project.project_type ?? 'mod',
			has_update: false,
			update_version_id: null,
			enabled: true,
			installing: true,
		}
		const next = new Map(installingItems.value)
		const items = next.get(instanceId) ?? []
		if (items.some((i) => i.file_name === placeholder.file_name)) return
		next.set(instanceId, [...items, placeholder])
		installingItems.value = next

		if (project.organization) {
			get_organization(project.organization)
				.then((org: { id: string; slug: string; name: string; icon_url?: string }) => {
					updateInstallingItem(instanceId, placeholder.file_name, {
						owner: {
							id: org.id,
							name: org.name,
							avatar_url: org.icon_url,
							type: 'organization',
						},
					})
				})
				.catch(() => {})
		} else if (project.team) {
			get_team(project.team)
				.then(
					(
						members: {
							user: { id: string; username: string; avatar_url?: string }
							is_owner: boolean
						}[],
					) => {
						const owner = members.find((m) => m.is_owner)
						if (owner) {
							updateInstallingItem(instanceId, placeholder.file_name, {
								owner: {
									id: owner.user.id,
									name: owner.user.username,
									avatar_url: owner.user.avatar_url,
									type: 'user',
								},
							})
						}
					},
				)
				.catch(() => {})
		}
	}

	function updateInstallingItem(
		instanceId: string,
		fileName: string,
		updates: Partial<ContentItem>,
	) {
		const next = new Map(installingItems.value)
		const items = next.get(instanceId)
		if (!items) return
		const index = items.findIndex((i) => i.file_name === fileName)
		if (index === -1) return
		const updated = [...items]
		updated[index] = { ...updated[index], ...updates }
		next.set(instanceId, updated)
		installingItems.value = next
	}

	function removeInstallingItems(instanceId: string, projectIds: string[]) {
		const next = new Map(installingItems.value)
		const items = next.get(instanceId)
		if (items) {
			const idsToRemove = new Set(projectIds.map((id) => `__installing_${id}`))
			const filtered = items.filter((i) => !idsToRemove.has(i.file_name))
			if (filtered.length > 0) {
				next.set(instanceId, filtered)
			} else {
				next.delete(instanceId)
			}
			installingItems.value = next
		}
	}

	function resolvedProjectIds(plan: ResolveContentPlan) {
		return [
			plan.primary.project_id,
			...plan.dependencies.map((dependency) => dependency.project_id),
		]
	}

	async function addInstallingItemsForPlan(
		instanceId: string,
		plan: ResolveContentPlan,
		primaryProject: Labrinth.Projects.v2.Project,
		primaryVersion: Labrinth.Versions.v2.Version,
	) {
		const entries = [plan.primary, ...plan.dependencies]
		const projectIds = [...new Set(entries.map((entry) => entry.project_id))]
		const versionIds = [...new Set(entries.map((entry) => entry.version_id))]
		const projectMap = new Map<string, InstallingProjectDisplay>([
			[primaryProject.id, primaryProject],
		])
		const versionMap = new Map<string, Labrinth.Versions.v2.Version>([
			[primaryVersion.id, primaryVersion],
		])

		const [projects, versions] = await Promise.all([
			get_project_many(projectIds, 'bypass').catch(() => []),
			get_version_many(versionIds, 'bypass').catch(() => []),
		])

		for (const project of projects as InstallingProjectDisplay[]) {
			if (project?.id) projectMap.set(project.id, project)
		}
		for (const version of versions as Labrinth.Versions.v2.Version[]) {
			if (version?.id) versionMap.set(version.id, version)
		}

		for (const entry of entries) {
			const project = projectMap.get(entry.project_id)
			const version = versionMap.get(entry.version_id)
			addInstallingItem(
				instanceId,
				{
					id: entry.project_id,
					slug: project?.slug ?? entry.project_id,
					title: project?.title ?? project?.name ?? entry.project_id,
					icon_url: project?.icon_url ?? null,
					project_type: project?.project_type ?? project?.type ?? primaryProject.project_type,
					organization: project?.organization ?? null,
					team: project?.team,
				},
				version,
			)
		}
	}

	function markInstanceContentChanged(instanceId: string) {
		const next = new Map(installRevisionByInstance.value)
		next.set(instanceId, (next.get(instanceId) ?? 0) + 1)
		installRevisionByInstance.value = next
	}

	function markInstanceContentInstallFailed(instanceId: string) {
		const next = new Map(installFailureRevisionByInstance.value)
		next.set(instanceId, (next.get(instanceId) ?? 0) + 1)
		installFailureRevisionByInstance.value = next
	}

	const contentInstallWaiters = new Map<string, (succeeded: boolean) => void>()

	function contentInstallKey(instanceId: string, projectId: string) {
		return `${instanceId}\0${projectId}`
	}

	/**
	 * Registers a waiter for the background install started by `install_project_with_dependencies`.
	 * Must be called before invoking the install so a fast completion event is not missed.
	 */
	function waitForContentInstall(instanceId: string, projectId: string) {
		const key = contentInstallKey(instanceId, projectId)
		contentInstallWaiters.get(key)?.(false)
		let resolver: (succeeded: boolean) => void = () => {}
		const result = new Promise<boolean>((resolve) => {
			resolver = resolve
		})
		contentInstallWaiters.set(key, resolver)
		return {
			result,
			cancel: () => {
				if (contentInstallWaiters.get(key) === resolver) contentInstallWaiters.delete(key)
			},
		}
	}

	function settleContentInstall(instanceId: string, projectIds: string[], succeeded: boolean) {
		const primaryProjectId = projectIds[0]
		if (!primaryProjectId) return
		const key = contentInstallKey(instanceId, primaryProjectId)
		const resolve = contentInstallWaiters.get(key)
		if (!resolve) return
		contentInstallWaiters.delete(key)
		resolve(succeeded)
	}

	opts.appEvents.on('instance', (event) => {
		if (event.event === 'content_install_finished') {
			markInstanceContentChanged(event.instance_id)
			removeInstallingItems(event.instance_id, event.project_ids)
			settleContentInstall(event.instance_id, event.project_ids, true)
		} else if (event.event === 'content_install_failed') {
			removeInstallingItems(event.instance_id, event.project_ids)
			markInstanceContentInstallFailed(event.instance_id)
			markInstanceContentChanged(event.instance_id)
			opts.handleError(event.message)
			settleContentInstall(event.instance_id, event.project_ids, false)
		}
	})

	let modalRef: ModalRef | null = null
	let modpackAlreadyInstalledModalRef: ModpackAlreadyInstalledModalRef | null = null
	let incompatibilityWarningModalRef: ModalRef | null = null
	let currentProject: Labrinth.Projects.v2.Project | null = null
	/**
	 * A content source install waiting for the user to pick an instance. Its
	 * download is written by the source, so only the instance id matters here.
	 */
	let currentSourceInstall: ((instanceId: string) => Promise<void>) | null = null
	let currentVersions: Labrinth.Versions.v2.Version[] = []
	let currentCallback: ContentInstallCallback = () => {}
	let instanceMap: Record<string, InstallTargetInstance> = {}
	let incompatibilityWarningInstance: InstallTargetInstance | null = null
	let incompatibilityWarningProject: Labrinth.Projects.v2.Project | null = null
	let incompatibilityWarningCallback: ContentInstallCallback = () => {}
	let incompatibilityWarningInstalled = false

	let pendingModpackInstall: {
		project: Labrinth.Projects.v2.Project
		version: string
		callback: ContentInstallCallback
		createInstanceCallback: (instanceId: string) => void
	} | null = null

	/**
	 * Shared tail of the modpack install flow: ask for a target library, kick off
	 * the install job and report it. Returns `false` when the user cancelled the
	 * library picker, so callers can abort silently.
	 */
	async function createModpackInstance(pending: {
		project: Labrinth.Projects.v2.Project
		version: string
		source: string
		callback: ContentInstallCallback
		createInstanceCallback: (instanceId: string) => void
	}): Promise<boolean> {
		const { project, version, source, callback, createInstanceCallback } = pending

		const { cancelled, library } = await pickInstallLibrary()
		if (cancelled) return false

		const job = await install_create_modpack_instance(
			{
				type: 'fromVersionId',
				project_id: project.id,
				version_id: version,
				title: project.title,
				icon_url: project.icon_url,
			},
			null,
			library?.path ?? null,
			library?.format ?? null,
		)
		const instanceId = installJobInstanceId(job)
		if (instanceId) {
			createInstanceCallback(instanceId)
		}
		trackEvent('PackInstall', {
			id: project.id,
			version_id: version,
			title: project.title,
			source,
		})
		callback(version)
		return true
	}

	async function showModInstallModal(
		project: Labrinth.Projects.v2.Project,
		versions: Labrinth.Versions.v2.Version[],
		onInstall: ContentInstallCallback,
		hints?: {
			preferredLoader?: string
			preferredGameVersion?: string
			showProjectInfo?: boolean
			showModal?: boolean
		},
	) {
		currentProject = project
		currentVersions = versions
		currentCallback = onInstall

		instances.value = []
		loading.value = true
		defaultTab.value = 'existing'

		let projectInfoPromise: Promise<unknown> = Promise.resolve()
		// `hints?.showProjectInfo` is only ever true for a Modrinth project. A
		// content source has no project page, team or icon here, and looking one up
		// by a synthetic id would throw before the instance list was built —
		// leaving an empty modal that looks like the install path itself broke.
		if (hints?.showProjectInfo && project.id) {
			projectInfo.value = {
				title: project.title,
				iconUrl: project.icon_url,
				link: `/project/${project.slug ?? project.id}`,
			}
			if (project.organization) {
				projectInfoPromise = get_organization(project.organization)
					.then((org: { id: string; slug: string; name: string; icon_url?: string }) => {
						if (projectInfo.value) {
							const orgSlug = org.slug ?? org.id
							projectInfo.value = {
								...projectInfo.value,
								owner: {
									name: org.name,
									iconUrl: org.icon_url,
									circle: false,
									link: () => openUrl(`https://modrinth.com/organization/${orgSlug}`),
								},
							}
						}
					})
					.catch(() => {})
			} else if (project.team) {
				projectInfoPromise = get_team(project.team)
					.then(
						(
							members: {
								user: { id: string; username: string; avatar_url?: string }
								is_owner: boolean
							}[],
						) => {
							const owner = members.find((m) => m.is_owner)
							if (owner && projectInfo.value) {
								projectInfo.value = {
									...projectInfo.value,
									owner: {
										name: owner.user.username,
										iconUrl: owner.user.avatar_url,
										circle: true,
										link: `/user/${encodeURIComponent(owner.user.username)}`,
									},
								}
							}
						},
					)
					.catch(() => {})
			}
		} else {
			projectInfo.value = null
		}

		const loaderSet = new Set<string>()
		const gameVersionSet = new Set<string>()
		for (const v of versions) {
			for (const l of v.loaders) loaderSet.add(l)
			for (const gv of v.game_versions) gameVersionSet.add(gv)
		}
		const mappedLoaders = new Set<string>()
		for (const l of loaderSet) {
			if (SUPPORTED_LOADERS.has(l)) mappedLoaders.add(l)
			else if (VANILLA_COMPATIBLE_LOADERS.has(l)) mappedLoaders.add('vanilla')
		}
		compatibleLoaders.value = sortLoaders([...mappedLoaders])
		gameVersions.value = [...gameVersionSet]
		releaseGameVersions.value = new Set(gameVersionSet)

		preferredLoader.value =
			hints?.preferredLoader && loaderSet.has(hints.preferredLoader) ? hints.preferredLoader : null
		preferredGameVersion.value =
			hints?.preferredGameVersion && gameVersionSet.has(hints.preferredGameVersion)
				? hints.preferredGameVersion
				: null

		await nextTick()
		if (hints?.showModal !== false) {
			modalRef?.show()
		}

		const gameVersionMetadataPromise = get_game_versions()
			.then((allGameVersions) => {
				const releases = new Set<string>()
				const ordered: string[] = []
				for (const gv of allGameVersions) {
					if (gameVersionSet.has(gv.version)) {
						ordered.push(gv.version)
						if (gv.version_type === 'release') {
							releases.add(gv.version)
						}
					}
				}
				gameVersions.value = ordered
				releaseGameVersions.value = releases
			})
			.catch(() => {})

		try {
			// The picker filters by library; the library list must be in hand
			// before the instance list is built, since the `list()` fallback below
			// matches each instance against it.
			await refreshLibraries()
			// `get_install_candidates` derives loader and version compatibility from
			// the content's versions; with nothing in the project (a source-provided
			// entry) there is nothing to derive from, so the raw instance list is used
			// and every instance counts as compatible.
			const candidates = project.versions?.length
				? await get_install_candidates(
						project.id,
						project.project_type,
						getInstallTargets(versions),
					)
				: (await list()).map((instance) => ({
						...instance,
						installed: false,
						compatible: true,
						// The candidate call resolves the library backend-side; this
						// fallback carries only the instance path, so it is matched
						// against the library list here instead.
						library_path: libraryPathForInstance(instance.path, libraries.value),
					}))
			const newInstanceMap: Record<string, InstallTargetInstance> = {}
			const newInstances: ContentInstallInstance[] = candidates.map((instance) => {
				newInstanceMap[instance.id] = instance
				return {
					id: instance.id,
					name: instance.name,
					iconUrl: getInstanceIconUrl(instance.icon_path),
					installed: instance.installed,
					compatible: instance.compatible,
					installing: false,
					libraryPath: instance.library_path ?? null,
				}
			})

			instanceMap = newInstanceMap
			instances.value = newInstances

			if (!newInstances.some((i) => i.compatible && !i.installed)) {
				defaultTab.value = 'new'
			}
		} catch (err) {
			opts.handleError(err)
		} finally {
			loading.value = false
		}
		await gameVersionMetadataPromise
		await projectInfoPromise
	}

	/**
	 * Open the instance picker for a content source entry.
	 *
	 * This is the same modal Modrinth installs through, entered without a project
	 * behind it: the source downloads and installs on its own once an instance is
	 * chosen, so all the picker needs is a plain list of instances — no version
	 * compatibility, no project page, no "create a new instance" tab.
	 */
	async function showSourceInstallModal(
		install: (instanceId: string) => Promise<void>,
		info?: {
			title: string
			iconUrl?: string
			link?: string
			/** Which source the content belongs to, for the installed check. */
			sourceId?: string
			projectId?: string
			/** The content's type, which the compatibility rule is applied against. */
			projectType?: string
			/**
			 * The content's versions, so an instance's loader and game version can
			 * be held against them. Omit it and the list degrades to "everything is
			 * compatible" — the picker still works, it just stops narrowing.
			 */
			versions?: ContentVersion[]
		},
	) {
		currentProject = null
		currentVersions = []
		currentCallback = () => {}
		currentSourceInstall = install
		instanceMap = {}
		projectInfo.value = info ?? null

		instances.value = []
		loading.value = true
		defaultTab.value = 'existing'

		await nextTick()
		modalRef?.show()
		trackEvent('ProjectInstallStart', { source: 'ContentSourceModal' })

		const { sourceId, projectId, versions } = info ?? {}
		const targets = getInstallTargets((versions ?? []).map(toVersionRow))

		try {
			await refreshLibraries()
			const listInstances = await list()
			// Compatibility comes from the same backend call a Modrinth install
			// uses, so "compatible" means the same thing on both pages. A foreign
			// project id matches nothing there, so `installed` is filled in below
			// from the source's own install records instead.
			const candidates = targets.length
				? await get_install_candidates(projectId ?? '', info?.projectType ?? 'mod', targets)
				: listInstances.map((instance) => ({
						...instance,
						installed: false,
						compatible: true,
						library_path: libraryPathForInstance(instance.path, libraries.value),
					}))

			// One read per instance, in parallel: the records live with each
			// instance, and the dialog must not open before it knows.
			const installedHere = new Map<string, boolean>()
			if (sourceId && projectId) {
				await Promise.all(
					candidates.map(async (candidate) => {
						try {
							const records = await listInstalledSourceContent(candidate.id)
							installedHere.set(
								candidate.id,
								records.some(
									(record) =>
										record.source_id === sourceId && record.project_id === projectId,
								),
							)
						} catch {
							// Not knowing is the same as not installed here; the install
							// itself will report any real failure.
							installedHere.set(candidate.id, false)
						}
					}),
				)
			}

			instanceMap = Object.fromEntries(
				candidates.map((candidate) => [
					candidate.id,
					{
						...candidate,
						installed: installedHere.get(candidate.id) ?? candidate.installed,
					},
				]),
			)
			instances.value = candidates.map((candidate) => ({
				id: candidate.id,
				name: candidate.name,
				iconUrl: getInstanceIconUrl(candidate.icon_path),
				installed: installedHere.get(candidate.id) ?? candidate.installed,
				compatible: candidate.compatible,
				libraryPath: candidate.library_path ?? null,
			}))

			if (!instances.value.some((i) => i.compatible && !i.installed)) {
				defaultTab.value = 'new'
			}
		} catch (err) {
			opts.handleError(err)
		} finally {
			loading.value = false
		}
	}

	async function prepareNewInstance(projectId: string) {
		const project: Labrinth.Projects.v2.Project = await get_project(projectId, 'must_revalidate')
		if (!project || project.project_type === 'modpack') {
			throw new Error(`Project cannot be prepared as a new instance: '${projectId}'`)
		}

		const versions = (
			(await get_version_many(project.versions)) as Labrinth.Versions.v2.Version[]
		).sort((a, b) => dayjs(b.date_published).valueOf() - dayjs(a.date_published).valueOf())

		await showModInstallModal(project, versions, () => {}, {
			showProjectInfo: true,
			showModal: false,
		})
	}

	/**
	 * Install a content source's modpack: the same tail a Modrinth pack runs
	 * through — stage the archive, let the source resolve its files, pick a
	 * library, create the instance — with no instance picker, because a pack
	 * *is* an instance. The archive format decides the path: a CurseForge
	 * manifest goes to the source's `resolveModpack`, a Modrinth index installs
	 * as-is.
	 */
	async function showSourceModpackInstall(options: {
		sourceId: string
		projectId: string
		versionId?: string
		title: string
		iconUrl?: string
		callback?: ContentInstallCallback
		createInstanceCallback?: (instanceId: string) => void
	}): Promise<boolean> {
		const { sourceId, projectId, versionId, title, iconUrl } = options
		const provider = sourceProvider(sourceId)
		if (!provider?.resolveDownload) {
			// A catalogue source with no files of its own: the pack lives somewhere
			// else, and the source's own project page names where. Pointing at those
			// links is more use than a bare "unsupported", because the launcher turns
			// a recognized one (a CurseForge URL) into a jump to the source that can
			// actually install it.
			throw new Error(
				'这个整合包在来源站上没有可直接下载的文件，请到详情页的「相关链接」里找它的发布页。',
			)
		}

		const { cancelled, library } = await pickInstallLibrary()
		if (cancelled) return false

		const descriptor = await provider.resolveDownload(projectId, versionId)
		const staged = await sourceStageModpack(sourceId, {
			url: descriptor.url,
			headers: descriptor.headers,
			fileName: descriptor.fileName,
			hash: descriptor.hash,
		})

		let plan: ContentModpackPlan | undefined
		if (staged.format === 'curseforge') {
			if (!provider.resolveModpack) {
				throw new Error('该内容源不支持解析整合包。')
			}
			if (!staged.manifestJson) {
				throw new Error('整合包里没有找到 manifest.json。')
			}
			plan = await provider.resolveModpack(staged.manifestJson)
		}

		const job = await install_create_modpack_instance(
			{
				type: 'fromContentSource',
				// `rename_all` on that enum renames the variant, not the fields
				// inside it, so these stay snake_case — the same shape the
				// `fromVersionId` branch above sends.
				staged_path: staged.stagedPath,
				title,
				icon_url: iconUrl ?? null,
				source_id: sourceId,
				project_id: projectId,
				version_id: versionId ?? null,
				plan: plan ?? null,
			},
			null,
			library?.path ?? null,
			library?.format ?? null,
		)
		const instanceId = installJobInstanceId(job)
		if (instanceId) {
			options.createInstanceCallback?.(instanceId)
		}
		trackEvent('PackInstall', {
			id: projectId,
			version_id: versionId ?? '',
			title,
			source: sourceId,
		})
		options.callback?.(versionId ?? '')
		return true
	}

	/**
	 * `get_install_candidates` derives loader and version compatibility from the
	 * content's versions; this only reads the two lists it compares against, so a
	 * source's own version rows — which carry the same two — work here too.
	 */
	function getInstallTargets(
		versions: { game_versions?: string[]; loaders?: string[] }[],
	) {
		const targets: { game_version: string; loader: string }[] = []
		const seen = new Set<string>()

		for (const version of versions) {
			for (const gameVersion of version.game_versions ?? []) {
				for (const loader of version.loaders ?? []) {
					const key = `${gameVersion}\0${loader}`
					if (seen.has(key)) continue
					seen.add(key)
					targets.push({ game_version: gameVersion, loader })
				}
			}
		}

		return targets
	}

	async function handleInstallToInstance(instance: ContentInstallInstance) {
		const selectedInstance = instanceMap[instance.id]
		const storeInstance = instances.value.find((i) => i.id === instance.id)
		if (!selectedInstance) {
			opts.handleError('No instance selected')
			return
		}

		// A content source install: there is no project to resolve a version from,
		// so the choice of instance *is* the whole confirmation step. The download
		// is done by the source through the launcher's install path.
		if (currentSourceInstall) {
			const run = currentSourceInstall
			currentSourceInstall = null
			modalRef?.hide()
			if (storeInstance) storeInstance.installing = true
			try {
				await run(instance.id)
			} catch (err) {
				opts.handleError(err)
			} finally {
				const fresh = instances.value.find((i) => i.id === instance.id)
				if (fresh) fresh.installing = false
			}
			return
		}
		if (!currentProject) {
			opts.handleError('No project or instance found')
			return
		}

		const version = findPreferredVersion(currentVersions, currentProject, selectedInstance)
		if (!version) {
			if (currentVersions.length > 0 && incompatibilityWarningModalRef) {
				const onIncompatibleInstall = (versionId?: string) => {
					if (versionId && storeInstance) {
						storeInstance.installed = true
					}
					currentCallback(versionId, versionId && currentProject ? [currentProject.id] : undefined)
				}
				await showIncompatibilityWarning(
					selectedInstance,
					currentProject,
					currentVersions,
					currentVersions[0],
					onIncompatibleInstall,
				)
			} else {
				opts.handleError('No version found')
			}
			return
		}

		if (storeInstance) storeInstance.installing = true

		const installedProjectIds: string[] = [currentProject.id]
		let plannedProjectIds: string[] = [currentProject.id]
		addInstallingItem(instance.id, currentProject, version)

		const installWaiter = waitForContentInstall(instance.id, currentProject.id)
		try {
			const request = {
				project_id: currentProject.id,
				version_id: version.id,
				content_type: resolveContentType(currentProject.project_type),
			}
			const plan = await install_project_with_dependencies(instance.id, request)
			plannedProjectIds = resolvedProjectIds(plan)
			await addInstallingItemsForPlan(instance.id, plan, currentProject, version)
			installedProjectIds.splice(
				0,
				installedProjectIds.length,
				plan.primary.project_id,
				...plan.dependencies.map((dependency) => dependency.project_id),
			)
			if (!(await installWaiter.result)) {
				if (storeInstance) storeInstance.installing = false
				return
			}
			if (storeInstance) {
				storeInstance.installed = true
				storeInstance.installing = false
			}
			currentCallback(version.id, installedProjectIds)
		} catch (err) {
			installWaiter.cancel()
			if (storeInstance) storeInstance.installing = false
			removeInstallingItems(instance.id, plannedProjectIds)
			markInstanceContentInstallFailed(instance.id)
			opts.handleError(err)
		}
	}

	async function showIncompatibilityWarning(
		instance: InstallTargetInstance,
		project: Labrinth.Projects.v2.Project,
		versions: Labrinth.Versions.v2.Version[],
		version: Labrinth.Versions.v2.Version,
		callback: ContentInstallCallback,
	) {
		incompatibilityWarningInstance = instance
		incompatibilityWarningProject = project
		incompatibilityWarningCallback = callback
		incompatibilityWarningInstalled = false
		incompatibilityWarningInstalling.value = false
		incompatibilityWarningVersions.value = versions
		incompatibilityWarningCurrentGameVersion.value = instance.game_version ?? ''
		incompatibilityWarningCurrentLoader.value = instance.loader ?? ''
		incompatibilityWarningProjectType.value = project.project_type
		incompatibilityWarningProjectIconUrl.value = project.icon_url ?? undefined
		incompatibilityWarningProjectName.value = project.title

		const compatibilityLabel =
			project.project_type === 'resourcepack' || project.project_type === 'datapack'
				? (instance.game_version ?? '')
				: `${instance.loader ?? ''} ${instance.game_version ?? ''}`.trim()
		incompatibilityWarningMessage.value = formatMessage(noCompatibleVersionsMessage, {
			compatibilityLabel,
		})

		await nextTick()
		incompatibilityWarningModalRef?.show(version.id)
	}

	async function handleIncompatibilityWarningInstall(version: Labrinth.Versions.v2.Version) {
		if (!incompatibilityWarningInstance || !incompatibilityWarningProject) return

		incompatibilityWarningInstalling.value = true
		addInstallingItem(incompatibilityWarningInstance.id, incompatibilityWarningProject, version)
		try {
			await add_project_from_version(incompatibilityWarningInstance.id, version.id, 'standalone')
		} catch (err) {
			opts.handleError(err)
			incompatibilityWarningInstalling.value = false
			removeInstallingItems(incompatibilityWarningInstance.id, [incompatibilityWarningProject.id])
			markInstanceContentInstallFailed(incompatibilityWarningInstance.id)
			return
		}

		incompatibilityWarningInstalling.value = false
		incompatibilityWarningInstalled = true
		incompatibilityWarningCallback(version.id, [incompatibilityWarningProject.id])
		markInstanceContentChanged(incompatibilityWarningInstance.id)
		incompatibilityWarningModalRef?.hide()
		removeInstallingItems(incompatibilityWarningInstance.id, [incompatibilityWarningProject.id])
	}

	function handleIncompatibilityWarningCancel() {
		if (!incompatibilityWarningInstalled) {
			incompatibilityWarningCallback()
		}
		incompatibilityWarningInstalled = false
	}

	async function handleCreateAndInstall(data: {
		name: string
		iconPath: string | null
		iconPreviewUrl: string | null
		loader: string
		gameVersion: string
	}) {
		const loaderCandidates =
			data.loader === 'vanilla' ? ['vanilla', 'datapack', 'minecraft'] : [data.loader]
		const version =
			currentVersions.find(
				(v) =>
					v.game_versions.includes(data.gameVersion) &&
					loaderCandidates.some((l) => v.loaders.includes(l)),
			) ?? currentVersions[0]

		let createdInstanceId: string | null = null
		try {
			const job = await install_create_instance({
				name: data.name,
				gameVersion: data.gameVersion,
				loader: data.loader as InstanceLoader,
				loaderVersion: 'latest',
				iconPath: data.iconPath,
			})
			const id = installJobInstanceId(job)
			if (!id) return
			createdInstanceId = id
			await wait_for_install_job(opts.appEvents, job.job_id)
			addInstallingItem(id, currentProject!, version)

			const plan = await install_project_with_dependencies(id, {
				project_id: currentProject!.id,
				version_id: version.id,
				content_type: resolveContentType(currentProject!.project_type),
			})
			await addInstallingItemsForPlan(id, plan, currentProject!, version)
			await opts.router.push(`/instance/${encodeURIComponent(id)}`)

			currentCallback(version.id, resolvedProjectIds(plan))
			modalRef?.hide()
		} catch (err) {
			if (createdInstanceId && currentProject) {
				removeInstallingItems(createdInstanceId, [currentProject.id])
				markInstanceContentInstallFailed(createdInstanceId)
			}
			opts.handleError(err)
		}
	}

	function handleNavigate(instance: ContentInstallInstance) {
		modalRef?.hide()
		opts.router.push(`/instance/${encodeURIComponent(instance.id)}`)
	}

	function handleCancel() {
		currentSourceInstall = null
		currentCallback?.()
	}

	async function install(
		projectId: string,
		versionId?: string | null,
		instanceId?: string | null,
		_source: string = 'unknown',
		callback: ContentInstallCallback = () => {},
		createInstanceCallback: (instanceId: string) => void = () => {},
		hints?: { preferredLoader?: string; preferredGameVersion?: string; showProjectInfo?: boolean },
	) {
		const project: Labrinth.Projects.v2.Project = await get_project(projectId, 'must_revalidate')

		if (!project) {
			opts.handleError(`Project not found: '${projectId}'`)
			return
		}

		if (project.project_type === 'modpack') {
			let version = versionId ?? null
			if (!version) {
				const hasHints = !!(hints?.preferredGameVersion || hints?.preferredLoader)
				if (hasHints) {
					const versions = (await get_version_many(
						project.versions,
						'must_revalidate',
					)) as Labrinth.Versions.v2.Version[]
					const matching = getLatestMatchingInstallVersion(versions, {
						gameVersions: hints?.preferredGameVersion ? [hints.preferredGameVersion] : undefined,
						loaders: hints?.preferredLoader ? [hints.preferredLoader] : undefined,
					})
					version = matching?.id ?? null
				}
				version ??= project.versions[project.versions.length - 1]
			}
			const packs = await list()
			const existingPack = packs.find((pack) => pack.link?.project_id === project.id)

			if (existingPack && !appSettings.skipNonEssentialWarnings) {
				pendingModpackInstall = { project, version, callback, createInstanceCallback }
				modpackAlreadyInstalledModalRef?.show(existingPack.name, existingPack.id)
				return
			}

			await createModpackInstance({
				project,
				version,
				source,
				callback,
				createInstanceCallback,
			})
		} else if (instanceId) {
			const [instanceOrNull, instanceProjects, versions] = await Promise.all([
				get(instanceId),
				get_projects(instanceId),
				get_version_many(project.versions, 'must_revalidate') as Promise<
					Labrinth.Versions.v2.Version[]
				>,
			])
			if (!instanceOrNull) return

			const instance = instanceOrNull
			const projectVersions = versions.sort(
				(a, b) => dayjs(b.date_published).valueOf() - dayjs(a.date_published).valueOf(),
			)

			let version = versionId
				? projectVersions.find((v) => v.id === versionId)
				: findPreferredVersion(projectVersions, project, instance)
			if (!version) version = projectVersions[0]

			if (isVersionCompatible(version, project, instance)) {
				for (const [path, file] of Object.entries(instanceProjects)) {
					if (file.metadata?.project_id === project.id) {
						await remove_project(instance.id, path)
					}
				}

				const installedProjectIds: string[] = [project.id]
				let plannedProjectIds: string[] = [project.id]
				addInstallingItem(instanceId, project, version)
				const installWaiter = waitForContentInstall(instance.id, project.id)
				try {
					const request = {
						project_id: project.id,
						version_id: version.id,
						content_type: resolveContentType(project.project_type),
					}
					const plan = await install_project_with_dependencies(instance.id, request)
					plannedProjectIds = resolvedProjectIds(plan)
					await addInstallingItemsForPlan(instanceId, plan, project, version)
					installedProjectIds.splice(
						0,
						installedProjectIds.length,
						plan.primary.project_id,
						...plan.dependencies.map((dependency) => dependency.project_id),
					)
					if (!(await installWaiter.result)) {
						callback()
						return
					}

					callback(version.id, installedProjectIds)
				} catch (err) {
					installWaiter.cancel()
					removeInstallingItems(instanceId, plannedProjectIds)
					markInstanceContentInstallFailed(instanceId)
					throw err
				}
			} else {
				await showIncompatibilityWarning(instance, project, projectVersions, version, callback)
			}
		} else {
			let versions = (
				(await get_version_many(project.versions)) as Labrinth.Versions.v2.Version[]
			).sort((a, b) => dayjs(b.date_published).valueOf() - dayjs(a.date_published).valueOf())
			if (versionId) versions = versions.filter((v) => v.id === versionId)
			await showModInstallModal(project, versions, callback, hints)
		}
	}

	return {
		instances,
		compatibleLoaders,
		gameVersions,
		loading,
		defaultTab,
		preferredLoader,
		preferredGameVersion,
		releaseGameVersions,
		projectInfo,
		libraries,
		handleInstallToInstance,
		handleCreateAndInstall,
		prepareNewInstance,
		showSourceInstallModal,
		showSourceModpackInstall,
		handleNavigate,
		handleCancel,
		setContentInstallModal(ref: ModalRef) {
			modalRef = ref
		},
		setModpackAlreadyInstalledModal(ref: ModpackAlreadyInstalledModalRef) {
			modpackAlreadyInstalledModalRef = ref
		},
		async handleModpackDuplicateCreateAnyway() {
			if (!pendingModpackInstall) return
			const pending = pendingModpackInstall
			pendingModpackInstall = null
			await createModpackInstance(pending)
		},
		handleModpackDuplicateGoToInstance(instanceId: string) {
			pendingModpackInstall = null
			opts.router.push(`/instance/${encodeURIComponent(instanceId)}`)
		},
		setIncompatibilityWarningModal(ref: ModalRef) {
			incompatibilityWarningModalRef = ref
		},
		incompatibilityWarningVersions,
		incompatibilityWarningCurrentGameVersion,
		incompatibilityWarningCurrentLoader,
		incompatibilityWarningProjectType,
		incompatibilityWarningProjectIconUrl,
		incompatibilityWarningProjectName,
		incompatibilityWarningMessage,
		incompatibilityWarningInstalling,
		handleIncompatibilityWarningInstall,
		handleIncompatibilityWarningCancel,
		install,
		installingItems,
		installRevisionByInstance,
		installFailureRevisionByInstance,
	}
}
