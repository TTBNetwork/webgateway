<script setup lang="ts">
import { computed, ref } from 'vue'
import AppIcon from '../components/AppIcon.vue'
import AppModal from '../components/AppModal.vue'
import EmptyState from '../components/EmptyState.vue'
import SelectField from '../components/SelectField.vue'
import { api, type UserSummary } from '../api'
import { confirmAction } from '../confirm'
import { usePolling } from '../composables/usePolling'
import { errorMessage, formatDate } from '../format'
import { t } from '../i18n'
import { session } from '../session'
import { notifySuccess } from '../toast'

const items = ref<UserSummary[]>([])
const loading = ref(false)
const error = ref('')

const showForm = ref(false)
const username = ref('')
const role = ref('user')
const submitting = ref(false)
const formError = ref('')
const newSecret = ref('')
const newSecretUser = ref('')

const roles = ['admin', 'user', 'view']
const roleOptions = computed(() => roles.map((role) => ({ value: role, label: role })))

async function load(): Promise<void> {
  loading.value = true
  error.value = ''
  try {
    items.value = await api.users()
  } catch (reason) {
    error.value = errorMessage(reason)
  } finally {
    loading.value = false
  }
}

function openForm(): void {
  username.value = ''
  role.value = 'user'
  formError.value = ''
  newSecret.value = ''
  newSecretUser.value = ''
  showForm.value = true
}

async function create(): Promise<void> {
  formError.value = ''
  submitting.value = true
  try {
    const result = await api.createUser(username.value.trim(), role.value)
    newSecret.value = result.totp_secret
    newSecretUser.value = result.user.username
    showForm.value = false
    notifySuccess(t('users.create'))
    await load()
  } catch (reason) {
    formError.value = errorMessage(reason)
  } finally {
    submitting.value = false
  }
}

async function updateRole(user: UserSummary, role: string): Promise<void> {
  if (role === user.role) return
  error.value = ''
  try {
    await api.updateUser(user.id, { role })
    await load()
  } catch (reason) {
    error.value = errorMessage(reason)
    await load()
  }
}

async function resetTotp(user: UserSummary): Promise<void> {
  if (
    !(await confirmAction({
      message: t('users.resetConfirm', { username: user.username }),
      confirmLabel: t('users.resetTotp'),
      danger: true,
    }))
  )
    return
  error.value = ''
  try {
    const result = await api.resetUserTotp(user.id)
    newSecret.value = result.totp_secret
    newSecretUser.value = user.username
    notifySuccess(t('users.resetTotp'))
  } catch (reason) {
    error.value = errorMessage(reason)
  }
}

async function revoke(user: UserSummary): Promise<void> {
  if (
    !(await confirmAction({
      message: t('users.revokeConfirm', { username: user.username }),
      confirmLabel: t('users.revoke'),
      danger: true,
    }))
  )
    return
  error.value = ''
  try {
    await api.revokeUser(user.id)
    error.value = ''
  } catch (reason) {
    error.value = errorMessage(reason)
  }
}

async function remove(user: UserSummary): Promise<void> {
  if (
    !(await confirmAction({
      message: t('users.deleteConfirm', { username: user.username }),
      confirmLabel: t('common.delete'),
      danger: true,
    }))
  )
    return
  error.value = ''
  try {
    await api.deleteUser(user.id)
    await load()
  } catch (reason) {
    error.value = errorMessage(reason)
  }
}

function isSelf(user: UserSummary): boolean {
  return session.user?.id === user.id
}

usePolling(load, 30_000)
</script>

<template>
  <div class="page">
    <header class="page-head">
      <div>
        <h2>{{ t('users.title') }}</h2>
        <p class="page-subtitle">{{ t('users.subtitle') }}</p>
      </div>
      <div class="page-actions">
        <button class="btn primary" type="button" @click="openForm">
          <AppIcon name="plus" :size="15" />
          {{ t('users.add') }}
        </button>
      </div>
    </header>

    <div v-if="error" class="error-banner">
      <AppIcon name="alert" :size="16" />
      <span>{{ error }}</span>
    </div>

    <div v-if="newSecret" class="card">
      <div class="form-success">{{ t('users.secretOnce', { username: newSecretUser }) }}</div>
      <code class="code" style="display: block; margin-top: 8px; word-break: break-all">
        {{ newSecret }}
      </code>
      <button class="btn small" type="button" style="margin-top: 10px" @click="newSecret = ''">
        {{ t('common.close') }}
      </button>
    </div>

    <div v-if="loading && items.length === 0" class="loading">{{ t('common.loading') }}…</div>

    <div v-else-if="items.length" class="card table-card">
      <div class="table-wrap">
        <table>
          <thead>
            <tr>
              <th>{{ t('users.username') }}</th>
              <th>{{ t('users.role') }}</th>
              <th>{{ t('users.lastLogin') }}</th>
              <th>{{ t('common.actions') }}</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="user in items" :key="user.id">
              <td>
                <div class="entity">
                  <span class="user-avatar">{{ user.username.slice(0, 1).toUpperCase() }}</span>
                  <div>
                    <strong>{{ user.username }}</strong>
                    <div class="muted small-text mono">{{ user.id }}</div>
                  </div>
                </div>
              </td>
              <td>
                <SelectField
                  :model-value="user.role"
                  :options="roleOptions"
                  :disabled="isSelf(user)"
                  @update:model-value="(value) => updateRole(user, String(value))"
                />
              </td>
              <td class="muted">
                {{ formatDate(user.last_login) }}
              </td>
              <td>
                <div class="button-row">
                  <button class="btn small text" type="button" @click="resetTotp(user)">
                    {{ t('users.resetTotp') }}
                  </button>
                  <button class="btn small text" type="button" @click="revoke(user)">
                    {{ t('users.revoke') }}
                  </button>
                  <button
                    class="btn small text danger"
                    type="button"
                    :disabled="isSelf(user)"
                    @click="remove(user)"
                  >
                    {{ t('users.delete') }}
                  </button>
                </div>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
    </div>

    <EmptyState v-else-if="!loading" icon="users" :title="t('users.empty')" />

    <AppModal v-if="showForm" :title="t('users.add')" @close="showForm = false">
      <div class="form-grid">
        <label class="field field-wide">
          <span class="field-label">{{ t('users.username') }}</span>
          <input v-model="username" class="input" :placeholder="t('users.usernameHint')" />
        </label>
        <label class="field field-wide">
          <span class="field-label">{{ t('users.role') }}</span>
          <SelectField v-model="role" :options="roleOptions" />
        </label>
      </div>
      <div v-if="formError" class="form-error">{{ formError }}</div>
      <template #footer>
        <button class="btn" type="button" @click="showForm = false">
          {{ t('certs.cancel') }}
        </button>
        <button class="btn primary" type="button" :disabled="submitting" @click="create">
          {{ submitting ? t('users.creating') : t('users.create') }}
        </button>
      </template>
    </AppModal>
  </div>
</template>
