<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'

const props = withDefaults(
  defineProps<{
    data: string[]
    modelValue?: number
    disabled?: number[]
    ariaLabel?: string
  }>(),
  {
    modelValue: 0,
    disabled: () => [],
    ariaLabel: 'Switch view',
  },
)
const emit = defineEmits<{ 'update:modelValue': [value: number] }>()

const container = ref<HTMLElement | null>(null)
const indicatorX = ref(0)
const indicatorWidth = ref(0)
const ready = ref(false)
let resizeObserver: ResizeObserver | null = null

const active = computed(() => {
  if (props.data.length === 0) return 0
  return Math.min(Math.max(props.modelValue, 0), props.data.length - 1)
})

function measure(): void {
  const root = container.value
  if (!root) return
  const buttons = root.querySelectorAll<HTMLButtonElement>('.switch-bar-item')
  const button = buttons[active.value]
  if (!button) return
  const buttonRect = button.getBoundingClientRect()
  const rootRect = root.getBoundingClientRect()
  indicatorX.value = buttonRect.left - rootRect.left
  indicatorWidth.value = buttonRect.width
  ready.value = true
}

function scheduleMeasure(): void {
  void nextTick(() => requestAnimationFrame(measure))
}

function setActive(index: number): void {
  if (props.disabled.includes(index)) return
  emit('update:modelValue', index)
}

watch(
  () => props.modelValue,
  () => scheduleMeasure(),
)
watch(
  () => props.data,
  () => scheduleMeasure(),
  { deep: true },
)

onMounted(() => {
  scheduleMeasure()
  window.addEventListener('resize', scheduleMeasure)
  if (typeof ResizeObserver !== 'undefined' && container.value) {
    resizeObserver = new ResizeObserver(scheduleMeasure)
    resizeObserver.observe(container.value)
  }
})

onBeforeUnmount(() => {
  window.removeEventListener('resize', scheduleMeasure)
  resizeObserver?.disconnect()
})

defineExpose({ active, measure })
</script>

<template>
  <div
    ref="container"
    class="switch-bar"
    :class="{ 'is-ready': ready }"
    role="group"
    :aria-label="ariaLabel"
  >
    <span
      class="switch-bar-indicator"
      :style="{ width: indicatorWidth + 'px', transform: 'translateX(' + indicatorX + 'px)' }"
      aria-hidden="true"
    />
    <button
      v-for="(label, index) in data"
      :key="label + index"
      class="switch-bar-item"
      :class="{ active: index === active }"
      type="button"
      :disabled="disabled.includes(index)"
      :aria-pressed="index === active"
      @click="setActive(index)"
    >
      {{ label }}
    </button>
  </div>
</template>

<style scoped>
.switch-bar {
  position: relative;
  display: inline-flex;
  gap: 2px;
  padding: 3px;
  overflow: hidden;
  border: 1px solid var(--border);
  border-radius: var(--radius-sm);
  background: var(--panel-soft);
}

.switch-bar-indicator {
  position: absolute;
  top: 3px;
  bottom: 3px;
  left: 0;
  z-index: 0;
  border-radius: 4px;
  background: var(--accent);
  opacity: 0;
  transition:
    transform 0.28s cubic-bezier(0.22, 1, 0.36, 1),
    width 0.28s cubic-bezier(0.22, 1, 0.36, 1),
    opacity 0.15s ease;
}

.switch-bar.is-ready .switch-bar-indicator {
  opacity: 1;
}

.switch-bar-item {
  position: relative;
  z-index: 1;
  flex: 0 0 auto;
  height: 28px;
  padding: 0 12px;
  border: 0;
  border-radius: 4px;
  color: var(--muted);
  background: transparent;
  font-size: 12px;
  white-space: nowrap;
  cursor: pointer;
  transition: color 0.2s ease;
}

.switch-bar-item:hover:not(:disabled):not(.active) {
  color: var(--text);
}

.switch-bar-item.active {
  color: var(--accent-contrast);
}

.switch-bar-item:disabled {
  opacity: 0.4;
  cursor: not-allowed;
}
</style>
