<script setup lang="ts">
import { computed, ref } from 'vue'
import AppIcon from '../components/AppIcon.vue'
import AppModal from '../components/AppModal.vue'
import EmptyState from '../components/EmptyState.vue'
import SelectField from '../components/SelectField.vue'
import StatusBadge from '../components/StatusBadge.vue'
import { api, type Certificate, type DnsProvider } from '../api'
import { confirmAction } from '../confirm'
import { usePolling } from '../composables/usePolling'
import { daysUntil, errorMessage, formatDate, formatRelative } from '../format'
import { t } from '../i18n'
import { notifySuccess } from '../toast'

type CertStatus = 'pending' | 'valid' | 'expiring' | 'expired' | 'unknown'

const items = ref<Certificate[]>([])
const providers = ref<DnsProvider[]>([])
const loading = ref(false)
const error = ref('')

const showForm = ref(false)
const mode = ref<'auto' | 'manual'>('auto')
const name = ref('')
const hosts = ref('')
const email = ref('')
const zone = ref('')
const dnsProviderId = ref('')
const fullchain = ref('')
const privateKey = ref('')
const submitting = ref(false)
const formError = ref('')
const formSuccess = ref('')

const providerOptions = computed(() =>
  providers.value.map((provider) => ({
    value: provider.id,
    label: provider.name || provider.domains.join(', ') || provider.id,
    hint: provider.domains.join(', '),
  })),
)

function certificateStatus(item: Certificate): CertStatus {
  if (item.status === 'pending') return 'pending'
  if (item.status === 'expired') return 'expired'
  if (item.status === 'expiring') return 'expiring'
  if (item.status === 'valid') return 'valid'
  const days = daysUntil(item.expires_at)
  if (days === null) return 'unknown'
  if (days < 0) return 'expired'
  if (days <= 30) return 'expiring'
  return 'valid'
}

function statusLabel(status: CertStatus): string {
  if (status === 'pending') return t('certs.pending')
  if (status === 'valid') return t('certs.valid')
  if (status === 'expiring') return t('certs.expiring')
  if (status === 'expired') return t('certs.expired')
  return t('certs.unknown')
}

// Ordered ACME stages shown while a certificate is being issued (A-05).
const issuanceSteps = ['account', 'order', 'challenge', 'dns', 'validation', 'issue', 'download']

function stageIndex(item: Certificate): number {
  if (item.issuance_stage === 'done') return issuanceSteps.length
  return issuanceSteps.indexOf(item.issuance_stage ?? '')
}

function stageLabel(stage: string): string {
  switch (stage) {
    case 'account':
      return t('certs.stage.account')
    case 'order':
      return t('certs.stage.order')
    case 'challenge':
      return t('certs.stage.challenge')
    case 'dns':
      return t('certs.stage.dns')
    case 'validation':
      return t('certs.stage.validation')
    case 'issue':
      return t('certs.stage.issue')
    case 'download':
      return t('certs.stage.download')
    default:
      return t('certs.stage.queued')
  }
}

function expiryHint(expires: string | null): string {
  const days = daysUntil(expires)
  if (days === null) return '—'
  return days < 0 ? t('certs.daysExpired', { days: Math.abs(days) }) : t('certs.daysLeft', { days })
}

function parseHosts(value: string): string[] {
  return value
    .split(/[\s,]+/)
    .map((host) => host.trim())
    .filter(Boolean)
}

function resetForm(): void {
  mode.value = 'auto'
  name.value = ''
  hosts.value = ''
  email.value = ''
  zone.value = ''
  dnsProviderId.value = ''
  fullchain.value = ''
  privateKey.value = ''
  formError.value = ''
  formSuccess.value = ''
}

function openForm(): void {
  resetForm()
  const firstProvider = providers.value[0]
  if (providers.value.length === 1 && firstProvider) dnsProviderId.value = firstProvider.id
  showForm.value = true
}

async function load(): Promise<void> {
  loading.value = true
  error.value = ''
  try {
    const [certificates, dnsProviders] = await Promise.all([api.certificates(), api.dnsProviders()])
    items.value = certificates
    providers.value = dnsProviders
  } catch (reason) {
    error.value = errorMessage(reason)
  } finally {
    loading.value = false
  }
}

async function submit(): Promise<void> {
  formError.value = ''
  formSuccess.value = ''
  submitting.value = true
  try {
    const hostnames = parseHosts(hosts.value)
    if (mode.value === 'auto') {
      if (hostnames.length === 0) {
        throw new Error(t('certs.hostsRequired'))
      }
      if (!dnsProviderId.value) {
        throw new Error(t('certs.providerRequired'))
      }
      await api.issueCertificate({
        name: name.value.trim() || undefined,
        hostnames,
        email: email.value.trim() || undefined,
        dns_provider_id: dnsProviderId.value || undefined,
        dns_zone: zone.value.trim() || undefined,
      })
      formSuccess.value = t('certs.queued')
      notifySuccess(t('certs.queued'))
    } else {
      if (!fullchain.value.trim() || !privateKey.value.trim()) {
        throw new Error(t('certs.pemRequired'))
      }
      await api.uploadCertificate({
        name: name.value.trim() || undefined,
        hostnames: hostnames.length ? hostnames : undefined,
        fullchain: fullchain.value,
        private_key: privateKey.value,
      })
      formSuccess.value = t('certs.uploaded')
      notifySuccess(t('certs.uploaded'))
    }
    fullchain.value = ''
    privateKey.value = ''
    await load()
  } catch (reason) {
    formError.value = errorMessage(reason)
  } finally {
    submitting.value = false
  }
}

async function reissue(item: Certificate): Promise<void> {
  error.value = ''
  try {
    await api.reissueCertificate(item.id)
    notifySuccess(t('certs.reissue'))
    await load()
  } catch (reason) {
    error.value = errorMessage(reason)
  }
}

