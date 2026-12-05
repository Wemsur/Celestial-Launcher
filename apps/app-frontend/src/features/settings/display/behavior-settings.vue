<script setup lang="ts">
import {
	defineMessages,
	DropdownSelect,
	injectNotificationManager,
	Toggle,
	useSavable,
	useVIntl,
} from '@modrinth/ui'
import { useMutation, useQuery, useQueryClient } from '@tanstack/vue-query'
import { onBeforeUnmount, onMounted } from 'vue'

import { useAppSettings } from '@/composables/use-app-settings.ts'
import { injectAppSettingsModal } from '@/features/settings/app-settings-modal/context'
import HiddenInstancesSettings from '@/features/settings/display/hidden-instances-settings/index.vue'
import {
	ensureUiPreferencesLoaded,
	setUiPreferences,
	useUiPreferences,
} from '@/composables/use-ui-preferences.ts'
import {
	type AppSettings,
	appSettingsKeys,
	appSettingsQueryOptions,
	get,
	set,
} from '@/helpers/settings.ts'
import {
	MINECRAFT_DOWNLOAD_SOURCE_PREFERENCES,
	type MinecraftDownloadSourcePreference,
} from '@/helpers/ui-preferences-store'

const appSettings = useAppSettings()
const { formatMessage } = useVIntl()
const { handleError } = injectNotificationManager()
const settingsModal = injectAppSettingsModal()
const queryClient = useQueryClient()

const messages = defineMessages({
	startupAndNavigationTitle: {
		id: 'app.behavior-settings.startup-and-navigation.title',
		defaultMessage: 'Startup and navigation',
	},
	contentTitle: {
		id: 'app.behavior-settings.content.title',
		defaultMessage: 'Home and content',
	},
	confirmationsTitle: {
		id: 'app.behavior-settings.confirmations.title',
		defaultMessage: 'Confirmations',
	},
	downloadsTitle: {
		id: 'app.behavior-settings.downloads.title',
		defaultMessage: 'Downloads',
	},
	minecraftDownloadSourceTitle: {
		id: 'app.behavior-settings.minecraft-download-source-preference.title',
		defaultMessage: 'Minecraft download source preference',
	},
	minecraftDownloadSourceDescription: {
		id: 'app.behavior-settings.minecraft-download-source-preference.description',
		defaultMessage:
			'All preferences allow fallback when a source fails. Automatic uses source health and measured speed; Official first and Mirror first prefer the corresponding healthy source. Supported files use BMCLAPI or Maven Central mirrors, which are third-party services. Generated launcher metadata and Java keep their own providers. Changes apply to new downloads; active downloads keep the preference they started with.',
	},
	minecraftDownloadSourceAuto: {
		id: 'app.behavior-settings.minecraft-download-source-preference.options.auto',
		defaultMessage: 'Automatic',
	},
	minecraftDownloadSourceOfficialFirst: {
		id: 'app.behavior-settings.minecraft-download-source-preference.options.official-first',
		defaultMessage: 'Official first',
	},
	minecraftDownloadSourceMirrorFirst: {
		id: 'app.behavior-settings.minecraft-download-source-preference.options.mirror-first',
		defaultMessage: 'Mirror first',
	},
	minimizeLauncherTitle: {
		id: 'app.appearance-settings.minimize-launcher.title',
		defaultMessage: 'Minimize app',
	},
	minimizeLauncherDescription: {
		id: 'app.appearance-settings.minimize-launcher.description',
		defaultMessage: 'Minimize Modrinth App when Minecraft starts.',
	},
	sidebarOnStartupTitle: {
		id: 'app.behavior-settings.sidebar-on-startup.title',
		defaultMessage: 'Show the right sidebar on startup',
	},
	refocusOnGameCloseTitle: {
		id: 'app.behavior-settings.refocus-on-game-close.title',
		defaultMessage: 'Refocus app when Minecraft closes',
	},
	refocusOnGameCloseDescription: {
		id: 'app.behavior-settings.refocus-on-game-close.description',
		defaultMessage: 'Bring Modrinth App to the foreground when Minecraft exits.',
	},
	defaultLandingPageHome: {
		id: 'app.appearance-settings.default-landing-page.home',
		defaultMessage: 'Home',
	},
	sidebarOnStartupDescription: {
		id: 'app.behavior-settings.sidebar-on-startup.description',
		defaultMessage: 'Whether the right sidebar is already open when the app launches.',
	},
	jumpBackInSidebarTitle: {
		id: 'app.appearance-settings.jump-back-in-sidebar.title',
		defaultMessage: 'Jump in on the sidebar',
	},
	jumpBackInSidebarDescription: {
		id: 'app.appearance-settings.jump-back-in-sidebar.description',
		defaultMessage:
			'Show a compact "Jump in" list at the top of the right sidebar, above your play account.',
	},
	compactModeTitle: {
		id: 'app.appearance-settings.compact-mode.title',
		defaultMessage: 'Compact mode',
	},
	compactModeDescription: {
		id: 'app.appearance-settings.compact-mode.description',
		defaultMessage: 'Display library instances in a compact row layout.',
	},
	showPlayTimeTitle: {
		id: 'app.appearance-settings.show-play-time.title',
		defaultMessage: 'Show play time',
	},
	showPlayTimeDescription: {
		id: 'app.appearance-settings.show-play-time.description',
		defaultMessage: `Show how long you've played each instance.`,
	},
	hideNametagTitle: {
		id: 'app.appearance-settings.hide-nametag.title',
		defaultMessage: 'Hide nametag',
	},
	hideNametagDescription: {
		id: 'app.appearance-settings.hide-nametag.description',
		defaultMessage: 'Hide your username above the player preview on the Skin selector page.',
	},
	unknownPackWarningTitle: {
		id: 'app.appearance-settings.unknown-pack-warning.title',
		defaultMessage: 'Warn me before installing unknown modpacks',
	},
	unknownPackWarningDescription: {
		id: 'app.appearance-settings.unknown-pack-warning.description',
		defaultMessage:
			"Show a safety warning before installing a Modrinth Pack (.mrpack) that isn't hosted on Modrinth.",
	},
	skipNonEssentialWarningsTitle: {
		id: 'app.appearance-settings.skip-non-essential-warnings.title',
		defaultMessage: 'Skip non-essential warnings',
	},
	skipNonEssentialWarningsDescription: {
		id: 'app.appearance-settings.skip-non-essential-warnings.description',
		defaultMessage:
			'Skip confirmations for low-risk actions such as duplicate installs, normal content deletion, bulk updates, unlinking, and repairs. Warnings for dangerous actions are always shown.',
	},
})

