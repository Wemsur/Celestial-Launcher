import { invoke } from '@tauri-apps/api/core'

export function isAutomation(): Promise<boolean> {
	return invoke<boolean>('is_automation')
}
