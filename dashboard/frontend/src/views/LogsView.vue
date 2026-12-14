<script setup lang="ts">
import { computed, reactive, ref, watch } from 'vue'
import AppIcon from '../components/AppIcon.vue'
import EmptyState from '../components/EmptyState.vue'
import AppModal from '../components/AppModal.vue'
import SelectField from '../components/SelectField.vue'
import StatusBadge from '../components/StatusBadge.vue'
import ToggleSwitch from '../components/ToggleSwitch.vue'
import { api, type AccessLog, type GeoLocation, type LogFilters } from '../api'
import { usePolling } from '../composables/usePolling'
import { errorMessage, formatBytes, formatDate } from '../format'
import { t } from '../i18n'

const items = ref<AccessLog[]>([])
const loading = ref(false)
const error = ref('')
const limit = ref(50)
const page = ref(1)
const total = ref(0)
const selected = ref<AccessLog | null>(null)
const geoConfigured = ref<boolean | null>(null)
const geoSource = ref<string | null>(null)
const geoDatabaseDate = ref<string | null>(null)

// Draft filter inputs; applied on submit so typing does not fire a request per
// keystroke. All filtering happens server-side (A-06).
const draft = reactive({
  status: '',
  host: '',
  remote_addr: '',
  path: '',
  header: '',
  from: '',
  to: '',
  invalid_host: false,
  waf: 'all',
})
const applied = ref<LogFilters>({})
const appliedCount = computed(
  () => Object.values(applied.value).filter((value) => value !== undefined && value !== '').length,
)
// Polling, filter changes and pagination can overlap; only the newest request
// is allowed to update the table so a slow initial load cannot clobber a
// filtered result.
let loadSequence = 0

const limitOptions = [
  { value: 50, label: '50' },
  { value: 100, label: '100' },
  { value: 200, label: '200' },
]

const wafOptions = computed(() => [
  { value: 'all', label: t('logs.wafAll') },
  { value: 'blocked', label: t('logs.wafBlockedOnly') },
  { value: 'ip', label: t('logs.wafIp') },
  { value: 'ua', label: t('logs.wafUa') },
  { value: 'cc', label: t('logs.wafCc') },
])

function wafReasonLabel(reason: string | null | undefined): string {
  switch (reason) {
    case 'ip':
      return t('logs.wafIp')
    case 'ua':
      return t('logs.wafUa')
    case 'cc':
      return t('logs.wafCc')
    default:
      return t('logs.wafNone')
  }
}

function geoLabel(geo: GeoLocation | null, includeIsp = false): string {
  if (!geo) return t('logs.geoUnknown')
  const parts = [
    geo.country_name || geo.country,
    geo.province,
    geo.city,
    includeIsp ? geo.isp : null,
  ].filter((part, index, all): part is string => Boolean(part) && all.indexOf(part) === index)
  return parts.join(' · ') || t('logs.geoUnknown')
}

function headers(value: Record<string, unknown> | null): Array<[string, string]> {
  if (!value) return []
  return Object.entries(value).map(([name, raw]) => [
    name,
    typeof raw === 'string' ? raw : JSON.stringify(raw),
  ])
}

const pages = computed(() => Math.max(1, Math.ceil(total.value / limit.value)))

function iso(value: string): string | undefined {
  if (!value) return undefined
  const date = new Date(value)
  return Number.isNaN(date.getTime()) ? undefined : date.toISOString()
}

function buildFilters(): LogFilters {
  const filters: LogFilters = {}
  const status = draft.status.trim()
  if (status) {
    const parsed = Number(status)
    if (Number.isFinite(parsed)) filters.status = parsed
  }
  if (draft.host.trim()) filters.host = draft.host.trim()
  if (draft.remote_addr.trim()) filters.remote_addr = draft.remote_addr.trim()
  if (draft.path.trim()) filters.path = draft.path.trim()
  if (draft.header.trim()) filters.header = draft.header.trim()
  if (draft.from) filters.from = iso(draft.from)
  if (draft.to) filters.to = iso(draft.to)
  if (draft.invalid_host) filters.invalid_host = true
  if (draft.waf === 'blocked') filters.blocked = true
  else if (['ip', 'ua', 'cc'].includes(draft.waf)) filters.waf = draft.waf
  return filters
}

