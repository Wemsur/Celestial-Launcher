import { isAutomation } from '@/platform/automation'

/** Native policy is authoritative; an unavailable policy never enables updates. */
export async function canRunSelfUpdates(): Promise<boolean> {
	try {
		return !(await isAutomation())
	} catch (error) {
		console.warn('[updater] Native update policy unavailable; skipping self-update', error)
		return false
	}
}
