import { onScopeDispose, reactive, watch } from 'vue'

import { defineMessages, useVIntl } from '#ui/composables/i18n'

import { createContext } from '../../../providers'
import {
	injectLibraryManagement,
	type LibraryFormat,
	type LibraryProbeResult,
} from '../../../providers/library-management'

export const addLibraryMessages = defineMessages({
	chooseFormatTitle: {
		id: 'library-modal.format.title',
		defaultMessage: 'What kind of library is this?',
	},
	detailsTitle: {
		id: 'library-modal.details.title',
		defaultMessage: 'Add a library',
	},
	modrinthFormatTitle: {
		id: 'library-modal.format.modrinth.title',
		defaultMessage: 'Modrinth format',
	},
	modrinthFormatDescription: {
		id: 'library-modal.format.modrinth.description',
		defaultMessage:
			'实例位于所选版本库的直接子目录中，并具有 Celestial Launcher 的 instance.json。官方 Modrinth App 数据目录请使用全部实例预览与原地接入。',
	},
	minecraftFormatTitle: {
		id: 'library-modal.format.minecraft.title',
		defaultMessage: '.minecraft format',
	},
	minecraftFormatDescription: {
		id: 'library-modal.format.minecraft.description',
		defaultMessage:
			'Versions live in a versions folder, as in a .minecraft directory. Works with PCL, HMCL, Baka XL and most other launchers.',
	},
	nameLabel: {
		id: 'library-modal.details.name.label',
		defaultMessage: 'Library name (optional)',
	},
	namePlaceholder: {
		id: 'library-modal.details.name.placeholder',
		defaultMessage: 'Uses the folder name when left empty',
	},
	pathLabel: {
		id: 'library-modal.details.path.label',
		defaultMessage: 'Library folder',
	},
	pathPlaceholder: {
		id: 'library-modal.details.path.placeholder',
		defaultMessage: 'Choose a folder or type a path',
	},
	browse: {
		id: 'library-modal.details.browse',
		defaultMessage: 'Browse for a folder',
	},
	formatLabel: {
		id: 'library-modal.details.format',
		defaultMessage: 'Format',
	},
	addButton: {
		id: 'library-modal.action.add',
		defaultMessage: 'Add / Create',
	},
	back: {
		id: 'library-modal.action.back',
		defaultMessage: 'Back',
	},
})

export interface AddLibraryContextValue {
	formatMessage: ReturnType<typeof useVIntl>['formatMessage']
	messages: typeof addLibraryMessages
	format: LibraryFormat | null
	name: string
	path: string
	submitting: boolean
	inspecting: boolean
	inspection: LibraryProbeResult | null
	inspectionError: string | null
	allowUnknown: boolean
	readonly canSubmit: boolean
	/** Moves to the next stage; the format choice is the only thing that needs it. */
	advance: () => void
	browse: () => Promise<void>
	addLibrary: () => Promise<string>
	reset: () => void
}

export const [injectAddLibraryContext, provideAddLibraryContext] =
	createContext<AddLibraryContextValue>('AddLibraryModal')

/**
 * The add-library dialog's state, shared by its two stages.
 *
 * A plain reactive object rather than a bag of refs: `MultiStageModal` renders
 * each stage with no props at all, so both stages reach the same four fields
 * through injection — the same way the creation flow's stages do.
 */
export function createAddLibraryContext(advance: () => void): AddLibraryContextValue {
	const { formatMessage } = useVIntl()
	const libraryManagement = injectLibraryManagement()

	let requestId = 0
	let debounce: ReturnType<typeof setTimeout> | undefined
	function invalidate() {
		requestId++
		clearTimeout(debounce)
		debounce = undefined
	}

	const ctx = reactive({
		formatMessage,
		messages: addLibraryMessages,
		format: null as LibraryFormat | null,
		name: '',
		path: '',
		submitting: false,
		inspecting: false,
		inspection: null as LibraryProbeResult | null,
		inspectionError: null as string | null,
		allowUnknown: false,
		get canSubmit(): boolean {
			if (!this.format || !this.path.trim() || this.submitting || this.inspecting || this.inspectionError) return false
			return this.inspection?.kind === 'empty' || this.inspection?.kind === 'existing' ||
				(this.inspection?.kind === 'nonempty_unknown' && this.allowUnknown)
		},
		advance,
		async browse() {
			if (this.submitting) return
			const current = requestId
			const chosen = await libraryManagement.pickFolder()
			if (chosen && current === requestId && !this.submitting) this.path = chosen
		},
		async addLibrary(): Promise<string> {
			if (!this.format) {
				throw new Error('A library format has to be chosen first.')
			}
			const trimmedPath = this.path.trim()
			await libraryManagement.addLibrary({
				path: trimmedPath,
				format: this.format,
				name: this.name.trim(),
				allowUnknown: this.inspection?.kind === 'nonempty_unknown' && this.allowUnknown,
			})
			return this.inspection?.canonicalPath ?? trimmedPath
		},
		reset() {
			invalidate()
			this.format = null
			this.name = ''
			this.path = ''
			this.submitting = false
			this.inspecting = false
			this.inspection = null
			this.inspectionError = null
			this.allowUnknown = false
		},
	}) as AddLibraryContextValue

	watch(() => [ctx.path, ctx.format] as const, ([path, format]) => {
		invalidate()
		ctx.inspection = null
		ctx.inspectionError = null
		ctx.allowUnknown = false
		ctx.inspecting = !!path.trim() && !!format
		if (!path.trim() || !format) return
		const current = requestId
		debounce = setTimeout(async () => {
			try {
				const result = await libraryManagement.inspectLibrary(path.trim(), format)
				if (current === requestId) ctx.inspection = result
			} catch (error) {
				if (current === requestId) ctx.inspectionError = error instanceof Error ? error.message : String(error)
			} finally {
				if (current === requestId) ctx.inspecting = false
			}
		}, 350)
	}, { flush: 'sync' })
	onScopeDispose(invalidate)
	return ctx
}
