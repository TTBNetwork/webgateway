<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import AppIcon from '../components/AppIcon.vue'
import EmptyState from '../components/EmptyState.vue'
import GeoMap from '../components/GeoMap.vue'
import IpTrendChart from '../components/IpTrendChart.vue'
import QpsPanel from '../components/QpsPanel.vue'
import SelectField from '../components/SelectField.vue'
import { api, type GeoSummary, type Summary, type Website } from '../api'
import { errorMessage, formatBytes, formatNumber } from '../format'
import { t } from '../i18n'

interface Metric {
  label: string
  value: string
  hint?: string
  tone?: 'warning' | 'danger'
}

const summary = ref<Summary | null>(null)
const geo = ref<GeoSummary | null>(null)
const sites = ref<Website[]>([])
const days = ref(1)
const scope = ref('all')
const loading = ref(false)
const error = ref('')
let summarySequence = 0
let geoSequence = 0

const rangeOptions = [
  { value: 1, label: '24h' },
  { value: 7, label: '7d' },
  { value: 30, label: '30d' },
]

const scopeOptions = computed(() => [
  { value: 'all', label: t('dashboard.scopeAll') },
  { value: 'sites', label: t('dashboard.scopeSites') },
  ...sites.value.map((site) => ({
    value: 'site:' + site.id,
    label: site.name || site.hosts[0] || site.id,
  })),
])

const websiteId = computed(() =>
  scope.value.startsWith('site:') ? scope.value.slice('site:'.length) : undefined,
)
const onlySites = computed(() => scope.value === 'sites')
const retentionLimited = computed(
  () => Boolean(summary.value) && days.value > (summary.value?.retention_days ?? 0),
)

const rates = computed(() => {
  const data = summary.value
  if (!data) return { backend: 0, e4xx: 0, e5xx: 0 }
  const total = data.requests_today
  const percent = (count: number) => (total > 0 ? (count / total) * 100 : 0)
  return {
    backend: percent(data.backend_errors_today),
    e4xx: percent(data.e4xx_today),
    e5xx: percent(data.e5xx_today),
  }
})

// v1's statistics page groups two numbers per panel and uses total requests as
// the denominator for all error rates.
const metricGroups = computed<Metric[][]>(() => {
  const data = summary.value
  if (!data) return []
  return [
    [
      { label: t('dashboard.requestCount'), value: formatNumber(data.requests_today) },
      {
        label: t('dashboard.uv'),
        value: formatNumber(data.uv_today),
        hint: t('dashboard.uniqueIPs') + ' ' + formatNumber(data.unique_ips_today),
      },
    ],
    [
      {
        label: t('dashboard.backendErrors'),
        value: formatNumber(data.backend_errors_today),
        tone: data.backend_errors_today > 0 ? 'danger' : undefined,
      },
      {
        label: t('dashboard.backendErrorRate'),
        value: rates.value.backend.toFixed(2) + '%',
        tone: rates.value.backend > 0 ? 'danger' : undefined,
      },
    ],
    [
      {
        label: t('dashboard.e4xxCount'),
        value: formatNumber(data.e4xx_today),
        tone: data.e4xx_today > 0 ? 'warning' : undefined,
      },
      {
        label: t('dashboard.e4xxRate'),
        value: rates.value.e4xx.toFixed(2) + '%',
        tone: rates.value.e4xx > 0 ? 'warning' : undefined,
      },
    ],
    [
      {
        label: t('dashboard.e5xxCount'),
        value: formatNumber(data.e5xx_today),
        tone: data.e5xx_today > 0 ? 'danger' : undefined,
      },
      {
        label: t('dashboard.e5xxRate'),
        value: rates.value.e5xx.toFixed(2) + '%',
        tone: rates.value.e5xx > 0 ? 'danger' : undefined,
      },
    ],
  ]
})

const byteCards = computed<Metric[]>(() => {
  const data = summary.value
  if (!data) return []
  return [
    { label: t('dashboard.requestSize'), value: formatBytes(data.requests_size_today) },
    { label: t('dashboard.responseSize'), value: formatBytes(data.response_size_today) },
  ]
})

