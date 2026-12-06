<template>
	<!--
		duration 0: the reveal used to cost ~400ms of dead time. `mode="out-in"`
		fades the blank shell out for `duration` and only then fades the content in,
		so a 200ms duration meant 400ms between "data is here" and "list is legible".
		`loading` never goes back to true, so there is no later transition to keep.
	-->
	<ReadyTransition :pending="loading" :duration="0">
		<ContentPageLayout :highlighted-item-id="highlightedItemId">
			<template #toolbar-actions="{ showUpdateAll }">
				<Button
					v-if="!showUpdateAll"
					type="quiet"
					class="!text-sm !font-medium"
					@click="sourceContentModal?.show()"
				>
					<CompassIcon />
					{{ formatMessage(messages.sourceContentButton) }}
				</Button>
			</template>
			<template #update-all-secondary="{ hide }">
				<Button type="quiet" class="w-full !text-sm !font-medium !px-2" @click="hide(); sourceContentModal?.show()">
					<CompassIcon class="shrink-0" />
					<span class="truncate">{{ formatMessage(messages.sourceContentButton) }}</span>
				</Button>
			</template>
			<template #modals>
				<SourceContentModal
					ref="sourceContentModal"
					:instance-id="instance.id"
					:game-version="instance.game_version"
					:loader="instance.loader"
				/>
				<SyncedContentModal ref="syncedContentModal" />
				<UnknownFileWarningModal
					ref="unknownFileWarningModal"
					mode="mod"
					:file-name="unknownFileName"
					@cancel="resolveUnknownFileWarning(false)"
					@continue="handleUnknownFileContinue"
				/>
				<ShareModalWrapper
					ref="shareModal"
					:share-title="formatMessage(messages.shareTitle)"
					:share-text="formatMessage(messages.shareText)"
					:open-in-new-tab="false"
				/>
				<ManagedContentModal
					ref="managedContentModal"
					:header="managedContentModalHeader"
					:source-name="managedContent?.card.manager.name"
					:source-icon-url="managedContent?.card.manager.iconUrl"
					:enable-toggle="!isServerInstance && !isSharedMember && !isContentLocked"
					:action-disabled="isBulkOperating || isInstanceBusy"
					override-files
					:get-overflow-options="getOverflowOptions"
					:switch-version="
						isServerInstance || isSharedMember || isContentLocked ? undefined : handleSwitchVersion
					"
					@update:enabled="handleManagedContentToggle"
					@bulk:enable="(items) => handleManagedContentBulkToggle(items, true)"
					@bulk:disable="(items) => handleManagedContentBulkToggle(items, false)"
				/>
				<ConfirmDisableModal
					ref="sharedDisableConfirmModal"
					:count="pendingManagedContentDisableItems.length"
					:item-type="formatMessage(messages.contentTypeProject)"
					:warning="managedContentPolicy.disableWarning(pendingManagedContentDisableItems)"
					:action-disabled="isInstanceBusy"
					@disable="confirmPendingManagedContentDisable"
				/>
				<ConfirmModpackUpdateModal
					ref="modpackUpdateConfirmModal"
					:downgrade="isModpackUpdateDowngrade"
					:backup-tip="
						[displayedModpackProject?.title, pendingModpackUpdateVersion?.version_number]
							.filter(Boolean)
							.join(' ')
					"
					@confirm="handleModpackUpdateConfirm"
					@cancel="handleModpackUpdateCancel"
				/>
				<ExportModal
					v-if="projects.length > 0 && !instance.quarantined"
					ref="exportModal"
					:instance="instance"
				/>
				<ContentUpdaterModal
					v-if="updatingProject || updatingModpack"
					ref="contentUpdaterModal"
					:versions="updatingProjectVersions"
					:current-game-version="instance.game_version"
					:current-loader="instance.loader"
					:current-version-id="
						updatingModpack
							? (instance.link?.version_id ?? '')
							: updatingSource ? (updatingSource.record.version_id ?? '') : (updatingProject?.version?.id ?? '')
					"
					:is-app="true"
					:project-type="updatingModpack ? 'modpack' : updatingProject?.project_type"
					:project-icon-url="
						updatingModpack ? displayedModpackProject?.icon_url : (updatingSource?.record.icon_url ?? updatingProject?.project?.icon_url ?? undefined)
					"
					:project-name="
						updatingModpack
							? (displayedModpackProject?.title ?? formatMessage(commonMessages.modpackLabel))
							: (updatingSource?.record.name ?? updatingProject?.project?.title ?? updatingProject?.file_name)
					"
					:loading="loadingVersions"
					:loading-changelog="loadingChangelog"
					:action-disabled="Boolean(updatingProject && (!canChangeContentVersion(updatingProject) || isBulkOperating || isInstanceBusy))"
					@update="handleModalUpdate"
					@cancel="resetUpdateState"
					@version-select="handleVersionSelect"
					@version-hover="handleVersionHover"
				/>
			</template>
		</ContentPageLayout>
	</ReadyTransition>
</template>

<script setup lang="ts">
import type { Labrinth } from '@modrinth/api-client'
import {
	ClipboardCopyIcon,
	CompassIcon,
	FolderOpenIcon,
	LockIcon,
	LockOpenIcon,
} from '@modrinth/assets'
import {
	type BulkOperationStatus,
	Button,
	type ButtonMenuOption,
	commonMessages,
	ConfirmDisableModal,
	ConfirmModpackUpdateModal,
	ContentCardLayout as ContentPageLayout,
	type ContentItem,
	type ContentOwner,
	ContentUpdaterModal,
	type ContentUpdaterModalHandle,
	type ContentUpdaterVersion,
	type ContentVersionAction,
	dedupeManagedContentItems,
	defineMessages,
	injectNotificationManager,
	type ManagedContentData,
	ManagedContentModal,
	type ManagedContentModalState,
	type ManagedContentProject,
	type ManagedContentVersion,
	provideContentManager,
	ReadyTransition,
	summarizeManagedContent,
	UnknownFileWarningModal,
	type UpdateAllSelection,
	useDebugLogger,
	useVIntl,
	versionChangesGameVersion,
} from '@modrinth/ui'
import { useMutation, useQuery, useQueryClient } from '@tanstack/vue-query'
import { open } from '@tauri-apps/plugin-dialog'
import { openUrl } from '@tauri-apps/plugin-opener'
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'

import ExportModal from '@/components/ui/ExportModal.vue'
import SourceContentModal from '@/components/ui/instance/SourceContentModal.vue'
import SyncedContentModal from '@/components/ui/instance/SyncedContentModal.vue'
import ShareModalWrapper from '@/components/ui/modal/ShareModalWrapper.vue'
import { useManagedContentPolicy } from '@/composables/instances/use-managed-content-policy'
import { useSyncedPackActions } from '@/composables/instances/use-synced-pack-actions'
import { useAppEvent } from '@/composables/use-app-event'
import { type FeatureFlag, useAppSettings } from '@/composables/use-app-settings.ts'
import {
	canTrackUpdates,
	checkSourceUpdates,
	indexSourceRecords,
	latestSourceVersion,
	sourceOriginOf,
	sourceRecordFor,
	type SourceRecordsByPath,
	type SourceUpdateAnswers,
	sourceUpdateSupport,
} from '@/content-sources/installed-content'
import { installSourceContent, listInstalledSourceContent, type SourceContentRecord } from '@/content-sources/ipc'
import { inspectSourceVersions, loadSourceVersions, sourcePickerVersion, ManualVersionError, manualVersionMessages } from '@/content-sources/manual-versions'
import { canInstall, installViaOpenDownload } from '@/content-sources/open-download'
import { sourceProvider } from '@/content-sources/registry'
import type { ContentType, ContentVersion } from '@/content-sources/types'
import { trackEvent } from '@/helpers/analytics'
import { get_project_versions, get_version, get_version_many } from '@/helpers/cache.js'
import { install_bulk_update_content } from '@/helpers/install'
import {
	add_project_from_path,
	edit,
	get_linked_modpack_content,
	get_shared_instance_publish_preview,
	getInstanceIconUrl,
	is_file_on_modrinth,
	remove_project,
	set_project_locked,
	switch_project_version_with_dependencies,
	toggle_disable_project,
	update_managed_modrinth_version,
} from '@/helpers/instance'
import { type InstanceContentData, loadInstanceContentData } from '@/helpers/instance-content'
import { listenNativeDragDrop } from '@/helpers/native-drag-drop'
import { get as getSettings, set as setSettings } from '@/helpers/settings'
import { set_synced_pack_enabled, syncedPackKeys } from '@/helpers/synced-packs'
import type { CacheBehaviour } from '@/helpers/types'
import { highlightModInInstance } from '@/helpers/utils.js'
import { injectContentInstall } from '@/providers/content-install'

import { injectInstancePage } from '../instance-context'
import {
	instanceContentQueryOptions,
	instanceContentSkeletonQueryOptions,
	instanceKeys,
} from '../query-options'
import { injectSharedInstance } from '../shared-instance-context'

