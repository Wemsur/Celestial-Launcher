<script setup lang="ts">
import {
	CodeIcon,
	CoffeeIcon,
	CompassIcon,
	EyeOffIcon,
	GaugeIcon,
	HeartHandshakeIcon,
	LanguagesIcon,
	LightBulbIcon,
	ModrinthIcon,
	PaintbrushIcon,
	PlugIcon,
	RefreshCwIcon,
	Settings2Icon,
	ToggleRightIcon,
	UserIcon,
    UsersIcon,
	WindowIcon,
	WrenchIcon,
} from '@modrinth/assets'
import {
	commonMessages,
	commonSettingsMessages,
	defineMessage,
	defineMessages,
	injectNotificationManager,
	ProgressBar,
	LoadingIndicator,
	TabbedModal,
	UnsavedChangesPopup,
	useVIntl,
} from '@modrinth/ui'
import { useMutation, useQuery, useQueryClient } from '@tanstack/vue-query'
import { getVersion } from '@tauri-apps/api/app'
import { platform as getOsPlatform, version as getOsVersion } from '@tauri-apps/plugin-os'
import { computed, defineAsyncComponent, ref } from 'vue'

import { useAppSettings } from '@/composables/use-app-settings.ts'
import type { InstanceDefaultsTab } from '@/features/settings/settings-actions'
import { appSettingsKeys, appSettingsQueryOptions, set } from '@/helpers/settings.ts'

const ContentSourceSettings = defineAsyncComponent(
	() => import('@/features/settings/content-sources/ContentSourceSettings.vue'),
)
const PluginSettings = defineAsyncComponent(() => import('@/features/settings/plugins/PluginSettings.vue'))
const PrivacySettings = defineAsyncComponent(() => import('@/features/settings/account/privacy-settings.vue'))
const ProfileSettings = defineAsyncComponent(() => import('@/features/settings/account/profile-settings.vue'))
const SocialSettings = defineAsyncComponent(() => import('@/features/settings/account/social-settings.vue'))
const AppearanceSettings = defineAsyncComponent(
	() => import('@/features/settings/display/appearance-settings.vue'),
)
const BehaviorSettings = defineAsyncComponent(
	() => import('@/features/settings/display/behavior-settings.vue'),
)
const FeatureFlagSettings = defineAsyncComponent(
	() => import('@/features/settings/display/feature-flag-settings.vue'),
)
const FeaturesSettings = defineAsyncComponent(() => import('@/features/settings/display/features-settings.vue'))
const LanguageSettings = defineAsyncComponent(() => import('@/features/settings/display/language-settings.vue'))
const JavaAndMemorySettings = defineAsyncComponent(
	() => import('@/features/settings/instance-defaults/java-and-memory-settings/index.vue'),
)
const LaunchHooksSettings = defineAsyncComponent(
	() => import('@/features/settings/instance-defaults/launch-hooks-settings.vue'),
)
const WindowSettings = defineAsyncComponent(
	() => import('@/features/settings/instance-defaults/window-settings.vue'),
)
const SyncingSettings = defineAsyncComponent(() => import('@/features/settings/syncing/syncing-settings.vue'))
const ResourceManagementSettings = defineAsyncComponent(
	() => import('@/features/settings/system/resource-management-settings/index.vue'),
)
const TroubleshootingSettings = defineAsyncComponent(
	() => import('@/features/settings/system/troubleshooting-settings.vue'),
)
import { injectAppUpdateDownloadProgress } from '@/providers/download-progress.ts'
import { useUnsavedChangesHost } from '@/shared/unsaved-changes/use-unsaved-changes-host'

import { provideAppSettingsModal } from './context'

// TODO: Apply COMPONENT_STRUCTURE.md here and extract out common setting option components
const appSettings = useAppSettings()

const { formatMessage } = useVIntl()
const { handleError } = injectNotificationManager()
const queryClient = useQueryClient()