async function loadSites(): Promise<void> {
  try {
    sites.value = await api.websites()
  } catch {
    // Site names are optional for the filter; keep the global options.
  }
}

async function loadSummary(): Promise<void> {
  const sequence = ++summarySequence
  loading.value = true
  error.value = ''
  try {
    const data = await api.summary(days.value, websiteId.value, onlySites.value)
    if (sequence === summarySequence) summary.value = data
  } catch (reason) {
    if (sequence === summarySequence) error.value = errorMessage(reason)
  } finally {
    if (sequence === summarySequence) loading.value = false
  }
}

// Country aggregation scans raw IPs; keep the previous map on transient
// failures. Only the latest request is applied when filters change quickly.
async function loadGeo(): Promise<void> {
  const sequence = ++geoSequence
  try {
    const data = await api.geo(days.value, websiteId.value, onlySites.value)
    if (sequence === geoSequence) geo.value = data
  } catch {
    // The map is optional; summary errors already surface the dashboard error.
  }
}

function reload(): void {
  void loadSummary()
  void loadGeo()
}

watch([days, scope], () => {
  reload()
})

// No page-wide polling: the QPS card owns its 10s clock, while summary/map
// reload only when the dashboard filters change.
onMounted(() => {
  void loadSites()
  reload()
})
</script>

<template>
  <div class="page">
    <header class="page-head dashboard-head">
      <div>
        <h2>{{ t('dashboard.title') }}</h2>
        <p class="page-subtitle">{{ t('dashboard.subtitle') }}</p>
      </div>
      <div class="page-actions dashboard-filters">
        <SelectField v-model="scope" :options="scopeOptions" />
        <SelectField v-model="days" :options="rangeOptions" />
      </div>
    </header>

    <p v-if="retentionLimited" class="filter-note">
      {{ t('dashboard.retentionNote', { days: summary?.retention_days ?? 0 }) }}
    </p>

    <div v-if="error" class="error-banner">
      <AppIcon name="alert" :size="16" />
      <span>{{ error }}</span>
    </div>

    <div v-if="!summary && loading" class="loading">{{ t('common.loading') }}…</div>

    <template v-if="summary">
      <section class="v1-metrics">
        <div class="v1-metric-grid">
          <article
            v-for="(group, groupIndex) in metricGroups"
            :key="groupIndex"
            class="v1-metric-card"
          >
            <div v-for="metric in group" :key="metric.label" class="v1-metric-cell">
              <span class="stat-label">{{ metric.label }}</span>
              <strong class="v1-metric-value" :class="metric.tone ? 'text-' + metric.tone : ''">
                {{ metric.value }}
              </strong>
              <span v-if="metric.hint" class="stat-hint">{{ metric.hint }}</span>
            </div>
          </article>
        </div>

        <div class="v1-byte-stack">
          <article v-for="metric in byteCards" :key="metric.label" class="v1-metric-card single">
            <div class="v1-metric-cell">
              <span class="stat-label">{{ metric.label }}</span>
              <strong class="v1-metric-value">{{ metric.value }}</strong>
            </div>
          </article>
        </div>

        <QpsPanel class="v1-qps-card" :website-id="websiteId" :only-sites="onlySites" />
      </section>

      <section class="dashboard-map-grid">
        <GeoMap
          :countries="geo?.countries ?? {}"
          :provinces="geo?.provinces ?? {}"
          :nodes="geo?.nodes ?? []"
          :configured="geo?.configured ?? false"
          :unknown="geo?.unknown ?? 0"
          :source="geo?.source ?? null"
          :database-date="geo?.database_date ?? null"
        />

        <section class="card traffic-card dashboard-ip-card">
          <div class="card-header">
            <h3>{{ t('dashboard.ipTrend') }}</h3>
          </div>
          <IpTrendChart :points="summary.ip_traffic" :days="days" />
        </section>
      </section>
    </template>

    <EmptyState v-else-if="!loading && !error" icon="dashboard" :title="t('common.empty')" />
  </div>
</template>
