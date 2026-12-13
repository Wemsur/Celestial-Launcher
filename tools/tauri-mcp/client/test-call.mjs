import { Client } from '@modelcontextprotocol/sdk/client/index.js'
import { StdioClientTransport } from '@modelcontextprotocol/sdk/client/stdio.js'
import { fileURLToPath } from 'node:url'

const client = new Client({ name: 'sandbox-first-round', version: '0.1.0' })
try {
	await client.connect(new StdioClientTransport({ command: process.execPath, args: [fileURLToPath(new URL('./index.mjs', import.meta.url))] }))
	const result = await client.callTool({ name: process.argv[2], arguments: JSON.parse(process.argv[3] || '{}') })
	console.log(JSON.stringify(result, null, 2))
} finally {
	await client.close()
}
