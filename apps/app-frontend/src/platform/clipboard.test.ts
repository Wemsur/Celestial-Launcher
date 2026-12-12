import { beforeEach, expect, it, vi } from 'vitest'

import { writeText } from './clipboard'

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }))

vi.mock('@tauri-apps/api/core', () => ({ invoke }))

beforeEach(() => vi.resetAllMocks())

it('writes text using the official native command without reading the clipboard', async () => {
	invoke.mockResolvedValue(undefined)
	await writeText('synthetic clipboard text')
	expect(invoke).toHaveBeenCalledTimes(1)
	expect(invoke).toHaveBeenCalledWith('plugin:clipboard-manager|write_text', {
		text: 'synthetic clipboard text',
	})
})

it('rejects a native write failure instead of reporting success', async () => {
	invoke.mockRejectedValue('synthetic clipboard busy')
	await expect(writeText('synthetic text')).rejects.toThrow('复制失败，请重试')
})