const devModeCounter = ref(0)

const developerModeEnabled = defineMessage({
	id: 'app.settings.developer-mode-enabled',
	defaultMessage: 'Developer mode enabled.',
})

const tabCategories = defineMessages({
	display: {
		id: 'settings.sidebar.label.display',
		defaultMessage: 'Display',
	},
	account: {
		id: 'settings.sidebar.label.account',
		defaultMessage: 'Account',
	},
	instanceDefaults: {
		id: 'app.settings.sidebar.label.instance-defaults',
		defaultMessage: 'Instance defaults',
	},
	system: {
		id: 'app.settings.sidebar.label.system',
		defaultMessage: 'System',
	},
	plugins: {
		id: 'app.settings.sidebar.label.plugins',
		defaultMessage: 'Launcher',
	},
})

const tabs = [
	{
		name: defineMessage({
			id: 'app.settings.tabs.appearance',
			defaultMessage: 'Appearance',
		}),
		category: tabCategories.display,
		icon: PaintbrushIcon,
		content: AppearanceSettings,
	},
	{
		name: defineMessage({
			id: 'app.settings.tabs.features',
			defaultMessage: 'Features',
		}),
		category: tabCategories.display,
		icon: LightBulbIcon,
		content: FeaturesSettings,
	},
	{
		name: defineMessage({
			id: 'app.settings.tabs.behavior',
			defaultMessage: 'Behavior',
		}),
		category: tabCategories.display,
		icon: Settings2Icon,
		content: BehaviorSettings,
	},
	{
		name: defineMessage({
			id: 'app.settings.tabs.language',
			defaultMessage: 'Language',
		}),
		category: tabCategories.display,
		icon: LanguagesIcon,
		content: LanguageSettings,
		badge: commonMessages.beta,
	},
	{
		name: commonSettingsMessages.featureFlags,
		category: tabCategories.display,
		icon: ToggleRightIcon,
		content: FeatureFlagSettings,
		developerOnly: true,
	},
	{
		name: commonSettingsMessages.profile,
		category: tabCategories.account,
		icon: UsersIcon,
		content: ProfileSettings,
	},
	{
		name: commonSettingsMessages.social,
		category: tabCategories.account,
		icon: HeartHandshakeIcon,
		content: SocialSettings,
	},
	{
		name: defineMessage({
			id: 'app.settings.tabs.privacy',
			defaultMessage: 'Privacy',
		}),
		category: tabCategories.account,
		icon: EyeOffIcon,
		content: PrivacySettings,
	},
	{
		name: defineMessage({
			id: 'app.settings.tabs.java-and-memory',
			defaultMessage: 'Java and memory',
		}),
		category: tabCategories.instanceDefaults,
		icon: CoffeeIcon,
		content: JavaAndMemorySettings,
	},
	{
		name: defineMessage({
			id: 'app.settings.tabs.plugins',
			defaultMessage: 'Plugins',
		}),
		category: tabCategories.plugins,
		icon: PlugIcon,
		content: PluginSettings,
		badge: commonMessages.beta,
	},
	{
		name: defineMessage({
			id: 'app.settings.tabs.content-sources',
			defaultMessage: 'Content sources',
		}),
		category: tabCategories.plugins,
		icon: CompassIcon,
		content: ContentSourceSettings,
		badge: commonMessages.beta,

	},
	{
		name: defineMessage({
			id: 'app.settings.tabs.window',
			defaultMessage: 'Window',
		}),
		category: tabCategories.instanceDefaults,
		icon: WindowIcon,
		content: WindowSettings,
	},
	{
		name: defineMessage({
			id: 'app.settings.tabs.launch-hooks',
			defaultMessage: 'Launch hooks',
		}),
		category: tabCategories.instanceDefaults,
		icon: CodeIcon,
		content: LaunchHooksSettings,
	},
	{
		name: defineMessage({
			id: 'app.settings.tabs.syncing',
			defaultMessage: 'Syncing',
		}),
		category: tabCategories.instanceDefaults,
		icon: RefreshCwIcon,
		content: SyncingSettings,
	},
	{
		name: defineMessage({
			id: 'app.settings.tabs.resources',
			defaultMessage: 'Resources',
		}),
		category: tabCategories.system,
		icon: GaugeIcon,
		content: ResourceManagementSettings,
	},
	{
		name: defineMessage({
			id: 'app.settings.tabs.troubleshooting',
			defaultMessage: 'Troubleshooting',
		}),
		category: tabCategories.system,
		icon: WrenchIcon,
		content: TroubleshootingSettings,
	},
]

