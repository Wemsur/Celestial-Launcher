<template>
	<div class="flex flex-col gap-4">
		<div class="flex flex-col gap-1">
			<h2 class="m-0 text-lg font-semibold text-contrast">
				{{ formatMessage(messages.nameLabel) }}
			</h2>
			<Input
				v-model="ctx.name"
				:disabled="ctx.submitting"
				:placeholder="formatMessage(messages.namePlaceholder)"
				type="text"
				wrapper-class="w-full"
			/>
		</div>

		<h2 class="m-0 text-lg font-semibold text-contrast">
			{{ formatMessage(messages.pathLabel) }}
		</h2>
		<Input
			v-model="ctx.path"
			:disabled="ctx.submitting"
			:placeholder="formatMessage(messages.pathPlaceholder)"
			:icon="BoxIcon"
			type="text"
			wrapper-class="w-full"
		>
			<template #right>
				<Button
					v-tooltip="formatMessage(messages.browse)"
					type="quiet"
					:aria-label="formatMessage(messages.browse)"
					:disabled="ctx.submitting"
					class="ml-1.5"
					@click="ctx.browse()"
				>
					<FolderSearchIcon aria-hidden="true" />
				</Button>
			</template>
		</Input>

		<!-- The format was chosen on the previous stage; showing it again is what
		     lets the user notice a wrong pick without walking back to check. -->
		<div v-if="ctx.format" class="flex flex-col gap-1">
			<span class="text-sm font-medium text-primary">{{ formatMessage(messages.formatLabel) }}</span>
			<span class="text-sm text-secondary">
				{{
					formatMessage(
						ctx.format === 'minecraft'
							? messages.minecraftFormatTitle
							: messages.modrinthFormatTitle,
					)
				}}
			</span>
		</div>
		<div aria-live="polite" class="flex flex-col gap-2 text-sm">
			<p v-if="ctx.inspecting" class="m-0 text-secondary">正在检测目录…</p>
			<p v-else-if="ctx.inspectionError" class="m-0 text-red">检测失败：{{ ctx.inspectionError }}</p>
			<template v-else-if="ctx.inspection">
				<p v-if="ctx.inspection.kind === 'existing'" class="m-0 text-[#22c55e]">识别库中存在到 {{ ctx.inspection.validCount }} 个已有版本</p>
				<p v-if="ctx.inspection.invalidCount > 0" class="m-0 text-secondary">另有 {{ ctx.inspection.invalidCount }} 个目录未计入有效版本数量；检测不保证资源完整或可启动。</p>
				<p v-if="ctx.inspection.kind === 'empty'" class="m-0 text-secondary">空文件夹，将作为新建版本库</p>
				<template v-if="ctx.inspection.kind === 'nonempty_unknown'">
					<p class="m-0 text-red">非空文件夹，未识别到有效版本。如为已有版本库，请检查所选位置及目录结构：</p>
					<pre class="m-0 whitespace-pre-wrap rounded-xl bg-surface-3 p-3">{{ ctx.format === 'minecraft' ? '版本库（所填入）\n└─ versions\n   └─ 游戏实例\n      └─ 版本描述 JSON' : '版本库（所填入）\n└─ 游戏实例（直接子目录）\n   └─ instance.json（Celestial Launcher 格式）' }}</pre>
					<Checkbox v-model="ctx.allowUnknown" :disabled="ctx.submitting" label="仍作为新版本库添加" />
				</template>
				<p v-if="ctx.inspection.kind === 'modrinth_data'" class="m-0 text-secondary">这是官方 Modrinth App 数据目录，不能直接注册为版本库。请先确认来源并预览全部实例，再原地接入。</p>
				<p v-if="ctx.inspection.message && !['empty', 'existing'].includes(ctx.inspection.kind)" class="m-0" :class="['wrong_level', 'inaccessible'].includes(ctx.inspection.kind) ? 'text-red' : 'text-secondary'">{{ ctx.inspection.message }}</p>
				<p v-if="ctx.inspection.kind === 'wrong_level' && !ctx.inspection.message" class="m-0 text-red">所选目录层级不正确，请选择版本库根目录。</p>
				<p v-if="ctx.inspection.kind === 'inaccessible' && !ctx.inspection.message" class="m-0 text-red">目录不存在、不可读取或不是文件夹，请重新选择。</p>
				<p v-if="ctx.inspection.suggestedPath" class="m-0 break-all text-secondary">建议位置：{{ ctx.inspection.suggestedPath }}（请自行确认后修改路径）</p>
			</template>
		</div>
	</div>
</template>

<script setup lang="ts">
import { BoxIcon, FolderSearchIcon } from '@modrinth/assets'

import { useVIntl } from '#ui/composables/i18n'

import Checkbox from '../../base/Checkbox.vue'
import { Button } from '../../base/buttons'
import Input from '../../base/inputs/Input.vue'
import { addLibraryMessages, injectAddLibraryContext } from './add-library-context'

const ctx = injectAddLibraryContext()
const { formatMessage } = useVIntl()
const messages = addLibraryMessages
</script>
