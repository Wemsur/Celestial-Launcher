import { QueryClient, VueQueryPlugin } from '@tanstack/vue-query'
import { expect, it, vi } from 'vitest'
import { createApp, effectScope, nextTick, ref } from 'vue'

import { type BackgroundPalette, loadBackgroundPalette } from '@/platform/appearance-palette'

import { useBackgroundPalette } from './use-background-palette'

vi.mock('@/platform/appearance-palette', () => ({ loadBackgroundPalette: vi.fn() }))
vi.mock('./store', () => ({
	useAppearance: () => ({ assets: { value: { first: {}, second: {} } } }),
}))

function solid(hex: string, hue: number): BackgroundPalette {
	const color = { hex, hue }
	return { colors: [color], smart: color, dominant: color, vibrant: color }
}

it('shares each local request and ignores late results when the displayed image changes', async () => {
	const client = new QueryClient()
	const app = createApp({}).use(VueQueryPlugin, { queryClient: client })
	const scope = effectScope()
	const current = ref('first')
	const red = solid('#FF0000', 0)
	const blue = solid('#0000FF', 240)
	let finishFirst!: (palette: BackgroundPalette) => void
	const first = new Promise<BackgroundPalette>((resolve) => { finishFirst = resolve })
	vi.mocked(loadBackgroundPalette).mockImplementation((id) => id === 'first' ? first : Promise.resolve(blue))
	try {
		const { runtime, editor } = app.runWithContext(() => scope.run(() => ({
			runtime: useBackgroundPalette(() => current.value),
			editor: useBackgroundPalette(() => 'first'),
		}))!)
		await vi.waitFor(() => expect(loadBackgroundPalette).toHaveBeenCalledTimes(1))
		current.value = 'second'
		await vi.waitFor(() => expect(runtime.palette.value).toEqual(blue))
		finishFirst(red)
		await vi.waitFor(() => expect(editor.palette.value).toEqual(red))
		expect(runtime.palette.value).toEqual(blue)
		current.value = 'missing'
		expect(runtime.palette.value).toBeUndefined()
		await nextTick()
		current.value = 'first'
		await nextTick()
		expect(runtime.palette.value).toEqual(red)
		expect(loadBackgroundPalette).toHaveBeenCalledTimes(2)
	} finally {
		scope.stop()
		client.unmount()
		client.clear()
	}
})
