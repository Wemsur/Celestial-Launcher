import type { AbstractModrinthClient, IconConfig } from '@modrinth/api-client'
import type { AbstractPopupNotificationManager, AbstractWebNotificationManager } from '@modrinth/ui'

import { setupInstanceActionsProvider } from '@/features/instances/instance-actions/context'
import { setupSharedInstanceActionsProvider } from '@/features/library/shared-instances/actions-context'

import type { AppEvents } from './app-events'
import { setupOnboardingChecklistProvider } from './onboarding-checklist'
import { setupCreationModal } from './setup/creation-modal'
import { setupFileDropProvider } from './setup/file-drop'
import { setupFilePickerProvider } from './setup/file-picker'
import { setupImageViewerEditorProvider } from './setup/image-viewer-editor'
import { setupInstanceImportProvider } from './setup/instance-import'
import { setupLibraryManagementProvider } from './setup/library-management'
import { setupTagsProvider } from './setup/tags'
import { setupUserCountryProvider } from './setup/user-country'

export function setupProviders(
	client: AbstractModrinthClient,
	notificationManager: AbstractWebNotificationManager,
	_popupNotificationManager: AbstractPopupNotificationManager,
	appEvents: AppEvents,
	getGeneratedIconConfig?: (iconPath: string) => IconConfig | null,
) {
	setupUserCountryProvider(client)
	const tags = setupTagsProvider(notificationManager)
	setupFileDropProvider()
	setupFilePickerProvider()
	setupImageViewerEditorProvider()
	setupInstanceImportProvider(notificationManager)
	const creationModal = setupCreationModal(notificationManager, getGeneratedIconConfig, appEvents)
	setupLibraryManagementProvider(creationModal.openModrinthImport)
	const onboardingChecklist = setupOnboardingChecklistProvider(appEvents)
	setupInstanceActionsProvider()
	setupSharedInstanceActionsProvider()

	return {
		...creationModal,
		onboardingChecklist,
		tags,
	}
}