const messages = defineMessages({
	modpackContentHeader: {
		id: 'app.instance.content.managed-content.modpack-header',
		defaultMessage: 'Modpack content',
	},
	sharedContentHeader: {
		id: 'app.instance.content.managed-content.shared-header',
		defaultMessage: 'Shared content',
	},
	shareTitle: {
		id: 'app.instance.mods.share-title',
		defaultMessage: 'Sharing modpack content',
	},
	shareText: {
		id: 'app.instance.mods.share-text',
		defaultMessage: "Check out the projects I'm using in my modpack!",
	},
	successfullyUploaded: {
		id: 'app.instance.mods.successfully-uploaded',
		defaultMessage: 'Successfully uploaded',
	},
	projectWasAdded: {
		id: 'app.instance.mods.project-was-added',
		defaultMessage: '"{name}" was added',
	},
	projectsWereAdded: {
		id: 'app.instance.mods.projects-were-added',
		defaultMessage: '{count} projects were added',
	},
	lockedContent: {
		id: 'app.instance.mods.locked-content',
		defaultMessage: 'Content in locked instances cannot be changed.',
	},
	freezeContent: {
		id: 'app.instance.mods.freeze-content',
		defaultMessage: 'Freeze version',
	},
	unfreezeContent: {
		id: 'app.instance.mods.unfreeze-content',
		defaultMessage: 'Unfreeze version',
	},
	sourceContentButton: {
		id: 'app.instance.content.source-content',
		defaultMessage: 'Content sources',
	},
	openSourcePage: {
		id: 'app.instance.content.open-source-page',
		defaultMessage: 'Open on its content source',
	},
	contentTypeProject: {
		id: 'app.instance.mods.content-type-project',
		defaultMessage: 'project',
	},
	bulkUpdateResolvingVersions: {
		id: 'app.instance.mods.bulk-update.resolving-versions',
		defaultMessage: 'Resolving versions...',
	},
	bulkUpdateDownloadingProjects: {
		id: 'app.instance.mods.bulk-update.downloading-projects',
		defaultMessage: 'Downloading {current, number}/{total, number} projects...',
	},
	bulkUpdateFinishing: {
		id: 'app.instance.mods.bulk-update.finishing',
		defaultMessage: 'Finishing update...',
	},
	bulkUpdateSourceFailed: {
		id: 'app.instance.mods.bulk-update.source-failed',
		defaultMessage: 'Some source content could not be updated',
	},
	bulkUpdateSourceFailedBody: {
		id: 'app.instance.mods.bulk-update.source-failed-body',
		defaultMessage:
			'{count, plural, one {# file from a content source} other {# files from content sources}} could not be updated. Check the content source it came from and try again.',
	},
	sourceCannotInstall: {
		id: 'app.instance.mods.source-cannot-install',
		defaultMessage: '{source} cannot install this content automatically. Try updating it from the source itself.',
	},
	sourceUpdated: {
		id: 'app.instance.mods.source-updated',
		defaultMessage: 'Updated {name}',
	},
	sourceUpdatedFrom: {
		id: 'app.instance.mods.source-updated-from',
		defaultMessage: 'From {source}',
	},
	sourceNotTracked: {
		id: 'app.instance.mods.source-not-tracked',
		defaultMessage: 'This file is not tracked by a content source.',
	},
})

let savedModalState: ManagedContentModalState | null = null

function contentOwnerLink(owner: ContentOwner): NonNullable<ContentOwner['link']> {
	if (owner.type === 'user') return `/user/${encodeURIComponent(owner.id)}`
	return () => {
		void openUrl(`https://modrinth.com/organization/${owner.id}`)
	}
}

const { formatMessage } = useVIntl()
const { handleError, addNotification } = injectNotificationManager()
const { installingItems, installRevisionByInstance, installFailureRevisionByInstance } =
	injectContentInstall()
const router = useRouter()
const route = useRoute()
const queryClient = useQueryClient()
const debug = useDebugLogger('Mods:ContentUpdate')
const appSettings = useAppSettings()
const skipNonEssentialWarnings = computed(() => appSettings.skipNonEssentialWarnings)

const instancePage = injectInstancePage()
const sharedInstanceState = injectSharedInstance()
const instance = instancePage.instance
const isServerInstance = instancePage.isServerInstance
const openSettings = () => instancePage.openSettings(1)
const managedContentPolicy = useManagedContentPolicy(computed(() => instance.value))
const {
	isManagedModpack: isSharedMember,
	isContentLocked,
	canMutateContent,
	canUpdateContent: canUpdateProject,
} = managedContentPolicy

const contentQuery = useQuery(
	computed(() => ({
		...instanceContentQueryOptions(instancePage.instanceId.value),
		enabled: !!instancePage.instanceId.value,
	})),
)
// Runs alongside the real query and almost always wins the race: it reads only
// the on-disk content cache, so the rows appear while the Modrinth metadata is
// still being resolved. Superseded the moment `contentQuery` produces data.
const skeletonQuery = useQuery(
	computed(() => ({
		...instanceContentSkeletonQueryOptions(instancePage.instanceId.value),
		enabled: !!instancePage.instanceId.value,
	})),
)
// True until the first content data lands, so the page shows its loading shell
// instead of flashing an empty "no content installed" state. The instance layout
// no longer blocks on the content list, which means this component can now mount
// before the list exists — unless a previous visit already cached it.
const loading = ref(
	queryClient.getQueryData(instanceKeys.content(instancePage.instanceId.value)) === undefined,
)
const projects = ref<ContentItem[]>([])

/*
 * Content sources are a second, independent view of the same instance: a file a
 * source placed is an ordinary file to the launcher, so the content list has no
 * author, version or update badge for it. The source's install records supply
 * all three, keyed by the path the list reports.
 */
const sourceRecords = ref<SourceRecordsByPath>(new Map())
/** Update answers from the sources, keyed by install-record id. */
const sourceUpdates = ref<SourceUpdateAnswers>({})
type ManualState = {
	identity: string
	action: ContentVersionAction
	latestVersionId?: string
	versions: ContentVersion[]
	error?: string
}
const manualVersions = ref<Record<string, ManualState>>({})
let manualEpoch = 0
let pageDisposed = false

function sourceIdentity(record: SourceContentRecord): string {
	return JSON.stringify([record.source_id, record.project_id, record.version_id, record.content_type,
		record.install_rule, record.relative_path.replace(/\.disabled$/, '')])
}

function manualRecord(item: ContentItem): SourceContentRecord | undefined {
	const record = recordOf(item)
	return record && canTrackUpdates(record) && !sourceUpdateSupport(record).canApplyAutomatically ? record : undefined
}

function manualState(record: SourceContentRecord): ManualState | undefined {
	const state = manualVersions.value[record.id]
	return state?.identity === sourceIdentity(record) ? state : undefined
}

function resetManualVersions(): void {
	manualEpoch++
	manualVersions.value = {}
}

function manualErrorMessage(error: unknown): string {
	return error instanceof ManualVersionError ? formatMessage(manualVersionMessages[error.reason])
		: error instanceof Error ? error.message : String(error)
}

async function checkManualVersion(item: ContentItem): Promise<void> {
	const record = manualRecord(item)
	if (!record || isInstanceBusy.value || isBulkOperating.value || item.installing || hasContentOperation(item)
		|| manualState(record)?.action === 'checking') return
	const epoch = manualEpoch
	const instanceId = instance.value.id
	const identity = sourceIdentity(record)
	manualVersions.value[record.id] = { identity, action: 'checking', versions: [] }
	try {
		const result = await inspectSourceVersions(record, { gameVersion: instance.value.game_version, loader: instance.value.loader })
		if (pageDisposed || epoch !== manualEpoch || instanceId !== instance.value.id
			|| !recordOf(item) || sourceIdentity(recordOf(item)!) !== identity
			|| !projects.value.some((project) => recordOf(project)?.id === record.id)) return
		manualVersions.value[record.id] = { identity, ...result }
	} catch (error) {
		if (pageDisposed || epoch !== manualEpoch || instanceId !== instance.value.id
			|| !recordOf(item) || sourceIdentity(recordOf(item)!) !== identity
			|| !projects.value.some((project) => recordOf(project)?.id === record.id)) return
		const message = manualErrorMessage(error)
		manualVersions.value[record.id] = { identity, action: 'check', versions: [], error: message }
		handleError(new Error(message))
	}
}

watch(() => [instance.value.id, instance.value.game_version, instance.value.loader], resetManualVersions)
onUnmounted(() => { pageDisposed = true; manualEpoch++ })

function recordOf(item: ContentItem) {
	return sourceRecordFor(sourceRecords.value, item.file_path)
}

async function loadSourceRecords(): Promise<SourceRecordsByPath> {
	const instanceId = instance.value?.id
	if (!instanceId) return new Map()
	try {
		const records = await listInstalledSourceContent(instanceId)
		const byPath = indexSourceRecords(records)
		if (instanceId !== instance.value.id || pageDisposed) return byPath
		const identities = new Map(records.map((record) => [record.id, sourceIdentity(record)]))
		for (const [id, state] of Object.entries(manualVersions.value)) {
			if (identities.get(id) !== state.identity) delete manualVersions.value[id]
		}
		sourceRecords.value = byPath
		return byPath
	} catch (error) {
		// Not knowing is the same as no source content; the file is still listed,
		// just without its origin.
		debug('could not load source install records', { error })
		if (instanceId !== instance.value.id || pageDisposed) return new Map()
		sourceRecords.value = new Map()
		return new Map()
	}
}

/**
 * Ask the sources whether their installed content has newer versions.
 *
 * Runs separately from the launcher's own Modrinth check: a source's check is a
 * plugin function that only exists in the webview, so the backend cannot call
 * it. The answers are folded into the same `has_update` flags the list uses.
 *
 * Throttled like the launcher's own check: this runs on every content refresh,
 * and each source's check is real network traffic, so asking again within a few
 * minutes would only cost requests for an answer that has not changed.
 */
const SOURCE_UPDATE_CHECK_INTERVAL = 5 * 60_000
let lastSourceUpdateCheck = 0

async function refreshSourceUpdates(force = false) {
	if (!force && Date.now() - lastSourceUpdateCheck < SOURCE_UPDATE_CHECK_INTERVAL) return
	lastSourceUpdateCheck = Date.now()

	const records = [...new Set(sourceRecords.value.values())].filter((record) => sourceUpdateSupport(record).canApplyAutomatically)
	if (records.length === 0) {
		sourceUpdates.value = {}
		return
	}
	const answers = await checkSourceUpdates(records, {
		gameVersion: instance.value?.game_version,
		loader: instance.value?.loader,
	})
	sourceUpdates.value = answers
}

function sourceUpdateVersionId(item: ContentItem): string | null {
	const record = recordOf(item)
	if (!record) return null
	return latestSourceVersion(sourceUpdates.value, record)
}

/** The launcher's update badge, extended to files a content source installed. */
function hasSourceUpdate(item: ContentItem): boolean {
	const record = recordOf(item)
	if (record) return sourceUpdateSupport(record).canApplyAutomatically && Boolean(sourceUpdateVersionId(item))
	return canUpdateProject(item)
}

const installingBuffer = ref<ContentItem[]>([])
const handledInstallRevision = ref(0)

watch(
	() => installingItems.value.get(instance.value.id),
	(items) => {
		if (items && items.length > 0) {
			installingBuffer.value = [...items]
		}
	},
	{ immediate: true, deep: true },
)

watch(projects, (newProjects) => {
	if (installingBuffer.value.length === 0) return
	const realProjectIds = new Set(newProjects.map((p) => p.project?.id).filter(Boolean))
	if (installingBuffer.value.every((item) => realProjectIds.has(item.project?.id))) {
		installingBuffer.value = []
	}
})

