import { check_for_import, get_import_banner_setting } from '@/platform/modrinth-import'

/** A failed source check is not evidence that there is an importable source. */
export async function showModrinthImportSuggestion(show: () => void): Promise<void> {
	try {
		const result = await check_for_import()
		if (result.should_show && !(await get_import_banner_setting())) show()
	} catch {
		// The selective import flow remains available manually; do not infer a source from an empty library.
	}
}