const minecraftDownloadSourceOptions = [...MINECRAFT_DOWNLOAD_SOURCE_PREFERENCES]
const minecraftDownloadSourceLabels = {
	auto: messages.minecraftDownloadSourceAuto,
	official_first: messages.minecraftDownloadSourceOfficialFirst,
	mirror_first: messages.minecraftDownloadSourceMirrorFirst,
}

function minecraftDownloadSourceLabel(preference: MinecraftDownloadSourcePreference): string {
	return formatMessage(minecraftDownloadSourceLabels[preference])
}

type BehaviorSettingsState = {
	minimizeApp: boolean
	/** UI document preference: the sidebar's state at launch, nothing more. */
	showSidebarOnStartup: boolean
	showJumpInSidebar: boolean
	minecraftDownloadSourcePreference: MinecraftDownloadSourcePreference
	refocusOnGameClose: boolean
	compactInstanceCards: boolean
	showPlayTime: boolean
	hideNametag: boolean
	warnOnUnknownModpacks: boolean
	skipNonEssentialWarnings: boolean
}

const settingsQuery = useQuery(appSettingsQueryOptions())
await settingsQuery.suspense()

/** Await the `ui_preferences` document in `celestial.db` so `saved` starts out correct. */
const uiPreferences = useUiPreferences()
await ensureUiPreferencesLoaded()

function getBehaviorSettingsState(settings: AppSettings): BehaviorSettingsState {
	return {
		minimizeApp: settings.hide_on_process_start,
		showSidebarOnStartup: uiPreferences.sidebarVisibleOnStartup,
		showJumpInSidebar: uiPreferences.jumpBackInSidebar,
		minecraftDownloadSourcePreference: uiPreferences.minecraftDownloadSourcePreference,
		refocusOnGameClose: settings.refocus_on_game_close,
		compactInstanceCards: settings.compact_instance_cards,
		showPlayTime: settings.show_play_time,
		warnOnUnknownModpacks: settings.warn_on_unknown_modpacks,
		skipNonEssentialWarnings: settings.skip_non_essential_warnings,
		hideNametag: settings.hide_nametag_skins_page,
	}
}