const mergedProjects = computed<ContentItem[]>(() => {
	const managedFiles = new Set(managedContentItems.value.map((item) => item.file_name))
	const additionalProjects = projects.value.filter((item) => !managedFiles.has(item.file_name))
	const active = installingItems.value.get(instance.value.id)
	const pending = (active ?? installingBuffer.value).filter(
		(item) => !managedFiles.has(item.file_name),
	)
	if (pending.length === 0) return additionalProjects
	const pendingProjectIds = new Set(pending.map((p) => p.project?.id).filter(Boolean))
	const displayProjects = additionalProjects.map((project) =>
		project.project?.id && pendingProjectIds.has(project.project.id)
			? { ...project, installing: true }
			: project,
	)
	const realProjectIds = new Set(displayProjects.map((p) => p.project?.id).filter(Boolean))
	const placeholders = pending.filter((item) => !realProjectIds.has(item.project?.id))
	return placeholders.length > 0 ? [...displayProjects, ...placeholders] : displayProjects
})

const highlightedItemId = computed(() => {
	const path = route.query.highlight
	if (typeof path !== 'string') return undefined
	return mergedProjects.value.find(matchesHighlightedFile)?.file_path ?? path
})

function matchesHighlightedFile(item: ContentItem) {
	const path = route.query.highlight
	return (
		typeof path === 'string' && (item.file_path === path || item.file_path === `${path}.disabled`)
	)
}

watch(
	() => installFailureRevisionByInstance.value.get(instance.value.id) ?? 0,
	(revision, previousRevision) => {
		if (revision === previousRevision) return
		installingBuffer.value = []
	},
)

const linkedModpackProject = ref<ManagedContentProject | null>(null)
const linkedModpackVersion = ref<ManagedContentVersion | null>(null)
const linkedModpackUpdateVersionId = ref<string | null>(null)
const localImportedModpackUnlinked = ref(false)

const localImportedModpackProject = computed<ManagedContentProject | null>(() => {
	const link = instance.value.link
	if (localImportedModpackUnlinked.value || link?.type !== 'imported_modpack') return null

	return {
		id: link.filename ?? instance.value.id,
		slug: link.filename ?? instance.value.id,
		title: link.name ?? instance.value.name,
		icon_url: getInstanceIconUrl(instance.value.icon_path) ?? undefined,
		filename: link.filename ?? undefined,
	}
})

const displayedModpackProject = computed(
	() => linkedModpackProject.value ?? localImportedModpackProject.value,
)

watch(
	() => instance.value.link,
	() => {
		localImportedModpackUnlinked.value = false
	},
)

const isModpackUpdating = ref(false)
const isBulkOperating = ref(false)
const isInstanceBusy = computed(() => instance.value?.install_stage !== 'installed')
const showSharedContentFilter = computed(() => instance.value.shared_instance?.role === 'member')
const isPackLocked = computed(
	() =>
		instance.value.content_locked ||
		instance.value?.link?.type === 'modrinth_modpack' ||
		instance.value?.link?.type === 'server_project_modpack',
)

const shareModal = ref<InstanceType<typeof ShareModalWrapper> | null>()
const exportModal = ref(null)
const contentUpdaterModal = ref<ContentUpdaterModalHandle | null>()
const managedContentModal = ref<InstanceType<typeof ManagedContentModal> | null>()
const modpackUpdateConfirmModal = ref<InstanceType<typeof ConfirmModpackUpdateModal> | null>()
const sharedDisableConfirmModal = ref<InstanceType<typeof ConfirmDisableModal> | null>()
const pendingManagedContentDisableItems = ref<ContentItem[]>([])
const unknownFileWarningModal = ref<InstanceType<typeof UnknownFileWarningModal> | null>()
const unknownFileName = ref('')
let resolveUnknownFileConfirmation: ((confirmed: boolean) => void) | null = null

const modpackContentQueryKey = computed(() => instanceKeys.linkedContent(instance.value.id))
const modpackContentQuery = useQuery({
	queryKey: modpackContentQueryKey,
	networkMode: 'always',
	queryFn: () => get_linked_modpack_content(instance.value.id),
	enabled: computed(
		() =>
			!!instance.value?.id &&
			!!instance.value?.link &&
			instance.value.install_stage === 'installed',
	),
})

const hasSharedManagedContent = computed(() => {
	if (instance.value.shared_instance?.role === 'owner') return false

	const linkType = instance.value.link?.type
	return (
		!!instance.value.shared_instance ||
		linkType === 'server_project' ||
		linkType === 'server_project_modpack'
	)
})

const managedContentItems = computed(() => {
	const linkedContent = instance.value.link ? (modpackContentQuery.data.value ?? []) : []
	const sourcedContent = hasSharedManagedContent.value
		? projects.value.filter((item) =>
				['server_project', 'shared_instance'].includes(item.source_kind ?? ''),
			)
		: []

	return dedupeManagedContentItems([...linkedContent, ...sourcedContent])
})

const highlightedManagedItemId = computed(() =>
	mergedProjects.value.some(matchesHighlightedFile)
		? undefined
		: managedContentItems.value.find(matchesHighlightedFile)?.id,
)

watch(
	[highlightedManagedItemId, managedContentModal],
	([id, modal]) => {
		if (id && modal) modal.show(managedContentItems.value, id)
	},
	{ flush: 'post' },
)

const managedContentSummary = computed(() =>
	modpackContentQuery.isLoading.value && modpackContentQuery.data.value === undefined
		? undefined
		: summarizeManagedContent(managedContentItems.value),
)

const managedContent = computed<ManagedContentData | null>(() => {
	const attachment = instance.value.shared_instance
	const sharedManager = sharedInstanceState.manager.value
	const linkedProject = instancePage.linkedProject.value
	const linkType = instance.value.link?.type
	const isSharedOwner = attachment?.role === 'owner'

	if (
		(linkType === 'server_project' || linkType === 'server_project_modpack') &&
		managedContentItems.value.length === 0
	) {
		return null
	}

	if (
		!isSharedOwner &&
		(attachment || linkType === 'server_project' || linkType === 'server_project_modpack')
	) {
		const serverManaged =
			sharedManager?.type === 'server' ||
			!!attachment?.server_manager_name ||
			linkType === 'server_project' ||
			linkType === 'server_project_modpack' ||
			(!attachment && isServerInstance.value)
		const managerName = serverManaged
			? (sharedManager?.name ??
				attachment?.server_manager_name ??
				linkedProject?.name ??
				instance.value.name)
			: (sharedManager?.name ?? instance.value.name)
		const managerIcon = serverManaged
			? (sharedManager?.avatarUrl ??
				getInstanceIconUrl(attachment?.server_manager_icon_url) ??
				linkedProject?.icon_url ??
				undefined)
			: (sharedManager?.avatarUrl ?? getInstanceIconUrl(instance.value.icon_path) ?? undefined)
		const managerLink = serverManaged
			? linkedProject
				? {
						path: `/project/${linkedProject.slug ?? linkedProject.id}`,
						query: { i: instancePage.instanceId.value },
					}
				: undefined
			: sharedManager?.type === 'user'
				? `/user/${encodeURIComponent(sharedManager.name)}`
				: undefined

		return {
			card: {
				kind: serverManaged ? 'server' : 'shared-instance',
				installing: isInstanceBusy.value,
				manager: {
					name: managerName,
					iconUrl: managerIcon,
					link: managerLink,
				},
				summary: managedContentSummary.value,
				syncedAt: sharedInstanceState.lastUpdateCheckAt.value,
				updateAvailable: instancePage.sharedInstanceUpdateAvailable.value,
			},
			disabled: attachment?.status === 'applying' || isInstanceBusy.value,
			disabledText: formatMessage(commonMessages.updatingLabel),
		}
	}

	const project = displayedModpackProject.value
	if (!project) return null

	return {
		card: {
			kind: 'modpack',
			installing: isInstanceBusy.value,
			manager: {
				name: project.title,
				iconUrl: project.icon_url ?? undefined,
				link: linkedModpackProject.value
					? {
							path: `/project/${project.slug ?? project.id}`,
							query: { i: instancePage.instanceId.value },
						}
					: undefined,
			},
			summary: managedContentSummary.value,
			versionNumber: linkedModpackVersion.value?.version_number,
			versionLink:
				linkedModpackProject.value && linkedModpackVersion.value
					? {
							path: `/project/${linkedModpackProject.value.slug ?? linkedModpackProject.value.id}/version/${linkedModpackVersion.value.id}`,
							query: { i: instancePage.instanceId.value },
						}
					: undefined,
			updatedAt: linkedModpackVersion.value?.date_published,
		},
		disabled: isModpackUpdating.value || isInstanceBusy.value,
		disabledText: formatMessage(commonMessages.updatingLabel),
	}
})

const managedContentModalHeader = computed(() =>
	formatMessage(
		managedContent.value?.card.kind === 'modpack'
			? messages.modpackContentHeader
			: messages.sharedContentHeader,
	),
)

// TODO: Extract content operation and updater modal state into composables; this page currently owns file mutations, dependency installs, busy flags, and version selection flow.
const updatingProject = ref<ContentItem | null>(null)
const updatingProjectVersions = ref<ContentUpdaterVersion[]>([])
const updatingSource = ref<{ instanceId: string; record: SourceContentRecord } | null>(null)
const loadingVersions = ref(false)
const loadingChangelog = ref(false)
const updatingModpack = ref(false)
const pendingModpackUpdateVersion = ref<ContentUpdaterVersion | null>(null)
const isModpackUpdateDowngrade = ref(false)
const activeContentOperationKeys = ref(new Set<string>())

let activeBulkContentOperationCount = 0
let updateRequestId = 0
const activeUpdateRequestId = ref(0)

function fileNameFromPath(path: string) {
	return path.split('/').pop() ?? path
}

function matchesContentItem(
	item: ContentItem,
	target: ContentItem,
	originalFileName: string,
	originalFilePath?: string,
) {
	if (item.file_name === originalFileName || item.file_path === originalFilePath) return true

	const projectId = target.project?.id
	if (!projectId || item.project?.id !== projectId) return false

	const versionId = target.version?.id
	return !versionId || item.version?.id === versionId
}

