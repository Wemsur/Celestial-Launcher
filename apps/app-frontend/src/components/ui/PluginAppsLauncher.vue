<script setup lang="ts">
import { DragDropProvider, type DragEndEvent } from '@dnd-kit/vue'
import { ImageIcon, LayoutGridIcon, PlusIcon, SettingsIcon, ShirtIcon } from '@modrinth/assets'
import { Button, defineMessages, Tooltip, useVIntl } from '@modrinth/ui'
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'

import { useAppSettings } from '@/composables/use-app-settings'
import {
	ensureUiPreferencesLoaded,
	setUiPreferences,
	useUiPreferences,
} from '@/composables/use-ui-preferences'
import { sidebarPages, type SidebarPageEntry } from '@/plugin-host'
import { listPlugins, setPluginPinnedPages } from '@/plugin-host/ipc'
import SidebarFeatureTile from './SidebarFeatureTile.vue'

const { formatMessage } = useVIntl()
const route = useRoute()
const router = useRouter()
const preferences = useUiPreferences()
const appSettings = useAppSettings()
const messages = defineMessages({
	title: { id: 'app.plugin-apps.title', defaultMessage: 'More features' },
	manage: { id: 'app.plugin-apps.manage', defaultMessage: 'Manage' },
	added: { id: 'app.plugin-apps.added', defaultMessage: 'Added features' },
	notAdded: { id: 'app.plugin-apps.not-added', defaultMessage: 'Available features' },
	launcher: { id: 'app.plugin-apps.launcher', defaultMessage: 'Launcher' },
	plugins: { id: 'app.plugin-apps.plugins', defaultMessage: 'Plugins' },
	skins: { id: 'app.skins.title', defaultMessage: 'Skin selector' },
	screenshots: { id: 'app.nav.screenshots', defaultMessage: 'Screenshots' },
	add: { id: 'app.plugin-apps.add', defaultMessage: 'Add' },
	remove: { id: 'app.plugin-apps.remove', defaultMessage: 'Remove' },
	cancel: { id: 'app.plugin-apps.cancel', defaultMessage: 'Cancel' },
	confirm: { id: 'app.plugin-apps.confirm', defaultMessage: 'Confirm' },
	noneAdded: { id: 'app.plugin-apps.none-added', defaultMessage: 'No features pinned yet.' },
	allAdded: { id: 'app.plugin-apps.all-added', defaultMessage: 'Every feature is pinned.' },
	allPinned: {
		id: 'app.plugin-apps.all-pinned',
		defaultMessage: 'Every feature is on the sidebar.',
	},
})
type Feature = {
	key: string
	path: string
	title: string
	icon?: string
	component?: typeof ShirtIcon
	pluginId?: string
}
const pages = computed<Feature[]>(() => [
	{
		key: 'builtin:/skins',
		path: '/skins',
		title: formatMessage(messages.skins),
		component: ShirtIcon,
	},
	{
		key: 'builtin:/screenshots',
		path: '/screenshots',
		title: formatMessage(messages.screenshots),
		component: ImageIcon,
	},
	...sidebarPages.map((page: SidebarPageEntry) => ({
		...page,
		key: `${page.pluginId}\n${page.path}`,
	})),
])
const fallbackIcon =
	'<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><rect x="3" y="3" width="18" height="18" rx="2"/></svg>'
const pinnedKeys = ref<string[]>([])
const draftKeys = ref<string[]>([])
const open = ref(false)
const manage = ref(false)
const saving = ref(false)
const saveError = ref('')
const panelEl = ref<HTMLElement | null>(null)
const triggerEl = ref<HTMLButtonElement | null>(null)
const ordered = (keys: string[]) =>
	keys.flatMap((key) => {
		const page = pages.value.find((page) => page.key === key)
		return page ? [page] : []
	})
