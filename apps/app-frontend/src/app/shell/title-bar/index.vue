<script setup lang="ts">
import { ChevronLeftIcon, ChevronRightIcon, RightArrowIcon, LanguagesIcon, SquareSplitHorizontalIcon } from '@modrinth/assets'
import { defineMessages, IconButton, TextLogo, useVIntl } from '@modrinth/ui'
import CelestialLogo from '@/assets/celestial.svg?component'
import AnnouncementButton from '@/components/ui/announcements/AnnouncementButton.vue'
import { isTranslationScope, useContentTranslation } from '@/composables/use-content-translation'
import { useSplitView } from '@/composables/use-split-view'
import { computed } from 'vue'
import { useRoute, useRouter } from 'vue-router'

import AppActionBar from './action-bar.vue'
import Breadcrumbs from './breadcrumbs.vue'
import WindowControls from './window-controls.vue'

defineProps<{
	canNavigateBack: boolean
	canNavigateForward: boolean
	showSidebarToggle: boolean
	sidebarToggled: boolean
}>()

const emit = defineEmits<{
	'toggle-sidebar': []
}>()

const { splitViewEnabled, canUseSplitView, toggleSplitView } = useSplitView()
const { enabled: translationEnabled, toggle: toggleTranslation } = useContentTranslation()
const route = useRoute()
const canTranslateContent = computed(() => isTranslationScope(route))
const router = useRouter()
const { formatMessage } = useVIntl()
const messages = defineMessages({
	goBack: { id: 'app.navigation.go-back', defaultMessage: 'Go back' },
	goForward: { id: 'app.navigation.go-forward', defaultMessage: 'Go forward' },
	nextImage: { id: 'app.navigation.next-image', defaultMessage: 'Next image' },
})
</script>

<template>
	<div
		data-plugin-region="topbar" data-tauri-drag-region
		class="app-title-bar relative z-[2] flex pl-1 [grid-area:status] [.mac-traffic-lights_&]:pl-20"
	>
		<div data-tauri-drag-region class="flex min-w-0 flex-1 items-center overflow-hidden p-2">
			<CelestialLogo class="h-8 w-auto shrink-0 text-contrast pointer-events-none" /><span class="ml-1 font-semibold text-xl text-contrast select-none">Celestial</span>
			<div data-tauri-drag-region class="ml-2 flex shrink-0 items-center gap-2">
				<IconButton
					type="outlined"
					:label="formatMessage(messages.goBack)"
					class="!h-7 !min-w-7 !w-7 !border !border-surface-4 !p-0 !opacity-100"
					:disabled="!canNavigateBack"
					@click="router.back()"
				>
					<ChevronLeftIcon
						class="!size-4 !text-primary"
						:class="{ 'opacity-20': !canNavigateBack }"
					/>
				</IconButton>
				<IconButton
					type="outlined"
					:label="formatMessage(messages.goForward)"
					class="!h-7 !min-w-7 !w-7 !border !border-surface-4 !p-0 !opacity-100"
					:disabled="!canNavigateForward"
					@click="router.forward()"
				>
					<ChevronRightIcon
						class="!size-4 !text-primary"
						:class="{ 'opacity-20': !canNavigateForward }"
					/>
				</IconButton>
			</div>
			<Breadcrumbs />
		</div>
		<section data-tauri-drag-region class="flex shrink-0 ml-auto items-center">
			<div data-plugin-slot="topbar.right" class="flex items-center gap-1"></div>
			<AnnouncementButton class="mr-3" />
			<IconButton v-if="canTranslateContent" :type="translationEnabled ? 'base' : 'quiet'" label="翻译内容" class="mr-3" @click="toggleTranslation()"><LanguagesIcon /></IconButton>
			<IconButton v-if="canUseSplitView" :type="splitViewEnabled ? 'base' : 'quiet'" label="切换分屏" class="mr-3" @click="toggleSplitView()"><SquareSplitHorizontalIcon /></IconButton>
			<IconButton
				v-if="showSidebarToggle"
				:type="sidebarToggled ? 'base' : 'quiet'"
				:label="formatMessage(messages.nextImage)"
				class="mr-3 transition-transform"
				:class="{ 'rotate-180': !sidebarToggled }"
				@click="emit('toggle-sidebar')"
			>
				<RightArrowIcon />
			</IconButton>
			<div class="flex mr-3">
				<Suspense>
					<AppActionBar />
				</Suspense>
			</div>
			<WindowControls />
		</section>
	</div>
</template>

<style scoped>
.app-title-bar {
	height: var(--top-bar-height);
	padding-right: var(--window-controls-width, 0px);
}
</style>
