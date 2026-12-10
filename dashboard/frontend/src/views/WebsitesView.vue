<script setup lang="ts">
import { computed, ref } from 'vue'
import AppIcon from '../components/AppIcon.vue'
import EmptyState from '../components/EmptyState.vue'
import { api, type Website } from '../api'
import { confirmAction } from '../confirm'
import { usePolling } from '../composables/usePolling'
import { errorMessage, formatBytes, formatNumber } from '../format'
import { t } from '../i18n'
import { navigate } from '../router'
import { session } from '../session'

const items = ref<Website[]>([])
const loading = ref(false)
const error = ref('')
const search = ref('')

const canAdmin = computed(() => ['admin', 'service'].includes(session.user?.role ?? ''))

const filtered = computed(() => {
  const needle = search.value.trim().toLowerCase()
  if (!needle) return items.value
  return items.value.filter((item) => {
    const haystack = [item.id, item.name ?? '', ...item.hosts].join(' ').toLowerCase()
    return haystack.includes(needle)
  })
})

function backendCount(value: unknown): number {
  return Array.isArray(value) ? value.length : 0
}

function siteTitle(item: Website): string {
  return item.name || item.hosts[0] || item.id
}

function formatPorts(ports: number[]): string {
  if (ports.length === 0) return t('websites.portNone')
  return ports.map((port) => (port === 443 ? '443/HTTPS' : String(port))).join(' · ')
}

function cacheEnabled(item: Website): boolean {
  const config = item.config as Record<string, unknown> | null
  const cache = config?.cache as Record<string, unknown> | undefined
  return Boolean(cache?.enabled)
}

function staticEnabled(item: Website): boolean {
  const config = item.config as Record<string, unknown> | null
  const staticConfig = config?.static as Record<string, unknown> | undefined
  return Boolean(staticConfig?.enabled)
}

function healthEnabled(item: Website): boolean {
  const config = item.config as Record<string, unknown> | null
  const health = config?.health_check as Record<string, unknown> | undefined
  return Boolean(health?.enabled)
}

function openCreate(): void {
  navigate('/websites/new')
}

function openSite(item: Website): void {
  navigate('/websites/' + encodeURIComponent(item.id))
}

function removeFromMenu(item: Website, event: MouseEvent): void {
  const details = (event.currentTarget as HTMLElement | null)?.closest('details')
  if (details) details.open = false
  void remove(item)
}

async function remove(item: Website): Promise<void> {
  if (
    !(await confirmAction({
      message: t('websites.deleteConfirm', { name: item.name || item.id }),
      confirmLabel: t('common.delete'),
      danger: true,
    }))
  )
    return
  error.value = ''
  try {
    await api.deleteWebsite(item.id)
    await load()
  } catch (reason) {
    error.value = errorMessage(reason)
  }
}

async function load(): Promise<void> {
  loading.value = true
  error.value = ''
  try {
    items.value = await api.websites()
  } catch (reason) {
    error.value = errorMessage(reason)
  } finally {
    loading.value = false
  }
}

usePolling(load)
</script>

<template>
  <div class="page">
    <header class="page-head">
      <div>
        <h2>{{ t('websites.title') }}</h2>
        <p class="page-subtitle">{{ t('websites.subtitle') }}</p>
      </div>
      <div class="page-actions">
        <label class="search-box">
          <AppIcon name="search" :size="15" />
          <input v-model="search" type="search" :placeholder="t('websites.search')" />
        </label>
        <button v-if="canAdmin" class="btn primary" type="button" @click="openCreate">
          <AppIcon name="plus" :size="15" />
          {{ t('websites.add') }}
        </button>
      </div>
    </header>

    <div v-if="error" class="error-banner">
      <AppIcon name="alert" :size="16" />
      <span>{{ error }}</span>
    </div>

    <div v-if="loading && items.length === 0" class="loading">{{ t('common.loading') }}…</div>

    <div v-else-if="filtered.length" class="site-grid">
      <article v-for="item in filtered" :key="item.id" class="card site-card">
        <div class="site-side">
          <span class="site-avatar"><AppIcon name="websites" :size="22" /></span>
          <span class="site-mode">{{ t('websites.proxyMode') }}</span>
          <div class="site-stats">
            <div class="site-stat">
              <span>{{ t('websites.requestsToday') }}</span>
              <strong>{{ formatNumber(item.today_requests) }}</strong>
            </div>
            <div class="site-stat">
              <span>{{ t('websites.todayTraffic') }}</span>
              <strong>{{ formatBytes(item.today_traffic) }}</strong>
            </div>
          </div>
        </div>

        <div class="site-main">
          <div class="site-card-head">
            <button
              class="site-title-btn"
              type="button"
              :title="siteTitle(item)"
              @click="openSite(item)"
            >
              <h3>{{ siteTitle(item) }}</h3>
            </button>
            <div class="site-card-actions">
              <button class="btn text small" type="button" @click="openSite(item)">
                {{ t('websites.open') }}
                <AppIcon name="arrow" :size="13" />
              </button>
              <details v-if="canAdmin" class="site-menu">
                <summary class="site-menu-trigger" :aria-label="t('common.actions')">
                  <AppIcon name="more" :size="16" />
                </summary>
                <div class="site-menu-list">
                  <button class="danger" type="button" @click="removeFromMenu(item, $event)">
                    {{ t('websites.delete') }}
                  </button>
                </div>
              </details>
            </div>
          </div>

          <div class="site-meta">
            <div class="site-meta-row">
              <span class="site-meta-label">
                <AppIcon name="websites" :size="13" />
                {{ t('websites.domain') }}
              </span>
              <strong :title="item.hosts.join(', ')">{{ item.hosts.join(', ') || '—' }}</strong>
            </div>
            <div class="site-meta-row">
              <span class="site-meta-label">
                <AppIcon name="gateways" :size="13" />
                {{ t('websites.ports') }}
              </span>
              <strong>{{ formatPorts(item.ports) }}</strong>
            </div>
          </div>

          <div class="site-features">
            <span v-if="staticEnabled(item)" class="site-pill">{{ t('websites.static') }}</span>
            <span v-if="cacheEnabled(item)" class="site-pill">{{ t('websites.cache') }}</span>
            <span v-if="healthEnabled(item)" class="site-pill">{{ t('websites.health') }}</span>
            <span class="site-pill">
              {{ t('websites.backends') }} {{ backendCount(item.backends) }}
            </span>
          </div>
        </div>
      </article>
    </div>

    <EmptyState
      v-else-if="!loading"
      icon="websites"
      :title="search ? t('common.empty') : t('websites.empty')"
    />
  </div>
</template>