const settingsMutation = useMutation({
	mutationKey: appSettingsKeys.update,
	scope: { id: 'app-settings' },
	mutationFn: async (value: BehaviorSettingsState) => {
		const latestSettings = await get()
		const nextSettings: AppSettings = {
			...latestSettings,
			hide_on_process_start: value.minimizeApp,
			hide_nametag_skins_page: value.hideNametag,
			refocus_on_game_close: value.refocusOnGameClose,
			compact_instance_cards: value.compactInstanceCards,
			show_play_time: value.showPlayTime,
			warn_on_unknown_modpacks: value.warnOnUnknownModpacks,
			skip_non_essential_warnings: value.skipNonEssentialWarnings,
		}

		await set(nextSettings)
		await setUiPreferences({
			jumpBackInSidebar: value.showJumpInSidebar,
			sidebarVisibleOnStartup: value.showSidebarOnStartup,
			minecraftDownloadSourcePreference: value.minecraftDownloadSourcePreference,
		})
		queryClient.setQueryData(appSettingsKeys.all, nextSettings)
		appSettings.refocusOnGameClose = value.refocusOnGameClose
		appSettings.compactInstanceCards = value.compactInstanceCards
		appSettings.showPlayTime = value.showPlayTime
		appSettings.warnOnUnknownModpacks = value.warnOnUnknownModpacks
		appSettings.skipNonEssentialWarnings = value.skipNonEssentialWarnings
		appSettings.hideNametagSkinsPage = value.hideNametag
	},
	onMutate: () => queryClient.cancelQueries({ queryKey: appSettingsKeys.all }),
	onError: handleError,
	onSettled: () => queryClient.invalidateQueries({ queryKey: appSettingsKeys.all }),
})

const { saved, current, changes, saving, hasChanges, reset, save } = useSavable(
	() => getBehaviorSettingsState(settingsQuery.data.value!),
	() => settingsMutation.mutateAsync({ ...current.value }),
)

async function saveBehaviorSettings(): Promise<void> {
	try {
		await save()
	} catch {
		return
	}
}

onMounted(() => {
	settingsModal.registerUnsavedChangesController({
		hasChanges: () => hasChanges.value,
		getOriginal: () => saved.value,
		getModified: () => changes.value,
		isSaving: () => saving.value,
		reset,
		save: saveBehaviorSettings,
	})
})