function updateLinkedModpackContentCache(
	target: ContentItem,
	originalFileName: string,
	originalFilePath: string | undefined,
	updates: Partial<ContentItem>,
) {
	queryClient.setQueryData<ContentItem[]>(modpackContentQueryKey.value, (items) => {
		if (!items) return items

		return items.map((item) =>
			matchesContentItem(item, target, originalFileName, originalFilePath)
				? { ...item, ...updates }
				: item,
		)
	})
}

function getContentItemId(item: ContentItem | null | undefined) {
	return item?.file_path ?? item?.file_name ?? item?.id ?? ''
}

function getContentOperationKeys(item: ContentItem) {
	return [getContentItemId(item), item.file_path, item.file_name].filter(
		(key): key is string => !!key,
	)
}

function hasContentOperation(item: ContentItem) {
	const keys = getContentOperationKeys(item)
	return keys.some((key) => activeContentOperationKeys.value.has(key))
}

function canDeleteContent(item: ContentItem) {
	return canMutateContent(item)
}

function canToggleContent(item: ContentItem) {
	return canMutateContent(item)
}

function canChangeContentVersion(item: ContentItem) {
	return canMutateContent(item) && !item.locked
}

async function reconcileSharedInstancePublishState() {
	if (instance.value.shared_instance?.role !== 'owner') return

	await get_shared_instance_publish_preview(instance.value.id).catch((error) => {
		debug('Failed to reconcile shared instance publish state', { error })
	})
}

function setContentItemBusy(
	item: ContentItem,
	busy: boolean,
	originalFileName = item.file_name,
	showInstalling = true,
) {
	item.installing = busy && showInstalling
	managedContentModal.value?.updateItem(originalFileName, {
		installing: item.installing,
		disabled: busy,
	})
	if (item.file_name !== originalFileName) {
		managedContentModal.value?.updateItem(item.file_name, {
			installing: item.installing,
			disabled: busy,
		})
	}
}

function beginContentOperation(item: ContentItem, blocksList = true) {
	if (hasContentOperation(item)) return null

	const keys = getContentOperationKeys(item)
	activeContentOperationKeys.value = new Set([...activeContentOperationKeys.value, ...keys])
	if (blocksList) {
		activeBulkContentOperationCount++
		isBulkOperating.value = true
	}
	setContentItemBusy(item, true, item.file_name, blocksList)

	return { keys, originalFileName: item.file_name, blocksList }
}

function finishContentOperation(
	item: ContentItem,
	operation: { keys: string[]; originalFileName: string; blocksList: boolean },
) {
	const nextKeys = new Set(activeContentOperationKeys.value)
	for (const key of operation.keys) {
		nextKeys.delete(key)
	}
	activeContentOperationKeys.value = nextKeys
	if (operation.blocksList) {
		activeBulkContentOperationCount = Math.max(0, activeBulkContentOperationCount - 1)
		isBulkOperating.value = activeBulkContentOperationCount > 0
	}
	setContentItemBusy(item, false, operation.originalFileName)
}

function beginUpdateRequest() {
	updateRequestId++
	activeUpdateRequestId.value = updateRequestId
	return updateRequestId
}

function isActiveUpdateRequest(requestId: number) {
	return activeUpdateRequestId.value === requestId
}

function sortVersionsByPublishedDate(versions: ContentUpdaterVersion[]) {
	return [...versions].sort(
		(a, b) => new Date(b.date_published ?? '').getTime() - new Date(a.date_published ?? '').getTime(),
	)
}

function mergeVersionIntoList(
	versions: ContentUpdaterVersion[],
	version: Labrinth.Versions.v2.Version,
) {
	const existingIndex = versions.findIndex((v) => v.id === version.id)
	if (existingIndex === -1) {
		return sortVersionsByPublishedDate([version, ...versions])
	}

	const mergedVersions = [...versions]
	mergedVersions[existingIndex] = version
	return sortVersionsByPublishedDate(mergedVersions)
}

async function getUpdaterProjectVersions(projectId: string, pinnedVersionId?: string) {
	let fetchError: unknown = null
	let versions = (await get_project_versions(projectId, 'bypass').catch((err) => {
		fetchError = err
		return null
	})) as Labrinth.Versions.v2.Version[] | null

	if (!versions) {
		versions = (await get_project_versions(projectId).catch(() => null)) as
			| Labrinth.Versions.v2.Version[]
			| null
	}

	if (!versions && fetchError) {
		handleError(fetchError as Error)
	}

	let mergedVersions = sortVersionsByPublishedDate(versions ?? [])

	if (pinnedVersionId && !mergedVersions.some((version) => version.id === pinnedVersionId)) {
		const pinnedVersion = (await get_version(pinnedVersionId, 'bypass').catch(
			() => null,
		)) as Labrinth.Versions.v2.Version | null

		if (pinnedVersion) {
			mergedVersions = mergeVersionIntoList(mergedVersions, pinnedVersion)
		}
	}

	return mergedVersions
}

async function handleBrowseContent() {
	if (!instance.value || instance.value.content_locked) return
	await instancePage.browseContent(instance.value.loader === 'vanilla' ? 'resourcepack' : 'mod')
}

async function handleUploadFiles() {
	if (!instance.value || instance.value.content_locked) return
	const files = await open({ multiple: true })
	if (!files) return
	const selectedFiles: Array<{ path: string; filename: string }> = []
	for (const file of files) {
		const path = (file as { path?: string }).path ?? file
		if (typeof path !== 'string') continue
		selectedFiles.push({
			path,
			filename: path.split(/[\\/]/).pop() ?? path,
		})
	}

	const fileRecognition = await Promise.all(
		selectedFiles.map(async ({ path }) => {
			try {
				return await is_file_on_modrinth(path)
			} catch {
				return true
			}
		}),
	)

	const confirmedFiles: Array<{ path: string; filename: string }> = []
	for (const [index, { path, filename }] of selectedFiles.entries()) {
		if (!fileRecognition[index] && !(await confirmUnknownFileInstallation(filename))) {
			continue
		}
		confirmedFiles.push({ path, filename })
	}

	const addedFiles = (
		await Promise.all(
			confirmedFiles.map(async ({ path, filename }) => {
				try {
					const installedPath = await add_project_from_path(instance.value.id, path)
					return { filename, installedPath }
				} catch (error) {
					handleError(error as Error)
					return null
				}
			}),
		)
	).filter((result): result is { filename: string; installedPath: string } => result !== null)
	const uniqueAddedFiles = [
		...new Map(addedFiles.map((file) => [file.installedPath, file])).values(),
	]

	await initProjects('must_revalidate')

	if (uniqueAddedFiles.length > 0) {
		const names = uniqueAddedFiles.map(({ filename, installedPath }) => {
			const item = projects.value.find((project) => project.file_path === installedPath)
			return item?.project?.title ?? filename
		})
		addNotification({
			type: 'success',
			title: formatMessage(messages.successfullyUploaded),
			text:
				names.length === 1
					? formatMessage(messages.projectWasAdded, { name: names[0] })
					: formatMessage(messages.projectsWereAdded, { count: names.length }),
		})
	}
}

function confirmUnknownFileInstallation(fileName: string) {
	if (!appSettings.warnOnUnknownModpacks) {
		return Promise.resolve(true)
	}

	unknownFileName.value = fileName
	return new Promise<boolean>((resolve) => {
		resolveUnknownFileConfirmation = resolve
		void nextTick(() => unknownFileWarningModal.value?.show())
	})
}

function resolveUnknownFileWarning(confirmed: boolean) {
	const resolve = resolveUnknownFileConfirmation
	resolveUnknownFileConfirmation = null
	unknownFileName.value = ''
	resolve?.(confirmed)
}

async function handleUnknownFileContinue(dontShowAgain: boolean) {
	if (dontShowAgain) {
		appSettings.warnOnUnknownModpacks = false
		try {
			const settings = await getSettings()
			settings.warn_on_unknown_modpacks = false
			await setSettings(settings)
		} catch (error) {
			handleError(error as Error)
		}
	}
	resolveUnknownFileWarning(true)
}

type ContentToggleVariables = {
	mod: ContentItem
	instanceId: string
	originalFileName: string
	originalFilePath: string
	enabled: boolean
	previousEnabled: ContentItem['enabled']
	reconcileSharedState: boolean
}

function updateToggledContent(
	{ mod, instanceId, originalFileName, originalFilePath }: ContentToggleVariables,
	updates: Partial<ContentItem>,
) {
	Object.assign(mod, updates)
	managedContentModal.value?.updateItem(originalFileName, updates)
	queryClient.setQueryData<ContentItem[]>(instanceKeys.linkedContent(instanceId), (items) =>
		items?.map((item) =>
			matchesContentItem(item, mod, originalFileName, originalFilePath)
				? { ...item, ...updates }
				: item,
		),
	)
	queryClient.setQueryData<InstanceContentData>(instanceKeys.content(instanceId), (data) => {
		if (!data) return data
		return {
			...data,
			contentItems:
				data.contentItems?.map((item) =>
					matchesContentItem(item, mod, originalFileName, originalFilePath)
						? { ...item, ...updates }
						: item,
				) ?? null,
		}
	})
}

const toggleContentMutation = useMutation({
	mutationKey: ['instances', 'toggle-content'],
	networkMode: 'always',
	onMutate: async (variables: ContentToggleVariables) => {
		await Promise.all([
			queryClient.cancelQueries({ queryKey: instanceKeys.content(variables.instanceId) }),
			queryClient.cancelQueries({ queryKey: instanceKeys.linkedContent(variables.instanceId) }),
		])
		updateToggledContent(variables, { enabled: variables.enabled })
		return { previousEnabled: variables.previousEnabled }
	},
	mutationFn: async (variables: ContentToggleVariables) => {
		const { mod, instanceId, originalFilePath, enabled } = variables
		const packSyncOption = mod.project_type === 'resourcepack' ? 'resource_packs' : 'data_packs'
		if (mod.synced_pack && instance.value.synced_options[packSyncOption]) {
			await set_synced_pack_enabled(mod.synced_pack.id, enabled)
			return null
		}
		return toggle_disable_project(instanceId, originalFilePath, enabled)
	},
	onSuccess: async (newPath, variables) => {
		const { enabled, reconcileSharedState } = variables
		if (newPath !== null) {
			updateToggledContent(variables, {
				file_path: newPath,
				file_name: fileNameFromPath(newPath),
				enabled,
			})
		} else {
			await refreshContentState('must_revalidate')
			await queryClient.invalidateQueries({ queryKey: syncedPackKeys.all })
		}
		if (reconcileSharedState) await reconcileSharedInstancePublishState()
	},
	onError: (error, variables, context) => {
		updateToggledContent(variables, {
			enabled: context?.previousEnabled ?? variables.previousEnabled,
		})
		handleError(error)
	},
	onSettled: (_data, _error, { instanceId }) => {
		return Promise.all([
			queryClient.invalidateQueries({
				queryKey: instanceKeys.content(instanceId),
				refetchType: 'none',
			}),
			queryClient.invalidateQueries({
				queryKey: instanceKeys.linkedContent(instanceId),
				refetchType: 'none',
			}),
		])
	},
})

