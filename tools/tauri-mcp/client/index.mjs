import { open, realpath } from 'node:fs/promises'
import path from 'node:path'
import { fileURLToPath } from 'node:url'
import { randomUUID } from 'node:crypto'
import WebSocket from 'ws'
import { McpServer } from '@modelcontextprotocol/sdk/server/mcp.js'
import { StdioServerTransport } from '@modelcontextprotocol/sdk/server/stdio.js'
import { z } from 'zod'

const repoPath = fileURLToPath(new URL('../../../', import.meta.url))
const descriptorPath = path.join(repoPath, '.claude', 'tauri-mcp', 'run.json')
const identity = { host: '127.0.0.1', port: 9323, box: 'Celestial_Automation', identifier: 'CelestialLauncher.Automation' }
const pathKeys = ['settingsDir', 'gameDir', 'backupDir', 'webviewDir']
const uuid = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i

class SafeError extends Error {}
const fail = (message) => { throw new SafeError(message) }
const publicError = (error) => error instanceof SafeError ? error.message : '自动化请求失败；请检查专用沙盒及桥是否就绪。原始错误不输出，以免泄漏凭据。'
const normalize = (value) => path.win32.normalize(value).replace(/[\\/]+$/, '').toLowerCase()
const samePath = (left, right) => typeof left === 'string' && typeof right === 'string' && normalize(left) === normalize(right)

async function readDescriptor() {
	let handle
	let run
	try {
		handle = await open(descriptorPath, 'r')
		const buffer = Buffer.alloc(16385)
		const { bytesRead } = await handle.read(buffer, 0, buffer.length, 0)
		if (bytesRead > 16384) fail('运行描述符过大，拒绝连接。')
		run = JSON.parse(buffer.subarray(0, bytesRead).toString('utf8').replace(/^﻿/, ''))
	} catch (error) {
		if (error instanceof SafeError) throw error
		fail('未找到有效的专用沙盒运行描述符；先用 scripts/start-sandbox-dev.ps1 启动，禁止扫描其它实例。')
	} finally {
		await handle?.close()
	}
	if (!run || Object.entries(identity).some(([key, value]) => run[key] !== value)) fail('描述符的主机、端口、沙盒或应用标识不匹配。')
	if (!uuid.test(run.runId) || typeof run.token !== 'string' || !/^[0-9a-f]{64,256}$/i.test(run.token)) fail('描述符的运行身份或认证令牌无效。')
	if (!Number.isFinite(Date.parse(run.startedAt))) fail('描述符缺少有效启动时间。')
	if (process.platform !== 'win32') fail('此入口仅支持获批的 Windows Sandboxie 专用环境。')
	if (!samePath(run.repoPath, await realpath(repoPath))) fail('运行描述符不属于当前仓库。')
	if (!process.env.APPDATA || !process.env.USERPROFILE) fail('缺少 Windows 用户目录环境，拒绝猜测测试路径。')
	const base = path.win32.join(process.env.APPDATA, 'CelestialLauncher - dev', 'Automation')
	const expected = {
		settingsDir: path.win32.join(base, 'settings'),
		backupDir: path.win32.join(base, 'backups'),
		webviewDir: path.win32.join(base, 'webview'),
		gameDir: path.win32.join(process.env.USERPROFILE, 'Minecraft', 'Modrinth', 'Automation'),
	}
	for (const key of pathKeys) {
		if (!samePath(run[key], expected[key])) fail(`描述符的 ${key} 不在批准的独立测试目录。`)
	}
	return run
}

class Bridge {
	constructor(run) {
		this.run = run
		this.pending = new Map()
		this.socket = new WebSocket('ws://127.0.0.1:9323', {
			headers: { Authorization: `Bearer ${run.token}` },
			handshakeTimeout: 5000,
			followRedirects: false,
			perMessageDeflate: false,
			maxPayload: 16 * 1024 * 1024,
		})
		this.socket.on('message', (bytes) => {
			let message
			try { message = JSON.parse(bytes.toString()) } catch { return }
			const pending = this.pending.get(message?.id)
			if (!pending) return
			this.pending.delete(message.id)
			clearTimeout(pending.timer)
			if (message.success !== true) pending.reject(new SafeError('测试桥或页面拒绝执行请求；原始错误不输出。'))
			else pending.resolve(message.data)
		})
		this.socket.on('close', () => this.rejectAll())
		this.socket.on('error', () => this.rejectAll())
	}
	async connect() {
		await new Promise((resolve, reject) => {
			this.socket.once('open', resolve)
			this.socket.once('error', () => reject(new SafeError('无法连接固定的认证测试桥；不重试其它端口或实例。')))
			this.socket.once('close', () => reject(new SafeError('认证测试桥已关闭连接。')))
		})
	}
	rejectAll() {
		for (const pending of this.pending.values()) {
			clearTimeout(pending.timer)
			pending.reject(new SafeError('测试桥连接已中断；请重新核对沙盒运行状态。'))
		}
		this.pending.clear()
	}
	request(command, args = {}) {
		if (this.socket.readyState !== WebSocket.OPEN) fail('测试桥未连接。')
		const id = randomUUID()
		return new Promise((resolve, reject) => {
			const timer = setTimeout(() => {
				this.pending.delete(id)
				reject(new SafeError('测试桥请求超时；不自动重放可能有副作用的操作。'))
			}, 12000)
			this.pending.set(id, { resolve, reject, timer })
			this.socket.send(JSON.stringify({ id, command, args }), (error) => {
				if (!error) return
				clearTimeout(timer)
				this.pending.delete(id)
				reject(new SafeError('测试桥发送失败；未自动重放。'))
			})
		})
	}
	js(script, windowLabel = 'main') {
		return this.request('execute_js', { script, windowLabel })
	}
	close() {
		this.rejectAll()
		this.socket.terminate()
	}
}