const pinnedPages = computed(() => ordered(manage.value ? draftKeys.value : pinnedKeys.value))
const collapsedPages = computed(() =>
	pages.value.filter((page) => !pinnedKeys.value.includes(page.key)),
)
const draftPinned = computed(() => ordered(draftKeys.value))
const unpinnedSections = computed(() => [
	{
		title: formatMessage(messages.launcher),
		pages: pages.value.filter((page) => !page.pluginId && !draftKeys.value.includes(page.key)),
	},
	{
		title: formatMessage(messages.plugins),
		pages: pages.value.filter((page) => page.pluginId && !draftKeys.value.includes(page.key)),
	},
])
let closeTimer: ReturnType<typeof setTimeout> | undefined
function cancelClose() {
	clearTimeout(closeTimer)
}
function openNow() {
	cancelClose()
	open.value = true
}
function onLeave() {
	if (manage.value) return
	cancelClose()
	closeTimer = setTimeout(() => {
		open.value = false
	}, 150)
}
function onFocusOut(event: FocusEvent) {
	if (
		event.relatedTarget instanceof Node &&
		(panelEl.value?.contains(event.relatedTarget) || triggerEl.value?.contains(event.relatedTarget))
	)
		return
	onLeave()
}
function toggle() {
	if (manage.value) return
	if (open.value) {
		cancelClose()
		open.value = false
	} else openNow()
}
function openPage(page: Feature) {
	void router.push(page.path)
	cancelClose()
	if (!manage.value) open.value = false
}
function enterManage() {
	draftKeys.value = [...pinnedKeys.value]
	saveError.value = ''
	manage.value = true
}
function cancelManage() {
	if (saving.value) return
	manage.value = false
}
function toggleDraft(page: Feature) {
	if (saving.value) return
	if (draftKeys.value.includes(page.key))
		draftKeys.value = draftKeys.value.filter((key) => key !== page.key)
	else draftKeys.value.push(page.key)
}
function finishDrag(event: DragEndEvent) {
	if (event.canceled || saving.value) return
	const source = event.operation.source
	if (source && 'initialIndex' in source && 'index' in source) {
		const visible = draftPinned.value.map((page) => page.key)
		const from = Number(source.initialIndex),
			to = Number(source.index)
		if (from >= 0 && to >= 0 && from < visible.length && to < visible.length && from !== to) {
			visible.splice(to, 0, visible.splice(from, 1)[0])
			const hidden = draftKeys.value.filter((key) => !visible.includes(key))
			draftKeys.value = [...visible, ...hidden]
			return
		}
	}
	const sourceKey = String(source?.id)
	const target = String(event.operation.target?.id)
	const from = draftKeys.value.indexOf(sourceKey),
		to = draftKeys.value.indexOf(target)
	if (from < 0 || to < 0 || from === to) return
	const next = [...draftKeys.value]
	next.splice(to, 0, next.splice(from, 1)[0])
	draftKeys.value = next
}
let refreshRevision = 0
async function refreshPinned() {
	const revision = ++refreshRevision
	await ensureUiPreferencesLoaded()
	const summaries = await listPlugins()
	if (revision !== refreshRevision || manage.value) return
	const keys = preferences.sidebarLauncherPins ?? [
		...(appSettings.showSkinSelectorInSidebar ? ['builtin:/skins'] : []),
		'builtin:/screenshots',
	]
	const active = [
		...keys,
		...summaries.flatMap((summary) =>
			(summary.pinned_pages ?? []).map((path) => `${summary.id}\n${path}`),
		),
	]
	pinnedKeys.value = [
		...new Set([
			...preferences.sidebarFeatureOrder.filter((key) => active.includes(key)),
			...active,
		]),
	]
}
async function confirmManage() {
	if (saving.value) return
	saving.value = true
	saveError.value = ''
	try {
		const summaries = await listPlugins()
		for (const summary of summaries) {
			const registered = pages.value.filter((page) => page.pluginId === summary.id)
			if (!registered.length) continue
			const paths = [
				...(summary.pinned_pages ?? []).filter(
					(path) => !registered.some((page) => page.path === path),
				),
				...draftPinned.value
					.filter((page) => page.pluginId === summary.id)
					.map((page) => page.path),
			]
			await setPluginPinnedPages(summary.id, paths)
		}
		const visible = new Set(pages.value.map((page) => page.key))
		await setUiPreferences({
			sidebarLauncherPins: draftKeys.value.filter((key) => key.startsWith('builtin:')),
			sidebarFeatureOrder: [
				...draftKeys.value,
				...preferences.sidebarFeatureOrder.filter(
					(key) => !visible.has(key) && !draftKeys.value.includes(key),
				),
			],
		})
		pinnedKeys.value = [...draftKeys.value]
		manage.value = false
	} catch (error) {
		saveError.value = String(error)
	} finally {
		saving.value = false
	}
}
function onKeydown(event: KeyboardEvent) {
	if (event.key !== 'Escape' || !open.value) return
	event.stopPropagation()
	if (manage.value) cancelManage()
	else {
		cancelClose()
		open.value = false
	}
}
function reloadPins() {
	void refreshPinned().catch((error) => {
		saveError.value = String(error)
	})
}
watch(
	() => appSettings.showSkinSelectorInSidebar,
	() => {
		if (preferences.sidebarLauncherPins === null) reloadPins()
	},
)
watch(() => sidebarPages.map((page) => `${page.pluginId}\n${page.path}`).join('|'), reloadPins)
onMounted(() => {
	reloadPins()
	window.addEventListener('keydown', onKeydown, true)
})
onBeforeUnmount(() => {
	cancelClose()
	refreshRevision++
	window.removeEventListener('keydown', onKeydown, true)
})
</script>