async function toggleDisableMod(
	mod: ContentItem,
	desiredEnabled?: boolean,
	reconcileSharedState = true,
) {
	if (!mod.file_path || !canToggleContent(mod)) return
	const variables: ContentToggleVariables = {
		mod,
		instanceId: instance.value.id,
		originalFileName: mod.file_name,
		originalFilePath: mod.file_path,
		enabled: desiredEnabled ?? !mod.enabled,
		previousEnabled: mod.enabled,
		reconcileSharedState,
	}
	const operation = beginContentOperation(mod, false)
	if (!operation) return

	try {
		await toggleContentMutation.mutateAsync(variables)
	} catch {
		// The mutation rolls back and reports the error.
	} finally {
		finishContentOperation(mod, operation)
	}
}

const toggleDisableDebounced = toggleDisableMod

async function removeMod(mod: ContentItem) {
	if (!mod.file_path || !canDeleteContent(mod)) return
	const operation = beginContentOperation(mod)
	if (!operation) return

	try {
		const removedPath = mod.file_path
		if (!(await packActions.deleteSyncedItem(mod))) {
			await remove_project(instance.value.id, removedPath)
		}
		if (mod.synced_pack) {
			await refreshContentState('must_revalidate')
			await queryClient.invalidateQueries({ queryKey: syncedPackKeys.all })
		} else {
			projects.value = projects.value.filter((x) => removedPath !== x.file_path)
		}
	} catch (err) {
		handleError(err as Error)
	} finally {
		finishContentOperation(mod, operation)
	}
}

function isBreakingDependency(dependency: Labrinth.Versions.v2.Dependency) {
	return dependency.dependency_type === 'required' || dependency.dependency_type === 'embedded'
}

function dependencyTargetsItem(dependency: Labrinth.Versions.v2.Dependency, item: ContentItem) {
	return (
		(!!dependency.project_id && dependency.project_id === item.project?.id) ||
		('version_id' in dependency &&
			!!dependency.version_id &&
			dependency.version_id === item.version?.id)
	)
}

async function getDeleteDependencyWarning(items: ContentItem[]) {
	if (isServerInstance.value) return null

	const deletingIds = new Set(items.map(getContentItemId))
	const remainingItems = projects.value.filter((item) => !deletingIds.has(getContentItemId(item)))
	const versionIds = [
		...new Set(remainingItems.map((item) => item.version?.id).filter((id): id is string => !!id)),
	]

	if (versionIds.length === 0) return null

	const versions = (await get_version_many(versionIds).catch((err) => {
		handleError(err as Error)
		return null
	})) as Labrinth.Versions.v2.Version[] | null

	if (!versions) return null

	const versionsById = new Map(versions.map((version) => [version.id, version]))

	const dependents = remainingItems
		.map((candidate) => {
			const version = candidate.version?.id ? versionsById.get(candidate.version.id) : null
			if (!version) return null

			const dependencies = items.filter((item) => {
				if (!item.project?.id && !item.version?.id) return false

				return version.dependencies?.some(
					(dependency) =>
						isBreakingDependency(dependency) && dependencyTargetsItem(dependency, item),
				)
			})

			return dependencies.length > 0 ? { item: candidate, dependencies } : null
		})
		.filter(
			(dependent): dependent is { item: ContentItem; dependencies: ContentItem[] } =>
				dependent !== null,
		)

	return dependents.length > 0 ? { items, dependents } : null
}

const bulkUpdateMutation = useMutation({
	mutationFn: ({
		instanceId,
		updates,
	}: {
		instanceId: string
		updates: Parameters<typeof install_bulk_update_content>[1]
	}) => install_bulk_update_content(instanceId, updates),
	onError: (error) => handleError(error),
})

async function bulkUpdateAllProjects(onProgress?: (status: BulkOperationStatus) => void) {
	const updates = projects.value.filter((item) => !recordOf(item) && !item.locked && canChangeContentVersion(item)
		&& item.file_path && item.update_version_id && item.version?.id !== item.update_version_id)
		.map((item) => ({ project_path: item.file_path!, version_id: item.update_version_id! }))
	let modrinthError: unknown = null
	try {
		if (updates.length) await bulkUpdateMutation.mutateAsync({ instanceId: instance.value.id, updates })
	} catch (error) {
		modrinthError = error
	}
	await updateAllSourceContent(onProgress)
	if (modrinthError) throw modrinthError
	await refreshContentState('must_revalidate')
}

async function bulkUpdateSelections(selections: UpdateAllSelection[]) {
	if (isInstanceBusy.value || bulkUpdateMutation.isPending.value) return
	const instanceId = instance.value.id
	const updates = selections.flatMap((selection) => {
		const item =
			projects.value.find((project) => getContentItemId(project) === selection.id) ??
			projects.value.find((project) => project.project?.id === selection.projectId)
		if (
			!item ||
			!canChangeContentVersion(item) ||
			!item.file_path ||
			item.version?.id === selection.version.id
		)
			return []
		return [{ project_path: item.file_path, version_id: selection.version.id }]
	})
	if (!updates.length) return
	await bulkUpdateMutation.mutateAsync({ instanceId, updates })
}

/**
 * Update every source-installed file whose source can apply an update itself.
 *
 * Deliberately narrower than the single-item path: a source that can only open
 * a download window needs the user in front of it, so it is left out of "update
 * all" and stays a per-row action. A file the user disabled is updated too —
 * the install keeps it disabled — because "update all" should not silently
 * leave something stale just because it is currently off.
 */
async function updateAllSourceContent(onProgress?: (status: BulkOperationStatus) => void) {
	const pending = projects.value.filter((item) => {
		if (item.locked || !canMutateContent(item)) return false
		const record = recordOf(item)
		if (!record || !canTrackUpdates(record)) return false
		if (!sourceUpdateVersionId(item)) return false
		return sourceUpdateSupport(record).canApplyAutomatically
	})
	if (pending.length === 0) return

	const total = pending.length
	let current = 0
	let failed = 0
	for (const item of pending) {
		onProgress?.({
			message: formatMessage(messages.bulkUpdateDownloadingProjects, { current, total }),
			progress: current,
			total,
		})
		try {
			await updateSourceContent(item, sourceUpdateVersionId(item)!)
		} catch (error) {
			failed += 1
			debug('bulk source update failed', { file: item.file_path, error })
		}
		current += 1
	}

	onProgress?.({
		message: formatMessage(messages.bulkUpdateFinishing),
		progress: total,
		total,
	})
	if (failed > 0) {
		addNotification({
			title: formatMessage(messages.bulkUpdateSourceFailed),
			text: formatMessage(messages.bulkUpdateSourceFailedBody, { count: failed }),
			type: 'warning',
		})
	}
}

/**
 * Apply a newer version of content a content source installed.
 *
 * The launcher's own update path resolves a Modrinth version and rewrites the
 * content entries, which a source's project has none of. Instead the source is
 * asked for the new version's file — the same descriptor an install uses — and
 * the launcher installs it over the existing file, replacing its record.
 *
 * A source that can only open a download window needs the user to fetch the
 * file, so this cannot run silently; the caller decides whether to allow it.
 */
async function updateSourceContent(item: ContentItem, versionId: string) {
	const targetInstanceId = instance.value.id
	const record = recordOf(item)
	if (!record) throw new Error(formatMessage(messages.sourceNotTracked))
	const provider = sourceProvider(record.source_id)
	if (!provider || !canInstall(provider)) {
		throw new Error(
			formatMessage(messages.sourceCannotInstall, { source: sourceOriginOf(record).name }),
		)
	}

	const metadata = {
		sourceId: record.source_id,
		projectId: record.project_id,
		versionId,
		name: record.name,
		author: record.author ?? undefined,
		iconUrl: record.icon_url ?? undefined,
		installRule: (record.install_rule as Record<string, unknown> | null) ?? undefined,
	}

	if (provider.resolveDownload) {
		await installSourceContent(
			targetInstanceId,
			record.content_type,
			await provider.resolveDownload(record.project_id, versionId),
			metadata,
		)
	} else {
		await installViaOpenDownload({
			provider,
			sourceId: record.source_id,
			projectId: record.project_id,
			contentType: record.content_type as ContentType,
			versionId,
			instanceId: targetInstanceId,
			meta: metadata,
		})
	}
}

async function updateProject(mod: ContentItem) {
	if (mod.locked || !canMutateContent(mod) || isInstanceBusy.value) return
	const record = recordOf(mod)
	const sourceVersionId = record ? manualState(record)?.latestVersionId ?? sourceUpdateVersionId(mod) : null
	// A source-installed file has no Modrinth version to switch to, so its
	// update is the source's own answer rather than `canUpdateProject`.
	if (!(record && sourceVersionId) && !canUpdateProject(mod)) return
	const operation = beginContentOperation(mod)
	if (!operation) return
	const operationInstanceId = instance.value.id

	try {
		if (record && sourceVersionId) {
			await updateSourceContent(mod, sourceVersionId)
			delete manualVersions.value[record.id]
			addNotification({
				title: formatMessage(messages.sourceUpdated, { name: record.name }),
				text: formatMessage(messages.sourceUpdatedFrom, {
					source: sourceOriginOf(record).name,
				}),
				type: 'success',
			})
			return
		}

		const updateVersionId = mod.update_version_id!
		await switch_project_version_with_dependencies(
			instance.value.id,
			mod.file_path,
			updateVersionId,
		)
	} catch (err) {
		handleError(err as Error)
		throw err
	} finally {
		try {
			if (operationInstanceId === instance.value.id && !pageDisposed) await refreshContentState('must_revalidate')
		} finally { finishContentOperation(mod, operation) }
	}
}

