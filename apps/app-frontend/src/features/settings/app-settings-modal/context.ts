import { createContext } from '@modrinth/ui'
import type { Component } from 'vue'

import type { UnsavedChangesController } from '@/shared/unsaved-changes/types'

export interface AppSettingsModalContext {
	close: () => boolean
	openSubpage: (page: {
		header: string
		width?: string
		backLabel?: string
		content: Component
	}) => void
	registerUnsavedChangesController: (controller: UnsavedChangesController | null) => void
}

export const [injectAppSettingsModal, provideAppSettingsModal] =
	createContext<AppSettingsModalContext>('AppSettingsModal', 'appSettingsModal')
