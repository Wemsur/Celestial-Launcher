<template>
	<ProjectPageSkeleton
		v-if="!projectReady"
		:split-view-active="splitViewActive"
		:failed="projectFailed"
		:error-message="formatMessage(messages.loadError)"
		@retry="retryProject"
	/>
	<div v-else-if="data">
		<Teleport v-if="!splitViewActive" to="#sidebar-teleport-target">
			<GameAwardsNomineeCard
				v-if="gameAwardsNominee"
				v-bind="gameAwardsNominee"
				:dismissed="gameAwardsDismissed"
				class="!mb-0 border-x-0 border-t-0 !rounded-none pr-6"
				@dismiss="dismissGameAwardsVotingDetails"
			/>
			<ProjectSidebarCompatibility
				v-if="!isServerProject"
				:project="data"
				:tags="{ loaders: allLoaders, gameVersions: allGameVersions }"
				:project-v3="projectV3"
				class="project-sidebar-section"
			/>
			<ProjectSidebarServerInfo
				v-if="isServerProject"
				:project-v3="projectV3"
				:tags="{ loaders: allLoaders, gameVersions: allGameVersions }"
				:required-content="serverRequiredContent"
				:recommended-version="serverRecommendedVersion"
				:supported-versions="serverSupportedVersions"
				:loaders="serverModpackLoaders"
				:ping="serverPing"
				:status-online="serverStatusOnline"
				class="project-sidebar-section"
			/>
			<ProjectSidebarLinks
				link-target="_blank"
				:project="data"
				:project-v3="projectV3"
				class="project-sidebar-section"
			/>
			<ProjectSidebarTags :project="data" class="project-sidebar-section" />
			<ProjectSidebarCreators
				:organization="organization"
				:members="members"
				:org-link="(slug) => `https://modrinth.com/organization/${slug}`"
				:user-link="(username) => `/user/${encodeURIComponent(username)}`"
				link-target="_blank"
				:user-link-target="null"
				class="project-sidebar-section"
			/>
			<ProjectSidebarDetails
				:project="data"
				:has-versions="versions.length > 0"
				:link-target="`_blank`"
				:hide-license="isServerProject"
				:show-followers="isServerProject"
				class="project-sidebar-section"
			/>
		</Teleport>
		<div class="flex flex-col gap-4 p-6">
			<div
				v-if="projectInstallContext && !splitViewActive"
				class="sticky top-0 z-20 -mx-6 -mt-6 rounded-tl-[--radius-xl] border-0 border-b border-solid bg-surface-1 px-6 py-4 border-surface-5"
			>
				<BrowseInstallHeader :install-context="projectHeaderInstallContext" />
			</div>
			<InstanceIndicator
				v-if="instance && !projectInstallContext && !splitViewActive"
				:instance="instance"
			/>
			<template v-if="data">
				<Teleport
					v-if="appSettings.featureFlags.project_background && !splitViewActive"
					to="#background-teleport-target"
				>
					<ProjectBackgroundGradient :project="data" />
				</Teleport>
				<ProjectPageHeader
					v-else
					:project="headerProject"
					:project-v3="projectV3"
					:show-status-badge="data.status !== 'approved'"
					stack-actions-when-narrow
					@contextmenu.prevent.stop="handleRightClick"
					@category="(category) => router.push(`${projectSearchUrl}?f=categories:${category}`)"
				>
					<template #actions>
						<template v-if="isServerProject">
							<Button
								v-if="serverPlaying"
								type="colored"
								color="red"
								size="xl"
								native-type="button"
								@click="handleStopServer"
							>
								<StopCircleIcon />
								{{ formatMessage(commonMessages.stopButton) }}
							</Button>
							<Button
								v-else
								type="colored"
								color="brand"
								size="xl"
								native-type="button"
								:disabled="serverInstallLoading"
								@click="handleClickPlay"
							>
								<PlayIcon />
								{{
									serverInstallLoading
										? formatMessage(commonMessages.installingLabel)
										: formatMessage(commonMessages.playButton)
								}}
							</Button>
							<IconButton
								v-tooltip="formatMessage(commonMessages.addServerToInstanceButton)"
								size="xl"
								:label="formatMessage(commonMessages.addServerToInstanceButton)"
								native-type="button"
								@click="handleAddServerToInstance"
							>
								<PlusIcon />
							</IconButton>
							<TeleportOverflowMenu
								type="quiet"
								size="xl"
								:label="formatMessage(messages.moreOptions)"
								:options="serverProjectHeaderMoreActions"
							>
								<MoreVerticalIcon />
							</TeleportOverflowMenu>
						</template>
						<template v-else>
							<Button
								v-if="showSwitchVersion && onVersionsPage"
								v-tooltip="formatMessage(messages.alreadyInstalled)"
								size="xl"
								native-type="button"
								disabled
							>
								<CheckIcon />
								{{ formatMessage(commonMessages.installedLabel) }}
							</Button>
							<Button
								v-else-if="showSwitchVersion"
								size="xl"
								native-type="button"
								@click="goToVersions"
							>
								<SwapIcon />
								{{ formatMessage(messages.switchVersion) }}
							</Button>
							<Button
								v-else
								v-tooltip="
									installButtonInstalled ? formatMessage(messages.alreadyInstalled) : undefined
								"
								type="colored"
								color="brand"
								size="xl"
								native-type="button"
								:disabled="installButtonDisabled"
								@click="install(null)"
							>
								<component :is="installButtonIcon" :class="installButtonIconClass" />
								{{
									installButtonInstalled
										? formatMessage(commonMessages.installedLabel)
										: installButtonValidating
											? formatMessage(commonMessages.validatingLabel)
											: installButtonLoading
												? formatMessage(commonMessages.installingLabel)
												: serverProjectSelected
													? formatMessage(commonMessages.selectedLabel)
													: formatMessage(commonMessages.installButton)
								}}
							</Button>
							<TeleportOverflowMenu
								type="quiet"
								size="xl"
								:label="formatMessage(messages.moreOptions)"
								:options="projectHeaderMoreActions"
							>
								<MoreVerticalIcon />
							</TeleportOverflowMenu>
						</template>
					</template>
				</ProjectPageHeader>
				<NavTabs
					:links="[
						{
							label: formatMessage(messages.descriptionTab),
							href: projectDescriptionHref,
						},
						{
							label: formatMessage(messages.versionsTab),
							href: versionsHref,
							subpages: ['version'],
							shown: projectV3?.minecraft_server == null,
						},
						{
							label: formatMessage(messages.galleryTab),
							href: projectGalleryHref,
							shown: data.gallery.length > 0,
						},
					]"
				/>
				<RouterView
					v-if="isProjectDetailRoute(route)"
					:route="displayedProjectRoute"
					:project="data"
					:versions="versions"
					:members="members"
					:instance="instance"
					:install="install"
					:installed="installed"
					:installing="installing"
					:installed-version="installedVersion"
					:server-install-context="serverProjectInstallContext"
					:server-installed="serverProjectInstalled"
					:server-selected-version-id="serverSelectedVersionId"
					:loader-tags="allLoaders ?? []"
					:game-version-tags="allGameVersions ?? []"
				/>
			</template>
			<template v-else>{{ formatMessage(messages.loadError) }}</template>
		</div>
		<!--
			In split view there is no room for a second sidebar, so the project's
			sections render inline at the bottom of the detail pane instead. The
			discover filters keep the app sidebar.
		-->
		<Teleport to="#sidebar-teleport-target" :disabled="splitViewActive">
			<div :class="splitViewActive ? 'split-project-sidebar bg-surface-1' : 'contents'">
				<ProjectSidebarCompatibility
					v-if="!isServerProject"
					:project="data"
					:tags="{ loaders: allLoaders, gameVersions: allGameVersions }"
					:project-v3="projectV3"
					class="project-sidebar-section"
				/>
				<ProjectSidebarServerInfo
					v-if="isServerProject"
					:project-v3="projectV3"
					:tags="{ loaders: allLoaders, gameVersions: allGameVersions }"
					:required-content="serverRequiredContent"
					:recommended-version="serverRecommendedVersion"
					:supported-versions="serverSupportedVersions"
					:loaders="serverModpackLoaders"
					:ping="serverPing"
					:status-online="serverStatusOnline"
					class="project-sidebar-section"
				/>
				<ProjectSidebarLinks
					link-target="_blank"
					:project="data"
					:project-v3="projectV3"
					class="project-sidebar-section"
				/>
				<ProjectSidebarTags :project="data" class="project-sidebar-section" />
				<ProjectSidebarCreators
					:organization="organization"
					:members="members"
					:org-link="(slug) => `https://modrinth.com/organization/${slug}`"
					:user-link="(username) => `/user/${encodeURIComponent(username)}`"
					link-target="_blank"
					:user-link-target="null"
					class="project-sidebar-section"
				/>
				<ProjectSidebarDetails
					:project="data"
					:has-versions="versions.length > 0"
					:link-target="`_blank`"
					:hide-license="isServerProject"
					:show-followers="isServerProject"
					class="project-sidebar-section"
				/>
			</div>
		</Teleport>
		<SelectedProjectsFloatingBar
			v-if="projectInstallContext && !splitViewActive"
			:install-context="projectInstallContext"
		/>
		<ContextMenu ref="options" :label="formatMessage(messages.projectActionsLabel)">
			<template #open_link="{ option }">
				<GlobeIcon /> {{ option.label }} <ExternalIcon />
			</template>
		</ContextMenu>
		<CreationFlowModal
			v-if="
				serverInstallContent.isServerContext.value &&
				serverInstallContent.serverFlowFrom.value !== 'onboarding'
			"
			ref="serverSetupModalRef"
			:type="
				serverInstallContent.serverFlowFrom.value === 'reset-server'
					? 'reset-server'
					: 'server-onboarding'
			"
			:available-loaders="['vanilla', 'fabric', 'neoforge', 'forge', 'quilt', 'paper', 'purpur']"
			:show-snapshot-toggle="true"
			:on-back="serverInstallContent.onServerFlowBack"
			:get-project-versions="serverInstallContent.getServerProjectVersions"
			:get-loader-manifest="getLoaderManifest"
			@hide="serverInstallContent.onServerFlowHide"
			@browse-modpacks="() => {}"
			@create="serverInstallContent.handleServerModpackFlowCreate"
		/>
	</div>
