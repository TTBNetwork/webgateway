<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { api } from '../api'
import { errorMessage } from '../format'
import { t } from '../i18n'
import { prefs } from '../prefs'
import { session } from '../session'
import { notifySuccess } from '../toast'

const canAdmin = computed(() => ['admin', 'service'].includes(session.user?.role ?? ''))
const proxyUrl = ref('')
const proxySaving = ref(false)
const proxyError = ref('')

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

onMounted(loadProxy)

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
      <h2>{{ t('settings.title') }}</h2>
    </header>

    <div class="settings-grid">
      <section class="card setting-card">
        <div class="card-header">
          <h3>{{ t('settings.appearance') }}</h3>
        </div>

        <div class="setting-row">
          <span>{{ t('settings.theme') }}</span>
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

        <div class="setting-row">
          <span>{{ t('settings.language') }}</span>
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
      </section>

      <section class="card setting-card">
        <div class="card-header">
          <h3>{{ t('settings.security') }}</h3>
        </div>

        <dl class="kv">
          <div>
            <dt>{{ t('settings.account') }}</dt>
            <dd>{{ session.user?.username ?? '—' }}</dd>
          </div>
          <div>
            <dt>{{ t('settings.role') }}</dt>
            <dd class="mono">{{ session.user?.role ?? '—' }}</dd>
          </div>
        </dl>
      </section>

      <section v-if="canAdmin" class="card setting-card">
        <div class="card-header">
          <h3>{{ t('settings.acmeProxy') }}</h3>
        </div>

        <div class="proxy-form">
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
        <p v-if="proxyError" class="form-error">{{ proxyError }}</p>
      </section>
    </div>
  </div>
</template>