async function switchProjectVersion(mod: ContentItem, version: ContentUpdaterVersion) {
	if (!canChangeContentVersion(mod)) return
	if (!mod.file_path) return
	const operation = beginContentOperation(mod)
	if (!operation) return

	const oldPath = mod.file_path

	try {
		await switch_project_version_with_dependencies(instance.value.id, oldPath, version.id)
	} catch (err) {
		handleError(err as Error)
	} finally {
		await refreshContentState('must_revalidate')
		finishContentOperation(mod, operation)
	}
}

async function handleUpdate(id: string) {
	const item = projects.value.find((p) => getContentItemId(p) === id)
	if (!item || item.locked) return

	const manual = manualRecord(item)
	if (manual) {
		if (!isBulkOperating.value && !isInstanceBusy.value && manualState(manual)?.action === 'update') await updateProject(item).catch(() => {})
		return
	}

	// Content a source installed has no Modrinth versions to pick from, so its
	// update goes straight to the source's own answer rather than the version
	// picker the Modrinth path opens.
	if (recordOf(item) && sourceUpdateVersionId(item)) {
		await updateProject(item).catch(() => {})
		return
	}

	if (!canUpdateProject(item) || !item.project?.id || !item.version?.id) return

	const requestId = beginUpdateRequest()
	const itemId = getContentItemId(item)

	debug('handleUpdate triggered', {
		fileName: item.file_name,
		projectType: item.project_type,
		projectId: item.project.id,
		projectTitle: item.project.title,
		currentVersionId: item.version.id,
		currentVersionNumber: item.version.version_number,
		updateVersionId: item.update_version_id,
		instanceGameVersion: instance.value.game_version,
		instanceLoader: instance.value.loader,
	})

	updatingModpack.value = false
	updatingSource.value = null
	updatingProject.value = item
	updatingProjectVersions.value = []
	loadingVersions.value = true
	loadingChangelog.value = false

	await nextTick()

	const initialVersionId = item.update_version_id ?? undefined
	debug('handleUpdate: opening content updater modal', {
		type: 'content',
		initialVersionId,
		item: {
			id: item.id,
			fileName: item.file_name,
			projectType: item.project_type,
			projectId: item.project.id,
			projectTitle: item.project.title,
			currentVersionId: item.version.id,
			currentVersionNumber: item.version.version_number,
			updateVersionId: item.update_version_id,
		},
		instance: {
			path: instance.value.id,
			name: instance.value.name,
			gameVersion: instance.value.game_version,
			loader: instance.value.loader,
			link: instance.value.link,
		},
		modalStateBeforeFetch: {
			updatingModpack: updatingModpack.value,
			updatingProjectId: updatingProject.value?.id,
			updatingProjectVersions: updatingProjectVersions.value.map((version) => ({
				id: version.id,
				versionNumber: version.version_number,
				gameVersions: version.game_versions,
				loaders: version.loaders,
				datePublished: version.date_published,
			})),
		},
	})
	contentUpdaterModal.value?.show(initialVersionId)

	const versions = await getUpdaterProjectVersions(item.project.id, initialVersionId)

	if (!isActiveUpdateRequest(requestId) || getContentItemId(updatingProject.value) !== itemId)
		return

	loadingVersions.value = false

	if (versions.length === 0) {
		debug('handleUpdate: no versions returned', { projectId: item.project.id })
		return
	}

	debug('handleUpdate: fetched versions', {
		projectId: item.project.id,
		projectType: item.project_type,
		totalVersions: versions.length,
		versionSample: versions.slice(0, 5).map((v) => ({
			id: v.id,
			number: v.version_number,
			loaders: v.loaders,
			gameVersions: v.game_versions,
		})),
		currentVersionInList: versions.some((v) => v.id === item.version?.id),
		updateVersionInList: versions.some((v) => v.id === item.update_version_id),
	})

	const preselectedVersion =
		versions.find((version) => version.id === initialVersionId) ?? versions[0] ?? null
	debug('handleUpdate: resolved content updater preselection', {
		type: 'content',
		initialVersionId,
		foundInitialVersion: versions.some((version) => version.id === initialVersionId),
		preselectedVersion: preselectedVersion
			? {
					id: preselectedVersion.id,
					versionNumber: preselectedVersion.version_number,
					gameVersions: preselectedVersion.game_versions,
					loaders: preselectedVersion.loaders,
					datePublished: preselectedVersion.date_published,
				}
			: null,
		versionCount: versions.length,
		currentVersionId: item.version.id,
		updateVersionId: item.update_version_id,
	})

	updatingProjectVersions.value = versions
}

async function showSourceVersions(item: ContentItem, record: SourceContentRecord) {
	const requestId = beginUpdateRequest()
	const instanceId = instance.value.id
	const identity = sourceIdentity(record)
	updatingModpack.value = false
	updatingProject.value = item
	updatingSource.value = { instanceId, record }
	updatingProjectVersions.value = []
	loadingVersions.value = true
	loadingChangelog.value = false
	await nextTick()
	contentUpdaterModal.value?.show(record.version_id ?? undefined, { switchMode: true })
	try {
		const versions = manualState(record)?.versions.length ? manualState(record)!.versions : await loadSourceVersions(record)
		if (!isActiveUpdateRequest(requestId) || instance.value.id !== instanceId || pageDisposed
			|| !recordOf(item) || sourceIdentity(recordOf(item)!) !== identity) return
		if (!projects.value.some((project) => recordOf(project)?.id === record.id)) return
		if (versions.length === 0) throw new ManualVersionError('emptyVersions')
		updatingProjectVersions.value = versions.map((version) => sourcePickerVersion(version, record.content_type))
	} catch (error) {
		if (isActiveUpdateRequest(requestId)) handleError(new Error(manualErrorMessage(error)))
	} finally {
		if (isActiveUpdateRequest(requestId)) loadingVersions.value = false
	}
}

async function handleSwitchVersion(item: ContentItem) {
	if (!canChangeContentVersion(item) || isBulkOperating.value || isInstanceBusy.value || hasContentOperation(item)) return
	const record = recordOf(item)
	if (record) {
		await showSourceVersions(item, record)
		return
	}
	updatingSource.value = null
	if (!item.project?.id || !item.version?.id) return

	const requestId = beginUpdateRequest()
	const itemId = getContentItemId(item)

	updatingModpack.value = false
	updatingSource.value = null
	updatingProject.value = item
	updatingProjectVersions.value = []
	loadingVersions.value = true
	loadingChangelog.value = false

	await nextTick()

	const initialVersionId = item.version.id
	contentUpdaterModal.value?.show(initialVersionId, { switchMode: true })

	const versions = await getUpdaterProjectVersions(item.project.id, initialVersionId)

	if (!isActiveUpdateRequest(requestId) || getContentItemId(updatingProject.value) !== itemId)
		return

	loadingVersions.value = false

	updatingProjectVersions.value = versions
}

async function handleManagedContentToggle(item: ContentItem, enabled: boolean) {
	if (!enabled && managedContentPolicy.disableWarning([item])) {
		pendingManagedContentDisableItems.value = [item]
		sharedDisableConfirmModal.value?.show()
		return
	}

	await toggleDisableDebounced(item, enabled)
}

async function handleManagedContentBulkToggle(items: ContentItem[], enabled: boolean) {
	if (!enabled && managedContentPolicy.disableWarning(items)) {
		pendingManagedContentDisableItems.value = items
		sharedDisableConfirmModal.value?.show()
		return
	}

	await setManagedContentEnabled(items, enabled)
}

async function confirmPendingManagedContentDisable() {
	const items = [...pendingManagedContentDisableItems.value]
	pendingManagedContentDisableItems.value = []
	await setManagedContentEnabled(items, false)
}

async function setManagedContentEnabled(items: ContentItem[], enabled: boolean) {
	await Promise.all(items.map((item) => toggleDisableMod(item, enabled, false)))
	await reconcileSharedInstancePublishState()
}

async function handleManagedContent() {
	if (!instance.value?.id) return

	if (modpackContentQuery.data.value !== undefined) {
		managedContentModal.value?.show(managedContentItems.value)
		return
	}

	managedContentModal.value?.showLoading()

	const { data, error } = await modpackContentQuery.refetch()

	if (data !== undefined) {
		managedContentModal.value?.show(managedContentItems.value)
	} else {
		if (error) handleError(error)
		managedContentModal.value?.hide()
	}
}

async function refreshManagedContentItems(cacheBehaviour?: CacheBehaviour) {
	if (!instance.value?.id) return

	const contentItems = await queryClient
		.fetchQuery({
			queryKey: modpackContentQueryKey.value,
			networkMode: 'always',
			queryFn: () => get_linked_modpack_content(instance.value.id, cacheBehaviour),
		})
		.catch(handleError)

	if (contentItems) {
		managedContentModal.value?.setItems(managedContentItems.value)
	}
}

async function refreshContentState(cacheBehaviour?: CacheBehaviour) {
	// A revalidating refresh follows something that just changed, so the source
	// update check runs again rather than waiting out its throttle.
	await initProjects(cacheBehaviour, 0, cacheBehaviour === 'must_revalidate')
	await refreshManagedContentItems(cacheBehaviour)
}

watch(
	() => installRevisionByInstance.value.get(instance.value.id) ?? 0,
	async (revision) => {
		if (revision <= handledInstallRevision.value) return
		handledInstallRevision.value = revision
		await refreshContentState('must_revalidate')
	},
)

