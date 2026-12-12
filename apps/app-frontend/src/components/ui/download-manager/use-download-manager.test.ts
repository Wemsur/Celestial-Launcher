import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { effectScope, nextTick } from 'vue'

import type { InstallJobSnapshot } from '@/helpers/install'

import { useDownloadManager } from './use-download-manager'

const mocks = vi.hoisted(() => ({
	create: vi.fn(),
	writeText: vi.fn(),
	getDetails: vi.fn(),
	getCachedUrl: vi.fn(),
	setCachedUrl: vi.fn(),
	openExternalUrl: vi.fn(),
	handleError: vi.fn(),
	onJob: undefined as ((job: InstallJobSnapshot) => void) | undefined,
}))

vi.mock('@modrinth/ui', () => ({
	commonMessages: {},
	defineMessages: (messages: unknown) => messages,
	injectNotificationManager: () => ({ handleError: mocks.handleError }),
	useFormatBytes: () => String,
	useVIntl: () => ({ formatMessage: () => '' }),
	injectModrinthClient: () => ({
		paste: {
			pastes_v0: {
				create: mocks.create,
				getUrl: (key: string) => `https://paste.example/${key}`,
			},
		},
	}),
}))
vi.mock('@tauri-apps/api/core', () => ({ convertFileSrc: (path: string) => path }))
vi.mock('@/composables/use-app-settings', () => ({
	useAppSettings: () => ({ alwaysShowCopyDetails: true }),
}))
vi.mock('@/helpers/errors', () => ({ toError: (error: unknown) => error }))
vi.mock('@/helpers/instance', () => ({ get_many: vi.fn().mockResolvedValue([]) }))
vi.mock('@/helpers/install', () => ({
	install_job_cancel: vi.fn(),
	install_job_dismiss: vi.fn(),
	install_job_list: vi.fn().mockResolvedValue([]),
	install_job_pause: vi.fn(),
	install_job_resume: vi.fn(),
	install_job_retry: vi.fn(),
	installJobInstanceId: () => null,
}))
vi.mock('@/platform/app-lib/install/commands', () => ({
	getInstallJobSupportDetails: mocks.getDetails,
	getInstallJobSupportPasteUrl: mocks.getCachedUrl,
	setInstallJobSupportPasteUrl: mocks.setCachedUrl,
}))
vi.mock('@/platform/clipboard', () => ({ writeText: mocks.writeText }))
vi.mock('@/platform/external-links', () => ({ openExternalUrl: mocks.openExternalUrl }))
vi.mock('@/providers/app-events', () => ({
	injectAppEvents: () => ({
		on: (event: string, callback: (job: InstallJobSnapshot) => void) => {
			if (event === 'install_job') mocks.onJob = callback
			return () => {}
		},
	}),
}))
vi.mock('./debug-info-export', async () => {
	const { ref } = await import('vue')
	return { debugInfoExports: ref(new Map()) }
})
vi.mock('./external-file-downloads', async () => {
	const { ref } = await import('vue')
	return { externalFileDownloads: ref(new Map()), getExternalFileDownloadRate: () => null }
})
vi.mock('./shared-instance-publishes', async () => {
	const { ref } = await import('vue')
	return { sharedInstancePublishes: ref(new Map()), getSharedInstancePublishRate: () => null }
})
vi.mock('./use-install-job-display', () => ({
	useInstallJobDisplay: () => ({
		getEffectiveProgress: () => null,
		getTitle: () => 'Synthetic job',
		getText: () => '',
		getProgress: () => 0,
		getProgressLabel: () => '',
		formatRate: () => '',
		formatEta: () => '',
	}),
}))
vi.mock('./download-transfer', () => ({
	createDownloadTransferTracker: () => ({ update() {}, remove() {}, get: () => ({}) }),
}))
vi.mock('./install-job-progress', () => ({
	createInstallJobProgressTracker: () => ({ update() {}, remove() {}, get: () => 0 }),
}))

let scope: ReturnType<typeof effectScope>
let manager: ReturnType<typeof useDownloadManager>

function updateJob(modified = '2026-01-01T00:00:00Z') {
	mocks.onJob?.({
		job_id: 'synthetic-job',
		status: 'failed',
		modified,
	} as InstallJobSnapshot)
}

beforeEach(() => {
	vi.clearAllMocks()
	mocks.create.mockReset().mockResolvedValue({ key: 'synthetic-log' })
	mocks.getDetails.mockReset().mockResolvedValue({ details: 'synthetic details', finished_modified: 1 })
	mocks.getCachedUrl.mockReset().mockResolvedValue(null)
	mocks.setCachedUrl.mockReset().mockResolvedValue(undefined)
	mocks.writeText.mockReset().mockResolvedValue(undefined)
	mocks.openExternalUrl.mockReset().mockResolvedValue(undefined)
	scope = effectScope()
	manager = scope.run(useDownloadManager)!
	updateJob()
})

afterEach(() => scope.stop())