onBeforeUnmount(() => {
	settingsModal.registerUnsavedChangesController(null)
})
</script>
<template>
	<section class="mt-6">
		<h2 class="m-0 text-xl font-semibold text-contrast">
			{{ formatMessage(messages.startupAndNavigationTitle) }}
		</h2>
		<div class="mt-4 flex flex-col gap-6">
			<div class="flex items-center justify-between gap-4">
				<div>
					<h3 class="m-0 text-lg font-semibold text-contrast">
						{{ formatMessage(messages.minimizeLauncherTitle) }}
					</h3>
					<p class="m-0 mt-1">
						{{ formatMessage(messages.minimizeLauncherDescription) }}
					</p>
				</div>
				<Toggle id="minimize-launcher" v-model="current.minimizeApp" />
			</div>

			<div class="flex items-center justify-between gap-4">
				<div>
					<h3 id="refocus-on-game-close-label" class="m-0 text-lg font-semibold text-contrast">
						{{ formatMessage(messages.refocusOnGameCloseTitle) }}
					</h3>
					<p id="refocus-on-game-close-description" class="m-0 mt-1">
						{{ formatMessage(messages.refocusOnGameCloseDescription) }}
					</p>
				</div>
				<Toggle
					id="refocus-on-game-close"
					v-model="current.refocusOnGameClose"
					aria-labelledby="refocus-on-game-close-label"
					aria-describedby="refocus-on-game-close-description"
				/>
			</div>

			<div class="flex items-center justify-between gap-4">
				<div>
					<h3 class="m-0 text-lg font-semibold text-contrast">
						{{ formatMessage(messages.sidebarOnStartupTitle) }}
					</h3>
					<p class="m-0 mt-1">{{ formatMessage(messages.sidebarOnStartupDescription) }}</p>
				</div>
				<Toggle id="sidebar-on-startup" v-model="current.showSidebarOnStartup" />
			</div>
		</div>
	</section>

	<section class="mt-8 border-0 border-t border-solid border-divider pt-6">
		<h2 class="m-0 text-xl font-semibold text-contrast">
			{{ formatMessage(messages.contentTitle) }}
		</h2>
		<div class="mt-4 flex flex-col gap-6">
			<div class="flex items-center justify-between gap-4">
				<div>
					<h3 class="m-0 text-lg font-semibold text-contrast">
						{{ formatMessage(messages.jumpBackInSidebarTitle) }}
					</h3>
					<p class="m-0 mt-1">
						{{ formatMessage(messages.jumpBackInSidebarDescription) }}
					</p>
				</div>
				<Toggle id="jump-back-in-sidebar" v-model="current.showJumpInSidebar" />
			</div>

			<div class="flex items-center justify-between gap-4">
				<div>
					<h3 class="m-0 text-lg font-semibold text-contrast">
						{{ formatMessage(messages.compactModeTitle) }}
					</h3>
					<p class="m-0 mt-1">{{ formatMessage(messages.compactModeDescription) }}</p>
				</div>
				<Toggle id="compact-mode" v-model="current.compactInstanceCards" />
			</div>

			<div class="flex items-center justify-between gap-4">
				<div>
					<h3 class="m-0 text-lg font-semibold text-contrast">
						{{ formatMessage(messages.showPlayTimeTitle) }}
					</h3>
					<p class="m-0 mt-1">{{ formatMessage(messages.showPlayTimeDescription) }}</p>
				</div>
				<Toggle id="show-play-time" v-model="current.showPlayTime" />
			</div>

			<div class="flex items-center justify-between gap-4">
				<div>
					<h3 class="m-0 text-lg font-semibold text-contrast">
						{{ formatMessage(messages.hideNametagTitle) }}
					</h3>
					<p class="m-0 mt-1">{{ formatMessage(messages.hideNametagDescription) }}</p>
				</div>
				<Toggle id="hide-nametag-skins-page" v-model="current.hideNametag" />
			</div>
		</div>
	</section>

	<section class="mt-8 border-0 border-t border-solid border-divider pt-6">
		<h2 class="m-0 text-xl font-semibold text-contrast">
			{{ formatMessage(messages.downloadsTitle) }}
		</h2>
		<div class="mt-4 flex flex-col gap-4 sm:flex-row sm:items-center sm:justify-between">
			<div class="min-w-0">
				<h3
					id="minecraft-download-source-preference-label"
					class="m-0 text-lg font-semibold text-contrast"
				>
					{{ formatMessage(messages.minecraftDownloadSourceTitle) }}
				</h3>
				<p id="minecraft-download-source-preference-description" class="m-0 mt-1">
					{{ formatMessage(messages.minecraftDownloadSourceDescription) }}
				</p>
			</div>
			<DropdownSelect
				v-model="current.minecraftDownloadSourcePreference"
				:options="minecraftDownloadSourceOptions"
				:display-name="minecraftDownloadSourceLabel"
				name="minecraft-download-source-preference"
				aria-labelledby="minecraft-download-source-preference-label"
				aria-describedby="minecraft-download-source-preference-description"
				class="shrink-0"
			/>
		</div>
	</section>

	<section class="mt-8 border-0 border-t border-solid border-divider pt-6">
		<h2 class="m-0 text-xl font-semibold text-contrast">
			{{ formatMessage(messages.confirmationsTitle) }}
		</h2>
		<div class="mt-4 flex flex-col gap-6">
			<div class="flex items-center justify-between gap-4">
				<div>
					<h3 class="m-0 text-lg font-semibold text-contrast">
						{{ formatMessage(messages.unknownPackWarningTitle) }}
					</h3>
					<p class="m-0 mt-1">
						{{ formatMessage(messages.unknownPackWarningDescription) }}
					</p>
				</div>
				<Toggle
					id="warn-before-installing-unknown-modpacks"
					v-model="current.warnOnUnknownModpacks"
				/>
			</div>

			<div class="flex items-center justify-between gap-4">
				<div>
					<h3 class="m-0 text-lg font-semibold text-contrast">
						{{ formatMessage(messages.skipNonEssentialWarningsTitle) }}
					</h3>
					<p class="m-0 mt-1">
						{{ formatMessage(messages.skipNonEssentialWarningsDescription) }}
					</p>
				</div>
				<Toggle id="skip-non-essential-warnings" v-model="current.skipNonEssentialWarnings" />
			</div>
		</div>
	</section>

	<HiddenInstancesSettings />
</template>