</template>

<script setup>
import {
	BookmarkIcon,
	CheckIcon,
	ClipboardCopyIcon,
	DownloadIcon,
	ExternalIcon,
	GlobeIcon,
	HeartIcon,
	MoreVerticalIcon,
	PlayIcon,
	PlusIcon,
	ReportIcon,
	SpinnerIcon,
	StopCircleIcon,
} from '@modrinth/assets'
import {
	BrowseInstallHeader,
	Button,
	commonMessages,
	ContextMenu,
	CreationFlowModal,
	defineMessages,
	GameAwardsNomineeCard,
	getGameAwardsNominee,
	getTargetInstallPreferences,
	IconButton,
	injectNotificationManager,
	NavTabs,
	ProjectBackgroundGradient,
	ProjectPageHeader,
	ProjectSidebarCompatibility,
	ProjectSidebarCreators,
	ProjectSidebarDetails,
	ProjectSidebarLinks,
	ProjectSidebarServerInfo,
	ProjectSidebarTags,
	requestInstall,
	SelectedProjectsFloatingBar,
	TeleportOverflowMenu,
	useVIntl,
} from '@modrinth/ui'
import { useQueryClient } from '@tanstack/vue-query'
import { openUrl } from '@tauri-apps/plugin-opener'
import { computed, onScopeDispose, ref, shallowRef, watch, watchEffect } from 'vue'
import { useRoute, useRouter } from 'vue-router'

