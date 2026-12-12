import { invoke } from '@tauri-apps/api/core'

export async function writeText(text: string): Promise<void> {
	try {
		await invoke('plugin:clipboard-manager|write_text', { text })
	} catch (error) {
		throw Object.assign(new Error('复制失败，请重试'), { cause: error })
	}
}
