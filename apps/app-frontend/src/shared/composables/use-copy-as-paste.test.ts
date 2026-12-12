import { beforeEach, describe, expect, it, vi } from 'vitest'

import { useCopyAsPaste, useUploadPaste } from './use-copy-as-paste'

const { create } = vi.hoisted(() => ({ create: vi.fn() }))

vi.mock('@modrinth/ui', () => ({
	injectModrinthClient: () => ({
		paste: {
			pastes_v0: {
				create,
				getUrl: (key: string) => `https://paste.example/${key}`,
			},
		},
	}),
}))

beforeEach(() => {
	vi.resetAllMocks()
	create.mockResolvedValue({ key: 'synthetic-log' })
})

describe('paste upload and copying', () => {
	it('uploads without writing to the clipboard', async () => {
		const upload = useUploadPaste()
		expect(await upload('synthetic details')).toBe('https://paste.example/synthetic-log')
		expect(create).toHaveBeenCalledWith('synthetic details', 'log')
	})

	it('uses the supplied native writer and returns the uploaded URL', async () => {
		const writeText = vi.fn().mockResolvedValue(undefined)
		const copy = useCopyAsPaste(writeText)
		expect(await copy('synthetic details')).toBe('https://paste.example/synthetic-log')
		expect(writeText).toHaveBeenCalledWith('https://paste.example/synthetic-log')
	})

	it('retains the uploaded URL when copying fails, but invalidates it for new content', async () => {
		const writeText = vi.fn().mockRejectedValueOnce(new Error('synthetic clipboard busy'))
		const copy = useCopyAsPaste(writeText)
		await expect(copy('synthetic details')).rejects.toThrow('synthetic clipboard busy')
		await copy('synthetic details')
		expect(create).toHaveBeenCalledTimes(1)
		await copy('different synthetic details')
		expect(create).toHaveBeenCalledTimes(2)
	})

	it('copies the original text when upload fails and does not mask a copy failure', async () => {
		create.mockRejectedValue(new Error('synthetic upload failure'))
		const writeText = vi.fn().mockResolvedValue(undefined)
		const copy = useCopyAsPaste(writeText)
		expect(await copy('synthetic raw details')).toBeNull()
		expect(writeText).toHaveBeenCalledWith('synthetic raw details')
		writeText.mockRejectedValue(new Error('synthetic clipboard failure'))
		await expect(copy('synthetic raw details')).rejects.toThrow('synthetic clipboard failure')
	})
})
