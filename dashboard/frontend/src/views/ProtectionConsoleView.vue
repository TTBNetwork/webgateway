<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, reactive, ref, watch } from 'vue'
import AppIcon from '../components/AppIcon.vue'
import EmptyState from '../components/EmptyState.vue'
import InfoTip from '../components/InfoTip.vue'
import SelectField from '../components/SelectField.vue'
import StatusBadge from '../components/StatusBadge.vue'
import ToggleSwitch from '../components/ToggleSwitch.vue'
import { api, type AccessLog, type WafCount, type WebsiteConfig } from '../api'
import { confirmAction } from '../confirm'
import { errorMessage, formatDateTime } from '../format'
import { applyWafToConfig, emptyWafForm, wafFromConfig, type WafForm } from '../lib/waf'
import { t } from '../i18n'
import { navigate, route, setNavigationGuard } from '../router'
import { session } from '../session'
import { notifySuccess } from '../toast'

const siteId = computed(() => {
  const path = route.path
  if (!path.startsWith('/protection/')) return ''
  return decodeURIComponent(path.slice('/protection/'.length).replace(/\/+$/, ''))
})

const site = ref<WebsiteConfig | null>(null)
const loading = ref(true)
const error = ref('')
const saving = ref(false)
const dirty = ref(false)
const stats = ref<WafCount>({ ip: 0, ua: 0, cc: 0, total: 0 })
const blockedLogs = ref<AccessLog[]>([])
const blockedTotal = ref(0)
const blockedLoading = ref(false)

const form = reactive<WafForm>(emptyWafForm())

const canWrite = computed(() => ['admin', 'service'].includes(session.user?.role ?? ''))
const wafModeOptions = computed(() => [
  { value: 'deny', label: t('websites.wafModeDeny') },
  { value: 'allow', label: t('websites.wafModeAllow') },
])
const wafStatusOptions = computed(() => [
  { value: 429, label: '429 Too Many Requests' },
  { value: 403, label: '403 Forbidden' },
])

let hydrating = false
watch(
  form,
  () => {
    if (!hydrating) dirty.value = true
  },
  { deep: true, flush: 'sync' },
)

async function load(): Promise<void> {
  if (!siteId.value) return
  loading.value = true
  error.value = ''
  try {
    const result = await api.website(siteId.value)
    hydrating = true
    site.value = result
    Object.assign(form, wafFromConfig(result.config))
    hydrating = false
    dirty.value = false
  } catch (reason) {
    site.value = null
    error.value = errorMessage(reason)
  } finally {
    loading.value = false
  }
  if (site.value) void loadEvents()
}

async function loadEvents(): Promise<void> {
  if (!siteId.value) return
  blockedLoading.value = true
  try {
    const [summary, logs] = await Promise.all([
      api.wafSummary(1).catch(() => null),
      api.logsPage(20, 1, { website_id: siteId.value, blocked: true }),
    ])
    stats.value = summary?.sites[siteId.value] ?? { ip: 0, ua: 0, cc: 0, total: 0 }
    blockedLogs.value = logs.items
    blockedTotal.value = logs.total
  } catch {
    // Keep the previous event list; the editor remains usable.
  } finally {
    blockedLoading.value = false
  }
}

