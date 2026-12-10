<script setup lang="ts">
import AppIcon from './AppIcon.vue'
import AppModal from './AppModal.vue'
import { confirmState, resolveConfirm } from '../confirm'
import { t } from '../i18n'
</script>

<template>
  <AppModal
    v-if="confirmState.open"
    :title="confirmState.title || t('common.confirmTitle')"
    @close="resolveConfirm(false)"
  >
    <div class="confirm-body">
      <span class="confirm-icon" :class="{ danger: confirmState.danger }">
        <AppIcon :name="confirmState.danger ? 'alert' : 'check'" :size="18" />
      </span>
      <p class="confirm-message">{{ confirmState.message }}</p>
    </div>
    <template #footer>
      <button class="btn" type="button" @click="resolveConfirm(false)">
        {{ confirmState.cancelLabel || t('common.cancel') }}
      </button>
      <button
        class="btn"
        :class="confirmState.danger ? 'danger' : 'primary'"
        type="button"
        @click="resolveConfirm(true)"
      >
        {{ confirmState.confirmLabel || t('common.confirm') }}
      </button>
    </template>
  </AppModal>
</template>
