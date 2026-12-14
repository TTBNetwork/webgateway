<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import AppIcon from '../components/AppIcon.vue'
import EmptyState from '../components/EmptyState.vue'
import SelectField from '../components/SelectField.vue'
import { api, type WafSummary, type Website } from '../api'
import { errorMessage } from '../format'
import { t } from '../i18n'
import { wafSummary } from '../lib/waf'
import { navigate } from '../router'

type StatusFilter = 'all' | 'on' | 'off'

const sites = ref<Website[]>([])
const loading = ref(true)
const error = ref('')
const search = ref('')
const status = ref<StatusFilter>('all')
const stats = ref<WafSummary | null>(null)
const statusOptions = computed(() => [
  { value: 'all' as const, label: t('protection.statusAll') },
  { value: 'on' as const, label: t('protection.statusOn') },
  { value: 'off' as const, label: t('protection.statusOff') },
])

function wafInfo(site: Website) {
  return wafSummary(site.config)
}

const enabledCount = computed(() => sites.value.filter((site) => wafInfo(site).enabled).length)
const filtered = computed(() => {
  const needle = search.value.trim().toLowerCase()
  return sites.value
    .filter((site) => {
      const info = wafInfo(site)
      if (status.value === 'on' && !info.enabled) return false
      if (status.value === 'off' && info.enabled) return false
      if (!needle) return true
      return [site.name ?? '', site.id, ...site.hosts].join(' ').toLowerCase().includes(needle)
    })
    .sort((left, right) => (left.name ?? left.id).localeCompare(right.name ?? right.id))
})

function siteBlocked(site: Website) {
  return stats.value?.sites[site.id] ?? { ip: 0, ua: 0, cc: 0, total: 0 }
}

function openSite(site: Website): void {
  navigate('/protection/' + encodeURIComponent(site.id))
}

async function load(): Promise<void> {
  loading.value = true
  error.value = ''
  try {
    const [list, summary] = await Promise.all([api.websites(), api.wafSummary(1).catch(() => null)])
    sites.value = list
    stats.value = summary
  } catch (reason) {
    error.value = errorMessage(reason)
  } finally {
    loading.value = false
  }
}

onMounted(load)
</script>

<template>
  <div class="page">
    <header class="page-head">
      <div>
        <h2>{{ t('protection.title') }}</h2>
        <p class="page-subtitle">{{ t('protection.subtitle') }}</p>
      </div>
      <div class="page-actions">
        <span class="muted small-text">
          {{ t('protection.enabledCount', { enabled: enabledCount, total: sites.length }) }}
          ·
          {{ t('protection.blockedCount', { total: stats?.totals.total ?? 0 }) }}
        </span>
      </div>
    </header>

    <div class="card protection-toolbar">
      <label class="search-box">
        <AppIcon name="search" :size="15" />
        <input v-model="search" type="search" :placeholder="t('protection.search')" />
      </label>
      <div class="protection-filter">
        <SelectField v-model="status" :options="statusOptions" />
      </div>
    </div>

    <div v-if="error" class="error-banner">
      <AppIcon name="alert" :size="16" />
      <span>{{ error }}</span>
    </div>

    <div v-if="loading" class="loading">{{ t('common.loading') }}…</div>

    <div v-else-if="filtered.length" class="card table-card">
      <div class="table-wrap">
        <table>
          <thead>
            <tr>
              <th>{{ t('protection.site') }}</th>
              <th>{{ t('protection.hosts') }}</th>
              <th>{{ t('protection.status') }}</th>
              <th>{{ t('protection.blocked24h') }}</th>
              <th>{{ t('protection.ip') }}</th>
              <th>{{ t('protection.ua') }}</th>
              <th>{{ t('protection.cc') }}</th>
              <th></th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="site in filtered"
              :key="site.id"
              class="clickable-row"
              tabindex="0"
              @click="openSite(site)"
              @keydown.enter="openSite(site)"
            >
              <td>
                <strong>{{ site.name || site.id }}</strong>
                <div class="muted small-text mono">{{ site.id }}</div>
              </td>
              <td class="mono small-text">{{ site.hosts.join(', ') }}</td>
              <td>
                <span class="protection-status" :class="{ on: wafInfo(site).enabled }">
                  {{ wafInfo(site).enabled ? t('protection.statusOn') : t('protection.statusOff') }}
                </span>
              </td>
              <td class="small-text">
                <template v-if="siteBlocked(site).total > 0">
                  <span v-if="siteBlocked(site).ip" class="waf-reason ip">
                    IP {{ siteBlocked(site).ip }}
                  </span>
                  <span v-if="siteBlocked(site).ua" class="waf-reason ua">
                    UA {{ siteBlocked(site).ua }}
                  </span>
                  <span v-if="siteBlocked(site).cc" class="waf-reason cc">
                    CC {{ siteBlocked(site).cc }}
                  </span>
                </template>
                <span v-else class="muted">—</span>
              </td>
              <td class="small-text">
                <template v-if="wafInfo(site).ipCount > 0">
                  {{
                    wafInfo(site).ipMode === 'allow'
                      ? t('websites.wafModeAllow')
                      : t('websites.wafModeDeny')
                  }}
                  · {{ wafInfo(site).ipCount }}
                </template>
                <span v-else class="muted">—</span>
              </td>
              <td class="small-text">
                <template v-if="wafInfo(site).uaCount > 0">
                  {{
                    wafInfo(site).uaMode === 'allow'
                      ? t('websites.wafModeAllow')
                      : t('websites.wafModeDeny')
                  }}
                  · {{ wafInfo(site).uaCount }}
                </template>
                <span v-else class="muted">—</span>
              </td>
              <td class="small-text">
                <template v-if="wafInfo(site).ccLimit > 0">
                  {{ wafInfo(site).ccLimit }} / {{ wafInfo(site).ccWindow }}s
                </template>
                <span v-else class="muted">{{ t('protection.ccOff') }}</span>
              </td>
              <td class="protection-action">
                <button class="btn small" type="button" @click.stop="openSite(site)">
                  {{ t('protection.manage') }}
                </button>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
    </div>

    <EmptyState
      v-else
      icon="websites"
      :title="t('protection.empty')"
      :hint="t('protection.emptyHint')"
    />
  </div>
</template>