async function handleModpackUpdate() {
	if (!instance.value?.link?.project_id) return
	updatingSource.value = null

	const requestId = beginUpdateRequest()

	updatingModpack.value = true
	updatingProject.value = null
	updatingProjectVersions.value = []
	loadingVersions.value = true
	loadingChangelog.value = false

	await nextTick()

	const initialVersionId =
		linkedModpackUpdateVersionId.value ?? instance.value?.link?.version_id ?? undefined
	debug('handleModpackUpdate: opening modpack updater modal', {
		type: 'modpack',
		initialVersionId,
		linkedModpackUpdateVersionId: linkedModpackUpdateVersionId.value,
		linkedModpackProject: linkedModpackProject.value,
		linkedModpackVersion: linkedModpackVersion.value,
		instance: {
			path: instance.value.id,
			name: instance.value.name,
			gameVersion: instance.value.game_version,
			loader: instance.value.loader,
			link: instance.value.link,
		},
		modalStateBeforeFetch: {
			updatingModpack: updatingModpack.value,
			updatingProjectId: updatingProject.value?.id,
			updatingProjectVersions: updatingProjectVersions.value.map((version) => ({
				id: version.id,
				versionNumber: version.version_number,
				gameVersions: version.game_versions,
				loaders: version.loaders,
				datePublished: version.date_published,
			})),
		},
	})
	contentUpdaterModal.value?.show(initialVersionId)

	const versions = await getUpdaterProjectVersions(instance.value.link.project_id, initialVersionId)

	if (!isActiveUpdateRequest(requestId) || !updatingModpack.value) return

	loadingVersions.value = false

	if (versions.length === 0) return

	const preselectedVersion =
		versions.find((version) => version.id === initialVersionId) ?? versions[0] ?? null
	debug('handleModpackUpdate: resolved modpack updater preselection', {
		type: 'modpack',
		initialVersionId,
		foundInitialVersion: versions.some((version) => version.id === initialVersionId),
		preselectedVersion: preselectedVersion
			? {
					id: preselectedVersion.id,
					versionNumber: preselectedVersion.version_number,
					gameVersions: preselectedVersion.game_versions,
					loaders: preselectedVersion.loaders,
					datePublished: preselectedVersion.date_published,
				}
			: null,
		versionCount: versions.length,
		linkedModpackUpdateVersionId: linkedModpackUpdateVersionId.value,
		currentLinkedVersionId: instance.value.link.version_id,
	})

	updatingProjectVersions.value = versions
}

async function fetchAndSpliceVersion(
	versionId: string,
	cacheBehaviour?: Parameters<typeof get_version>[1],
	onError?: (err: unknown) => void,
	requestId = activeUpdateRequestId.value,
) {
	const fullVersion = (await get_version(versionId, cacheBehaviour).catch(
		onError ?? (() => null),
	)) as Labrinth.Versions.v2.Version | null
	if (!isActiveUpdateRequest(requestId)) return
	if (!fullVersion) return
	updatingProjectVersions.value = mergeVersionIntoList(updatingProjectVersions.value, fullVersion)
}

async function handleVersionSelect(version: ContentUpdaterVersion) {
	if (updatingSource.value || version.changelog != null) return
	const requestId = activeUpdateRequestId.value
	loadingChangelog.value = true
	await fetchAndSpliceVersion(
		version.id,
		'must_revalidate',
		handleError as (err: unknown) => void,
		requestId,
	)
	if (isActiveUpdateRequest(requestId)) {
		loadingChangelog.value = false
	}
}

async function handleVersionHover(version: ContentUpdaterVersion) {
	if (updatingSource.value || version.changelog != null) return
	await fetchAndSpliceVersion(version.id, undefined, undefined, activeUpdateRequestId.value)
}

function resetUpdateState() {
	activeUpdateRequestId.value = 0
	updatingModpack.value = false
	updatingSource.value = null
	updatingProject.value = null
	updatingProjectVersions.value = []
	loadingVersions.value = false
	loadingChangelog.value = false
}

async function handleModpackUpdateRequest(selectedVersion: ContentUpdaterVersion) {
	pendingModpackUpdateVersion.value = selectedVersion

	const currentVersionId = instance.value?.link?.version_id
	const currentVersion = updatingProjectVersions.value.find((v) => v.id === currentVersionId)
	isModpackUpdateDowngrade.value = currentVersion
		? new Date(selectedVersion.date_published ?? '') < new Date(currentVersion.date_published ?? '')
		: false
	const shouldShowWarning =
		isModpackUpdateDowngrade.value ||
		versionChangesGameVersion(selectedVersion, instance.value.game_version)

	if (skipNonEssentialWarnings.value || !shouldShowWarning) {
		await handleModpackUpdateConfirm()
		return
	}

	modpackUpdateConfirmModal.value?.show()
}

async function handleModpackUpdateConfirm() {
	if (!pendingModpackUpdateVersion.value || !instance.value?.id) return

	const version = pendingModpackUpdateVersion.value
	pendingModpackUpdateVersion.value = null
	const requestId = activeUpdateRequestId.value

	contentUpdaterModal.value?.hide()
	isModpackUpdating.value = true
	try {
		await update_managed_modrinth_version(instance.value.id, version.id)
		await initProjects()
	} finally {
		isModpackUpdating.value = false
		if (isActiveUpdateRequest(requestId)) {
			resetUpdateState()
		}
	}
}

function handleModpackUpdateCancel() {
	pendingModpackUpdateVersion.value = null
}

async function handleModalUpdate(
	selectedVersion: ContentUpdaterVersion,
	event?: MouseEvent,
) {
	const sourceSelection = updatingSource.value
	if (sourceSelection) {
		const item = updatingProject.value
		if (!item || !projects.value.some((project) => getContentItemId(project) === getContentItemId(item))
			|| sourceSelection.instanceId !== instance.value.id || !canChangeContentVersion(item)
			|| isBulkOperating.value || isInstanceBusy.value || pageDisposed) return
		const record = recordOf(item)
		if (!record || sourceIdentity(record) !== sourceIdentity(sourceSelection.record)
			|| !updatingProjectVersions.value.some((version) => version.id === selectedVersion.id)) return
		const operation = beginContentOperation(item)
		if (!operation) return
		try {
			await updateSourceContent(item, selectedVersion.id)
			delete manualVersions.value[record.id]
			addNotification({ title: formatMessage(messages.sourceUpdated, { name: record.name }),
				text: formatMessage(messages.sourceUpdatedFrom, { source: sourceOriginOf(record).name }), type: 'success' })
		} catch (error) { handleError(error as Error) }
		finally {
			resetUpdateState()
			try {
				if (!pageDisposed && instance.value.id === sourceSelection.instanceId) await refreshContentState('must_revalidate')
			} finally { finishContentOperation(item, operation) }
		}
		return
	}
	if (updatingModpack.value) {
		if (event?.shiftKey) {
			pendingModpackUpdateVersion.value = selectedVersion
			await handleModpackUpdateConfirm()
		} else {
			await handleModpackUpdateRequest(selectedVersion)
		}
	} else if (updatingProject.value) {
		const mod = updatingProject.value
		const requestId = activeUpdateRequestId.value

		try {
			if (mod.has_update && mod.update_version_id === selectedVersion.id) {
				await updateProject(mod).catch(() => {})
			} else {
				await switchProjectVersion(mod, selectedVersion)
			}
		} finally {
			if (isActiveUpdateRequest(requestId)) {
				resetUpdateState()
			}
		}
	}
}

async function unpairInstance() {
	await edit(instance.value.id, {
		link: null as unknown as undefined,
	})
	linkedModpackProject.value = null
	linkedModpackVersion.value = null
	linkedModpackUpdateVersionId.value = null
	localImportedModpackUnlinked.value = true
	await initProjects()
}

async function handleShareItems(
	items: ContentItem[],
	format: 'names' | 'file-names' | 'urls' | 'markdown',
) {
	const source = items.length > 0 ? items : projects.value
	let text: string
	switch (format) {
		case 'names':
			text = source.map((x) => x.project?.title ?? x.file_name).join('\n')
			break
		case 'file-names':
			text = source.map((x) => x.file_name).join('\n')
			break
		case 'urls':
			text = source
				.filter((x) => x.project?.slug)
				.map((x) => `https://modrinth.com/${x.project_type}/${x.project?.slug}`)
				.join('\n')
			break
		case 'markdown':
			text = source
				.map((x) => {
					const name = x.project?.title ?? x.file_name
					if (x.project?.slug) {
						return `[${name}](https://modrinth.com/${x.project_type}/${x.project.slug})`
					}
					return name
				})
				.join('\n')
			break
	}
	await shareModal.value?.show(text)
}

const syncedContentModal = ref<InstanceType<typeof SyncedContentModal>>()
const sourceContentModal = ref<InstanceType<typeof SourceContentModal>>()
const packActions = useSyncedPackActions(instance, syncedContentModal, canMutateContent, () =>
	refreshContentState('must_revalidate'),
)

function getOverflowOptions(item: ContentItem): ButtonMenuOption[] {
	const options: ButtonMenuOption[] = packActions.overflowOptions(item)

	options.push({
		id: 'show-file',
		label: formatMessage(commonMessages.showFileButton),
		icon: FolderOpenIcon,
		action: () => highlightModInInstance(instance.value.id, item.file_path),
	})

	if (item.project?.slug) {
		options.push({
			id: 'copy-link',
			label: formatMessage(commonMessages.copyLinkButton),
			icon: ClipboardCopyIcon,
			action: async () => {
				await navigator.clipboard.writeText(
					`https://modrinth.com/${item.project_type}/${item.project?.slug}`,
				)
			},
		})
	}

	if (canMutateContent(item)) {
		options.push(
			{ type: 'divider' },
			{
				id: item.locked ? 'unfreeze-content' : 'freeze-content',
				label: formatMessage(item.locked ? messages.unfreezeContent : messages.freezeContent),
				icon: item.locked ? LockOpenIcon : LockIcon,
				action: () => handleContentFreeze(item, !item.locked),
			},
		)
	}

	// A source-installed row has no Modrinth page behind it, so the one link
	// worth offering is the source's own project page.
	const origin = recordOf(item)
	if (origin) {
		options.push({
			id: 'open-source-page',
			label: formatMessage(messages.openSourcePage),
			icon: CompassIcon,
			action: () => {
				void router.push(sourceOriginOf(origin).link)
			},
		})
	}

	return options
}

async function handleContentFreeze(item: ContentItem, frozen: boolean) {
	if (!item.file_path || !canMutateContent(item)) return
	const operation = beginContentOperation(item)
	if (!operation) return
	const originalFilePath = item.file_path

	try {
		await set_project_locked(instance.value.id, item.file_path, frozen)
		item.locked = frozen
		managedContentModal.value?.updateItem(operation.originalFileName, { locked: frozen })
		updateLinkedModpackContentCache(item, operation.originalFileName, originalFilePath, {
			locked: frozen,
		})
	} catch (err) {
		handleError(err as Error)
	} finally {
		finishContentOperation(item, operation)
	}
}

async function initProjects(
	cacheBehaviour?: CacheBehaviour,
	staleTime = 0,
	forceSourceUpdates = false,
) {
	if (!instance.value) return

	const [, contentData] = await Promise.all([
		loadSourceRecords(),
		queryClient.fetchQuery({
			...instanceContentQueryOptions(instance.value.id),
			queryFn: () => loadInstanceContentData(instance.value.id, cacheBehaviour, handleError),
			staleTime,
		}),
	])
	applyContentData(contentData)
	void refreshSourceUpdates(forceSourceUpdates).then(() => {
		applySourceFields()
	})
}

