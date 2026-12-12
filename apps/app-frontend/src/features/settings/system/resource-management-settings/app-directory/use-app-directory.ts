import { injectNotificationManager } from '@modrinth/ui'
import { useMutation, useQuery, useQueryClient } from '@tanstack/vue-query'
import { computed, watch } from 'vue'

import {
	appSettingsKeys,
	appSettingsQueryOptions,
	cancel_directory_change,
	get,
	set,
} from '@/helpers/settings'
import { restartApp } from '@/helpers/utils.js'
import { getDefaultAppDirectory, getAppDirectoryStatus } from '@/platform/app-lib/settings/commands'

export function useAppDirectory() {
	const { handleError } = injectNotificationManager()
	const queryClient = useQueryClient()
	const settingsQuery = useQuery(appSettingsQueryOptions())
	const defaultDirQuery = useQuery({
		queryKey: ['app-directory', 'default'],
		networkMode: 'always',
		queryFn: getDefaultAppDirectory,
		staleTime: Infinity,
	})

	watch([settingsQuery.error, defaultDirQuery.error], ([settingsError, defaultDirError]) => {
		const error = settingsError ?? defaultDirError
		if (error) handleError(error)
	})

	const defaultDir = computed(() => defaultDirQuery.data.value ?? null)

	const directoryQuery = useQuery({
		queryKey: ['app-directory', 'status'],
		networkMode: 'always',
		queryFn: getAppDirectoryStatus,
	})
	watch(() => settingsQuery.data.value, () => { void directoryQuery.refetch() })
	const currentDir = computed(() => directoryQuery.data.value?.current ?? null)
	const pendingDir = computed(() => directoryQuery.data.value?.pending ?? null)
	const pendingAdoption = computed(() => directoryQuery.data.value?.adoption ?? false)
	watch(directoryQuery.error, (error) => { if (error) handleError(error) })

	const settingsMutationOptions = {
		networkMode: 'always',
		mutationKey: appSettingsKeys.update,
		scope: { id: 'app-settings' },
		onMutate: () => queryClient.cancelQueries({ queryKey: appSettingsKeys.all }),
		onError: handleError,
		onSettled: async () => {
			await queryClient.invalidateQueries({ queryKey: appSettingsKeys.all })
			await queryClient.invalidateQueries({ queryKey: ['app-directory', 'status'] })
		},
	} as const

	const changeMutation = useMutation({
		...settingsMutationOptions,
		mutationFn: async ({ directory, restartNow }: { directory: string; restartNow: boolean }) => {
			await set({ ...(await get()), custom_dir: directory })
			if (restartNow) await restartApp()
		},
	})

	const cancelMutation = useMutation({
		...settingsMutationOptions,
		mutationFn: () => cancel_directory_change(),
	})

	const busy = computed(() => changeMutation.isPending.value || cancelMutation.isPending.value)

	function changeDirectory(directory: string, restartNow: boolean) {
		changeMutation.mutate({ directory, restartNow })
	}

	function cancelMove() {
		cancelMutation.mutate()
	}

	function restartNow() {
		restartApp().catch(handleError)
	}

	return { currentDir, defaultDir, pendingDir, pendingAdoption, busy, changeDirectory, cancelMove, restartNow }
}