import { SwapIcon } from '@/assets/icons/index.js'
import InstanceIndicator from '@/components/ui/InstanceIndicator.vue'
import { MODRINTH_COLOR } from '@/content-sources/catalog'
import { useAppEvent } from '@/composables/use-app-event'
import { useAppSettings } from '@/composables/use-app-settings.ts'
import { useContentTranslation } from '@/composables/use-content-translation.ts'
import {
	isProjectDetailRoute,
	isSplitProjectRoute,
	PLAIN_ROUTE_NAME_BY_SUBPAGE,
	projectBasePathOf,
	projectSubpageOf,
	setBrowseProjectTypeHint,
	setSplitDetailColor,
	SPLIT_ROUTE_NAME_BY_SUBPAGE,
	useSplitView,
} from '@/composables/use-split-view.ts'
import ProjectPageSkeleton from '@/features/projects/project-page-skeleton.vue'
import { useProjectPage } from '@/features/projects/use-project-page'
import { fetchCachedServerStatus, getFreshCachedServerStatus } from '@/features/servers/queries'
import { get_project_v3, get_version } from '@/helpers/cache.js'
import { getInstanceIconUrl, kill, list as listInstances } from '@/helpers/instance'
import { get_loader_versions as getLoaderManifest } from '@/helpers/metadata'
import { get_by_instance_id } from '@/helpers/process'
import { getServerAddress } from '@/helpers/worlds'
import { useServerInstallContent } from '@/platform/adapters/browse/server-install-content'
import { injectContentInstall } from '@/providers/content-install'
import { injectServerInstall } from '@/providers/server-install'
import { provideBreadcrumbParent, useBreadcrumb } from '@/shared/breadcrumbs'

const { handleError } = injectNotificationManager()
const { install: installVersion } = injectContentInstall()
const route = useRoute()
const router = useRouter()

const displayedProjectRoute = shallowRef(router.currentRoute.value)
watch(
	() => router.currentRoute.value,
	(nextRoute) => {
		if (isProjectDetailRoute(nextRoute)) {
			displayedProjectRoute.value = nextRoute
		}
	},
	{ immediate: true },
)
const { splitViewActive } = useSplitView()
const projectBreadcrumbTo = computed(() => {
	const currentRoute = displayedProjectRoute.value
	if (projectSubpageOf(currentRoute) === 'version') {
		const split = isSplitProjectRoute(currentRoute)
		return {
			name: split ? SPLIT_ROUTE_NAME_BY_SUBPAGE.versions : PLAIN_ROUTE_NAME_BY_SUBPAGE.versions,
			params: split
				? { projectType: currentRoute.params.projectType, id: currentRoute.params.id }
				: { id: currentRoute.params.id },
			query: currentRoute.query,
		}
	}

	return currentRoute.fullPath
})
const queryClient = useQueryClient()
const appSettings = useAppSettings()
const { formatMessage } = useVIntl()

const messages = defineMessages({
	moreOptions: { id: 'app.project.more-options', defaultMessage: 'More options' },
	projectActionsLabel: { id: 'app.project.actions.label', defaultMessage: 'Project actions' },
	descriptionTab: { id: 'app.project.tab.description', defaultMessage: 'Description' },
	versionsTab: { id: 'app.project.tab.versions', defaultMessage: 'Versions' },
	galleryTab: { id: 'app.project.tab.gallery', defaultMessage: 'Gallery' },
	loadError: {
		id: 'app.project.load-error',
		defaultMessage: 'Project data could not be loaded.',
	},
	comingSoon: { id: 'app.project.coming-soon', defaultMessage: 'Coming soon' },
	backToBrowse: {
		id: 'app.project.install-context.back-to-browse',
		defaultMessage: 'Back to discover',
	},
	backToInstance: {
		id: 'app.project.install-context.back-to-instance',
		defaultMessage: 'Back to instance',
	},
	alreadyInstalled: {
		id: 'app.project.install-button.already-installed',
		defaultMessage: 'This project is already installed',
	},
	switchVersion: {
		id: 'app.project.install-button.switch-version',
		defaultMessage: 'Switch version',
	},
})

const { installingServerProjects, playServerProject, showAddServerToInstanceModal } =
	injectServerInstall()
