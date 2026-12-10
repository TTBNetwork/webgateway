<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import AppIcon from '../components/AppIcon.vue'
import AppModal from '../components/AppModal.vue'
import StatusBadge from '../components/StatusBadge.vue'
import { api, type TotpBindResult, type TotpStatus } from '../api'
import { confirmAction } from '../confirm'
import { errorMessage, formatDate } from '../format'
import { t, type MessageKey } from '../i18n'
import { prefs } from '../prefs'
import { session } from '../session'
import { notifySuccess } from '../toast'

const canAdmin = computed(() => ['admin', 'service'].includes(session.user?.role ?? ''))
const isService = computed(() => session.user?.role === 'service')

const proxyUrl = ref('')
const proxySaving = ref(false)
const proxyError = ref('')

const totp = ref<TotpStatus | null>(null)
const totpError = ref('')
const bindResult = ref<TotpBindResult | null>(null)
const bindOpen = ref(false)
const bindCode = ref('')
const bindError = ref('')
const bindNotice = ref('')
const binding = ref(false)
const confirming = ref(false)
const unbinding = ref(false)
const activeSection = ref('appearance')
const promptDismissed = ref(readPromptDismissed())

interface Section {
  id: string
  key: MessageKey
}

const sections = computed<Section[]>(() => {
  const items: Section[] = [
    { id: 'appearance', key: 'settings.groupAppearance' },
    { id: 'account', key: 'settings.groupAccount' },
    { id: 'security', key: 'settings.groupSecurity' },
  ]
  if (canAdmin.value) items.push({ id: 'certificate', key: 'settings.groupCertificate' })
  items.push({ id: 'api', key: 'settings.groupApi' })
  return items
})

function readPromptDismissed(): boolean {
  try {
    return localStorage.getItem('wg.totp.prompt') === 'dismissed'
  } catch {
    return false
  }
}

function dismissPrompt(): void {
  promptDismissed.value = true
  try {
    localStorage.setItem('wg.totp.prompt', 'dismissed')
  } catch {
    // Storage is optional; the prompt simply reappears next time.
  }
}

function scrollTo(id: string): void {
  activeSection.value = id
  document.getElementById(id)?.scrollIntoView({ behavior: 'smooth', block: 'start' })
}

async function loadProxy(): Promise<void> {
  if (!canAdmin.value) return
  try {
    proxyUrl.value = (await api.getAcmeProxy()).url ?? ''
  } catch (reason) {
    proxyError.value = t('settings.acmeProxyLoadFailed') + ': ' + errorMessage(reason)
  }
}

async function saveProxy(): Promise<void> {
  proxySaving.value = true
  proxyError.value = ''
  try {
    const value = proxyUrl.value.trim()
    const result = await api.updateAcmeProxy(value || null)
    proxyUrl.value = result.url ?? ''
    notifySuccess(value ? t('settings.acmeProxySaved') : t('settings.acmeProxyCleared'))
  } catch (reason) {
    proxyError.value = errorMessage(reason)
  } finally {
    proxySaving.value = false
  }
}

async function loadTotp(): Promise<void> {
  if (isService.value) return
  totpError.value = ''
  try {
    totp.value = await api.totpStatus()
  } catch (reason) {
    totpError.value = t('settings.totpLoadFailed') + ': ' + errorMessage(reason)
  }
}

async function beginBind(): Promise<void> {
  binding.value = true
  totpError.value = ''
  bindError.value = ''
  bindNotice.value = ''
  bindCode.value = ''
  try {
    // Phase 1 only stages the secret: the account stays unbound until the user
    // enters a code from the new secret in confirmTotp().
    bindResult.value = await api.bindTotp()
    bindOpen.value = true
  } catch (reason) {
    totpError.value = errorMessage(reason)
  } finally {
    binding.value = false
  }
}

async function confirmTotp(): Promise<void> {
  if (!bindResult.value) return
  const code = bindCode.value.replace(/\s+/g, '')
  if (!/^\d{6}$/.test(code)) {
    bindError.value = t('settings.totpCodeInvalid')
    return
  }
  confirming.value = true
  bindError.value = ''
  try {
    await api.confirmTotp(code)
    bindOpen.value = false
    bindResult.value = null
    bindCode.value = ''
    promptDismissed.value = true
    bindNotice.value = ''
    await loadTotp()
    notifySuccess(t('settings.totpBoundMsg'))
  } catch (reason) {
    // Keep the modal open so the user can retry with the current code.
    bindError.value = errorMessage(reason)
  } finally {
    confirming.value = false
  }
}

