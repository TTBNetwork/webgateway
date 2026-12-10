<script setup lang="ts">
import { computed, nextTick, onMounted, ref, watch } from 'vue'

const props = withDefaults(
  defineProps<{
    modelValue?: string
    inputName?: string
    type?: string
    placeholder?: string
    wrapperClass?: string
    inputClass?: string
    labelClass?: string
    inputWrapperClass?: string
    title?: string
    mode?: 'input' | 'textarea'
  }>(),
  {
    modelValue: '',
    inputName: '',
    type: 'text',
    placeholder: 'Enter something',
    wrapperClass: '',
    inputClass: '',
    labelClass: '',
    inputWrapperClass: '',
    title: '',
    mode: 'input',
  },
)
const emit = defineEmits<{ 'update:modelValue': [value: string] }>()

const isFocus = ref(false)
const inputRef = ref<HTMLInputElement | HTMLTextAreaElement | null>(null)
const inputId = 'input-edit-' + Math.random().toString(36).slice(2, 10)
const active = computed(() => isFocus.value || props.modelValue.length > 0)
const isTextarea = computed(() => props.mode === 'textarea')

function applyHeight(): void {
  const element = inputRef.value as HTMLTextAreaElement | null
  if (!element || !isTextarea.value) return
  element.style.height = 'auto'
  element.style.height = element.scrollHeight + 'px'
}

function handleInput(event: Event): void {
  const value = (event.target as HTMLInputElement | HTMLTextAreaElement).value
  emit('update:modelValue', value)
  if (isTextarea.value) applyHeight()
}

function focusInput(): void {
  inputRef.value?.focus()
}

watch(
  () => props.modelValue,
  () => {
    if (isTextarea.value) void nextTick(applyHeight)
  },
)

onMounted(() => {
  if (isTextarea.value) void nextTick(applyHeight)
})

defineExpose({ focus: focusInput })
</script>

<template>
  <div
    class="input-edit"
    :class="[
      wrapperClass,
      { 'is-active': active, 'is-focused': isFocus, 'is-textarea': isTextarea },
    ]"
    @click="focusInput"
  >
    <label class="input-edit-label" :class="labelClass" :for="inputId">
      {{ placeholder }}
    </label>
    <div class="input-edit-shell" :class="inputWrapperClass">
      <component
        :is="isTextarea ? 'textarea' : 'input'"
        :id="inputId"
        ref="inputRef"
        :type="isTextarea ? undefined : type"
        :name="inputName || undefined"
        :value="modelValue"
        :rows="isTextarea ? 1 : undefined"
        :title="title || undefined"
        :class="['input-edit-control', inputClass]"
        @focus="isFocus = true"
        @blur="isFocus = false"
        @input="handleInput"
      />
    </div>
  </div>
</template>

<style scoped>
.input-edit {
  position: relative;
  width: 100%;
  min-width: 0;
}

.input-edit-shell {
  display: flex;
  align-items: center;
  width: 100%;
  border: 1px solid var(--border-strong);
  border-radius: var(--radius-sm);
  background: var(--panel);
  transition:
    border-color 0.15s ease,
    box-shadow 0.15s ease;
}

.input-edit.is-focused .input-edit-shell {
  border-color: var(--accent);
  box-shadow: 0 0 0 3px var(--accent-soft);
}

.input-edit-control {
  width: 100%;
  height: 42px;
  padding: 14px 12px 4px;
  border: 0;
  outline: 0;
  color: var(--text);
  background: transparent;
  font: inherit;
  font-size: 13px;
}

.input-edit.is-textarea .input-edit-control {
  min-height: 42px;
  padding-top: 16px;
  overflow: hidden;
  resize: none;
  line-height: 1.5;
}

.input-edit-label {
  position: absolute;
  top: 12px;
  left: 9px;
  z-index: 1;
  padding: 0 3px;
  color: var(--muted);
  background: var(--panel);
  font-size: 13px;
  line-height: 1.2;
  pointer-events: none;
  transform-origin: left top;
  transition:
    transform 0.18s ease,
    color 0.18s ease,
    top 0.18s ease;
}

.input-edit.is-active .input-edit-label {
  top: -7px;
  transform: scale(0.78);
}

.input-edit.is-focused .input-edit-label {
  color: var(--accent);
}

.input-edit.is-textarea.is-active .input-edit-label {
  top: -7px;
}

.input-edit:has(.input-edit-control:disabled) {
  opacity: 0.7;
}

.input-edit:has(.input-edit-control:disabled) .input-edit-shell {
  background: var(--panel-soft);
  cursor: not-allowed;
}
</style>