function trustedPage(value) {
	try {
		const url = new URL(value)
		return url.protocol === 'http:' && ['localhost', '127.0.0.1'].includes(url.hostname) && url.port === '8064'
	} catch { return false }
}

async function withSession(operation, windowLabel = 'main') {
	const run = await readDescriptor()
	const bridge = new Bridge(run)
	try {
		await bridge.connect()
		const windows = await bridge.request('list_windows')
		if (!Array.isArray(windows) || !windows.some((window) => window.label === 'main' && trustedPage(window.url))) fail('main 窗口未在专用本地 dev 页面就绪。')
		const rawStatus = await bridge.js("return await window.__TAURI_INTERNALS__.invoke('automation_status');")
		const status = rawStatus && Object.fromEntries(['runId', 'identifier', 'pid', 'box', ...pathKeys].map((key) => [key, rawStatus[key]]))
		if (!status || status.runId !== run.runId || status.identifier !== identity.identifier || status.box !== identity.box || !Number.isSafeInteger(status.pid) || status.pid <= 0) fail('应用 PID、沙盒或运行身份核对失败。')
		for (const key of pathKeys) {
			if (!samePath(status[key], run[key])) fail(`应用 ${key} 与本轮测试描述符不匹配。`)
		}
		if (!windows.some((window) => window.label === windowLabel && trustedPage(window.url))) fail('目标窗口不属于本地测试 dev 页面。')
		const current = await readDescriptor()
		if (current.runId !== run.runId || current.token !== run.token || pathKeys.some((key) => !samePath(current[key], run[key]))) fail('核验期间运行描述符改变，拒绝继续操作。')
		return await operation(bridge, status, windows)
	} finally {
		bridge.close()
	}
}

function textResult(value, token) {
	let text = JSON.stringify(value ?? null, null, 2)
	if (token) text = text.replaceAll(token, '[REDACTED]')
	return { content: [{ type: 'text', text }] }
}

const server = new McpServer({ name: 'celestial-sandbox', version: '0.1.0' })
const windowSchema = { windowLabel: z.string().min(1).max(128).default('main').describe('目标本地测试窗口 label；默认 main') }
function tool(name, description, inputSchema, readOnly, operation) {
	server.registerTool(name, {
		description,
		inputSchema,
		annotations: { readOnlyHint: readOnly, destructiveHint: !readOnly, idempotentHint: readOnly, openWorldHint: !readOnly },
	}, async (args) => {
		try {
			return await withSession(async (bridge, status, windows) => {
				const value = await operation(bridge, args, status, windows)
				if (name === 'sandbox_screenshot') return value
				return textResult(value, bridge.run.token)
			}, args.windowLabel)
		} catch (error) {
			return { isError: true, content: [{ type: 'text', text: publicError(error) }] }
		}
	})
}

tool('sandbox_readiness', '只读核对固定测试桥、运行 UUID、应用 PID、Sandboxie 身份和四个独立数据目录；不启动应用。', {}, true,
	async (_bridge, _args, status, windows) => ({ ready: true, status, windows }))
tool('sandbox_windows', '列出本轮已核验沙盒应用的窗口；不会连接其它应用或扫描端口。', {}, true,
	async (_bridge, _args, _status, windows) => windows)