const installing = ref(false)
const breadcrumbProject = shallowRef(null)
const data = computed(() => projectResult.value?.project ?? null)

const { translate: translateContent } = useContentTranslation()

/*
 * Only the header summary is cloned here (`description` is the summary in the v2
 * shape). Everything else keeps the original object, and the description card
 * translates its own rendered HTML.
 */
const headerProject = computed(() =>
	data.value ? { ...data.value, description: translateContent(data.value.description ?? '') } : null,
)

/*
 * The colour the discover page washes its split pane with: the built-in
 * source's own brand colour. A project's `color` field is *not* used — that
 * value is extracted from the project's icon, and the pane is meant to carry
 * the source's identity, not a per-project sample of it.
 */
watchEffect(() => setSplitDetailColor(MODRINTH_COLOR))
onScopeDispose(() => setSplitDetailColor(null))
const GAME_AWARDS_VOTING_DETAILS_DISMISSED_KEY = 'game-awards-voting-details-dismissed'
const gameAwardsDismissed = ref(
	localStorage.getItem(GAME_AWARDS_VOTING_DETAILS_DISMISSED_KEY) === 'true',
)
const gameAwardsNominee = computed(() => getGameAwardsNominee(data.value))

function dismissGameAwardsVotingDetails() {
	gameAwardsDismissed.value = true
	localStorage.setItem(GAME_AWARDS_VOTING_DETAILS_DISMISSED_KEY, 'true')
}

function getProjectBreadcrumbSummary(projectId) {
	const identifier = Array.isArray(projectId) ? projectId[0] : projectId
	if (typeof identifier !== 'string' || !identifier) return undefined

	return queryClient.getQueryData(['projects', 'summary', identifier])
}

function getProjectBreadcrumbLabel(projectId) {
	const summary = getProjectBreadcrumbSummary(projectId)
	return summary?.name ?? summary?.title ?? formatMessage(commonMessages.loadingLabel)
}

const projectBreadcrumbLabel = ref(getProjectBreadcrumbLabel(route.params.id))
const projectBreadcrumb = useBreadcrumb({
	slot: 'project',
	id: () => `project:${String(displayedProjectRoute.value.params.id ?? '')}`,
	label: projectBreadcrumbLabel,
	visual: () => {
		const identifier = String(displayedProjectRoute.value.params.id ?? '')
		const loadedProject =
			breadcrumbProject.value?.id === identifier || breadcrumbProject.value?.slug === identifier
				? breadcrumbProject.value
				: undefined
		const project = loadedProject ?? getProjectBreadcrumbSummary(identifier)
		return {
			type: 'image',
			src: project?.icon_url,
			alt: projectBreadcrumbLabel.value,
			tintBy: identifier,
		}
	},
	to: projectBreadcrumbTo,
})
provideBreadcrumbParent(projectBreadcrumb)

const installed = ref(false)
const installedVersion = ref(null)
const serverRequiredContent = shallowRef(null)
const serverRecommendedVersion = shallowRef(null)
const serverSupportedVersions = shallowRef([])
const serverModpackLoaders = shallowRef([])
const serverPing = ref(undefined)
const serverStatusOnline = ref(false)
const serverInstancePath = ref(null)
const serverPlaying = ref(false)
const serverSetupModalRef = ref(null)
const serverInstallContent = useServerInstallContent({
	serverSetupModalRef,
	inheritBreadcrumbServer: true,
})

serverInstallContent.watchServerContextChanges()

const {
	result: projectResult,
	ready: projectReady,
	failed: projectFailed,
	retry: retryProject,
	captureRequest,
} = useProjectPage({
	request: () => ({
		projectId: String(route.params.id ?? ''),
		instanceId: typeof route.query.i === 'string' && route.query.i ? route.query.i : null,
		contextKey: JSON.stringify([
			serverInstallContent.serverIdQuery.value,
			serverInstallContent.worldIdQuery.value,
			serverInstallContent.browseFrom.value,
		]),
		active: isProjectDetailRoute(route),
	}),
	initializeContext: async () => {
		await serverInstallContent.initServerContext()
		const serverId = serverInstallContent.serverIdQuery.value
		if (
			serverId &&
			(serverInstallContent.serverContextServerData.value?.server_id !== serverId ||
				!serverInstallContent.effectiveServerWorldId.value)
		) {
			throw new Error('Missing server context')
		}
	},
})
const versions = computed(() => projectResult.value?.versions ?? [])
const members = computed(() => projectResult.value?.members ?? [])
const organization = computed(() => projectResult.value?.organization ?? null)
const instance = computed(() => projectResult.value?.instance ?? null)
const projectV3 = computed(() => projectResult.value?.projectV3 ?? null)
const isServerProject = computed(() => projectV3.value?.minecraft_server != null)
const allLoaders = computed(() => projectResult.value?.loaders ?? [])
const allGameVersions = computed(() => projectResult.value?.gameVersions ?? [])

const instanceFilters = computed(() => {
	if (!instance.value) {
		return {}
	}

	const loaders = []
	if (data.value.project_type === 'mod') {
		if (instance.value.loader !== 'vanilla') {
			loaders.push(instance.value.loader)
		}
		if (instance.value.loader === 'vanilla' || data.value.loaders.includes('datapack')) {
			loaders.push('datapack')
		}
	}

	return { l: loaders, g: instance.value.game_version }
})