const availableTabs = computed(() =>
	tabs.filter((tab) => !tab.developerOnly || appSettings.devMode),
)

const modal = ref<InstanceType<typeof TabbedModal> | null>(null)
const {
	popup: unsavedChangesPopup,
	original: originalUnsavedChangesState,
	modified: modifiedUnsavedChangesState,
	saving: savingUnsavedChanges,
	hasUnsavedChanges,
	canLeave: canLeaveCurrentTab,
	register: registerUnsavedChangesController,
	reset: resetUnsavedChanges,
	save: saveUnsavedChanges,
} = useUnsavedChangesHost()

function close(): boolean {
	return modal.value?.hide() ?? false
}

provideAppSettingsModal({
	close,
	openSubpage: (page) => { void modal.value?.showSubpage(page) },
	registerUnsavedChangesController,
})

function show() {
	modal.value?.show()
}

function showProfile(): void {
	const profileTabIndex = availableTabs.value.findIndex((tab) => tab.content === ProfileSettings)
	modal.value?.show(undefined, profileTabIndex >= 0 ? profileTabIndex : undefined)
}

function showFeatureFlags(): void {
	const featureFlagsTabIndex = availableTabs.value.findIndex(
		(tab) => tab.content === FeatureFlagSettings,
	)
	modal.value?.show(undefined, featureFlagsTabIndex >= 0 ? featureFlagsTabIndex : undefined)
}

function showSyncedOptions(): void {
	const syncedOptionsTabIndex = availableTabs.value.findIndex(
		(tab) => tab.content === SyncingSettings,
	)
	modal.value?.show(undefined, syncedOptionsTabIndex >= 0 ? syncedOptionsTabIndex : undefined)
}

function showInstanceDefaults(tab: InstanceDefaultsTab): void {
	const content = {
		java: JavaAndMemorySettings,
		window: WindowSettings,
		hooks: LaunchHooksSettings,
	}[tab]
	const tabIndex = availableTabs.value.findIndex((tab) => tab.content === content)
	modal.value?.show(undefined, tabIndex >= 0 ? tabIndex : undefined)
}

defineExpose({ show, showProfile, showFeatureFlags, showSyncedOptions, showInstanceDefaults })

const { progress, version: downloadingVersion } = injectAppUpdateDownloadProgress()

const { data: appInfo } = useQuery({
	queryKey: ['app-info'],
	networkMode: 'always',
	queryFn: async () => ({
		version: await getVersion(),
		osPlatform: getOsPlatform(),
		osVersion: getOsVersion(),
	}),
	staleTime: Infinity,
})

const developerModeMutation = useMutation({
	networkMode: 'always',
	mutationKey: appSettingsKeys.update,
	scope: { id: 'app-settings' },
	mutationFn: async (enabled: boolean) => {
		const settings = await queryClient.fetchQuery(appSettingsQueryOptions())
		const nextSettings = { ...settings, developer_mode: enabled }
		await set(nextSettings)
		return nextSettings
	},
	onMutate: () => queryClient.cancelQueries({ queryKey: appSettingsKeys.all }),
	onSuccess: (settings) => {
		const selectedTab = modal.value ? availableTabs.value[modal.value.selectedTab] : undefined

		queryClient.setQueryData(appSettingsKeys.all, settings)
		appSettings.devMode = settings.developer_mode

		if (modal.value) {
			const selectedTabIndex = selectedTab ? availableTabs.value.indexOf(selectedTab) : -1
			modal.value.setTab(selectedTabIndex >= 0 ? selectedTabIndex : 0)
		}
	},
	onError: handleError,
	onSettled: () => queryClient.invalidateQueries({ queryKey: appSettingsKeys.all }),
})