<template>
	<button
		v-for="page in pinnedPages"
		:key="page.key"
		v-tooltip.right="page.title"
		class="apps-nav-btn"
		:class="route.path === page.path ? 'apps-nav-btn-active' : 'text-primary'"
		@click="openPage(page)"
	>
		<component :is="page.component" v-if="page.component" class="size-6" />
		<span v-else class="apps-icon" v-html="page.icon || fallbackIcon"></span>
	</button>
	<Tooltip
		class="plugin-apps-tooltip-trigger"
		:delay="0"
		:open="open"
		:exclusive="manage"
		placement="right-start"
		panel-class="plugin-apps-panel"
		interactive
		transition-size
		animate-long-moves
	>
		<button
			ref="triggerEl"
			class="apps-nav-btn text-2xl"
			:class="{ 'apps-nav-btn-open': open }"
			:aria-label="formatMessage(messages.title)"
			:aria-expanded="open"
			@mouseenter="openNow"
			@mouseleave="onLeave"
			@focusin="openNow"
			@focusout="onFocusOut"
			@click="toggle"
		>
			<LayoutGridIcon />
		</button>
		<template #popper>
			<div
				ref="panelEl"
				class="plugin-apps-menu"
				role="region"
				:aria-label="formatMessage(messages.title)"
				@mouseenter="cancelClose"
				@mouseleave="onLeave"
				@focusin="cancelClose"
				@focusout="onFocusOut"
			>
				<div class="apps-header">
					<h2 class="apps-title">{{ formatMessage(messages.title) }}</h2>
					<button v-if="!manage" class="apps-manage-btn" @click="enterManage">
						<SettingsIcon class="size-4" />{{ formatMessage(messages.manage) }}
					</button>
				</div>
				<template v-if="manage">
					<div class="apps-management-cards">
						<section class="apps-management-card">
							<h3 class="apps-card-title">{{ formatMessage(messages.added) }}</h3>
							<DragDropProvider v-if="draftPinned.length" @drag-end="finishDrag">
								<div class="apps-grid">
									<SidebarFeatureTile
										v-for="(page, index) in draftPinned"
										:key="page.key"
										:feature-key="page.key"
										:index="index"
										:disabled="saving"
										:remove-label="formatMessage(messages.remove)"
										:suppress-tooltip="open"
										@remove="toggleDraft(page)"
									>
										<component :is="page.component" v-if="page.component" class="size-7" /><span
											v-else
											class="apps-icon-lg"
											v-html="page.icon || fallbackIcon"
										></span>
										<span class="apps-tile-label">{{ page.title }}</span>
									</SidebarFeatureTile>
								</div>
							</DragDropProvider>
							<p v-else class="apps-empty">{{ formatMessage(messages.noneAdded) }}</p>
						</section>
						<section class="apps-management-card">
							<h3 class="apps-card-title">{{ formatMessage(messages.notAdded) }}</h3>
							<template v-for="(section, index) in unpinnedSections" :key="section.title">
								<hr v-if="index > 0" class="apps-section-divider" />
								<section>
									<h4 class="apps-section-label">{{ section.title }}</h4>
									<div v-if="section.pages.length" class="apps-grid">
										<div v-for="page in section.pages" :key="page.key" class="apps-tile">
											<button
												class="apps-badge"
												type="button"
												:disabled="saving"
												:aria-label="formatMessage(messages.add)"
												:title="formatMessage(messages.add)"
												@click="toggleDraft(page)"
											>
												<PlusIcon />
											</button>
											<component :is="page.component" v-if="page.component" class="size-7" /><span
												v-else
												class="apps-icon-lg"
												v-html="page.icon || fallbackIcon"
											></span>
											<span class="apps-tile-label">{{ page.title }}</span>
										</div>
									</div>
									<p v-else class="apps-empty">{{ formatMessage(messages.allAdded) }}</p>
								</section>
							</template>
						</section>
					</div>
					<p v-if="saveError" role="alert" class="text-red text-sm">{{ saveError }}</p>
					<div class="apps-footer">
						<Button type="outlined" :disabled="saving" @click="cancelManage">{{
							formatMessage(messages.cancel)
						}}</Button
						><Button type="colored" color="brand" :disabled="saving" @click="confirmManage">{{
							formatMessage(messages.confirm)
						}}</Button>
					</div>
				</template>
				<template v-else>
					<div v-if="collapsedPages.length" class="apps-grid">
						<button
							v-for="page in collapsedPages"
							:key="page.key"
							class="apps-tile apps-tile-click"
							@click="openPage(page)"
						>
							<component :is="page.component" v-if="page.component" class="size-7" /><span
								v-else
								class="apps-icon-lg"
								v-html="page.icon || fallbackIcon"
							></span
							><span class="apps-tile-label">{{ page.title }}</span>
						</button>
					</div>
					<p v-else class="apps-empty">{{ formatMessage(messages.allPinned) }}</p>
				</template>
			</div>
		</template>
	</Tooltip>
