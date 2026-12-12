import { provideLibraryManagement } from '@modrinth/ui'
import { open } from '@tauri-apps/plugin-dialog'

import { library_add, library_list, library_probe } from '@/helpers/library'

/**
 * The launcher's side of the add-library dialog: the dialog itself lives in
 * `@modrinth/ui`, and this is the only thing it needs from the app.
 *
 * Registering a library already emits `library_changed`, which the home page
 * and the creation modal both listen for, so nothing here has to tell them.
 */
export function setupLibraryManagementProvider(openModrinthImport: (path: string) => Promise<void>) {
	provideLibraryManagement({
		inspectLibrary: library_probe,
		openModrinthImport,
		async addLibrary({ path, format, name, allowUnknown }) {
			await library_add(path, format, name || undefined, allowUnknown)
		},
		async pickFolder() {
			const result = await open({ directory: true, multiple: false })
			return typeof result === 'string' ? result : null
		},
		async libraries() {
			const config = await library_list()
			return (config.libraries ?? []).map((library) => {
				const format = String(library.type).toLowerCase()
				if (format !== 'minecraft' && format !== 'modrinth') {
					throw new Error('版本库格式无法识别，请检查版本库配置。')
				}
				return { path: library.path, name: library.name, format }
			})
		},
	})
}