function devModeCount() {
	if (developerModeMutation.isPending.value) return
	devModeCounter.value++
	if (devModeCounter.value > 5) {
		devModeCounter.value = 0
		developerModeMutation.mutate(!appSettings.devMode)
	}
}

const messages = defineMessages({
	downloading: {
		id: 'app.settings.downloading',
		defaultMessage: 'Downloading v{version}',
	},
	appVersion: {
		id: 'app.settings.app-version',
		defaultMessage: 'Celetial Launcher {version}',
	},
	macos: {
		id: 'app.settings.operating-system.macos',
		defaultMessage: 'macOS',
	},
	developerModeButtonLabel: {
		id: 'app.settings.developer-mode-button.label',
		defaultMessage: 'Toggle developer mode',
	},
})
</script>
<template>
	<TabbedModal
		ref="modal"
		:tabs="availableTabs"
		:header="formatMessage(commonMessages.settingsLabel)"
		:before-hide="canLeaveCurrentTab"
		:before-tab-change="canLeaveCurrentTab"
		:floating-action-bar-shown="hasUnsavedChanges"
	>
		<template #content="{ tab, index }">
			<Suspense :timeout="0">
				<component :is="tab?.content" v-if="tab?.content" :key="index" />
				<template #fallback>
					<div aria-busy="true" class="flex min-h-48 items-center justify-center">
						<span class="sr-only">{{ formatMessage(commonMessages.loadingLabel) }}</span>
						<LoadingIndicator />
					</div>
				</template>
			</Suspense>
		</template>
		<template #floating-action-bar>
			<UnsavedChangesPopup
				ref="unsavedChangesPopup"
				:original="originalUnsavedChangesState"
				:modified="modifiedUnsavedChangesState"
				:saving="savingUnsavedChanges"
				inline
				@reset="resetUnsavedChanges"
				@save="saveUnsavedChanges"
			/>
		</template>
		<template #footer>
			<div class="mt-auto text-secondary text-sm">
				<div v-if="progress > 0 && progress < 1" class="mb-3">
					<p class="m-0 mb-2">
						{{ formatMessage(messages.downloading, { version: downloadingVersion }) }}
					</p>
					<ProgressBar :progress="progress" />
				</div>
				<p v-if="appSettings.devMode" class="text-brand font-semibold m-0 mb-2">
					{{ formatMessage(developerModeEnabled) }}
				</p>
				<div class="flex items-center gap-3">
					<button
						:aria-label="formatMessage(messages.developerModeButtonLabel)"
						:disabled="developerModeMutation.isPending.value"
						class="p-0 m-0 bg-transparent border-none cursor-pointer button-animation"
						:class="{
							'text-brand': appSettings.devMode,
							'text-secondary': !appSettings.devMode,
						}"
						@click="devModeCount"
					>
						<ModrinthIcon aria-hidden="true" class="w-6 h-6" />
					</button>
					<div v-if="appInfo" class="max-w-[200px]">
						<p class="m-0">
							{{ formatMessage(messages.appVersion, { version: appInfo.version }) }}
						</p>
						<p class="m-0">
							<span v-if="appInfo.osPlatform === 'macos'">{{ formatMessage(messages.macos) }}</span>
							<span v-else class="capitalize">{{ appInfo.osPlatform }}</span>
							{{ appInfo.osVersion }}
						</p>
					</div>
				</div>
			</div>
		</template>
	</TabbedModal>
</template>