async function load(): Promise<void> {
  const sequence = ++loadSequence
  loading.value = true
  error.value = ''
  try {
    const result = await api.logsPage(limit.value, page.value, applied.value)
    if (sequence !== loadSequence) return
    items.value = result.items
    total.value = result.total
    geoConfigured.value = result.geo_configured
    geoSource.value = result.geo_source ?? null
    geoDatabaseDate.value = result.geo_database_date ?? null
    if (items.value.length === 0 && page.value > 1) {
      page.value = 1
    }
  } catch (reason) {
    if (sequence === loadSequence) error.value = errorMessage(reason)
  } finally {
    if (sequence === loadSequence) loading.value = false
  }
}

usePolling(load, 15_000)

watch(limit, () => {
  page.value = 1
  void load()
})

watch(page, () => {
  void load()
})

function applyFilters(): void {
  applied.value = buildFilters()
  if (page.value === 1) {
    void load()
  } else {
    page.value = 1
  }
}

function resetFilters(): void {
  draft.status = ''
  draft.host = ''
  draft.remote_addr = ''
  draft.path = ''
  draft.header = ''
  draft.from = ''
  draft.to = ''
  draft.invalid_host = false
  draft.waf = 'all'
  applied.value = {}
  if (page.value === 1) {
    void load()
  } else {
    page.value = 1
  }
}
</script>

