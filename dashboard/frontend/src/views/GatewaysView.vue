<script setup lang="ts">
import { onMounted, onUnmounted, ref, watch } from 'vue'
import AppIcon from '../components/AppIcon.vue'
import EmptyState from '../components/EmptyState.vue'
import StatusBadge from '../components/StatusBadge.vue'
import ToggleSwitch from '../components/ToggleSwitch.vue'
import { api, type Gateway } from '../api'
import { usePolling } from '../composables/usePolling'
import { errorMessage, formatDateTime, formatRelative } from '../format'
import { t } from '../i18n'
import { notifySuccess } from '../toast'

const items = ref<Gateway[]>([])
const loading = ref(false)
const error = ref('')
const showAll = ref(false)
// Ticks every second so the relative heartbeat text stays current without
// another API request; the node list itself still polls every 20s (A-09).
const now = ref(Date.now())
let clock: number | undefined
let loadSequence = 0

function location(gateway: Gateway): string {
  return [gateway.city, gateway.country].filter(Boolean).join(', ') || '—'
}

function relative(value: string | null): string {
  return formatRelative(value, now.value)
}

async function copyId(id: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(id)
    notifySuccess(t('common.copied'))
  } catch {
    // Clipboard permission is optional; the ID stays selectable in the card.
  }
}

async function load(): Promise<void> {
  // A poll can overlap with the history toggle; ignore stale responses.
  const sequence = ++loadSequence
  loading.value = true
  error.value = ''
  try {
    // The API defaults to 7 days; showAll switches to the full history.
    const result = await api.gateways(showAll.value ? 0 : 7)
    if (sequence !== loadSequence) return
    items.value = result
  } catch (reason) {
    if (sequence === loadSequence) error.value = errorMessage(reason)
  } finally {
    if (sequence === loadSequence) loading.value = false
  }
}

usePolling(load, 20_000)

watch(showAll, () => {
  void load()
})

onMounted(() => {
  clock = window.setInterval(() => {
    now.value = Date.now()
  }, 1_000)
})

onUnmounted(() => {
  if (clock) window.clearInterval(clock)
})
</script>

<template>
  <div class="page">
    <header class="page-head">
      <div>
        <h2>{{ t('gateways.title') }}</h2>
        <p class="page-subtitle">{{ t('gateways.subtitle') }}</p>
      </div>
      <div class="page-actions">
        <ToggleSwitch
          v-model="showAll"
          :label="showAll ? t('gateways.showAll') : t('gateways.recentOnly')"
        />
      </div>
    </header>

    <div v-if="error" class="error-banner">
      <AppIcon name="alert" :size="16" />
      <span>{{ error }}</span>
    </div>

    <div v-if="loading && items.length === 0" class="loading">{{ t('common.loading') }}…</div>

    <div v-else-if="items.length" class="gateway-grid">
      <article v-for="gateway in items" :key="gateway.id" class="card gateway-card">
        <div class="gateway-head">
          <div class="entity">
            <span class="entity-icon"><AppIcon name="gateways" :size="17" /></span>
            <div class="gateway-identity">
              <strong>{{ gateway.name || t('gateways.node') }}</strong>
              <button
                class="gateway-id mono"
                type="button"
                :title="t('common.copy')"
                @click="copyId(gateway.id)"
              >
                <span>{{ gateway.id }}</span>
              </button>
            </div>
          </div>
          <StatusBadge
            :status="gateway.online ? 'online' : 'offline'"
            :label="gateway.online ? t('common.online') : t('common.offline')"
          />
        </div>

        <dl class="kv">
          <div>
            <dt>{{ t('gateways.location') }}</dt>
            <dd>{{ location(gateway) }}</dd>
          </div>
          <div>
            <dt>{{ t('gateways.version') }}</dt>
            <dd class="mono">{{ gateway.version || '—' }}</dd>
          </div>
          <div>
            <dt>{{ t('gateways.lastSeen') }}</dt>
            <dd class="gateway-heartbeat">
              <span>{{ formatDateTime(gateway.last_seen_at) }}</span>
              <span class="small-text muted">{{ relative(gateway.last_seen_at) }}</span>
            </dd>
          </div>
          <div>
            <dt>{{ t('gateways.started') }}</dt>
            <dd>{{ formatDateTime(gateway.started_at) }}</dd>
          </div>
        </dl>
      </article>
    </div>

    <EmptyState v-else-if="!loading" icon="gateways" :title="t('gateways.empty')" />
  </div>
</template>