</template>

<style scoped>
.apps-nav-btn {
	width: 3rem;
	height: 3rem;
	border: none;
	background: transparent;
	border-radius: 9999px;
	display: flex;
	align-items: center;
	justify-content: center;
	cursor: pointer;
	transition:
		background 0.15s,
		color 0.15s;
	color: var(--color-primary);
}
.apps-nav-btn:hover {
	background: var(--color-button-bg);
	color: var(--color-contrast);
}
.apps-nav-btn-active {
	color: var(--color-button-text-selected);
	background: var(--color-button-bg-selected);
}
.apps-nav-btn-open {
	color: var(--color-contrast);
	background: var(--color-button-bg);
}
.apps-icon,
.apps-icon-lg {
	display: inline-flex;
}
.apps-icon :deep(svg) {
	width: 1.5rem;
	height: 1.5rem;
}
.apps-icon-lg :deep(svg) {
	width: 1.75rem;
	height: 1.75rem;
}
.plugin-apps-tooltip-trigger {
	display: flex;
	width: 3rem;
	height: 3rem;
	flex: 0 0 3rem;
}
:global(.v-popper__inner.plugin-apps-panel) {
	position: fixed;
	width: 22rem;
	max-width: calc(100vw - 5rem);
	max-height: calc(100vh - 1rem);
	overflow: visible;
	border: 1px solid var(--color-divider);
	border-radius: 0.75rem !important;
	padding: 1rem !important;
	box-shadow: 0 8px 24px rgba(0, 0, 0, 0.35);
}
.plugin-apps-menu {
	width: 20rem;
	max-width: calc(100vw - 7rem);
	max-height: calc(100vh - 3rem);
	overflow-y: auto;
}
.apps-header {
	display: flex;
	align-items: center;
	justify-content: space-between;
	margin-bottom: 0.75rem;
}
.apps-title {
	font-size: 1.125rem;
	font-weight: 700;
	margin: 0;
	color: var(--color-contrast);
}
.apps-manage-btn {
	display: inline-flex;
	align-items: center;
	gap: 0.25rem;
	border: none;
	background: transparent;
	cursor: pointer;
	color: var(--color-secondary);
	font-size: 0.875rem;
}
.apps-management-cards {
	display: grid;
	gap: 0.75rem;
}
.apps-management-card {
	min-width: 0;
	padding: 0.75rem;
	border-radius: var(--radius-lg);
	background-color: color-mix(in srgb, var(--surface-2-5) 75%, transparent);
}
.apps-card-title {
	margin: 0 0 0.5rem;
	font-size: 0.875rem;
	font-weight: 600;
	color: var(--color-contrast);
}
.apps-section-label {
	margin: 0 0 0.375rem;
	font-size: 0.8125rem;
	font-weight: 500;
	color: var(--color-secondary);
}
.apps-section-divider {
	margin: 0.625rem 0.5rem;
	border: 0;
	border-top: 1px solid var(--color-divider);
}
.apps-grid {
	display: grid;
	grid-template-columns: repeat(4, minmax(0, 1fr));
	gap: 0.5rem;
}
.apps-tile {
	position: relative;
	display: flex;
	flex-direction: column;
	align-items: center;
	justify-content: center;
	gap: 0.375rem;
	padding: 0.625rem 0.25rem;
	border-radius: 0.5rem;
	background: transparent;
	border: none;
	color: var(--color-primary);
	text-align: center;
}
.apps-tile-click {
	cursor: pointer;
}
.apps-tile-click:hover {
	background: var(--color-button-bg);
	color: var(--color-contrast);
}
.apps-tile-label {
	font-size: 0.75rem;
	line-height: 1.1;
	max-width: 100%;
	overflow: hidden;
	text-overflow: ellipsis;
	white-space: nowrap;
}
.apps-badge {
	position: absolute;
	top: 0.125rem;
	right: 0.125rem;
	width: 1.125rem;
	height: 1.125rem;
	border-radius: 9999px;
	border: none;
	display: flex;
	align-items: center;
	justify-content: center;
	cursor: pointer;
	color: #fff;
	background: var(--color-brand);
	padding: 0;
}
.apps-badge svg {
	width: 0.75rem;
	height: 0.75rem;
}
.apps-empty {
	color: var(--color-secondary);
	font-size: 0.8125rem;
	margin: 0.25rem 0 0.5rem;
}
.apps-footer {
	display: flex;
	justify-content: flex-end;
	gap: 0.5rem;
	margin-top: 1rem;
}
</style>
