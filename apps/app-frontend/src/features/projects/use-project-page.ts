import type { Labrinth } from '@modrinth/api-client'
import { useQuery } from '@tanstack/vue-query'
import { computed, onMounted, onScopeDispose, ref, watch } from 'vue'

import {
	get_organization,
	get_project,
	get_project_v3,
	get_team,
	get_version_many,
} from '@/helpers/cache.js'
import { get as getInstance, get_projects as getInstanceProjects } from '@/helpers/instance'
import { get_game_versions, get_loaders } from '@/helpers/tags'

interface ProjectPageRequest {
	projectId: string
	instanceId: string | null
	contextKey: string
	active: boolean
}

async function fetchProjectPage(request: ProjectPageRequest, checkActive: () => void) {
	checkActive()

	const [project, projectV3, loaders, gameVersions] = await Promise.all([
		get_project(request.projectId, 'must_revalidate') as Promise<Labrinth.Projects.v2.Project>,
		get_project_v3(request.projectId, 'must_revalidate') as Promise<Labrinth.Projects.v3.Project>,
		get_loaders() as Promise<Labrinth.Tags.v2.Loader[]>,
		get_game_versions() as Promise<Labrinth.Tags.v2.GameVersion[]>,
	])
	checkActive()
	if (!project || !projectV3 || !Array.isArray(loaders) || !Array.isArray(gameVersions)) {
		throw new Error('Error loading project')
	}

	const [versions, members, organization, instance, instanceProjects] = await Promise.all([
		get_version_many(project.versions, 'must_revalidate') as Promise<Labrinth.Versions.v2.Version[]>,
		get_team(project.team) as Promise<Labrinth.Projects.v3.TeamMember[]>,
		project.organization
			? (get_organization(project.organization) as Promise<Labrinth.Organizations.v3.Organization>)
			: null,
		request.instanceId ? getInstance(request.instanceId) : null,
		request.instanceId ? getInstanceProjects(request.instanceId) : null,
	])
	checkActive()
	if (
		!Array.isArray(versions) ||
		!Array.isArray(members) ||
		(project.organization && !organization) ||
		(request.instanceId && (!instance || !instanceProjects))
	) {
		throw new Error('Error loading project')
	}

	return {
		requestKey: JSON.stringify([request.projectId, request.instanceId, request.contextKey]),
		project,
		projectV3,
		loaders,
		gameVersions,
		versions: [...versions].sort(
			(a, b) => Date.parse(b.date_published) - Date.parse(a.date_published),
		),
		members,
		organization,
		instance,
		instanceProjects,
	}
}

/** Keeps the project and its install target unavailable until the whole request is ready. */
export function useProjectPage(options: {
	request: () => ProjectPageRequest
	initializeContext: () => Promise<void>
}) {
	const mounted = ref(false)
	let disposed = false
	let revision = 0
	let contextInitialization = Promise.resolve()
	const request = computed(options.request)
	const requestKey = computed(() =>
		JSON.stringify([request.value.projectId, request.value.instanceId, request.value.contextKey]),
	)

	onMounted(() => {
		mounted.value = true
	})
	onScopeDispose(() => {
		disposed = true
		revision++
	})
	watch([requestKey, () => request.value.active], () => revision++, { flush: 'sync' })

	const query = useQuery(
		computed(() => {
			const currentRequest = request.value
			return {
				queryKey: ['projects', 'page', requestKey.value],
				enabled: mounted.value && currentRequest.active && !!currentRequest.projectId,
				queryFn: async ({ signal }: { signal: AbortSignal }) => {
					const currentRevision = revision
					const currentKey = JSON.stringify([
						currentRequest.projectId,
						currentRequest.instanceId,
						currentRequest.contextKey,
					])
					function checkActive() {
						if (
							disposed ||
							signal.aborted ||
							!request.value.active ||
							currentRevision !== revision ||
							currentKey !== requestKey.value
						) {
							throw new DOMException('', 'AbortError')
						}
					}

					contextInitialization = contextInitialization.catch(() => {}).then(async () => {
						checkActive()
						await options.initializeContext()
					})
					await contextInitialization
					checkActive()
					return fetchProjectPage(currentRequest, checkActive)
				},
				staleTime: 0,
				gcTime: 0,
				retry: false,
				refetchOnWindowFocus: false,
				refetchOnReconnect: false,
			}
		}),
	)

	const ready = computed(
		() =>
			!disposed &&
			mounted.value &&
			request.value.active &&
			query.isSuccess.value &&
			query.data.value?.requestKey === requestKey.value,
	)
	const result = computed(() => (ready.value ? query.data.value : undefined))
	const failed = computed(
		() => query.isError.value && !query.isFetching.value && query.data.value === undefined,
	)

	function captureRequest() {
		const currentRevision = revision
		const currentKey = requestKey.value
		return () =>
			!disposed &&
			ready.value &&
			currentRevision === revision &&
			currentKey === requestKey.value
	}

	function retry() {
		if (disposed || !request.value.active || query.isFetching.value) return
		revision++
		void query.refetch()
	}

	return { result, ready, failed, retry, captureRequest }
}