async function remove(item: Certificate): Promise<void> {
  if (
    !(await confirmAction({
      message: t('certs.deleteConfirm'),
      confirmLabel: t('common.delete'),
      danger: true,
    }))
  )
    return
  error.value = ''
  try {
    await api.deleteCertificate(item.id)
    await load()
  } catch (reason) {
    error.value = errorMessage(reason)
  }
}

usePolling(load, 20_000)
</script>

<template>
  <div class="page">
    <header class="page-head">
      <div>
        <h2>{{ t('certs.title') }}</h2>
        <p class="page-subtitle">{{ t('certs.subtitle') }}</p>
      </div>
      <div class="page-actions">
        <button class="btn primary" type="button" @click="openForm">
          <AppIcon name="plus" :size="15" />
          {{ t('certs.add') }}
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
              <th>{{ t('certs.hostnames') }}</th>
              <th>{{ t('certs.status') }}</th>
              <th>{{ t('certs.expires') }}</th>
              <th>{{ t('common.actions') }}</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="item in items" :key="item.id">
              <td>
                <div class="entity">
                  <span class="entity-icon"><AppIcon name="certificates" :size="17" /></span>
                  <div>
                    <strong>{{ item.name || item.id }}</strong>
                    <div class="chips">
                      <span v-for="host in item.hostnames" :key="host" class="chip">{{
                        host
                      }}</span>
                    </div>
                  </div>
                </div>
              </td>
              <td>
                <StatusBadge
                  :status="
                    certificateStatus(item) === 'pending' ? 'pending' : certificateStatus(item)
                  "
                  :label="statusLabel(certificateStatus(item))"
                />
                <div v-if="item.last_error" class="small-text text-danger" style="margin-top: 4px">
                  {{ item.last_error }}
                </div>
                <div v-if="certificateStatus(item) === 'pending'" class="issuance-steps">
                  <span
                    v-for="(step, index) in issuanceSteps"
                    :key="step"
                    class="issuance-step"
                    :class="{
                      done: stageIndex(item) > index,
                      active: stageIndex(item) === index,
                    }"
                  >
                    <i aria-hidden="true"></i>
                    <span>{{ stageLabel(step) }}</span>
                  </span>
                </div>
                <div
                  v-if="certificateStatus(item) === 'pending' && item.issuance_stage_at"
                  class="small-text muted"
                >
                  {{ t('certs.stageAt') }} {{ formatRelative(item.issuance_stage_at) }}
                </div>
              </td>
              <td class="muted">
                {{ formatDate(item.expires_at) }}
                <div class="small-text">{{ expiryHint(item.expires_at) }}</div>
              </td>
              <td>
                <div class="button-row">
                  <button
                    v-if="item.auto_renew"
                    class="btn small"
                    type="button"
                    @click="reissue(item)"
                  >
                    {{ t('certs.reissue') }}
                  </button>
                  <button class="btn small text danger" type="button" @click="remove(item)">
                    {{ t('certs.delete') }}
                  </button>
                </div>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
    </div>

    <EmptyState v-else-if="!loading" icon="certificates" :title="t('certs.empty')" />

    <AppModal v-if="showForm" :title="t('certs.add')" wide @close="showForm = false">
      <div class="segmented">
        <button
          class="segment"
          :class="{ active: mode === 'auto' }"
          type="button"
          @click="mode = 'auto'"
        >
          {{ t('certs.auto') }}
        </button>
        <button
          class="segment"
          :class="{ active: mode === 'manual' }"
          type="button"
          @click="mode = 'manual'"
        >
          {{ t('certs.manual') }}
        </button>
      </div>

      <div class="form-grid">
        <label class="field">
          <span class="field-label">{{ t('certs.name') }}</span>
          <input v-model="name" class="input" :placeholder="t('certs.nameHint')" />
        </label>
        <label class="field">
          <span class="field-label">{{ t('certs.hosts') }}</span>
          <input v-model="hosts" class="input" :placeholder="t('certs.hostsHint')" />
        </label>

        <template v-if="mode === 'auto'">
          <label class="field">
            <span class="field-label">{{ t('certs.email') }}</span>
            <input v-model="email" class="input" placeholder="admin@example.com" />
          </label>
          <label class="field">
            <span class="field-label">{{ t('certs.dnsProvider') }}</span>
            <SelectField v-model="dnsProviderId" :options="providerOptions" />
          </label>
          <label class="field field-wide">
            <span class="field-label">{{ t('certs.zone') }}</span>
            <input v-model="zone" class="input" :placeholder="t('certs.zoneHint')" />
          </label>
        </template>

        <template v-else>
          <label class="field field-wide">
            <span class="field-label">{{ t('certs.fullchain') }}</span>
            <textarea
              v-model="fullchain"
              class="input code"
              rows="6"
              placeholder="-----BEGIN CERTIFICATE-----"
            ></textarea>
          </label>
          <label class="field field-wide">
            <span class="field-label">{{ t('certs.privateKey') }}</span>
            <textarea
              v-model="privateKey"
              class="input code"
              rows="6"
              placeholder="-----BEGIN PRIVATE KEY-----"
            ></textarea>
          </label>
        </template>
      </div>

      <div v-if="formError" class="form-error">{{ formError }}</div>
      <div v-if="formSuccess" class="form-success">{{ formSuccess }}</div>

      <template #footer>
        <button class="btn" type="button" @click="showForm = false">
          {{ t('certs.cancel') }}
        </button>
        <button class="btn primary" type="button" :disabled="submitting" @click="submit">
          {{ submitting ? t('certs.submitting') : t('certs.submit') }}
        </button>
      </template>
    </AppModal>
  </div>
</template>