function buildProjectHref(path, extraQuery = {}) {
	const params = new URLSearchParams()
	for (const [key, val] of Object.entries({ ...route.query, ...extraQuery })) {
		if (Array.isArray(val)) {
			for (const v of val) params.append(key, v)
		} else if (val) {
			params.append(key, String(val))
		}
	}
	const qs = params.toString()
	return qs ? `${path}?${qs}` : path
}

function buildBrowseHref(path) {
	const params = new URLSearchParams()
	for (const [key, val] of Object.entries(route.query)) {
		if (key === 'b' || key === 'g' || key === 'l') continue
		if (Array.isArray(val)) {
			for (const v of val) params.append(key, v)
		} else if (val) {
			params.append(key, String(val))
		}
	}
	const qs = params.toString()
	return qs ? `${path}?${qs}` : path
}

/** `/project/<id>` or, in split view, `/browse/<type>/p/<id>`. */
const projectBasePath = computed(() => projectBasePathOf(route))
const projectDescriptionHref = computed(() => buildProjectHref(projectBasePath.value))
const versionsHref = computed(() =>
	buildProjectHref(`${projectBasePath.value}/versions`, instanceFilters.value),
)
const projectGalleryHref = computed(() => buildProjectHref(`${projectBasePath.value}/gallery`))

const projectBrowseBackUrl = computed(() => {
	const browsePath = route.query.b
	if (typeof browsePath === 'string' && browsePath.startsWith('/browse/')) return browsePath
	if (serverInstallContent.isServerContext.value) return serverInstallContent.serverBackUrl.value
	const instanceId = route.query.i
	if (typeof instanceId === 'string' && instanceId) {
		return `/instance/${encodeURIComponent(instanceId)}`
	}
	const type = data.value?.project_type ? `${data.value.project_type}` : 'mod'
	return buildBrowseHref(`/browse/${type}`)
})
const projectBackLabel = computed(() => {
	if (typeof route.query.b === 'string') return formatMessage(messages.backToBrowse)
	if (serverInstallContent.isServerContext.value) return serverInstallContent.serverBackLabel.value
	return typeof route.query.i === 'string'
		? formatMessage(messages.backToInstance)
		: formatMessage(messages.backToBrowse)
})

const projectInstallContext = computed(() => {
	const serverData = serverInstallContent.serverContextServerData.value
	if (serverData) {
		return {
			name: serverData.name,
			loader: serverInstallContent.serverContextPlatform.value.loader ?? '',
			gameVersion: serverInstallContent.serverContextPlatform.value.gameVersion ?? '',
			serverId: serverInstallContent.serverIdQuery.value,
			upstream: serverData.upstream,
			iconSrc: null,
			isMedal: serverData.is_medal,
			backUrl: projectBrowseBackUrl.value,
			backLabel: projectBackLabel.value,
			heading: serverInstallContent.serverBrowseHeading.value,
			queuedCount: serverInstallContent.queuedServerInstallCount.value,
			selectedProjects: serverInstallContent.selectedServerInstallProjects.value,
			isInstallingSelected: serverInstallContent.isInstallingQueuedServerInstalls.value,
			installProgress: serverInstallContent.queuedInstallProgress.value,
			clearQueued: serverInstallContent.clearQueuedServerInstalls,
			clearSelected: serverInstallContent.clearQueuedServerInstalls,
			discardSelectedAndBack: serverInstallContent.discardQueuedServerInstallsAndBack,
			installSelected: serverInstallContent.installQueuedServerInstallsAndBack,
		}
	}

	if (instance.value) {
		return {
			name: instance.value.name,
			loader: instance.value.loader,
			gameVersion: instance.value.game_version,
			iconSrc: getInstanceIconUrl(instance.value.icon_path),
			backUrl: projectBrowseBackUrl.value,
			backLabel: projectBackLabel.value,
			heading: formatMessage(commonMessages.installingContentLabel),
		}
	}

	return null
})

/**
 * Going back from a project returns to browse, where the selection is still shown, so the header
 * skips the "selected projects not installed yet" prompt that would otherwise leave to the server.
 */
const projectHeaderInstallContext = computed(() => {
	const context = projectInstallContext.value
	if (!context) return null
	return {
		...context,
		selectedProjects: [],
		isInstallingSelected: false,
	}
})