/**
 * Re-derive the fields that come from a source's install records.
 *
 * The records load alongside the content list rather than before it, so the
 * first paint may have mapped rows without an author; this runs once they are
 * in and once the update answers are back.
 */
function applySourceFields() {
	projects.value = projects.value.map((item) => {
		const record = recordOf(item)
		return {
			...item,
			owner:
				item.owner ??
				(record?.author
					? { id: record.author, name: record.author, type: 'user' as const }
					: undefined),
			has_update: hasSourceUpdate(item),
		}
	})
}

function applyContentData(contentData: InstanceContentData) {
	if (contentData.path !== instance.value.id) {
		return false
	}

	if (!contentData.contentItems) {
		loading.value = false
		return true
	}

	projects.value = contentData.contentItems.map((item) => {
		const record = recordOf(item)
		return {
			...item,
			// A source's project has no Modrinth metadata behind it, so the row's
			// author comes from the install record instead.
			owner:
				item.owner ??
				(record?.author
					? { id: record.author, name: record.author, type: 'user' as const }
					: undefined),
			has_update: hasSourceUpdate(item),
		}
	})
	// The skeleton query can land before the source records do, in which case the
	// rows above have no origin yet; re-derive them once both are in.
	if (!contentData.partial) applySourceFields()

	// Placeholder rows know nothing about the linked modpack, so leave whatever
	// the real query already established alone rather than clearing it.
	if (!contentData.partial) {
		if (contentData.modpack) {
			linkedModpackProject.value = contentData.modpack.project
			linkedModpackVersion.value = contentData.modpack.version
			linkedModpackUpdateVersionId.value = contentData.modpack.updateVersionId
		} else {
			linkedModpackProject.value = null
			linkedModpackVersion.value = null
			linkedModpackUpdateVersionId.value = null
		}
	}

	loading.value = false
	return true
}

function contentVersionLabel(item: ContentItem): string {
	if (item.embedded_metadata?.version) return item.embedded_metadata.version
	return formatMessage(commonMessages.unknownLabel)
}

provideContentManager({
	items: mergedProjects,
	loading,
	error: ref(null),
	managedContent,
	isPackLocked,
	isBusy: computed(() => isInstanceBusy.value || packActions.isPending.value),
	disableAddContent: isContentLocked,
	disableAddContentTooltip: formatMessage(messages.lockedContent),
	isBulkOperating,
	skipNonEssentialWarnings,
	contentTypeLabel: ref(formatMessage(messages.contentTypeProject)),
	toggleEnabled: toggleDisableDebounced,
	bulkEnableItems: async (items: ContentItem[]) => {
		await Promise.all(
			items
				.filter((item) => canToggleContent(item) && !item.enabled)
				.map((item) => toggleDisableMod(item, true, false)),
		)
		await reconcileSharedInstancePublishState()
	},
	bulkDisableItems: async (items: ContentItem[]) => {
		await Promise.all(
			items
				.filter((item) => canToggleContent(item) && item.enabled)
				.map((item) => toggleDisableMod(item, false, false)),
		)
		await reconcileSharedInstancePublishState()
	},
	deleteItem: removeMod,
	bulkDeleteItems: (items: ContentItem[]) =>
		Promise.all(items.filter(canDeleteContent).map((item) => removeMod(item))).then(() => {}),
	canDeleteItem: canDeleteContent,
	canToggleItem: canToggleContent,
	getDeleteWarning: managedContentPolicy.deleteWarning,
	getDisableWarning: managedContentPolicy.disableWarning,
	confirmAction: packActions.confirmAction,
	confirmDeleteItems: packActions.confirmDeleteItems,
	getDeleteDependencyWarning,
	refresh: async () => { resetManualVersions(); await initProjects('must_revalidate') },
	browse: handleBrowseContent,
	uploadFiles: handleUploadFiles,
	hasUpdateSupport: true,
	updateItem: handleUpdate,
	checkVersion: checkManualVersion,
	bulkUpdateAll: bulkUpdateAllProjects,
	bulkUpdateItem: updateProject,
	bulkUpdateSelections,
	bulkUpdatesInBackground: true,
	currentGameVersion: computed(() => instance.value.game_version),
	currentLoader: computed(() => instance.value.loader),
	runManagedContentPrimaryAction:
		instance.value.shared_instance?.role === 'member'
			? instancePage.reviewSharedInstanceUpdate
			: instance.value.link?.type === 'modrinth_modpack' && !isContentLocked.value
				? handleModpackUpdate
				: undefined,
	viewManagedContent: handleManagedContent,
	unlinkModpack: unpairInstance,
	openManagedContentSettings: openSettings,
	switchVersion: handleSwitchVersion,
	getOverflowOptions,
	shareItems: handleShareItems,
	getItemId: getContentItemId,
	mapToTableItem: (item: ContentItem) => ({
		id: getContentItemId(item),
		project: item.project ?? {
			id: item.file_name,
			slug: null,
			title: item.embedded_metadata?.name ?? item.file_name.replace('.disabled', ''),
			icon_url: item.embedded_metadata?.icon_url ?? null,
		},
		projectLink: item.project?.id
			? { path: `/project/${item.project.id}`, query: { i: instancePage.instanceId.value } }
			: undefined,
		version: item.version ?? {
			id: item.file_name,
			version_number: contentVersionLabel(item),
			file_name: item.file_name,
		},
		versionLink:
			item.project?.id && item.version?.id
				? {
						path: `/project/${item.project.id}/version/${item.version.id}`,
						query: { i: instancePage.instanceId.value },
					}
				: undefined,
		owner: item.owner
			? {
					...item.owner,
					// A source's author is a plain name with no profile behind it,
					// so it must not become a link to a Modrinth user of that name.
					link: recordOf(item)?.author === item.owner.id ? undefined : contentOwnerLink(item.owner),
				}
			: undefined,
		origin: (() => {
			const record = recordOf(item)
			return record ? sourceOriginOf(record) : undefined
		})(),
		external: item.external ?? !item.project,
		enabled: canMutateContent(item) ? item.enabled : undefined,
		synced: !!item.synced_pack,
		syncUpdatePending: item.synced_pack?.update_pending,
		locked: item.locked,
		installing: item.installing,
		hideDelete: !canDeleteContent(item),
		// A source's content has no Modrinth versions, and this menu switches
		// through the Modrinth update path, so it stays hidden for those rows.
		hideSwitchVersion: !canChangeContentVersion(item) || !item.project?.id || !item.version?.id,
		hasUpdate: hasSourceUpdate(item) && !item.locked,
		versionAction: (() => {
			const record = manualRecord(item)
			return record ? manualState(record)?.action ?? 'check' : undefined
		})(),
		versionActionTooltip: (() => {
			const record = manualRecord(item)
			return record ? manualState(record)?.error : undefined
		})(),
		versionCheckDisabled: isInstanceBusy.value || isBulkOperating.value || hasContentOperation(item),
		versionActionDisabled: !canChangeContentVersion(item),
	}),
	showSharedContentFilter,
	filterPersistKey: instance.value.id,
	searchQueryParam: 'q',
})

type UnlistenFn = () => void

const initialContentReady = loadInitialContent()
void initialContentReady.then(restoreManagedContentModalState).catch(handleError)

function getInstallRevision() {
	return installRevisionByInstance.value.get(instance.value.id) ?? 0
}

function loadInitialContent() {
	const installRevision = getInstallRevision()
	if (installRevision > handledInstallRevision.value) {
		handledInstallRevision.value = installRevision
		return initProjects('must_revalidate')
	}

	return initProjects(undefined, 30_000)
}

watch(
	contentQuery.data,
	(data) => {
		if (data) applyContentData(data)
	},
	{ immediate: true },
)
// Only paints while the real query has nothing yet — once it lands, its data is
// strictly better and the placeholder must not overwrite it.
watch(
	skeletonQuery.data,
	(data) => {
		if (data && contentQuery.data.value === undefined) applyContentData(data)
	},
	{ immediate: true },
)
watch(contentQuery.error, (error) => {
	if (error) {
		loading.value = false
		handleError(error)
	}
})

async function restoreManagedContentModalState() {
	if (!savedModalState) return

	const stateToRestore = savedModalState
	savedModalState = null
	await nextTick()
	managedContentModal.value?.restore(stateToRestore)
}

// Save modal state when navigating away so it can be restored on back
const removeBeforeEach = router.beforeEach(() => {
	const state = managedContentModal.value?.getState()
	savedModalState = state ?? null
})

let isUnmounted = false
let unlistenDragDrop: UnlistenFn | null = null

useAppEvent('instance', async (event) => {
	if (
		instance.value &&
		event.instance_id === instance.value.id &&
		event.event === 'synced' &&
		instance.value.install_stage === 'installed' &&
		!isBulkOperating.value &&
		activeContentOperationKeys.value.size === 0
	) {
		await initProjects()
	}
})

onMounted(() => {
	void listenNativeDragDrop(async (event) => {
		if (event.type !== 'drop' || !instance.value || isInstanceBusy.value) return

		for (const file of event.paths) {
			if (file.endsWith('.mrpack')) continue
			await add_project_from_path(instance.value.id, file).catch(handleError)
		}
		await initProjects()
	})
		.then((unlisten) => {
			if (isUnmounted) {
				unlisten()
				return
			}

			unlistenDragDrop = unlisten
		})
		.catch(handleError)
})

watch(
	() => instance.value?.install_stage,
	async (newStage, oldStage) => {
		if (oldStage !== 'installed' && newStage === 'installed') {
			await refreshContentState('must_revalidate')
		} else if (oldStage === 'not_installed' && newStage === 'pack_installing') {
			await initProjects()
		}
	},
)

watch(
	() => instance.value?.link,
	async (newInstanceLink, oldInstanceLink) => {
		if (oldInstanceLink && !newInstanceLink) {
			await initProjects('must_revalidate')
		}
	},
)

watch(
	() => instance.value?.update_channel,
	async (newValue, oldValue) => {
		if (newValue !== oldValue) {
			await initProjects('must_revalidate')
		}
	},
)

onUnmounted(() => {
	isUnmounted = true
	removeBeforeEach()
	unlistenDragDrop?.()
})
</script>
