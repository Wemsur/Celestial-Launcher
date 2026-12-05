<script setup lang="ts" generic="T extends string">
import { MoonIcon, RadioButtonCheckedIcon, RadioButtonIcon, SunIcon } from '@modrinth/assets'
import { computed } from 'vue'

import { defineMessages, useVIntl } from '#ui/composables/i18n'

const { formatMessage } = useVIntl()

const { ariaLabel, modelValue, themeOptions, systemThemeColor, preferredDarkTheme } = defineProps<{
	ariaLabel: string
	modelValue: T
	themeOptions: readonly T[]
	systemThemeColor: T
	preferredDarkTheme: T
}>()

const visibleThemeOptions = computed(() =>
	themeOptions.filter((option) => !['light', 'dark'].includes(option)),
)

const emit = defineEmits<{
	'update:modelValue': [theme: T]
}>()

const themeLabels = defineMessages({
	system: {
		id: 'settings.display.theme.system',
		defaultMessage: 'Sync with system',
	},
	light: {
		id: 'settings.display.theme.light',
		defaultMessage: 'Light',
	},
	dark: {
		id: 'settings.display.theme.dark',
		defaultMessage: 'Dark',
	},
	oled: {
		id: 'settings.display.theme.oled',
		defaultMessage: 'OLED',
	},
	retro: {
		id: 'settings.display.theme.retro',
		defaultMessage: 'Retro',
	},
    elegant: {
        id: 'settings.display.theme.elegant',
        defaultMessage: 'Elegant',
    },
	antiquedark: {
		id: 'settings.display.theme.antiquedark',
		defaultMessage: 'AntiqueDark',
	},
    customdark: {
        id: 'settings.display.theme.customdark',
        defaultMessage: 'Customdark',
    },
    customlight: {
        id: 'settings.display.theme.customlight',
        defaultMessage: 'Customlight',
    },
})

const themeTooltips = defineMessages({
	preferredLight: {
		id: 'settings.display.theme.preferred-light-theme',
		defaultMessage: 'Preferred light theme',
	},
	preferredDark: {
		id: 'settings.display.theme.preferred-dark-theme',
		defaultMessage: 'Preferred dark theme',
	},
})

function formatTheme(theme: T): string {
	const message = themeLabels[theme as keyof typeof themeLabels]
	return message ? formatMessage(message) : theme
}

function formatTooltip(key: keyof typeof themeTooltips): string {
	return formatMessage(themeTooltips[key])
}

function getPreviewClass(option: T): string {
	const base = option === 'system' ? systemThemeColor : option
	return base.endsWith('-mode') ? base : `${base}-mode`
}
</script>

<template>
	<div class="theme-options" role="group" :aria-label="ariaLabel">
		<button
			v-for="option in visibleThemeOptions"
			:key="option"
			type="button"
			class="preview-radio button-base"
			:class="{ selected: modelValue === option }"
			:aria-pressed="modelValue === option"
			@click="emit('update:modelValue', option)"
		>
			<div class="preview" :class="getPreviewClass(option)" aria-hidden="true">
				<div class="example-card rounded-lg border border-solid border-surface-4 bg-surface-3">
					<div class="example-icon"></div>
					<div class="example-text-1"></div>
					<div class="example-text-2"></div>
				</div>
			</div>
			<div class="label">
				<RadioButtonCheckedIcon
					v-if="modelValue === option"
					class="radio shrink-0"
					aria-hidden="true"
				/>
				<RadioButtonIcon v-else class="radio shrink-0" aria-hidden="true" />
				{{ formatTheme(option) }}
				<SunIcon
					v-if="'customlight' === option"
					v-tooltip="formatTooltip('preferredLight')"
					class="theme-icon shrink-0"
					aria-hidden="true"
				/>
				<MoonIcon
					v-else-if="'customdark' === option"
					v-tooltip="formatTooltip('preferredDark')"
					class="theme-icon shrink-0"
					aria-hidden="true"
				/>
                <span
                    v-if="'customlight' === option"
                    class="rounded-full px-1.5 py-0.5 text-xs ml-auto mr-0 font-bold bg-brand-highlight text-brand-green"
                >
						自由配色
					</span>
                <span
                    v-else-if="'customdark' === option"
                    class="rounded-full px-1.5 py-0.5 text-xs ml-auto mr-0 font-bold bg-brand-highlight text-brand-green"
                >
						自由配色
					</span>
                <span
                    v-else-if="'system' === option"
                    class="rounded-full px-1.5 py-0.5 text-xs ml-auto mr-0 font-bold bg-brand-highlight text-brand-green"
                >
                        自由配色
					</span>
			</div>
		</button>
	</div>
</template>

<style scoped lang="scss">
.theme-options {
	display: grid;
	grid-template-columns: repeat(auto-fill, minmax(min(12rem, 100%), 1fr));
	gap: var(--gap-lg);

	.preview {
		&.light-mode {
			@extend .light-mode;
		}

		&.dark-mode {
			@extend .dark-mode;
		}

		&.oled-mode {
			@extend .oled-mode;
		}

		&.retro-mode {
			@extend .retro-mode;
		}
        &.elegant-mode {
            @extend .elegant-mode;
        }

        &.antiquedark-mode {
            @extend .antiquedark-mode;
        }
        &.customdark-mode {
            @extend .customdark-mode;
        }
        &.customlight-mode {
            @extend .customlight-mode;
        }
	}

	.preview .example-card {
		margin: 0;
		padding: 1rem;
		display: grid;
		grid-template: 'icon text1' 'icon text2';
		grid-template-columns: auto 1fr;
		gap: 0.5rem;
		outline: 2px solid transparent;

		.example-icon {
			grid-area: icon;
			width: 2rem;
			height: 2rem;
			background-color: var(--color-button-bg);
			border-radius: var(--radius-sm);
			outline: 2px solid transparent;
		}

		.example-text-1,
		.example-text-2 {
			height: 0.5rem;
			border-radius: var(--radius-sm);
			outline: 2px solid transparent;
		}

		.example-text-1 {
			grid-area: text1;
			width: 100%;
			background-color: var(--color-base);
		}

		.example-text-2 {
			grid-area: text2;
			width: 60%;
			background-color: var(--color-secondary);
		}
	}
}
</style>
