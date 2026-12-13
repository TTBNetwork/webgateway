<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, reactive, ref, watch } from 'vue'
import AppIcon from '../components/AppIcon.vue'
import EmptyState from '../components/EmptyState.vue'
import InfoTip from '../components/InfoTip.vue'
import SelectField from '../components/SelectField.vue'
import ToggleSwitch from '../components/ToggleSwitch.vue'
import { api, type WebsiteConfig } from '../api'
import { confirmAction } from '../confirm'
import { errorMessage, formatDateTime } from '../format'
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

const form = reactive({
  enabled: false,
  ipMode: 'deny',
  ipRules: '',
  uaMode: 'deny',
  uaRules: '',
  ccLimit: 0,
  ccWindow: 60,
  ccStatus: 429,
})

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

function objectValue(value: unknown): Record<string, unknown> {
  return value && typeof value === 'object' && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : {}
}

function applyWaf(config: unknown): void {
  const waf = objectValue(objectValue(config).waf)
  const ip = objectValue(waf.ip)
  const ua = objectValue(waf.ua)
  const cc = objectValue(waf.cc)
  form.enabled = Boolean(waf.enabled)
  form.ipMode = ip.mode === 'allow' ? 'allow' : 'deny'
  form.ipRules = Array.isArray(ip.rules) ? ip.rules.map(String).join('\n') : ''
  form.uaMode = ua.mode === 'allow' ? 'allow' : 'deny'
  form.uaRules = Array.isArray(ua.rules) ? ua.rules.map(String).join('\n') : ''
  form.ccLimit = Number(cc.limit ?? 0) || 0
  form.ccWindow = Number(cc.window_secs ?? 60) || 60
  form.ccStatus = Number(cc.status) === 403 ? 403 : 429
}

async function load(): Promise<void> {
  if (!siteId.value) return
  loading.value = true
  error.value = ''
  try {
    const result = await api.website(siteId.value)
    hydrating = true
    site.value = result
    applyWaf(result.config)
    hydrating = false
    dirty.value = false
  } catch (reason) {
    site.value = null
    error.value = errorMessage(reason)
  } finally {
    loading.value = false
  }
}

function splitRules(value: string): string[] {
  return value
    .split(/\r?\n/)
    .map((rule) => rule.trim())
    .filter(Boolean)
}

async function save(): Promise<void> {
  if (!site.value || !canWrite.value || saving.value) return
  const config = { ...objectValue(site.value.config) }
  if (form.enabled) {
    const waf: Record<string, unknown> = { enabled: true }
    const ipRules = splitRules(form.ipRules)
    if (ipRules.length > 0) waf.ip = { mode: form.ipMode, rules: ipRules }
    const uaRules = splitRules(form.uaRules)
    if (uaRules.length > 0) waf.ua = { mode: form.uaMode, rules: uaRules }
    const ccLimit = Math.max(0, Math.round(form.ccLimit) || 0)
    if (ccLimit > 0) {
      waf.cc = {
        limit: Math.min(1_000_000, ccLimit),
        window_secs: Math.min(3600, Math.max(1, Math.round(form.ccWindow) || 60)),
        status: form.ccStatus === 403 ? 403 : 429,
      }
    }
    config.waf = waf
  } else {
    delete config.waf
  }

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
    </template>

    <EmptyState v-else icon="websites" :title="t('protection.notFound')" />
  </div>
</template>