const serverProjectInstallContext = computed(
	() =>
		!!serverInstallContent.serverContextServerData.value &&
		['modpack', 'mod', 'plugin', 'datapack', 'resourcepack', 'shader'].includes(
			data.value?.project_type,
		),
)
const serverProjectSelected = computed(
	() =>
		!serverInstallContent.isSetupServerContext.value &&
		!!data.value &&
		serverInstallContent.queuedServerInstallProjectIds.value.has(data.value.id),
)
const serverProjectInstalled = computed(
	() =>
		!serverInstallContent.isSetupServerContext.value &&
		!!data.value &&
		(serverInstallContent.serverContentProjectIds.value.has(data.value.id) ||
			serverInstallContent.serverContextServerData.value?.upstream?.project_id === data.value.id),
)
const serverSelectedVersionId = computed(() =>
	serverProjectInstallContext.value && serverProjectSelected.value
		? (serverInstallContent.getQueuedServerInstallPlans().get(data.value.id)?.versionId ?? null)
		: null,
)
const installButtonLoading = computed(
	() =>
		installing.value ||
		serverInstallContent.isInstallingQueuedServerInstalls.value ||
		serverInstallContent.activeServerModpackInstallProjectId.value === data.value?.id,
)
const installButtonValidating = computed(
	() =>
		serverProjectInstallContext.value &&
		installing.value &&
		data.value?.project_type !== 'modpack' &&
		!serverInstallContent.isInstallingQueuedServerInstalls.value,
)
const installButtonInstalled = computed(() =>
	serverProjectInstallContext.value ? serverProjectInstalled.value : installed.value,
)
const installButtonDisabled = computed(
	() => !projectReady.value || installButtonInstalled.value || installButtonLoading.value,
)
const serverInstallLoading = computed(
	() => !!data.value && installingServerProjects.value.includes(data.value.id),
)
const installButtonIcon = computed(() => {
	if (installButtonLoading.value && !installButtonInstalled.value) return SpinnerIcon
	if (!installButtonInstalled.value && !serverProjectSelected.value) return DownloadIcon
	return CheckIcon
})
const installButtonIconClass = computed(() =>
	installButtonLoading.value && !installButtonInstalled.value ? 'animate-spin' : undefined,
)
const serverProjectHeaderMoreActions = computed(() => [
	{
		id: 'open-in-browser',
		label: formatMessage(commonMessages.openInModrinthButton),
		icon: ExternalIcon,
		action: openProjectInBrowser,
	},
	{
		type: 'divider',
	},
	{
		id: 'report',
		label: formatMessage(commonMessages.reportButton),
		icon: ReportIcon,
		tone: 'red',
		action: reportProject,
	},
])
const projectHeaderMoreActions = computed(() => [
	{
		id: 'follow',
		label: formatMessage(commonMessages.followButton),
		icon: HeartIcon,
		disabled: true,
		tooltip: formatMessage(messages.comingSoon),
		action: () => {},
	},
	{
		id: 'save',
		label: formatMessage(commonMessages.saveButton),
		icon: BookmarkIcon,
		disabled: true,
		tooltip: formatMessage(messages.comingSoon),
		action: () => {},
	},
	{
		id: 'open-in-browser',
		label: formatMessage(commonMessages.openInModrinthButton),
		icon: ExternalIcon,
		action: openProjectInBrowser,
	},
	{
		type: 'divider',
	},
	{
		id: 'report',
		label: formatMessage(commonMessages.reportButton),
		icon: ReportIcon,
		tone: 'red',
		action: reportProject,
	},
])
const projectSearchUrl = computed(
	() => `/browse/${isServerProject.value ? 'server' : data.value?.project_type}`,
)

// Lets the split view toggle pick a matching discover list when the user got
// here without one (deep link, instance page, notification, ...).
watch(
	() => (isServerProject.value ? 'server' : data.value?.project_type),
	(projectType) => setBrowseProjectTypeHint(projectType),
	{ immediate: true },
)

const showSwitchVersion = computed(() => !!instance.value && installed.value)
const onVersionsPage = computed(() => projectSubpageOf(route) === 'versions')

function goToVersions() {
	router.push(versionsHref.value)
}

async function handleClickPlay() {
	if (!projectReady.value || !isServerProject.value || serverInstallLoading.value) return
	const isCurrent = captureRequest()
	try {
		await playServerProject(data.value.id)
		if (isCurrent()) await updateServerPlayState()
	} catch (error) {
		if (isCurrent()) handleError(error)
	}
}

async function updateServerPlayState() {
	if (!projectReady.value || !isServerProject.value || !data.value) return
	const isCurrent = captureRequest()
	const projectId = data.value.id
	const packs = await listInstances()
	if (!isCurrent()) return
	const inst = packs.find((p) => p.link?.project_id === projectId)
	if (inst) {
		const processes = await get_by_instance_id(inst.id).catch(() => [])
		if (!isCurrent()) return
		serverInstancePath.value = inst.id
		serverPlaying.value = Array.isArray(processes) && processes.length > 0
	} else {
		serverInstancePath.value = null
		serverPlaying.value = false
	}
}

async function handleStopServer() {
	if (!projectReady.value || !serverInstancePath.value) return
	const isCurrent = captureRequest()
	await kill(serverInstancePath.value).catch(() => {})
	if (isCurrent()) serverPlaying.value = false
}

function handleAddServerToInstance() {
	const address = getServerAddress(projectV3.value?.minecraft_java_server)
	if (!address || !data.value) return
	showAddServerToInstanceModal(data.value.title, address)
}

function openProjectInBrowser() {
	if (!data.value) return
	const type = isServerProject.value ? 'project' : data.value.project_type
	void openUrl(`https://modrinth.com/${type}/${data.value.slug}`)
}

function reportProject() {
	if (!data.value) return
	void openUrl(`https://modrinth.com/report?item=project&itemID=${data.value.id}`)
}

