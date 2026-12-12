import { injectModrinthClient } from '@modrinth/ui'

export function useUploadPaste() {
	const client = injectModrinthClient()

	return async function uploadPaste(content: string): Promise<string | null> {
		try {
			const { key } = await client.paste.pastes_v0.create(content, 'log')
			return client.paste.pastes_v0.getUrl(key)
		} catch (error) {
			console.error('Failed to upload to paste.modrinth.com, copying raw text instead', error)
			return null
		}
	}
}

export function useCopyAsPaste(writeText: (text: string) => Promise<void>) {
	const uploadPaste = useUploadPaste()
	let cached: { content: string; url: string } | undefined

	return async function copyAsPaste(content: string): Promise<string | null> {
		const url = cached?.content === content ? cached.url : await uploadPaste(content)
		cached = url ? { content, url } : undefined
		await writeText(url ?? content)
		return url
	}
}
