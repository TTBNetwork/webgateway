<script setup lang="ts">
import { computed, reactive, ref, watch } from 'vue'
import AppIcon from '../components/AppIcon.vue'
import EmptyState from '../components/EmptyState.vue'
import SelectField from '../components/SelectField.vue'
import StatusBadge from '../components/StatusBadge.vue'
import { api, type AuditFilters, type AuditLog } from '../api'
import { usePolling } from '../composables/usePolling'
import { errorMessage, formatDateTime } from '../format'
import { t } from '../i18n'

const items = ref<AuditLog[]>([])
const loading = ref(false)
const error = ref('')
const limit = ref(50)
const page = ref(1)
const total = ref(0)
let loadSequence = 0

const draft = reactive({
  q: '',
  action: '',
  user: '',
  from: '',
  to: '',
})
const applied = ref<AuditFilters>({})
const appliedCount = computed(
  () => Object.values(applied.value).filter((value) => value !== undefined && value !== '').length,
)

const limitOptions = [
  { value: 50, label: '50' },
  { value: 100, label: '100' },
  { value: 200, label: '200' },
]

const pages = computed(() => Math.max(1, Math.ceil(total.value / limit.value)))

function actionLabel(action: string): string {
  switch (action) {
    case 'auth.login':
      return t('audit.actionLogin')
    case 'auth.login_failed':
      return t('audit.actionLoginFailed')
    case 'auth.login_throttled':
      return t('audit.actionLoginThrottled')
    case 'http.write':
      return t('audit.actionWrite')
    default:
      return action
  }
}

function iso(value: string): string | undefined {
  if (!value) return undefined
  const date = new Date(value)
  return Number.isNaN(date.getTime()) ? undefined : date.toISOString()
}

function buildFilters(): AuditFilters {
  const filters: AuditFilters = {}
  if (draft.q.trim()) filters.q = draft.q.trim()
  if (draft.action.trim()) filters.action = draft.action.trim()
  if (draft.user.trim()) filters.user = draft.user.trim()
  if (draft.from) filters.from = iso(draft.from)
  if (draft.to) filters.to = iso(draft.to)
  return filters
}

async function load(): Promise<void> {
  const sequence = ++loadSequence
  loading.value = true
  error.value = ''
  try {
    const result = await api.auditLogs(page.value, limit.value, applied.value)
    if (sequence !== loadSequence) return
    items.value = result.items
    total.value = result.total
    if (items.value.length === 0 && page.value > 1) page.value = 1
  } catch (reason) {
    if (sequence === loadSequence) error.value = errorMessage(reason)
  } finally {
    if (sequence === loadSequence) loading.value = false
  }
}

usePolling(load, 30_000)

watch(limit, () => {
  page.value = 1
  void load()
})

watch(page, () => {
  void load()
})

function applyFilters(): void {
  applied.value = buildFilters()
  if (page.value === 1) void load()
  else page.value = 1
}

function resetFilters(): void {
  draft.q = ''
  draft.action = ''
  draft.user = ''
  draft.from = ''
  draft.to = ''
  applied.value = {}
  if (page.value === 1) void load()
  else page.value = 1
}
</script>

<template>
  <div class="page">
    <header class="page-head">
      <div>
        <h2>{{ t('audit.title') }}</h2>
        <p class="page-subtitle">{{ t('audit.subtitle') }}</p>
      </div>
      <div class="page-actions">
        <label class="select-box">
          <span>{{ t('logs.limit') }}</span>
          <SelectField v-model="limit" :options="limitOptions" />
        </label>
        <div class="pager">
          <button class="btn small" type="button" :disabled="page <= 1" @click="page--">‹</button>
          <span>{{ page }} / {{ pages }}</span>
          <button class="btn small" type="button" :disabled="page >= pages" @click="page++">
            ›
          </button>
        </div>
      </div>
    </header>

    <form class="card log-filters" @submit.prevent="applyFilters">
      <div class="log-filter-head">
        <h3>{{ t('audit.filters') }}</h3>
        <span class="muted small-text">{{ t('audit.subtitle') }}</span>
      </div>

      <div class="log-filter-grid">
        <label class="field">
          <span class="field-label">{{ t('audit.search') }}</span>
          <input v-model="draft.q" class="input" :placeholder="t('audit.searchPlaceholder')" />
        </label>
        <label class="field">
          <span class="field-label">{{ t('audit.user') }}</span>
          <input v-model="draft.user" class="input" :placeholder="t('audit.userPlaceholder')" />
        </label>
        <label class="field">
          <span class="field-label">{{ t('audit.action') }}</span>
          <input
            v-model="draft.action"
            class="input mono"
            :placeholder="t('audit.actionPlaceholder')"
          />
        </label>
        <label class="field">
          <span class="field-label">{{ t('audit.from') }}</span>
          <input v-model="draft.from" class="input" type="datetime-local" />
        </label>
        <label class="field">
          <span class="field-label">{{ t('audit.to') }}</span>
          <input v-model="draft.to" class="input" type="datetime-local" />
        </label>
      </div>

      <div class="log-filter-actions">
        <span class="muted small-text">
          {{ t('audit.total', { total }) }}
          <template v-if="appliedCount > 0">· {{ appliedCount }}</template>
        </span>
        <button class="btn text" type="button" @click="resetFilters">
          {{ t('logs.reset') }}
        </button>
        <button class="btn primary" type="submit">{{ t('logs.apply') }}</button>
      </div>
    </form>

    <div v-if="error" class="error-banner">
      <AppIcon name="alert" :size="16" />
      <span>{{ error }}</span>
    </div>

    <div v-if="loading && items.length === 0" class="loading">{{ t('common.loading') }}…</div>

    <div v-else-if="items.length" class="card table-card">
      <div class="table-wrap">
        <table>
          <thead>
            <tr>
              <th>{{ t('audit.time') }}</th>
              <th>{{ t('audit.user') }}</th>
              <th>{{ t('audit.action') }}</th>
              <th>{{ t('audit.request') }}</th>
              <th>{{ t('audit.status') }}</th>
              <th>{{ t('audit.address') }}</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="item in items" :key="item.id">
              <td class="muted nowrap">{{ formatDateTime(item.created_at) }}</td>
              <td>
                <strong>{{ item.username }}</strong>
                <div v-if="item.role" class="muted small-text">{{ item.role }}</div>
              </td>
              <td>
                <span>{{ actionLabel(item.action) }}</span>
                <div class="muted small-text mono">{{ item.action }}</div>
              </td>
              <td>
                <span v-if="item.method" class="method">{{ item.method }}</span>
                <span class="mono small-text">{{ item.path || '—' }}</span>
              </td>
              <td><StatusBadge :status="item.status" /></td>
              <td class="muted mono small-text">{{ item.address || '—' }}</td>
            </tr>
          </tbody>
        </table>
      </div>
    </div>

    <EmptyState
      v-else-if="!loading"
      icon="logs"
      :title="appliedCount > 0 ? t('common.empty') : t('audit.empty')"
    />
  </div>
</template>