watch(
	projectResult,
	(result) => {
		installing.value = false
		installed.value = false
		installedVersion.value = null
		serverRequiredContent.value = null
		serverRecommendedVersion.value = null
		serverSupportedVersions.value = []
		serverModpackLoaders.value = []
		serverPing.value = undefined
		serverStatusOnline.value = false
		serverInstancePath.value = null
		serverPlaying.value = false
		if (!result) {
			if (isProjectDetailRoute(route)) {
				breadcrumbProject.value = null
				projectBreadcrumbLabel.value = getProjectBreadcrumbLabel(route.params.id)
			}
			return
		}

		breadcrumbProject.value = result.project
		projectBreadcrumbLabel.value = result.project.title
		for (const member of result.members) {
			for (const identifier of [member.user.id, member.user.username]) {
				if (identifier) queryClient.setQueryData(['users', 'summary', identifier], member.user)
			}
		}

		const installedFile = result.instanceProjects
			? Object.values(result.instanceProjects).find(
					(file) => file.metadata?.project_id === result.project.id,
				)
			: undefined
		installed.value = !!installedFile
		installedVersion.value = installedFile?.metadata.version_id ?? null
		serverStatusOnline.value = !!result.projectV3.minecraft_java_server?.ping?.data
		fetchDeferredServerData(result.project)
	},
	{ immediate: true, flush: 'sync' },
)

function fetchDeferredServerData(project) {
	const isCurrent = captureRequest()
	const serverAddress = projectV3.value?.minecraft_java_server?.address
	if (serverAddress) {
		const cachedStatus = getFreshCachedServerStatus(queryClient, serverAddress)
		if (cachedStatus) {
			serverPing.value = cachedStatus.ping
			serverStatusOnline.value = true
		} else {
			serverPing.value = undefined
		}

		fetchCachedServerStatus(queryClient, serverAddress)
			.then((status) => {
				if (!isCurrent()) return
				serverPing.value = status.ping
				serverStatusOnline.value = true
			})
			.catch((error) => {
				console.error(`Failed to ping server ${serverAddress}:`, error)
			})
	}

	const content = projectV3.value?.minecraft_java_server?.content
	if (content?.kind === 'modpack' && content.version_id) {
		get_version(content.version_id, 'bypass')
			.then(async (modpackVersion) => {
				if (!isCurrent() || !modpackVersion) return
				serverRecommendedVersion.value = modpackVersion.game_versions?.[0] ?? null
				serverModpackLoaders.value = modpackVersion.mrpack_loaders ?? []
				if (modpackVersion.project_id) {
					const modpackProject = await get_project_v3(
						modpackVersion.project_id,
						'must_revalidate',
					)
					if (!isCurrent()) return
					if (modpackProject) {
						const primaryFile =
							modpackVersion.files?.find((f) => f.primary) ?? modpackVersion.files?.[0]

						serverRequiredContent.value = {
							name: modpackProject.name,
							versionNumber: modpackVersion.version_number ?? '',
							icon: modpackProject.icon_url,
							onclickName:
								modpackProject.id !== project.id
									? () => router.push(`/project/${modpackProject.id}`)
									: undefined,
							onclickVersion:
								modpackProject.id !== project.id
									? () => router.push(`/project/${modpackProject.id}/version/${modpackVersion.id}`)
									: undefined,
							onclickDownload: primaryFile?.url ? () => openUrl(primaryFile.url) : undefined,
							showCustomModpackTooltip: modpackProject.id === project.id,
						}
					}
				}
			})
			.catch((error) => {
				if (isCurrent()) handleError(error)
			})
	} else if (content?.kind === 'vanilla') {
		serverRecommendedVersion.value = content.recommended_game_version ?? null
		const supported = content.supported_game_versions ?? []
		serverSupportedVersions.value = supported.filter((v) => !!v)
	}

	void updateServerPlayState().catch((error) => {
		if (isCurrent()) handleError(error)
	})
}

useAppEvent('process', (e) => {
	if (
		projectReady.value &&
		e.event === 'finished' &&
		serverInstancePath.value &&
		e.instance_id === serverInstancePath.value
	) {
		serverPlaying.value = false
	}
})

async function install(version) {
	if (!projectReady.value || !data.value || installing.value) return
	const isCurrent = captureRequest()
	const project = data.value
	const projectVersions = versions.value
	const instanceId = instance.value?.id ?? null
	if (version && !projectVersions.some((candidate) => candidate.id === version)) return

	if (serverProjectInstallContext.value) {
		if (serverProjectSelected.value) {
			serverInstallContent.removeQueuedServerInstall(project.id)
			return
		}
		if (installButtonDisabled.value) return

		installing.value = true
		try {
			const contentType = project.project_type
			const setupContext = serverInstallContent.isSetupServerContext.value
			const targetPreferences = setupContext
				? {}
				: getTargetInstallPreferences(
						{
							gameVersion: serverInstallContent.serverContextPlatform.value.gameVersion,
							loader: serverInstallContent.serverContextPlatform.value.loader,
						},
						contentType,
					)
			const updateChannel = version
				? undefined
				: await serverInstallContent.getServerUpdateChannel()
			if (!isCurrent()) return
			await requestInstall({
				project: { ...project, project_id: project.id },
				contentType,
				mode: contentType === 'modpack' || setupContext ? 'immediate' : 'queue',
				selectedFilters: [],
				providedFilters: [],
				overriddenProvidedFilterTypes: [],
				targetPreferences,
				updateChannel,
				getProjectVersions: async () =>
					isCurrent()
						? version
							? projectVersions.filter((candidate) => candidate.id === version)
							: projectVersions
						: [],
				queue: {
					get: () =>
						isCurrent() ? serverInstallContent.getQueuedServerInstallPlans() : new Map(),
					set: (plans) => {
						if (isCurrent()) serverInstallContent.setQueuedServerInstallPlans(plans)
					},
				},
				install: (plan) => {
					if (!isCurrent()) return
					return serverInstallContent.openServerModpackInstallFlow({
						projectId: plan.projectId,
						contentType: plan.contentType,
						versionId: plan.versionId,
						name: plan.project.title ?? plan.project.name ?? project.title,
						iconUrl: plan.project.icon_url ?? undefined,
					})
				},
			})
		} catch (err) {
			if (isCurrent()) handleError(err)
		} finally {
			if (isCurrent()) installing.value = false
		}
		return
	}

	installing.value = true
	try {
		await installVersion(
			project.id,
			version,
			instanceId,
			'ProjectPage',
			(installedVersionId, installedProjectIds) => {
				if (!isCurrent()) return
				installing.value = false
				const installedIds = installedProjectIds ?? [project.id]
				if (instanceId && installedVersionId && installedIds.includes(project.id)) {
					installed.value = true
					installedVersion.value = installedVersionId
				}
			},
			(profile) => {
				if (isCurrent()) router.push(`/instance/${profile}`)
			},
		)
	} catch (error) {
		if (isCurrent()) {
			installing.value = false
			handleError(error)
		}
	}
}