function wafReasonLabel(reason: string | null): string {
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

function userAgent(log: AccessLog): string {
  const value = log.request_headers?.['user-agent']
  return typeof value === 'string' ? value : '—'
}

async function save(): Promise<void> {
  if (!site.value || !canWrite.value || saving.value) return
  const config = applyWafToConfig(site.value.config, form)

  saving.value = true
  error.value = ''
  try {
    await api.updateWebsite(site.value.id, {
      name: site.value.name ?? undefined,
      hosts: site.value.hosts,
      ports: site.value.ports,
      backends: site.value.backends,
      config,
    })
    notifySuccess(t('protection.saved'))
    await load()
  } catch (reason) {
    error.value = errorMessage(reason)
  } finally {
    saving.value = false
  }
}

function goBack(): void {
  void navigate('/protection')
}

function openSiteConfig(): void {
  if (!site.value) return
  void navigate('/websites/' + encodeURIComponent(site.value.id))
}

function openLogs(): void {
  void navigate('/logs')
}

function handleBeforeUnload(event: BeforeUnloadEvent): void {
  if (!dirty.value) return
  event.preventDefault()
  event.returnValue = ''
}

onMounted(() => {
  window.addEventListener('beforeunload', handleBeforeUnload)
  setNavigationGuard(async () => {
    if (!dirty.value) return true
    return await confirmAction({
      message: t('protection.discardConfirm'),
      confirmLabel: t('common.discardChanges'),
      danger: true,
    })
  })
  void load()
})

onBeforeUnmount(() => {
  setNavigationGuard(null)
  window.removeEventListener('beforeunload', handleBeforeUnload)
})
</script>

<template>
  <div class="page protection-console">
    <header class="page-head">
      <div class="protection-head">
        <button class="icon-btn" type="button" :aria-label="t('protection.back')" @click="goBack">
          <AppIcon name="back" :size="17" />
        </button>
        <div>
          <h2>{{ site?.name || siteId || t('protection.title') }}</h2>
          <p class="page-subtitle">
            {{ site?.hosts.join(', ') || '' }}
            <template v-if="site?.updated_at"> · {{ formatDateTime(site.updated_at) }}</template>
          </p>
        </div>
      </div>
      <div class="page-actions">
        <button v-if="site" class="btn small" type="button" @click="openSiteConfig">
          {{ t('protection.siteConfig') }}
        </button>
        <button
          v-if="canWrite"
          class="btn primary"
          type="button"
          :disabled="saving || !dirty"
          @click="save"
        >
          {{ saving ? t('common.saving') : t('common.save') }}
        </button>
      </div>
    </header>

    <div v-if="error" class="error-banner">
      <AppIcon name="alert" :size="16" />
      <span>{{ error }}</span>
    </div>

    <div v-if="loading" class="loading">{{ t('common.loading') }}…</div>

    <template v-else-if="site">
      <p v-if="!canWrite" class="filter-note">{{ t('protection.readOnly') }}</p>

      <section class="card console-card protection-card" data-testid="waf-editor">
        <div class="section-head">
          <div>
            <h3 class="label-with-tip">
              {{ t('websites.waf') }}
              <InfoTip :text="t('websites.wafHint')" />
            </h3>
            <p class="field-note">{{ t('websites.wafSubtitle') }}</p>
          </div>
          <ToggleSwitch
            v-model="form.enabled"
            :label="t('websites.wafEnabled')"
            :disabled="!canWrite"
          />
        </div>

        <template v-if="form.enabled">
          <div class="form-grid">
            <label class="field">
              <span class="field-label">{{ t('websites.wafIpMode') }}</span>
              <SelectField v-model="form.ipMode" :options="wafModeOptions" :disabled="!canWrite" />
            </label>
            <label class="field">
              <span class="field-label">{{ t('websites.wafUaMode') }}</span>
              <SelectField v-model="form.uaMode" :options="wafModeOptions" :disabled="!canWrite" />
            </label>
          </div>

          <label class="field">
            <span class="field-label">{{ t('websites.wafIpRules') }}</span>
            <textarea
              v-model="form.ipRules"
              class="input mono waf-rules"
              :placeholder="t('websites.wafIpPlaceholder')"
              :readonly="!canWrite"
            ></textarea>
            <span class="field-note">{{ t('websites.wafIpHint') }}</span>
          </label>

          <label class="field">
            <span class="field-label">{{ t('websites.wafUaRules') }}</span>
            <textarea
              v-model="form.uaRules"
              class="input mono waf-rules"
              :placeholder="t('websites.wafUaPlaceholder')"
              :readonly="!canWrite"
            ></textarea>
            <span class="field-note">{{ t('websites.wafUaHint') }}</span>
          </label>

          <div class="form-grid">
            <label class="field">
              <span class="field-label">{{ t('websites.wafCcLimit') }}</span>
              <input
                v-model.number="form.ccLimit"
                class="input"
                type="number"
                min="0"
                max="1000000"
                :readonly="!canWrite"
              />
            </label>
            <label class="field">
              <span class="field-label">{{ t('websites.wafCcWindow') }}</span>
              <input
                v-model.number="form.ccWindow"
                class="input"
                type="number"
                min="1"
                max="3600"
                :readonly="!canWrite"
              />
            </label>
            <label class="field">
              <span class="field-label">{{ t('websites.wafCcStatus') }}</span>
              <SelectField
                v-model="form.ccStatus"
                :options="wafStatusOptions"
                :disabled="!canWrite"
              />
            </label>
          </div>
          <p class="field-note">{{ t('websites.wafCcHint') }}</p>
        </template>
        <p v-else class="muted small-text">{{ t('websites.wafHint') }}</p>
      </section>

      <section class="card console-card protection-events" data-testid="waf-events">
        <div class="section-head">
          <div>
            <h3>{{ t('protection.eventsTitle') }}</h3>
            <p class="field-note">{{ t('protection.eventsHint') }}</p>
          </div>
          <div class="protection-event-totals">
            <span class="waf-reason ip">IP {{ stats.ip }}</span>
            <span class="waf-reason ua">UA {{ stats.ua }}</span>
            <span class="waf-reason cc">CC {{ stats.cc }}</span>
          </div>
        </div>

        <div v-if="blockedLoading && blockedLogs.length === 0" class="muted small-text">
          {{ t('common.loading') }}…
        </div>
        <div v-else-if="blockedLogs.length === 0" class="muted small-text">
          {{ t('protection.eventsEmpty') }}
        </div>
        <div v-else class="table-wrap">
          <table>
            <thead>
              <tr>
                <th>{{ t('protection.time') }}</th>
                <th>{{ t('protection.statusCode') }}</th>
                <th>{{ t('protection.reason') }}</th>
                <th>{{ t('protection.client') }}</th>
                <th>{{ t('protection.request') }}</th>
                <th>{{ t('protection.userAgent') }}</th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="log in blockedLogs" :key="log.id">
                <td class="muted small-text nowrap">{{ formatDateTime(log.requested_at) }}</td>
                <td><StatusBadge :status="log.status" /></td>
                <td>
                  <span class="waf-reason" :class="log.waf_reason || 'none'">
                    {{ wafReasonLabel(log.waf_reason) }}
                  </span>
                </td>
                <td class="mono small-text">{{ log.remote_addr }}</td>
                <td>
                  <span class="method">{{ log.method }}</span>
                  <span class="mono small-text">{{ log.host }}{{ log.path }}</span>
                </td>
                <td class="small-text">{{ userAgent(log) }}</td>
              </tr>
            </tbody>
          </table>
        </div>

        <div class="protection-events-foot">
          <span class="muted small-text">
            {{ t('protection.eventsTotal', { total: blockedTotal }) }}
          </span>
          <button class="btn small" type="button" @click="openLogs">
            {{ t('protection.viewLogs') }}
          </button>
        </div>
      </section>
    </template>

    <EmptyState v-else icon="websites" :title="t('protection.notFound')" />
  </div>
</template>
