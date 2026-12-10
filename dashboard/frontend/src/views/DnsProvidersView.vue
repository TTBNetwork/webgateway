<script setup lang="ts">
import { computed, ref } from 'vue'
import AppIcon from '../components/AppIcon.vue'
import EmptyState from '../components/EmptyState.vue'
import AppModal from '../components/AppModal.vue'
import SelectField from '../components/SelectField.vue'
import { api, type DnsProvider } from '../api'
import { confirmAction } from '../confirm'
import { usePolling } from '../composables/usePolling'
import { errorMessage } from '../format'
import { t } from '../i18n'
import { session } from '../session'
import { notifySuccess } from '../toast'

const items = ref<DnsProvider[]>([])
const loading = ref(false)
const error = ref('')

const showForm = ref(false)
const name = ref('')
const domains = ref('')
const kind = ref('tencent')
const secretId = ref('')
const secretKey = ref('')
const submitting = ref(false)
const formError = ref('')

const canAdmin = computed(() => ['admin', 'service'].includes(session.user?.role ?? ''))
const kindOptions = computed(() => [{ value: 'tencent', label: t('dns.tencent') }])

async function load(): Promise<void> {
  loading.value = true
  error.value = ''
  try {
    items.value = await api.dnsProviders()
  } catch (reason) {
    error.value = errorMessage(reason)
  } finally {
    loading.value = false
  }
}

usePolling(load, 30_000)

function openCreate(): void {
  name.value = ''
  domains.value = ''
  kind.value = 'tencent'
  secretId.value = ''
  secretKey.value = ''
  formError.value = ''
  showForm.value = true
}

async function submit(): Promise<void> {
  formError.value = ''
  const domainList = domains.value
    .split(/[\s,]+/)
    .map((value) => value.trim())
    .filter(Boolean)
  if (domainList.length === 0) {
    formError.value = t('dns.required')
    return
  }
  submitting.value = true
  try {
    await api.createDnsProvider({
      name: name.value.trim() || undefined,
      domains: domainList,
      kind: kind.value,
      from_env: false,
      secret_id: secretId.value.trim() || undefined,
      secret_key: secretKey.value.trim() || undefined,
    })
    showForm.value = false
    notifySuccess(t('dns.created'))
    await load()
  } catch (reason) {
    formError.value = errorMessage(reason)
  } finally {
    submitting.value = false
  }
}

async function remove(item: DnsProvider): Promise<void> {
  const label = item.name || item.domains.join(', ') || item.id
  if (
    !(await confirmAction({
      message: t('dns.deleteConfirm', { name: label }),
      confirmLabel: t('common.delete'),
      danger: true,
    }))
  )
    return
  try {
    await api.deleteDnsProvider(item.id)
    notifySuccess(t('dns.deleted'))
    await load()
  } catch (reason) {
    error.value = errorMessage(reason)
  }
}
</script>

<template>
  <div class="page">
    <header class="page-head">
      <div>
        <h2>{{ t('dns.title') }}</h2>
        <p class="page-subtitle">{{ t('dns.subtitle') }}</p>
      </div>
      <div class="page-actions">
        <button v-if="canAdmin" class="btn primary" type="button" @click="openCreate">
          <AppIcon name="plus" :size="15" />
          {{ t('dns.add') }}
        </button>
      </div>
    </header>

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
              <th>{{ t('dns.name') }}</th>
              <th>{{ t('dns.kind') }}</th>
              <th>{{ t('dns.domains') }}</th>
              <th>{{ t('common.actions') }}</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="item in items" :key="item.id">
              <td>
                <div class="entity">
                  <span class="entity-icon"><AppIcon name="dns" :size="17" /></span>
                  <div>
                    <strong>{{ item.name || item.id }}</strong>
                    <div class="muted small-text mono">{{ item.id }}</div>
                  </div>
                </div>
              </td>
              <td>
                <span class="badge badge-info">{{ item.kind }}</span>
              </td>
              <td>
                <div class="chips">
                  <span v-for="domain in item.domains" :key="domain" class="chip">
                    {{ domain }}
                  </span>
                </div>
              </td>
              <td>
                <button
                  v-if="canAdmin"
                  class="btn small text danger"
                  type="button"
                  @click="remove(item)"
                >
                  {{ t('dns.delete') }}
                </button>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
    </div>

    <EmptyState v-else-if="!loading" icon="dns" :title="t('dns.empty')" />

    <AppModal v-if="showForm" :title="t('dns.add')" @close="showForm = false">
      <div class="form-grid">
        <label class="field">
          <span class="field-label">{{ t('dns.name') }}</span>
          <input v-model="name" class="input" :placeholder="t('dns.nameHint')" />
        </label>
        <label class="field">
          <span class="field-label">{{ t('dns.kind') }}</span>
          <SelectField v-model="kind" :options="kindOptions" />
        </label>
        <label class="field field-wide">
          <span class="field-label">{{ t('dns.domains') }}</span>
          <input v-model="domains" class="input" :placeholder="t('dns.domainsHint')" />
        </label>
        <label class="field">
          <span class="field-label">{{ t('dns.secretId') }}</span>
          <input v-model="secretId" class="input" autocomplete="off" />
        </label>
        <label class="field">
          <span class="field-label">{{ t('dns.secretKey') }}</span>
          <input v-model="secretKey" class="input" type="password" autocomplete="new-password" />
        </label>
        <div v-if="formError" class="form-error field-wide">{{ formError }}</div>
      </div>
      <template #footer>
        <button class="btn" type="button" @click="showForm = false">
          {{ t('certs.cancel') }}
        </button>
        <button class="btn primary" type="button" :disabled="submitting" @click="submit">
          {{ submitting ? t('dns.creating') : t('dns.create') }}
        </button>
      </template>
    </AppModal>
  </div>
</template>