const options = ref(null)
const handleRightClick = (event) => {
	if (!projectReady.value || !data.value || !options.value) return
	const project = data.value
	const isCurrent = captureRequest()
	options.value.open(event, [
		{
			id: 'install',
			label: formatMessage(commonMessages.installButton),
			icon: DownloadIcon,
			disabled: installButtonDisabled.value,
			action: () => {
				if (isCurrent()) return install(null)
			},
		},
		{ type: 'divider' },
		{
			id: 'open_link',
			label: formatMessage(commonMessages.openInModrinthButton),
			icon: GlobeIcon,
			action: () => openProjectLink(project),
		},
		{
			id: 'copy_link',
			label: formatMessage(commonMessages.copyLinkButton),
			icon: ClipboardCopyIcon,
			action: () => copyProjectLink(project),
		},
	])
}
const getProjectLink = (project) => `https://modrinth.com/${project.project_type}/${project.slug}`
const openProjectLink = (project) => openUrl(getProjectLink(project))
const copyProjectLink = (project) => navigator.clipboard.writeText(getProjectLink(project))
</script>

<style scoped lang="scss">
.root-container {
	display: flex;
	flex-direction: row;
	min-height: 100%;
}

.project-sidebar {
	position: fixed;
	width: calc(300px + 1.5rem);
	min-height: calc(100vh - 3.25rem);
	height: fit-content;
	max-height: calc(100vh - 3.25rem);
	padding: 1rem 0.5rem 1rem 1rem;
	overflow-y: auto;
	-ms-overflow-style: none;
	scrollbar-width: none;

	&::-webkit-scrollbar {
		width: 0;
		background: transparent;
	}
}

.sidebar-card {
	display: flex;
	flex-direction: column;
	gap: 1rem;
}

.content-container {
	display: flex;
	flex-direction: column;
	width: 100%;
	padding: 1rem;
	margin-left: calc(300px + 1rem);
}

.button-group {
	display: flex;
	flex-wrap: wrap;
	flex-direction: row;
	gap: 0.5rem;
}

.stats {
	display: flex;
	flex-direction: column;
	flex-wrap: wrap;
	gap: var(--gap-md);

	.stat {
		display: flex;
		flex-direction: row;
		align-items: center;
		width: fit-content;
		gap: var(--gap-xs);
		--stat-strong-size: 1.25rem;

		strong {
			font-size: var(--stat-strong-size);
		}

		p {
			margin: 0;
		}

		svg {
			min-height: var(--stat-strong-size);
			min-width: var(--stat-strong-size);
		}
	}

	.date {
		margin-top: auto;
	}
}

.tabs {
	display: flex;
	flex-direction: row;
	gap: 1rem;
	margin-bottom: var(--gap-md);
	justify-content: space-between;

	.tab {
		display: flex;
		flex-direction: row;
		align-items: center;
		border-radius: var(--border-radius);
		cursor: pointer;
		transition: background-color 0.2s ease-in-out;

		&:hover {
			background-color: var(--color-raised-bg);
		}

		&.router-view-active {
			background-color: var(--color-raised-bg);
		}
	}
}

.links {
	a {
		display: inline-flex;
		align-items: center;
		border-radius: 1rem;
		color: var(--color-text);

		svg,
		img {
			height: 1rem;
			width: 1rem;
		}

		span {
			margin-left: 0.25rem;
			text-decoration: underline;
			line-height: 2rem;
		}

		&:focus-visible,
		&:hover {
			svg,
			img,
			span {
				color: var(--color-heading);
			}
		}

		&:active {
			svg,
			img,
			span {
				color: var(--color-text-dark);
			}
		}

		&:not(:last-child)::after {
			content: '•';
			margin: 0 0.25rem;
		}
	}
}

.install-loading {
	scale: 0.2;
	height: 1rem;
	width: 1rem;
	margin-right: -1rem;

	:deep(svg) {
		color: var(--color-contrast);
	}
}

.project-sidebar-section {
	@apply p-4 flex flex-col gap-2 border-0 border-b-[1px] border-[--brand-gradient-border] border-solid;
}

/* Split view: the same sections as a card at the end of the detail pane. */
.split-project-sidebar {
	@apply mx-6 mb-6 flex flex-col overflow-hidden rounded-2xl border-[1px] border-solid border-[--brand-gradient-border];

	> :last-child {
		@apply border-b-0;
	}
}
</style>