tool('sandbox_dom_snapshot', '读取测试窗口内可见 DOM 摘要（不是完整无障碍树）；不读取表单值，密码字段排除。输出最多 500 项。', {
	...windowSchema,
	limit: z.number().int().min(1).max(500).default(200),
}, true, (bridge, args) => bridge.js(`return (() => {
	const nodes = Array.from(document.querySelectorAll('body *')).filter(el => {
		const style = getComputedStyle(el);
		return el.getClientRects().length && style.visibility !== 'hidden' && !el.closest('script,style,input[type="password"]');
	});
	return { title: document.title, url: location.href, truncated: nodes.length > ${args.limit}, elements: nodes.slice(0, ${args.limit}).map(el => ({
		tag: el.tagName.toLowerCase(), id: el.id || null, role: el.getAttribute('role'),
		label: el.getAttribute('aria-label'), text: Array.from(el.childNodes).filter(n => n.nodeType === Node.TEXT_NODE).map(n => n.textContent).join(' ').trim().slice(0, 300),
		disabled: Boolean(el.disabled)
	})) };
})();`, args.windowLabel))
tool('sandbox_read_js', '在已核验沙盒页面执行用于检查状态的 JS 并返回 JSON；仅限用户授权的只读检查。JS 本身有强权限，不能保证无副作用，不提供任意原生 Rust 调试。禁止读取真实数据或凭据。', {
	...windowSchema,
	script: z.string().min(1).max(32000).describe('检查脚本；建议显式 return。不得执行业务变更或访问真实数据。'),
}, false, (bridge, args) => bridge.js(args.script, args.windowLabel))
tool('sandbox_click', '点击已核验沙盒页面内的 CSS 目标；可能触发业务副作用，必须先有具体测试授权。', {
	...windowSchema,
	selector: z.string().min(1).max(2000),
}, false, (bridge, args) => bridge.js(`return (() => { const el = document.querySelector(${JSON.stringify(args.selector)}); if (!(el instanceof HTMLElement) || !el.getClientRects().length || el.disabled) throw new Error('目标不可点击'); el.click(); return { clicked: true }; })();`, args.windowLabel))
tool('sandbox_fill', '填充已核验沙盒页面中的 input/textarea/select 并派发 input/change；可能触发业务副作用，不接受密码或文件输入。', {
	...windowSchema,
	selector: z.string().min(1).max(2000),
	value: z.string().max(32000),
}, false, (bridge, args) => bridge.js(`return (() => {
	const el = document.querySelector(${JSON.stringify(args.selector)});
	if (!el || !el.getClientRects().length || el.disabled || el.readOnly) throw new Error('目标不可填充');
	let prototype;
	if (el instanceof HTMLInputElement && !['password', 'file', 'checkbox', 'radio', 'button', 'submit', 'reset', 'image', 'hidden'].includes(el.type)) prototype = HTMLInputElement.prototype;
	else if (el instanceof HTMLTextAreaElement) prototype = HTMLTextAreaElement.prototype;
	else if (el instanceof HTMLSelectElement) prototype = HTMLSelectElement.prototype;
	else throw new Error('不支持此输入类型');
	const setter = Object.getOwnPropertyDescriptor(prototype, 'value').set;
	setter.call(el, ${JSON.stringify(args.value)});
	el.dispatchEvent(new Event('input', { bubbles: true })); el.dispatchEvent(new Event('change', { bubbles: true }));
	return { filled: true };
})();`, args.windowLabel))
tool('sandbox_screenshot', '使用上游 native screenshot 协议截取已核验测试窗口，返回 PNG；不得向外部发送截图中的私密信息。', {
	...windowSchema,
	maxWidth: z.number().int().min(200).max(2400).default(1440),
}, true, async (bridge, args) => {
	const image = await bridge.request('capture_native_screenshot', { windowLabel: args.windowLabel, format: 'png', maxWidth: args.maxWidth })
	const dataUrl = image?.dataUrl
	if (typeof dataUrl !== 'string' || !/^data:image\/png;base64,[A-Za-z0-9+/=]+$/.test(dataUrl)) fail('测试桥未返回预期 PNG 数据。')
	return { content: [{ type: 'image', mimeType: 'image/png', data: dataUrl.substring(dataUrl.indexOf(',') + 1) }] }
})
tool('sandbox_console_logs', '读取桥在本轮页面内捕获的 console 日志（不是任意 Rust/系统日志）；可能含私密数据，禁止对外发送。', {
	...windowSchema,
	limit: z.number().int().min(1).max(200).default(50),
}, true, (bridge, args) => bridge.js(`return (window.__MCP_CONSOLE_LOGS__ || []).slice(-${args.limit});`, args.windowLabel))

if (process.argv.slice(2).length && !(process.argv.length === 3 && process.argv[2] === '--handshake')) {
	process.stderr.write('仅支持无参数的 MCP stdio 模式或 --handshake。\n')
	process.exitCode = 1
} else if (process.argv[2] === '--handshake') {
	try {
		const result = await withSession(async (bridge, status, windows) => textResult({ ready: true, status, windows }, bridge.run.token))
		process.stdout.write(result.content[0].text + '\n')
	} catch (error) {
		process.stderr.write(publicError(error) + '\n')
		process.exitCode = 1
	}
} else {
	try {
		await server.connect(new StdioServerTransport())
	} catch (error) {
		process.stderr.write(publicError(error) + '\n')
		process.exitCode = 1
	}
}