function closeBind(): void {
  bindOpen.value = false
  bindResult.value = null
  bindCode.value = ''
  bindError.value = ''
  // Closing without confirming is not a successful bind: no bound toast.
  bindNotice.value = t('settings.totpBindCancelled')
}

async function unbindTotp(): Promise<void> {
  if (
    !(await confirmAction({
      message: t('settings.totpUnbindConfirm'),
      confirmLabel: t('settings.totpUnbind'),
      danger: true,
    }))
  )
    return
  unbinding.value = true
  totpError.value = ''
  try {
    await api.unbindTotp()
    bindNotice.value = ''
    await loadTotp()
    notifySuccess(t('settings.totpUnboundMsg'))
  } catch (reason) {
    totpError.value = errorMessage(reason)
  } finally {
    unbinding.value = false
  }
}

async function copy(value: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(value)
    notifySuccess(t('common.copied'))
  } catch {
    // Clipboard permissions are optional; the value stays selectable.
  }
}

onMounted(() => {
  void loadProxy()
  void loadTotp()
})

function setTheme(theme: 'dark' | 'light'): void {
  prefs.theme = theme
}

function setLocale(locale: 'zh' | 'en'): void {
  prefs.locale = locale
}
</script>

<template>
  <div class="page">
    <header class="page-head">
      <div>
        <h2>{{ t('settings.title') }}</h2>
        <p class="page-subtitle">{{ t('settings.subtitle') }}</p>
      </div>
    </header>

    <div class="settings-layout">
      <nav class="card settings-nav" aria-label="Settings sections">
        <button
          v-for="section in sections"
          :key="section.id"
          type="button"
          :class="{ active: activeSection === section.id }"
          @click="scrollTo(section.id)"
        >
          {{ t(section.key) }}
        </button>
      </nav>

      <div class="settings-panels">
        <section id="appearance" class="card settings-panel">
          <div class="settings-panel-head">
            <h3>{{ t('settings.groupAppearance') }}</h3>
            <p>{{ t('settings.subtitle') }}</p>
          </div>

          <div class="settings-form">
            <div class="settings-field">
              <div class="settings-field-copy">
                <span class="settings-field-label">{{ t('settings.theme') }}</span>
                <span class="settings-field-desc">{{ t('settings.themeHint') }}</span>
              </div>
              <div class="settings-field-control">
                <div class="segmented">
                  <button
                    type="button"
                    class="segment"
                    :class="{ active: prefs.theme === 'dark' }"
                    @click="setTheme('dark')"
                  >
                    {{ t('common.dark') }}
                  </button>
                  <button
                    type="button"
                    class="segment"
                    :class="{ active: prefs.theme === 'light' }"
                    @click="setTheme('light')"
                  >
                    {{ t('common.light') }}
                  </button>
                </div>
              </div>
            </div>

            <div class="settings-field">
              <div class="settings-field-copy">
                <span class="settings-field-label">{{ t('settings.language') }}</span>
                <span class="settings-field-desc">{{ t('settings.languageHint') }}</span>
              </div>
              <div class="settings-field-control">
                <div class="segmented">
                  <button
                    type="button"
                    class="segment"
                    :class="{ active: prefs.locale === 'zh' }"
                    @click="setLocale('zh')"
                  >
                    中文
                  </button>
                  <button
                    type="button"
                    class="segment"
                    :class="{ active: prefs.locale === 'en' }"
                    @click="setLocale('en')"
                  >
                    English
                  </button>
                </div>
              </div>
            </div>
          </div>
        </section>

        <section id="account" class="card settings-panel">
          <div class="settings-panel-head">
            <h3>{{ t('settings.groupAccount') }}</h3>
          </div>

          <div class="settings-form">
            <div class="settings-field">
              <div class="settings-field-copy">
                <span class="settings-field-label">{{ t('settings.account') }}</span>
                <span class="settings-field-desc">{{ t('settings.accountHint') }}</span>
              </div>
              <div class="settings-field-control">
                <span>{{ session.user?.username ?? '—' }}</span>
              </div>
            </div>
            <div class="settings-field">
              <div class="settings-field-copy">
                <span class="settings-field-label">{{ t('settings.role') }}</span>
                <span class="settings-field-desc">{{ t('settings.roleHint') }}</span>
              </div>
              <div class="settings-field-control">
                <span class="mono">{{ session.user?.role ?? '—' }}</span>
              </div>
            </div>
            <div class="settings-field">
              <div class="settings-field-copy">
                <span class="settings-field-label">{{ t('settings.token') }}</span>
                <span class="settings-field-desc">{{ t('settings.tokenHint') }}</span>
              </div>
              <div class="settings-field-control">
                <span class="muted">{{ t('settings.tokenStored') }}</span>
              </div>
            </div>
          </div>
        </section>

        <section id="security" class="card settings-panel">
          <div class="settings-panel-head">
            <h3>{{ t('settings.groupSecurity') }}</h3>
          </div>

          <div v-if="isService" class="form-error">{{ t('settings.totpServiceDenied') }}</div>

          <template v-else>
            <div v-if="totp && !totp.bound && !promptDismissed" class="settings-prompt">
              <AppIcon name="alert" :size="16" />
              <div>
                <strong>{{ t('settings.totpUnbound') }}</strong>
                <p>{{ t('settings.totpUnboundHint') }}</p>
              </div>
              <div class="settings-prompt-actions">
                <button class="btn small" type="button" @click="dismissPrompt">
                  {{ t('settings.totpLater') }}
                </button>
                <button
                  class="btn small primary"
                  type="button"
                  :disabled="binding"
                  @click="beginBind"
                >
                  {{ t('settings.totpBind') }}
                </button>
              </div>
            </div>

            <div class="settings-form">
              <div class="settings-field">
                <div class="settings-field-copy">
                  <span class="settings-field-label">{{ t('settings.totp') }}</span>
                  <span class="settings-field-desc">{{ t('settings.totpHint') }}</span>
                </div>
                <div class="settings-field-control">
                  <StatusBadge
                    :status="totp?.bound ? 'success' : 'warning'"
                    :label="totp?.bound ? t('settings.totpBound') : t('settings.totpUnbound')"
                  />
                  <button
                    v-if="totp?.bound"
                    class="btn small"
                    type="button"
                    :disabled="unbinding"
                    @click="unbindTotp"
                  >
                    {{ t('settings.totpUnbind') }}
                  </button>
                  <button
                    class="btn small primary"
                    type="button"
                    :disabled="binding"
                    @click="beginBind"
                  >
                    {{ totp?.bound ? t('settings.totpRebind') : t('settings.totpBind') }}
                  </button>
                </div>
              </div>
            </div>

            <p v-if="totp?.bound" class="settings-meta muted small-text">
              {{ t('settings.totpEnrolledAt') }} {{ formatDate(totp.enrolled_at) }} ·
              {{ t('settings.totpDevices', { count: totp.devices }) }}
            </p>
            <p v-if="bindNotice" class="settings-meta muted small-text">{{ bindNotice }}</p>
            <p v-if="totpError" class="form-error">{{ totpError }}</p>
          </template>
        </section>

        <section v-if="canAdmin" id="certificate" class="card settings-panel">
          <div class="settings-panel-head">
            <h3>{{ t('settings.groupCertificate') }}</h3>
          </div>

          <div class="settings-form">
            <div class="settings-field">
              <div class="settings-field-copy">
                <span class="settings-field-label">{{ t('settings.acmeProxy') }}</span>
                <span class="settings-field-desc">{{ t('settings.acmeProxyHint') }}</span>
              </div>
              <div class="settings-field-control">
                <input
                  v-model="proxyUrl"
                  class="input"
                  :placeholder="t('settings.acmeProxyPlaceholder')"
                  autocomplete="off"
                />
                <button class="btn" type="button" :disabled="proxySaving" @click="saveProxy">
                  {{ proxySaving ? t('websites.saving') : t('common.save') }}
                </button>
              </div>
            </div>
          </div>
          <p v-if="proxyError" class="form-error">{{ proxyError }}</p>
        </section>

        <section id="api" class="card settings-panel">
          <div class="settings-panel-head">
            <h3>{{ t('settings.groupApi') }}</h3>
          </div>

          <div class="settings-form">
            <div class="settings-field">
              <div class="settings-field-copy">
                <span class="settings-field-label">{{ t('settings.groupApi') }}</span>
                <span class="settings-field-desc">{{ t('settings.apiHint') }}</span>
              </div>
              <div class="settings-field-control">
                <a class="btn small" href="/api/openapi.json" target="_blank" rel="noopener">
                  <AppIcon name="arrow" :size="13" />
                  {{ t('settings.apiOpen') }}
                </a>
              </div>
            </div>
          </div>
        </section>
      </div>
    </div>

    <AppModal v-if="bindOpen && bindResult" :title="t('settings.totp')" @close="closeBind">
      <p class="muted small-text">{{ t('settings.totpCopyHint') }}</p>

      <div class="settings-qr-wrap">
        <div class="settings-qr" v-html="bindResult.qr_svg"></div>
        <p class="muted small-text">{{ t('settings.totpScanHint') }}</p>
        <p class="muted small-text">
          {{ t('settings.totpExpires') }} {{ formatDate(bindResult.expires_at) }}
        </p>
      </div>

      <div class="settings-secret">
        <span class="field-label">{{ t('settings.totpSecret') }}</span>
        <div class="settings-secret-row">
          <code>{{ bindResult.secret }}</code>
          <button class="btn small" type="button" @click="copy(bindResult.secret)">
            {{ t('common.copy') }}
          </button>
        </div>
        <p class="muted small-text">{{ t('settings.totpSecretHint') }}</p>
      </div>

      <div class="settings-secret">
        <span class="field-label">{{ t('settings.totpOtpauth') }}</span>
        <div class="settings-secret-row">
          <code class="settings-secret-url">{{ bindResult.otpauth_url }}</code>
          <button class="btn small" type="button" @click="copy(bindResult.otpauth_url)">
            {{ t('common.copy') }}
          </button>
        </div>
      </div>

      <div class="settings-secret">
        <label class="field-label" for="totp-confirm-code">{{ t('settings.totpCode') }}</label>
        <div class="settings-secret-row">
          <input
            id="totp-confirm-code"
            v-model="bindCode"
            class="input settings-code-input"
            inputmode="numeric"
            autocomplete="one-time-code"
            maxlength="6"
            :placeholder="t('settings.totpCodePlaceholder')"
            :disabled="confirming"
            @keyup.enter="confirmTotp"
          />
          <button
            class="btn primary"
            type="button"
            :disabled="confirming || !bindCode"
            @click="confirmTotp"
          >
            {{ confirming ? t('settings.totpConfirming') : t('settings.totpConfirm') }}
          </button>
        </div>
        <p class="muted small-text">{{ t('settings.totpCodeHint') }}</p>
        <p v-if="bindError" class="form-error">{{ bindError }}</p>
      </div>

      <template #footer>
        <button class="btn" type="button" :disabled="confirming" @click="closeBind">
          {{ t('common.cancel') }}
        </button>
        <button
          class="btn primary"
          type="button"
          :disabled="confirming || !bindCode"
          @click="confirmTotp"
        >
          {{ confirming ? t('settings.totpConfirming') : t('settings.totpConfirm') }}
        </button>
      </template>
    </AppModal>
  </div>
</template>

<style scoped>
.settings-qr-wrap {
  display: flex;
  flex-direction: column;
  align-items: flex-start;
  gap: 6px;
  margin-bottom: 14px;
}

.settings-qr {
  display: inline-flex;
  padding: 10px;
  border-radius: var(--radius-sm);
  background: #ffffff;
  line-height: 0;
}

.settings-qr :deep(svg) {
  width: 220px;
  height: auto;
  max-width: 100%;
}

.settings-code-input {
  max-width: 180px;
  font-family: var(--mono);
  font-size: 18px;
  letter-spacing: 0.2em;
  text-align: center;
}
</style>