describe('download details copying', () => {
	it('persists the uploaded URL before copying and reuses it after clipboard rejection', async () => {
		mocks.writeText.mockRejectedValueOnce(new Error('synthetic clipboard busy'))
		await manager.copyDetails('synthetic-job')
		expect(mocks.setCachedUrl).toHaveBeenCalledWith(
			'synthetic-job', 'https://paste.example/synthetic-log', 1,
		)
		expect(mocks.setCachedUrl.mock.invocationCallOrder[0]).toBeLessThan(
			mocks.writeText.mock.invocationCallOrder[0],
		)
		expect(manager.attentionJobs.value[0].copied).toBe(false)
		expect(mocks.openExternalUrl).not.toHaveBeenCalled()
		await manager.copyDetails('synthetic-job')
		expect(mocks.create).toHaveBeenCalledTimes(1)
		expect(mocks.writeText).toHaveBeenLastCalledWith('https://paste.example/synthetic-log')
		expect(manager.attentionJobs.value[0].copied).toBe(true)
	})

	it('keeps the in-memory URL when persistence and the first clipboard write both fail', async () => {
		mocks.setCachedUrl.mockRejectedValue(new Error('synthetic persistence unavailable'))
		mocks.writeText.mockRejectedValueOnce(new Error('synthetic clipboard busy'))
		await manager.copyDetails('synthetic-job')
		await manager.copyDetails('synthetic-job')
		expect(mocks.create).toHaveBeenCalledTimes(1)
		expect(mocks.writeText).toHaveBeenCalledTimes(2)
		expect(manager.attentionJobs.value[0].copied).toBe(true)
	})

	it('writes backend-cached links through the native clipboard without uploading', async () => {
		mocks.getCachedUrl.mockResolvedValue('https://paste.example/cached')
		await manager.copyDetails('synthetic-job')
		expect(mocks.writeText).toHaveBeenCalledWith('https://paste.example/cached')
		expect(mocks.create).not.toHaveBeenCalled()
	})

	it('invalidates a URL when the finished detail version changes', async () => {
		await manager.copyDetails('synthetic-job')
		mocks.getDetails.mockResolvedValue({ details: 'synthetic details', finished_modified: 2 })
		updateJob('2026-01-01T00:00:01Z')
		await manager.copyDetails('synthetic-job')
		expect(mocks.create).toHaveBeenCalledTimes(2)
	})

	it('reuses a finished-version URL even when the live application log grows after copying fails', async () => {
		mocks.writeText.mockRejectedValueOnce(new Error('synthetic clipboard busy'))
		await manager.copyDetails('synthetic-job')
		mocks.getDetails.mockResolvedValue({
			details: 'synthetic details with an appended application log', finished_modified: 1,
		})
		await manager.copyDetails('synthetic-job')
		expect(mocks.create).toHaveBeenCalledTimes(1)
		expect(mocks.writeText).toHaveBeenCalledTimes(2)
	})

	it('does not persist unfinished details and invalidates their in-memory URL as they change', async () => {
		mocks.getDetails.mockResolvedValue({ details: 'synthetic running details', finished_modified: null })
		await manager.copyDetails('synthetic-job')
		await manager.copyDetails('synthetic-job')
		expect(mocks.create).toHaveBeenCalledTimes(1)
		expect(mocks.setCachedUrl).not.toHaveBeenCalled()
		mocks.getDetails.mockResolvedValue({ details: 'synthetic progress details', finished_modified: null })
		await manager.copyDetails('synthetic-job')
		expect(mocks.create).toHaveBeenCalledTimes(2)
	})

	it('ignores a concurrent click using the existing action guard', async () => {
		let resolve!: (result: { key: string }) => void
		mocks.create.mockImplementation(() => new Promise((done) => { resolve = done }))
		const first = manager.copyDetails('synthetic-job')
		await manager.copyDetails('synthetic-job')
		await nextTick()
		expect(mocks.create).toHaveBeenCalledTimes(1)
		resolve({ key: 'synthetic-log' })
		await first
	})

	it('copies raw details after upload failure, but only marks a successful clipboard write', async () => {
		mocks.create.mockRejectedValue(new Error('synthetic upload failure'))
		mocks.writeText.mockRejectedValueOnce(new Error('synthetic clipboard failure'))
		await manager.copyDetails('synthetic-job')
		expect(manager.attentionJobs.value[0].copied).toBe(false)
		await manager.copyDetails('synthetic-job')
		expect(mocks.writeText).toHaveBeenCalledWith('synthetic details')
		expect(manager.attentionJobs.value[0].copied).toBe(true)
		expect(mocks.openExternalUrl).not.toHaveBeenCalled()
	})

	it('does not confuse an external-browser error with clipboard failure', async () => {
		mocks.openExternalUrl.mockRejectedValue(new Error('synthetic browser unavailable'))
		await manager.copyDetails('synthetic-job')
		expect(manager.attentionJobs.value[0].copied).toBe(true)
		expect(mocks.create).toHaveBeenCalledTimes(1)
	})
})