<template>
  <div class="page">
    <header class="page-head">
      <div>
        <h2>{{ t('logs.title') }}</h2>
        <p class="page-subtitle">{{ t('logs.subtitle') }}</p>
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

    <p v-if="geoConfigured === false" class="filter-note">
      {{ t('logs.geoUnavailable') }}
    </p>
    <p v-else-if="geoConfigured" class="filter-note">
      {{ t('logs.geoSource') }}: {{ geoSource || '—' }}
      <template v-if="geoDatabaseDate">
        · {{ t('logs.geoDatabaseDate') }}: {{ geoDatabaseDate }}
      </template>
    </p>

    <form class="card log-filters" @submit.prevent="applyFilters">
      <div class="log-filter-head">
        <h3>{{ t('logs.filters') }}</h3>
        <span class="muted small-text">{{ t('logs.serverPaged') }}</span>
      </div>

      <div class="log-filter-grid">
        <label class="field">
          <span class="field-label">{{ t('logs.filterStatus') }}</span>
          <input
            v-model="draft.status"
            class="input"
            inputmode="numeric"
            :placeholder="t('logs.filterStatusPlaceholder')"
          />
        </label>
        <label class="field">
          <span class="field-label">{{ t('logs.filterHost') }}</span>
          <input
            v-model="draft.host"
            class="input"
            :placeholder="t('logs.filterHostPlaceholder')"
          />
        </label>
        <label class="field">
          <span class="field-label">{{ t('logs.filterRemote') }}</span>
          <input
            v-model="draft.remote_addr"
            class="input mono"
            :placeholder="t('logs.filterRemotePlaceholder')"
          />
        </label>
        <label class="field">
          <span class="field-label">{{ t('logs.filterPath') }}</span>
          <input
            v-model="draft.path"
            class="input mono"
            :placeholder="t('logs.filterPathPlaceholder')"
          />
        </label>
        <label class="field">
          <span class="field-label">{{ t('logs.filterHeader') }}</span>
          <input
            v-model="draft.header"
            class="input mono"
            :placeholder="t('logs.filterHeaderPlaceholder')"
          />
        </label>
        <label class="field">
          <span class="field-label">{{ t('logs.filterFrom') }}</span>
          <input v-model="draft.from" class="input" type="datetime-local" />
        </label>
        <label class="field">
          <span class="field-label">{{ t('logs.filterTo') }}</span>
          <input v-model="draft.to" class="input" type="datetime-local" />
        </label>
        <label class="field" data-testid="log-waf-filter">
          <span class="field-label">{{ t('logs.filterWaf') }}</span>
          <SelectField v-model="draft.waf" :options="wafOptions" />
        </label>
        <div class="field log-filter-toggle">
          <ToggleSwitch v-model="draft.invalid_host" :label="t('logs.filterInvalidHost')" />
        </div>
      </div>

      <div class="log-filter-actions">
        <span class="muted small-text">
          {{ t('logs.total', { total }) }}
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
              <th>{{ t('logs.time') }}</th>
              <th>{{ t('logs.host') }}</th>
              <th>{{ t('logs.status') }}</th>
              <th>{{ t('logs.remote') }}</th>
              <th>{{ t('logs.size') }}</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="item in items"
              :key="item.id"
              class="clickable-row"
              tabindex="0"
              @click="selected = item"
              @keydown.enter="selected = item"
            >
              <td class="muted nowrap">{{ formatDate(item.requested_at) }}</td>
              <td>
                <div class="log-target">
                  <span class="method">{{ item.method }}</span>
                  <div>
                    <strong>{{ item.host }}</strong>
                    <div class="muted small-text mono">{{ item.path }}</div>
                  </div>
                </div>
              </td>
              <td>
                <StatusBadge :status="item.status" />
                <div v-if="item.waf_reason" class="waf-reason-row">
                  <span class="waf-reason" :class="item.waf_reason">
                    {{ wafReasonLabel(item.waf_reason) }}
                  </span>
                </div>
                <div class="muted small-text">{{ item.http_version }}</div>
              </td>
              <td>
                <div class="mono">{{ item.remote_addr }}</div>
                <div class="muted small-text">{{ geoLabel(item.geo) }}</div>
              </td>
              <td class="muted mono small-text">
                {{ formatBytes(item.request_size) }} /
                {{ item.response_size === null ? '—' : formatBytes(item.response_size) }}
              </td>
            </tr>
          </tbody>
        </table>
      </div>
    </div>

    <EmptyState
      v-else-if="!loading"
      icon="logs"
      :title="appliedCount > 0 ? t('common.empty') : t('logs.empty')"
    />

    <AppModal v-if="selected" :title="t('logs.detail')" wide @close="selected = null">
      <div class="detail-head">
        <span class="method">{{ selected.method }}</span>
        <StatusBadge :status="selected.status" />
        <span class="mono">{{ selected.host }}{{ selected.path }}</span>
      </div>
      <dl class="detail-grid">
        <div>
          <dt>{{ t('logs.time') }}</dt>
          <dd>{{ formatDate(selected.requested_at) }}</dd>
        </div>
        <div>
          <dt>{{ t('logs.remote') }}</dt>
          <dd class="mono">{{ selected.remote_addr }}</dd>
        </div>
        <div>
          <dt>{{ t('logs.geo') }}</dt>
          <dd>{{ geoLabel(selected.geo, true) }}</dd>
        </div>
        <div>
          <dt>{{ t('logs.waf') }}</dt>
          <dd>
            <span v-if="selected.waf_reason" class="waf-reason" :class="selected.waf_reason">
              {{ wafReasonLabel(selected.waf_reason) }}
            </span>
            <span v-else>{{ t('logs.wafNone') }}</span>
          </dd>
        </div>
        <div v-if="selected.request_headers?.['user-agent']">
          <dt>{{ t('logs.userAgent') }}</dt>
          <dd class="mono small-text">{{ selected.request_headers['user-agent'] }}</dd>
        </div>
        <div>
          <dt>{{ t('logs.version') }}</dt>
          <dd class="mono">{{ selected.http_version }}</dd>
        </div>
        <div>
          <dt>{{ t('logs.website') }}</dt>
          <dd class="mono">{{ selected.website_id || '—' }}</dd>
        </div>
        <div>
          <dt>{{ t('logs.size') }}</dt>
          <dd class="mono">
            {{ formatBytes(selected.request_size) }} /
            {{ selected.response_size === null ? '—' : formatBytes(selected.response_size) }}
          </dd>
        </div>
      </dl>

      <div class="detail-columns">
        <section>
          <h4>{{ t('logs.requestHeaders') }}</h4>
          <div v-if="headers(selected.request_headers).length" class="header-list">
            <div
              v-for="[name, value] in headers(selected.request_headers)"
              :key="'req-' + name"
              class="header-row"
            >
              <span class="mono">{{ name }}</span>
              <span class="mono">{{ value }}</span>
            </div>
          </div>
          <p v-else class="muted small-text">{{ t('logs.noHeaders') }}</p>
        </section>
        <section>
          <h4>{{ t('logs.responseHeaders') }}</h4>
          <div v-if="headers(selected.response_headers).length" class="header-list">
            <div
              v-for="[name, value] in headers(selected.response_headers)"
              :key="'res-' + name"
              class="header-row"
            >
              <span class="mono">{{ name }}</span>
              <span class="mono">{{ value }}</span>
            </div>
          </div>
          <p v-else class="muted small-text">{{ t('logs.noHeaders') }}</p>
        </section>
      </div>
    </AppModal>
  </div>
</template>
