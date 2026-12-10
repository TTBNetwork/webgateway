<script setup lang="ts">
import { nextTick, onBeforeUnmount, reactive, ref } from 'vue'

const props = withDefaults(defineProps<{ text: string; label?: string }>(), { label: 'info' })

const open = ref(false)
const trigger = ref<HTMLElement | null>(null)
const bubble = ref<HTMLElement | null>(null)
const placement = ref<'top' | 'bottom'>('top')
const position = reactive({ top: 0, left: 0, arrow: 0 })
const tipId = 'info-tip-' + Math.random().toString(36).slice(2, 10)

function removeListeners(): void {
  window.removeEventListener('scroll', hide, true)
  window.removeEventListener('resize', hide)
}

function hide(): void {
  if (!open.value) return
  open.value = false
  removeListeners()
}

async function show(): Promise<void> {
  if (open.value) return
  open.value = true
  await nextTick()
  if (!open.value) return
  reposition()
  window.addEventListener('scroll', hide, true)
  window.addEventListener('resize', hide)
}

function reposition(): void {
  const anchor = trigger.value?.getBoundingClientRect()
  const tip = bubble.value?.getBoundingClientRect()
  if (!anchor || !tip) return

  const margin = 8
  let left = anchor.left + anchor.width / 2 - tip.width / 2
  left = Math.min(Math.max(margin, left), window.innerWidth - tip.width - margin)

  let top = anchor.top - tip.height - margin
  placement.value = 'top'
  if (top < margin) {
    top = anchor.bottom + margin
    placement.value = 'bottom'
  }
  if (placement.value === 'bottom' && top + tip.height > window.innerHeight - margin) {
    top = Math.max(margin, window.innerHeight - tip.height - margin)
  }

  position.top = Math.round(top)
  position.left = Math.round(left)
  position.arrow = Math.round(
    Math.min(Math.max(14, anchor.left + anchor.width / 2 - left), tip.width - 14),
  )
}

function onKeydown(event: KeyboardEvent): void {
  if (event.key === 'Escape') hide()
}

onBeforeUnmount(removeListeners)
</script>

<template>
  <span
    ref="trigger"
    class="info-tip"
    tabindex="0"
    role="note"
    :aria-label="props.text"
    :aria-describedby="open ? tipId : undefined"
    @mouseenter="show"
    @mouseleave="hide"
    @focus="show"
    @blur="hide"
    @keydown="onKeydown"
  >
    <span class="info-tip-icon" aria-hidden="true">?</span>
  </span>

  <Teleport to="body">
    <span
      v-if="open"
      :id="tipId"
      ref="bubble"
      class="info-tip-bubble"
      :class="'is-' + placement"
      :style="{
        top: position.top + 'px',
        left: position.left + 'px',
        '--tip-arrow': position.arrow + 'px',
      }"
      role="tooltip"
    >
      {{ props.text }}
    </span>
  </Teleport>
</template>
