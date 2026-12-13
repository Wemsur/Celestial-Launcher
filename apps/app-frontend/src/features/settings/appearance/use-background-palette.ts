import { queryOptions, useQuery } from '@tanstack/vue-query'
import { computed } from 'vue'

import { loadBackgroundPalette } from '@/platform/appearance-palette'

import { useAppearance } from './store'

export function backgroundPaletteOptions(id: string) {
	return queryOptions({
		queryKey: ['appearance', 'palette', id] as const,
		queryFn: async () => ({ id, palette: await loadBackgroundPalette(id) }),
		networkMode: 'always',
		staleTime: Infinity,
		retry: false,
		enabled: !!id,
	})
}

export function useBackgroundPalette(mediaId: () => string | null | undefined) {
	const { assets } = useAppearance()
	const id = computed(() => {
		const value = mediaId()
		return value && assets.value[value] ? value : ''
	})
	const query = useQuery(computed(() => backgroundPaletteOptions(id.value)))
	const palette = computed(() => {
		const result = query.data.value
		return result?.id === id.value ? result.palette : undefined
	})
	return { palette, loading: query.isFetching, failed: query.isError, retry: query.refetch }
}
