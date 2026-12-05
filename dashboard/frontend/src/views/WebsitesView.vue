<script setup lang="ts">
import { computed, reactive, ref } from 'vue'
import AppIcon from '../components/AppIcon.vue'
import EmptyState from '../components/EmptyState.vue'
import AppModal from '../components/AppModal.vue'
import InfoTip from '../components/InfoTip.vue'
import ToggleSwitch from '../components/ToggleSwitch.vue'
import {
  api,
  type Website,
  type WebsiteAsset,
  type WebsiteInput,
  type WebsiteVersion,
} from '../api'
import { usePolling } from '../composables/usePolling'
import { errorMessage, formatBytes, formatDateTime, formatNumber } from '../format'
import { t } from '../i18n'
import { session } from '../session'
import { notifySuccess } from '../toast'

interface BackendDraft {
  url: string
  weight: number
  priority: number
  matchPath: string
  matchUserAgent: string
  matchMethods: string
  matchQuery: string
  matchExtra: Record<string, unknown>
  extra: Record<string, unknown>
}

interface RewriteDraft {
  match: string
  target: string
  methods: string
  regex: boolean
  extra: Record<string, unknown>
}

const items = ref<Website[]>([])
const loading = ref(false)
const error = ref('')
const search = ref('')

const showForm = ref(false)
const editingId = ref<string | null>(null)
const submitting = ref(false)
const formError = ref('')

const form = reactive({
  name: '',
  hosts: '',
  ports: '80, 443',
  backends: [
    {
      url: 'http://127.0.0.1:8080',
      weight: 1,
      priority: 0,
      matchPath: '',
      matchUserAgent: '',
      matchMethods: '',
      matchQuery: '',
      matchExtra: {},
      extra: {},
    },
  ] as BackendDraft[],
  cacheEnabled: false,
  cacheTtl: 60,
  cacheTypes: '',
  cacheExtra: {} as Record<string, unknown>,
  healthEnabled: true,
  healthPath: '/',
  healthInterval: 10,
  healthTimeout: 2,
  unhealthyThreshold: 2,
  healthyThreshold: 2,
  healthExtra: {} as Record<string, unknown>,
  rewrites: [] as RewriteDraft[],
  staticEnabled: false,
  staticIndex: '/index.html',
  staticSpa: false,
  staticCacheControl: 'public, max-age=60',
  extraConfig: {} as Record<string, unknown>,
  errorPages: [] as Array<{ status: number; path: string }>,
})

const assetItems = ref<WebsiteAsset[]>([])
const assetUsage = ref(0)
const assetQuota = ref(16 * 1024 * 1024)
const assetLoading = ref(false)
const assetError = ref('')
const uploadPath = ref('')
const uploadFile = ref<File | null>(null)
const uploadFileInput = ref<HTMLInputElement | null>(null)
const uploadDirInput = ref<HTMLInputElement | null>(null)
const uploadDirPath = ref('/')
const uploadDirFiles = ref<File[]>([])
const uploadKind = ref<'single' | 'directory' | null>(null)
const uploadDone = ref(0)
const uploadTotal = ref(0)
const assetUploading = ref(false)

const previewAsset = ref<WebsiteAsset | null>(null)
const previewMode = ref<'image' | 'text' | 'download'>('download')
const previewText = ref('')
const previewNotice = ref('')
const previewError = ref('')
const previewLoading = ref(false)

const showHistory = ref(false)
const historySite = ref<Website | null>(null)
const versionItems = ref<WebsiteVersion[]>([])
const versionTotal = ref(0)
const versionPage = ref(1)
const versionPageSize = 10
const versionLoading = ref(false)
const versionError = ref('')
const restoringId = ref('')

const canAdmin = computed(() => ['admin', 'service'].includes(session.user?.role ?? ''))
// Read-only roles may inspect history; restore needs the same write access as
// the site_write routes (admin, service or user).
const canWriteSites = computed(() =>
  ['admin', 'service', 'user'].includes(session.user?.role ?? ''),
)
const versionPages = computed(() => Math.max(1, Math.ceil(versionTotal.value / versionPageSize)))
const assetPercent = computed(() =>
  Math.min(100, Math.round((assetUsage.value / Math.max(1, assetQuota.value)) * 100)),
)
const uploadDirTotal = computed(() =>
  uploadDirFiles.value.reduce((total, file) => total + file.size, 0),
)
const previewUrl = computed(() =>
  editingId.value && previewAsset.value
    ? api.websiteAssetUrl(editingId.value, previewAsset.value.path)
    : '',
)
const previewFilename = computed(() => previewAsset.value?.path.split('/').pop() ?? 'asset')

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
  if (ports.length === 0) return '—'
  return ports.map((port) => (port === 443 ? '443/HTTPS' : String(port))).join(' · ')
}

function portSummary(item: Website): string {
  return formatPorts(item.ports)
}

function versionActionLabel(action: string): string {
  switch (action) {
    case 'create':
      return t('websites.historyCreate')
    case 'update':
      return t('websites.historyUpdate')
    case 'delete':
      return t('websites.historyDelete')
    case 'rollback':
      return t('websites.historyRollback')
    default:
      return action
  }
}

function versionActor(version: WebsiteVersion): string {
  return version.created_by_username || version.created_by || '—'
}

function closeMenu(event: MouseEvent): void {
  const details = (event.currentTarget as HTMLElement | null)?.closest('details')
  if (details) details.open = false
}

function editSite(item: Website, event: MouseEvent): void {
  closeMenu(event)
  openEdit(item)
}

function deleteSite(item: Website, event: MouseEvent): void {
  closeMenu(event)
  void remove(item)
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

function parseHosts(value: string): string[] {
  return value
    .split(/[\s,]+/)
    .map((host) => host.trim())
    .filter(Boolean)
}

function parsePorts(value: string): number[] {
  return value
    .split(/[\s,]+/)
    .map((port) => port.trim())
    .filter(Boolean)
    .map((port) => {
      const parsed = Number(port)
      if (!Number.isInteger(parsed) || parsed < 1 || parsed > 65535) {
        throw new Error(t('websites.invalidPort', { port }))
      }
      return parsed
    })
}

function formatMatchQuery(value: unknown): string {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return ''
  return Object.entries(value as Record<string, unknown>)
    .map(([key, expected]) => key + '=' + (expected == null ? '' : String(expected)))
    .join('\n')
}

function parseMatchQuery(value: string): Record<string, string> {
  const query: Record<string, string> = {}
  value.split(/\r?\n/).forEach((line, index) => {
    const trimmed = line.trim()
    if (!trimmed) return
    const separator = trimmed.indexOf('=')
    const key = separator < 0 ? '' : trimmed.slice(0, separator).trim()
    if (!key) {
      throw new Error(t('websites.matchQueryInvalid', { line: index + 1 }))
    }
    if (Object.hasOwn(query, key)) {
      throw new Error(t('websites.matchQueryDuplicate', { key }))
    }
    query[key] = trimmed.slice(separator + 1).trim()
  })
  return query
}

function parseMatchMethods(value: string): string[] {
  return [
    ...new Set(
      value
        .split(/[\s,]+/)
        .map((method) => method.trim().toUpperCase())
        .filter(Boolean),
    ),
  ]
}

function resetForm(): void {
  form.name = ''
  form.hosts = ''
  form.ports = '80, 443'
  form.backends = [
    {
      url: 'http://127.0.0.1:8080',
      weight: 1,
      priority: 0,
      matchPath: '',
      matchUserAgent: '',
      matchMethods: '',
      matchQuery: '',
      matchExtra: {},
      extra: {},
    },
  ]
  form.cacheEnabled = false
  form.cacheTtl = 60
  form.cacheTypes = ''
  form.cacheExtra = {}
  form.healthEnabled = true
  form.healthPath = '/'
  form.healthInterval = 10
  form.healthTimeout = 2
  form.unhealthyThreshold = 2
  form.healthyThreshold = 2
  form.healthExtra = {}
  form.rewrites = []
  form.staticEnabled = false
  form.staticIndex = '/index.html'
  form.staticSpa = false
  form.staticCacheControl = 'public, max-age=60'
  form.extraConfig = {}
  form.errorPages = []
  assetItems.value = []
  assetUsage.value = 0
  assetQuota.value = 16 * 1024 * 1024
  assetError.value = ''
  uploadPath.value = ''
  uploadFile.value = null
  if (uploadFileInput.value) uploadFileInput.value.value = ''
  if (uploadDirInput.value) uploadDirInput.value.value = ''
  uploadDirPath.value = '/'
  uploadDirFiles.value = []
  uploadKind.value = null
  uploadDone.value = 0
  uploadTotal.value = 0
  closePreview()
  formError.value = ''
}

function openCreate(): void {
  editingId.value = null
  resetForm()
  showForm.value = true
}

function openEdit(item: Website): void {
  editingId.value = item.id
  resetForm()
  form.name = item.name ?? ''
  form.hosts = item.hosts.join(', ')
  form.ports = item.ports.join(', ')

  if (Array.isArray(item.backends)) {
    const backends = item.backends as Array<Record<string, unknown>>
    form.backends = backends.map((backend) => {
      const { url, weight, priority, match, ...rest } = backend
      const matchRules =
        match && typeof match === 'object' && !Array.isArray(match)
          ? { ...(match as Record<string, unknown>) }
          : {}
      const { path, user_agent, query, method, ...matchExtra } = matchRules
      return {
        url: String(url ?? ''),
        weight: Number(weight ?? 1) || 1,
        priority: Number(priority ?? 0) || 0,
        matchPath: typeof path === 'string' ? path : '',
        matchUserAgent: typeof user_agent === 'string' ? user_agent : '',
        matchMethods: Array.isArray(method) ? method.map(String).join(', ') : '',
        matchQuery: formatMatchQuery(query),
        matchExtra,
        extra: rest,
      }
    })
  }

  const config = (item.config ?? {}) as Record<string, unknown>
  const cache = (config.cache ?? {}) as Record<string, unknown>
  const health = (config.health_check ?? {}) as Record<string, unknown>
  const staticConfig = (config.static ?? {}) as Record<string, unknown>
  form.cacheEnabled = Boolean(cache.enabled)
  form.cacheTtl = Number(cache.ttl ?? 60) || 60
  form.cacheTypes = Array.isArray(cache.content_types)
    ? cache.content_types.map(String).join(', ')
    : ''
  const cacheExtra = { ...cache }
  delete cacheExtra.enabled
  delete cacheExtra.ttl
  delete cacheExtra.content_types
  form.cacheExtra = cacheExtra
  // Sites created before the health_check config existed should default to
  // active probes; an explicit enabled:false is still respected.
  form.healthEnabled = health.enabled === undefined ? true : Boolean(health.enabled)
  form.healthPath = String(health.path ?? '/')
  form.healthInterval = Number(health.interval_secs ?? 10) || 10
  form.healthTimeout = Number(health.timeout_secs ?? 2) || 2
  form.unhealthyThreshold = Number(health.unhealthy_threshold ?? 2) || 2
  form.healthyThreshold = Number(health.healthy_threshold ?? 2) || 2
  const healthExtra = { ...health }
  delete healthExtra.enabled
  delete healthExtra.path
  delete healthExtra.interval_secs
  delete healthExtra.timeout_secs
  delete healthExtra.unhealthy_threshold
  delete healthExtra.healthy_threshold
  form.healthExtra = healthExtra
  form.staticEnabled = Boolean(staticConfig.enabled)
  form.staticIndex = String(staticConfig.index ?? '/index.html')
  form.staticSpa = Boolean(staticConfig.spa)
  form.staticCacheControl = String(staticConfig.cache_control ?? 'public, max-age=60')
  form.rewrites = Array.isArray(config.rewrites)
    ? (config.rewrites as Array<Record<string, unknown>>).map((rule) => {
        const { match, target, methods, regex, ...rest } = rule
        return {
          match: String(match ?? ''),
          target: String(target ?? ''),
          methods: Array.isArray(methods) ? methods.map(String).join(', ') : '',
          regex: Boolean(regex),
          extra: rest,
        }
      })
    : []

  const errorPages = (config.error_pages ?? {}) as Record<string, unknown>
  form.errorPages = Object.entries(errorPages)
    .map(([status, path]) => ({ status: Number(status), path: String(path ?? '') }))
    .filter((row) => Number.isInteger(row.status))
  const extra = { ...config }
  delete extra.cache
  delete extra.health_check
  delete extra.error_pages
  delete extra.static
  delete extra.rewrites
  form.extraConfig = extra
  void loadAssets(item.id)
  showForm.value = true
}

async function loadAssets(id: string): Promise<void> {
  assetLoading.value = true
  assetError.value = ''
  try {
    const result = await api.websiteAssets(id)
    assetItems.value = result.items
    assetUsage.value = result.usage
    assetQuota.value = result.quota
  } catch (reason) {
    assetError.value = errorMessage(reason)
  } finally {
    assetLoading.value = false
  }
}

function addErrorPage(): void {
  form.errorPages.push({ status: 404, path: '/.wg/404.html' })
}

function removeErrorPage(index: number): void {
  form.errorPages.splice(index, 1)
}

function pickAssetFile(event: Event): void {
  const input = event.target as HTMLInputElement
  const file = input.files?.[0] ?? null
  uploadFile.value = file
  if (file) {
    const clean = file.name.replace(/[^A-Za-z0-9._-]/g, '_')
    uploadPath.value = '/.wg/' + clean
  }
}

function normalizeDirectoryBase(value: string): string {
  let base = value.trim()
  if (!base) return '/'
  if (!base.startsWith('/')) base = '/' + base
  base = base.replace(/\/+$/, '')
  return base || '/'
}

function directoryRelativePath(file: File): string {
  const raw = (
    (file as File & { webkitRelativePath?: string }).webkitRelativePath || file.name
  ).replace(/\\/g, '/')
  const parts = raw.split('/').filter(Boolean)
  // The browser includes the selected directory's own name in
  // webkitRelativePath. Drop it so choosing "dist" uploads dist/index.html as
  // /index.html instead of /dist/index.html.
  if (parts.length > 1) parts.shift()
  return parts.join('/')
}

function joinDirectoryAssetPath(base: string, relative: string): string {
  const cleanBase = normalizeDirectoryBase(base)
  const cleanRelative = relative.replace(/^\/+/, '')
  return cleanBase === '/' ? '/' + cleanRelative : cleanBase + '/' + cleanRelative
}

function pickAssetDirectory(event: Event): void {
  const input = event.target as HTMLInputElement
  uploadDirFiles.value = Array.from(input.files ?? [])
  assetError.value = ''
}

function previewModeFor(contentType: string): 'image' | 'text' | 'download' {
  const type = (contentType.split(';')[0] ?? '').trim().toLowerCase()
  if (type.startsWith('image/')) return 'image'
  if (
    type.startsWith('text/') ||
    type.includes('json') ||
    type.includes('xml') ||
    type.includes('javascript')
  ) {
    return 'text'
  }
  return 'download'
}

function closePreview(): void {
  previewAsset.value = null
  previewText.value = ''
  previewNotice.value = ''
  previewError.value = ''
  previewLoading.value = false
}

async function openPreview(item: WebsiteAsset): Promise<void> {
  if (!editingId.value) return
  previewAsset.value = item
  previewText.value = ''
  previewNotice.value = ''
  previewError.value = ''
  previewLoading.value = false
  const mode = previewModeFor(item.content_type)
  if (mode === 'download') {
    previewMode.value = 'download'
    previewNotice.value = t('websites.previewUnsupported')
    return
  }
  if (item.size > 1024 * 1024) {
    previewMode.value = 'download'
    previewNotice.value = t('websites.previewTooLarge')
    return
  }
  previewMode.value = mode
  if (mode !== 'text') return

  previewLoading.value = true
  try {
    previewText.value = await api.websiteAssetText(editingId.value, item.path)
  } catch (reason) {
    previewError.value = errorMessage(reason)
  } finally {
    previewLoading.value = false
  }
}

function previewImageError(): void {
  previewError.value = t('websites.previewLoadFailed')
}

async function uploadAsset(): Promise<void> {
  if (!editingId.value || !uploadFile.value || assetUploading.value) return
  const path = uploadPath.value.trim()
  if (!path) {
    assetError.value = t('websites.assetPathRequired')
    return
  }
  assetUploading.value = true
  uploadKind.value = 'single'
  uploadDone.value = 0
  uploadTotal.value = 1
  assetError.value = ''
  try {
    await api.uploadWebsiteAsset(editingId.value, path, uploadFile.value)
    uploadDone.value = 1
    notifySuccess(t('websites.assetUploaded'))
    uploadFile.value = null
    uploadPath.value = ''
    if (uploadFileInput.value) uploadFileInput.value.value = ''
    await loadAssets(editingId.value)
    await load()
  } catch (reason) {
    assetError.value = errorMessage(reason)
  } finally {
    assetUploading.value = false
    uploadKind.value = null
    uploadDone.value = 0
    uploadTotal.value = 0
  }
}

async function uploadDirectory(): Promise<void> {
  if (!editingId.value || uploadDirFiles.value.length === 0 || assetUploading.value) {
    assetError.value = t('websites.assetDirectoryEmpty')
    return
  }
  const files = [...uploadDirFiles.value]
  const existing = new Map(assetItems.value.map((item) => [item.path, item.size]))
  let projectedUsage = assetUsage.value
  for (const file of files) {
    const relative = directoryRelativePath(file)
    if (!relative) continue
    const target = joinDirectoryAssetPath(uploadDirPath.value, relative)
    projectedUsage = projectedUsage - (existing.get(target) ?? 0) + file.size
    existing.set(target, file.size)
  }
  if (projectedUsage > assetQuota.value) {
    assetError.value = t('websites.assetDirectoryQuota')
    return
  }
  assetUploading.value = true
  uploadKind.value = 'directory'
  uploadDone.value = 0
  uploadTotal.value = files.length
  assetError.value = ''
  let uploaded = 0
  try {
    for (const file of files) {
      const relative = directoryRelativePath(file)
      if (!relative) continue
      const target = joinDirectoryAssetPath(uploadDirPath.value, relative)
      try {
        await api.uploadWebsiteAsset(editingId.value, target, file)
      } catch (reason) {
        throw new Error(
          t('websites.assetDirectoryFailed', {
            path: relative,
            error: errorMessage(reason),
          }),
        )
      }
      uploaded += 1
      uploadDone.value = uploaded
    }
    if (uploaded === 0) throw new Error(t('websites.assetDirectoryEmpty'))
    notifySuccess(t('websites.assetDirectoryUploaded', { count: uploaded }))
    uploadDirFiles.value = []
    if (uploadDirInput.value) uploadDirInput.value.value = ''
    await loadAssets(editingId.value)
    await load()
  } catch (reason) {
    assetError.value = errorMessage(reason)
  } finally {
    assetUploading.value = false
    uploadKind.value = null
    uploadDone.value = 0
    uploadTotal.value = 0
  }
}

async function removeAsset(item: WebsiteAsset): Promise<void> {
  if (!editingId.value) return
  if (!window.confirm(t('websites.assetDeleteConfirm', { path: item.path }))) return
  assetError.value = ''
  try {
    await api.deleteWebsiteAsset(editingId.value, item.path)
    await loadAssets(editingId.value)
  } catch (reason) {
    assetError.value = errorMessage(reason)
  }
}

function addBackend(): void {
  form.backends.push({
    url: '',
    weight: 1,
    priority: 0,
    matchPath: '',
    matchUserAgent: '',
    matchMethods: '',
    matchQuery: '',
    matchExtra: {},
    extra: {},
  })
}

function removeBackend(index: number): void {
  form.backends.splice(index, 1)
}

function addRewrite(): void {
  form.rewrites.push({ match: '', target: '', methods: '', regex: false, extra: {} })
}

function removeRewrite(index: number): void {
  form.rewrites.splice(index, 1)
}

async function submit(): Promise<void> {
  formError.value = ''
  submitting.value = true
  try {
    const hosts = parseHosts(form.hosts)
    const ports = parsePorts(form.ports)
    if (hosts.length === 0) {
      throw new Error(t('websites.hosts'))
    }
    // Static-only sites (static hosting enabled) do not need an upstream;
    // every other site still requires at least one backend.
    if (form.backends.length === 0 && !form.staticEnabled) {
      throw new Error(t('websites.noBackends'))
    }
    const backends = form.backends.map((backend) => {
      const url = backend.url.trim()
      if (!/^https?:\/\//i.test(url)) {
        throw new Error(t('websites.invalidBackend'))
      }
      const matchPath = backend.matchPath.trim()
      if (matchPath && !matchPath.startsWith('/')) {
        throw new Error(t('websites.matchPathInvalid'))
      }
      const matchUserAgent = backend.matchUserAgent.trim()
      const matchMethods = parseMatchMethods(backend.matchMethods)
      const matchQuery = parseMatchQuery(backend.matchQuery)
      const match: Record<string, unknown> = { ...backend.matchExtra }
      if (matchPath) match.path = matchPath
      if (matchUserAgent) match.user_agent = matchUserAgent
      if (matchMethods.length > 0) match.method = matchMethods
      if (Object.keys(matchQuery).length > 0) match.query = matchQuery
      return {
        ...backend.extra,
        url,
        weight: Math.max(1, Math.round(backend.weight) || 1),
        ...(backend.priority > 0 ? { priority: Math.round(backend.priority) } : {}),
        ...(Object.keys(match).length > 0 ? { match } : {}),
      }
    })

    const config = { ...form.extraConfig }
    if (form.rewrites.length > 0) {
      if (backends.length === 0) {
        throw new Error(t('websites.rewriteRequiresBackend'))
      }
      config.rewrites = form.rewrites.map((rule) => {
        const match = rule.match.trim()
        const regexMode = rule.regex || match.includes('(?P<') || match.includes('(?<')
        if (!match || (!regexMode && !match.startsWith('/'))) {
          throw new Error(t('websites.rewriteMatchInvalid'))
        }
        const target = rule.target.trim()
        if (target && !target.startsWith('/')) {
          throw new Error(t('websites.rewriteTargetInvalid'))
        }
        const methods = parseMatchMethods(rule.methods)
        return {
          ...rule.extra,
          match,
          ...(rule.regex ? { regex: true } : {}),
          ...(target ? { target } : {}),
          ...(methods.length > 0 ? { methods } : {}),
        }
      })
    } else {
      delete config.rewrites
    }
    const errorPages: Record<string, string> = {}
    for (const row of form.errorPages) {
      const status = Math.round(row.status)
      if (!Number.isInteger(status) || status < 400 || status > 599) {
        throw new Error(t('websites.errorPageStatusInvalid'))
      }
      const path = row.path.trim()
      if (!path.startsWith('/')) {
        throw new Error(t('websites.errorPagePathInvalid'))
      }
      errorPages[String(status)] = path
    }
    if (Object.keys(errorPages).length > 0) {
      config.error_pages = errorPages
    } else {
      delete config.error_pages
    }
    if (form.cacheEnabled) {
      config.cache = {
        ...form.cacheExtra,
        enabled: true,
        ttl: Math.max(1, Math.round(form.cacheTtl) || 60),
        content_types: form.cacheTypes
          .split(',')
          .map((value) => value.trim())
          .filter(Boolean),
      }
    }
    if (form.staticEnabled) {
      const index = form.staticIndex.trim()
      if (!index.startsWith('/')) {
        throw new Error(t('websites.staticIndexInvalid'))
      }
      config.static = {
        enabled: true,
        index,
        spa: form.staticSpa,
        cache_control: form.staticCacheControl.trim(),
      }
    }
    if (form.healthEnabled) {
      config.health_check = {
        ...form.healthExtra,
        enabled: true,
        path: form.healthPath.trim() || '/',
        interval_secs: Math.max(1, Math.round(form.healthInterval) || 10),
        timeout_secs: Math.max(1, Math.round(form.healthTimeout) || 2),
        unhealthy_threshold: Math.max(1, Math.round(form.unhealthyThreshold) || 2),
        healthy_threshold: Math.max(1, Math.round(form.healthyThreshold) || 2),
      }
    }

    const payload: WebsiteInput = {
      name: form.name.trim() || undefined,
      hosts,
      ports,
      backends,
      config,
    }
    if (editingId.value) {
      await api.updateWebsite(editingId.value, payload)
    } else {
      await api.createWebsite(payload)
    }
    notifySuccess(t('websites.saved'))
    showForm.value = false
    await load()
  } catch (reason) {
    formError.value = errorMessage(reason)
  } finally {
    submitting.value = false
  }
}

async function remove(item: Website): Promise<void> {
  if (!window.confirm(t('websites.deleteConfirm', { name: item.name || item.id }))) return
  error.value = ''
  try {
    await api.deleteWebsite(item.id)
    await load()
  } catch (reason) {
    error.value = errorMessage(reason)
  }
}

function openHistory(item: Website): void {
  historySite.value = item
  versionPage.value = 1
  versionItems.value = []
  versionTotal.value = 0
  versionError.value = ''
  showHistory.value = true
  void loadVersions()
}

async function loadVersions(): Promise<void> {
  if (!historySite.value) return
  versionLoading.value = true
  versionError.value = ''
  try {
    const result = await api.websiteVersions(
      historySite.value.id,
      versionPage.value,
      versionPageSize,
    )
    versionItems.value = result.items
    versionTotal.value = result.total
    versionPage.value = result.page
  } catch (reason) {
    versionError.value = errorMessage(reason)
  } finally {
    versionLoading.value = false
  }
}

function goVersionPage(delta: number): void {
  const next = versionPage.value + delta
  if (next < 1 || next > versionPages.value || versionLoading.value) return
  versionPage.value = next
  void loadVersions()
}

async function restoreVersion(version: WebsiteVersion): Promise<void> {
  if (!historySite.value) return
  const label = version.created_at ? formatDateTime(version.created_at) : version.id
  if (!window.confirm(t('websites.historyRestoreConfirm', { time: label }))) return
  restoringId.value = version.id
  versionError.value = ''
  try {
    const result = await api.rollbackWebsite(historySite.value.id, version.id)
    notifySuccess(t('websites.historyRestored'))
    // Keep the modal open and show the new rollback entry, but refresh the
    // card data so the list reflects the restored configuration.
    historySite.value = {
      ...historySite.value,
      name: result.website.name,
      hosts: result.website.hosts,
      ports: result.website.ports,
      backends: result.website.backends,
      config: result.website.config,
      updated_at: result.website.updated_at,
    }
    versionPage.value = 1
    await load()
    await loadVersions()
  } catch (reason) {
    versionError.value = errorMessage(reason)
  } finally {
    restoringId.value = ''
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
      <h2>{{ t('websites.title') }}</h2>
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
            <h3 :title="siteTitle(item)">{{ siteTitle(item) }}</h3>
            <div class="site-card-actions">
              <button class="site-detail" type="button" @click="openEdit(item)">
                {{ t('common.details') }}
              </button>
              <button class="site-detail" type="button" @click="openHistory(item)">
                {{ t('websites.history') }}
              </button>
              <details v-if="canAdmin" class="site-menu">
                <summary class="site-menu-trigger" :aria-label="t('common.actions')">
                  <AppIcon name="more" :size="16" />
                </summary>
                <div class="site-menu-list">
                  <button type="button" @click="editSite(item, $event)">
                    {{ t('websites.edit') }}
                  </button>
                  <button class="danger" type="button" @click="deleteSite(item, $event)">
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
              <strong>{{ portSummary(item) }}</strong>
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

    <AppModal
      v-if="showForm"
      :title="editingId ? t('websites.editTitle') : t('websites.createTitle')"
      wide
      @close="showForm = false"
    >
      <div class="form-section">
        <h4>{{ t('websites.basics') }}</h4>
        <div class="form-grid">
          <label class="field">
            <span class="field-label">{{ t('websites.name') }}</span>
            <input v-model="form.name" class="input" :placeholder="t('websites.nameHint')" />
          </label>
          <label class="field">
            <span class="field-label">{{ t('websites.ports') }}</span>
            <input v-model="form.ports" class="input" :placeholder="t('websites.portsHint')" />
          </label>
          <label class="field field-wide">
            <span class="field-label">{{ t('websites.hosts') }}</span>
            <input v-model="form.hosts" class="input" :placeholder="t('websites.hostsHint')" />
          </label>
        </div>
      </div>

      <div class="form-section">
        <div class="section-head">
          <h4 class="label-with-tip">
            {{ t('websites.backends') }}
            <InfoTip :text="t('websites.backendsHint')" />
          </h4>
          <button class="btn small" type="button" @click="addBackend">
            <AppIcon name="plus" :size="13" />
            {{ t('websites.addBackend') }}
          </button>
        </div>
        <div class="backend-list">
          <div v-for="(backend, index) in form.backends" :key="index" class="backend-card">
            <div class="backend-row">
              <label class="field backend-url">
                <span class="field-label">{{ t('websites.backendUrl') }}</span>
                <input v-model="backend.url" class="input" placeholder="http://127.0.0.1:8080" />
              </label>
              <label class="field backend-number">
                <span class="field-label">{{ t('websites.weight') }}</span>
                <input v-model.number="backend.weight" class="input" type="number" min="1" />
              </label>
              <label class="field backend-number">
                <span class="field-label">{{ t('websites.priority') }}</span>
                <input v-model.number="backend.priority" class="input" type="number" min="0" />
              </label>
              <button
                class="icon-btn backend-remove"
                type="button"
                :aria-label="t('websites.delete')"
                @click="removeBackend(index)"
              >
                <AppIcon name="close" :size="15" />
              </button>
            </div>
            <div class="backend-match">
              <div class="backend-match-title">
                <span class="field-label">{{ t('websites.matchRules') }}</span>
                <span class="muted small-text">{{ t('websites.matchRulesHint') }}</span>
              </div>
              <div class="backend-match-grid">
                <label class="field">
                  <span class="field-label">{{ t('websites.matchPath') }}</span>
                  <input
                    v-model="backend.matchPath"
                    class="input mono"
                    placeholder="/api/*"
                    :title="t('websites.matchPathHint')"
                  />
                </label>
                <label class="field">
                  <span class="field-label">{{ t('websites.matchMethod') }}</span>
                  <input
                    v-model="backend.matchMethods"
                    class="input"
                    placeholder="GET, POST"
                    :title="t('websites.matchMethodHint')"
                  />
                </label>
                <label class="field">
                  <span class="field-label">{{ t('websites.matchUserAgent') }}</span>
                  <input
                    v-model="backend.matchUserAgent"
                    class="input mono"
                    placeholder="*bot*"
                    :title="t('websites.matchUserAgentHint')"
                  />
                </label>
                <label class="field backend-query">
                  <span class="field-label">{{ t('websites.matchQuery') }}</span>
                  <textarea
                    v-model="backend.matchQuery"
                    class="input code"
                    rows="2"
                    placeholder="version=v2&#10;lang=zh"
                    :title="t('websites.matchQueryHint')"
                  />
                </label>
              </div>
            </div>
          </div>
        </div>
        <div v-if="form.backends.length === 0" class="muted small-text">
          {{ form.staticEnabled ? t('websites.staticOnlyHint') : t('websites.noBackends') }}
        </div>
      </div>

      <div class="form-section">
        <div class="section-head">
          <h4 class="label-with-tip">
            {{ t('websites.rewrites') }}
            <InfoTip :text="t('websites.rewritesHint')" />
          </h4>
          <button class="btn small" type="button" @click="addRewrite">
            <AppIcon name="plus" :size="13" />
            {{ t('websites.addRewrite') }}
          </button>
        </div>
        <div v-if="form.rewrites.length === 0" class="muted small-text">
          {{ t('websites.rewritesEmpty') }}
        </div>
        <div v-for="(rule, index) in form.rewrites" :key="index" class="backend-card">
          <div class="backend-row">
            <label class="field">
              <span class="field-label">{{ t('websites.rewriteMatch') }}</span>
              <input
                v-model="rule.match"
                class="input mono"
                placeholder="/api/{name:int}/{rest:path}"
              />
            </label>
            <label class="field">
              <span class="field-label">{{ t('websites.rewriteTarget') }}</span>
              <input
                v-model="rule.target"
                class="input mono"
                placeholder="/api/method?name={name}&params=*"
              />
            </label>
            <label class="field">
              <span class="field-label">{{ t('websites.rewriteMethods') }}</span>
              <input v-model="rule.methods" class="input" placeholder="GET, POST" />
            </label>
            <label class="field rewrite-regex">
              <span class="field-label">{{ t('websites.rewriteRegex') }}</span>
              <ToggleSwitch v-model="rule.regex" :label="t('websites.rewriteRegexHint')" />
            </label>
            <button
              class="icon-btn backend-remove"
              type="button"
              :aria-label="t('websites.delete')"
              @click="removeRewrite(index)"
            >
              <AppIcon name="close" :size="15" />
            </button>
          </div>
        </div>
      </div>

      <div class="form-settings">
        <div class="form-section setting-section">
          <div class="section-head">
            <h4 class="label-with-tip">
              {{ t('websites.cache') }}
              <InfoTip :text="t('websites.cacheTypesHint')" />
            </h4>
            <ToggleSwitch v-model="form.cacheEnabled" :label="t('websites.cacheEnabled')" />
          </div>
          <div class="form-grid">
            <label class="field">
              <span class="field-label">{{ t('websites.cacheTtl') }}</span>
              <input
                v-model.number="form.cacheTtl"
                class="input"
                type="number"
                min="1"
                :disabled="!form.cacheEnabled"
              />
            </label>
            <label class="field">
              <span class="field-label">{{ t('websites.cacheTypes') }}</span>
              <input
                v-model="form.cacheTypes"
                class="input"
                :disabled="!form.cacheEnabled"
                placeholder="text/html, image/*"
              />
            </label>
          </div>
        </div>

        <div class="form-section setting-section">
          <div class="section-head">
            <h4 class="label-with-tip">
              {{ t('websites.health') }}
              <InfoTip :text="t('websites.healthEnableHint')" />
            </h4>
            <ToggleSwitch v-model="form.healthEnabled" :label="t('websites.healthEnabled')" />
          </div>
          <div class="form-grid">
            <label class="field">
              <span class="field-label">{{ t('websites.healthPath') }}</span>
              <input
                v-model="form.healthPath"
                class="input"
                :disabled="!form.healthEnabled"
                placeholder="/"
              />
            </label>
            <label class="field">
              <span class="field-label">{{ t('websites.healthInterval') }}</span>
              <input
                v-model.number="form.healthInterval"
                class="input"
                type="number"
                min="1"
                :disabled="!form.healthEnabled"
              />
            </label>
            <label class="field">
              <span class="field-label">{{ t('websites.healthTimeout') }}</span>
              <input
                v-model.number="form.healthTimeout"
                class="input"
                type="number"
                min="1"
                :disabled="!form.healthEnabled"
              />
            </label>
            <label class="field">
              <span class="field-label">{{ t('websites.unhealthyThreshold') }}</span>
              <input
                v-model.number="form.unhealthyThreshold"
                class="input"
                type="number"
                min="1"
                :disabled="!form.healthEnabled"
              />
            </label>
            <label class="field">
              <span class="field-label">{{ t('websites.healthyThreshold') }}</span>
              <input
                v-model.number="form.healthyThreshold"
                class="input"
                type="number"
                min="1"
                :disabled="!form.healthEnabled"
              />
            </label>
          </div>
        </div>
      </div>

      <div class="form-section">
        <div class="section-head">
          <h4 class="label-with-tip">
            {{ t('websites.static') }}
            <InfoTip :text="t('websites.staticHint')" />
          </h4>
          <ToggleSwitch v-model="form.staticEnabled" :label="t('websites.staticEnabled')" />
        </div>
        <div class="form-grid">
          <label class="field">
            <span class="field-label">{{ t('websites.staticIndex') }}</span>
            <input
              v-model="form.staticIndex"
              class="input mono"
              :disabled="!form.staticEnabled"
              placeholder="/index.html"
            />
          </label>
          <label class="field">
            <span class="field-label">{{ t('websites.staticCacheControl') }}</span>
            <input
              v-model="form.staticCacheControl"
              class="input"
              :disabled="!form.staticEnabled"
              placeholder="public, max-age=60"
            />
          </label>
          <label class="field static-spa">
            <span class="field-label">{{ t('websites.staticSpa') }}</span>
            <ToggleSwitch v-model="form.staticSpa" :label="t('websites.staticSpaHint')" />
          </label>
        </div>
      </div>

      <div class="form-section">
        <div class="section-head">
          <h4 class="label-with-tip">
            {{ t('websites.errorPages') }}
            <InfoTip :text="t('websites.errorPagesHint')" />
          </h4>
          <button class="btn small" type="button" @click="addErrorPage">
            <AppIcon name="plus" :size="13" />
            {{ t('websites.addErrorPage') }}
          </button>
        </div>
        <div v-if="form.errorPages.length === 0" class="muted small-text">
          {{ t('websites.errorPagesEmpty') }}
        </div>
        <div v-else class="backend-list">
          <div v-for="(row, index) in form.errorPages" :key="index" class="backend-row">
            <label class="field backend-number">
              <span class="field-label">{{ t('websites.errorPageStatus') }}</span>
              <input v-model.number="row.status" class="input" type="number" min="400" max="599" />
            </label>
            <label class="field backend-url">
              <span class="field-label">{{ t('websites.errorPagePath') }}</span>
              <input v-model="row.path" class="input mono" placeholder="/.wg/404.html" />
            </label>
            <button
              class="icon-btn backend-remove"
              type="button"
              :aria-label="t('websites.delete')"
              @click="removeErrorPage(index)"
            >
              <AppIcon name="close" :size="15" />
            </button>
          </div>
        </div>
      </div>

      <div class="form-section">
        <div class="section-head">
          <h4 class="label-with-tip">
            {{ t('websites.assets') }}
            <InfoTip :text="t('websites.assetsHint')" />
          </h4>
          <span class="muted small-text">
            {{ formatBytes(assetUsage) }} / {{ formatBytes(assetQuota) }}
          </span>
        </div>
        <div v-if="!editingId" class="muted small-text">
          {{ t('websites.assetsSaveFirst') }}
        </div>
        <template v-else>
          <div class="asset-upload">
            <label class="field">
              <span class="field-label">{{ t('websites.assetPath') }}</span>
              <input v-model="uploadPath" class="input mono" placeholder="/.wg/404.html" />
            </label>
            <label class="field">
              <span class="field-label">{{ t('websites.assetFile') }}</span>
              <input ref="uploadFileInput" class="input" type="file" @change="pickAssetFile" />
            </label>
            <button
              class="btn primary"
              type="button"
              :disabled="assetUploading || !uploadFile"
              @click="uploadAsset"
            >
              {{
                assetUploading && uploadKind === 'single'
                  ? t('websites.uploading')
                  : t('websites.upload')
              }}
            </button>
          </div>
          <div class="asset-upload-title">
            <span class="field-label">{{ t('websites.assetDirectory') }}</span>
            <span class="muted small-text">{{ t('websites.assetDirectoryHint') }}</span>
          </div>
          <div class="asset-upload">
            <label class="field">
              <span class="field-label">{{ t('websites.assetDirectoryBase') }}</span>
              <input
                v-model="uploadDirPath"
                class="input mono"
                placeholder="/"
                :title="t('websites.assetDirectoryBaseHint')"
                :disabled="assetUploading"
              />
            </label>
            <label class="field">
              <span class="field-label">{{ t('websites.assetDirectoryChoose') }}</span>
              <input
                ref="uploadDirInput"
                class="input"
                type="file"
                webkitdirectory
                multiple
                :disabled="assetUploading"
                @change="pickAssetDirectory"
              />
            </label>
            <button
              class="btn"
              type="button"
              :disabled="assetUploading || uploadDirFiles.length === 0"
              @click="uploadDirectory"
            >
              {{
                assetUploading && uploadKind === 'directory'
                  ? t('websites.assetDirectoryUploading', {
                      done: uploadDone,
                      total: uploadTotal,
                    })
                  : t('websites.assetDirectoryUpload')
              }}
            </button>
          </div>
          <div v-if="uploadDirFiles.length" class="muted small-text asset-dir-summary">
            {{
              t('websites.assetDirectorySelected', {
                count: uploadDirFiles.length,
                size: formatBytes(uploadDirTotal),
              })
            }}
          </div>
          <div class="asset-bar"><i :style="{ width: assetPercent + '%' }"></i></div>
          <div v-if="assetError" class="form-error">{{ assetError }}</div>
          <div v-if="assetLoading" class="muted small-text">{{ t('common.loading') }}…</div>
          <div v-else-if="assetItems.length === 0" class="muted small-text">
            {{ t('websites.assetsEmpty') }}
          </div>
          <div v-else class="asset-list">
            <div v-for="item in assetItems" :key="item.path" class="asset-row">
              <span class="mono asset-path" :title="item.path">{{ item.path }}</span>
              <span class="muted small-text">{{ item.content_type }}</span>
              <span class="muted small-text">{{ formatBytes(item.size) }}</span>
              <button
                class="icon-btn"
                type="button"
                :aria-label="t('websites.preview')"
                :title="t('websites.preview')"
                @click="openPreview(item)"
              >
                <AppIcon name="preview" :size="15" />
              </button>
              <button
                class="icon-btn"
                type="button"
                :aria-label="t('websites.delete')"
                @click="removeAsset(item)"
              >
                <AppIcon name="close" :size="15" />
              </button>
            </div>
          </div>
        </template>
      </div>

      <div v-if="formError" class="form-error">{{ formError }}</div>

      <template #footer>
        <button class="btn" type="button" @click="showForm = false">
          {{ t('certs.cancel') }}
        </button>
        <button class="btn primary" type="button" :disabled="submitting" @click="submit">
          {{ submitting ? t('websites.saving') : t('websites.save') }}
        </button>
      </template>
    </AppModal>
    <AppModal v-if="previewAsset" :title="previewAsset.path" wide @close="closePreview">
      <div v-if="previewLoading" class="muted small-text">{{ t('common.loading') }}…</div>
      <div v-else-if="previewError" class="form-error">{{ previewError }}</div>
      <div v-else class="asset-preview">
        <img
          v-if="previewMode === 'image'"
          :src="previewUrl"
          :alt="previewAsset.path"
          @error="previewImageError"
        />
        <pre v-else-if="previewMode === 'text'" class="asset-preview-text">{{ previewText }}</pre>
        <div v-else class="asset-preview-empty">{{ previewNotice }}</div>
      </div>
      <template #footer>
        <a class="btn" :href="previewUrl" :download="previewFilename">
          {{ t('websites.download') }}
        </a>
        <button class="btn" type="button" @click="closePreview">
          {{ t('common.close') }}
        </button>
      </template>
    </AppModal>
    <AppModal
      v-if="showHistory"
      :title="t('websites.historyTitle', { name: historySite ? siteTitle(historySite) : '' })"
      wide
      @close="showHistory = false"
    >
      <div class="form-section">
        <div class="section-head">
          <h4>{{ t('websites.history') }}</h4>
          <button class="btn small" type="button" :disabled="versionLoading" @click="loadVersions">
            <AppIcon name="refresh" :size="13" />
            {{ t('common.refresh') }}
          </button>
        </div>
        <p class="muted small-text">{{ t('websites.historyHint') }}</p>
        <div v-if="versionError" class="form-error">{{ versionError }}</div>
        <div v-if="versionLoading" class="muted small-text">{{ t('common.loading') }}…</div>
        <div v-else-if="versionItems.length === 0" class="muted small-text">
          {{ t('websites.historyEmpty') }}
        </div>
        <div v-else class="table-wrap">
          <table>
            <thead>
              <tr>
                <th>{{ t('websites.historyTime') }}</th>
                <th>{{ t('websites.historyAction') }}</th>
                <th>{{ t('websites.historyActor') }}</th>
                <th>{{ t('websites.historySummary') }}</th>
                <th></th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="version in versionItems" :key="version.id">
                <td class="muted nowrap">{{ formatDateTime(version.created_at) }}</td>
                <td>
                  <span>{{ versionActionLabel(version.action) }}</span>
                  <div class="muted small-text mono">{{ version.action }}</div>
                </td>
                <td class="muted mono small-text">{{ versionActor(version) }}</td>
                <td>
                  <strong>{{ version.name || '—' }}</strong>
                  <div class="muted small-text">{{ version.hosts.join(', ') || '—' }}</div>
                  <div class="muted small-text mono">{{ formatPorts(version.ports) }}</div>
                </td>
                <td>
                  <button
                    v-if="canWriteSites"
                    class="btn small"
                    type="button"
                    :disabled="restoringId === version.id"
                    @click="restoreVersion(version)"
                  >
                    {{
                      restoringId === version.id
                        ? t('websites.historyRestoring')
                        : t('websites.historyRestore')
                    }}
                  </button>
                </td>
              </tr>
            </tbody>
          </table>
        </div>
        <div v-if="versionPages > 1" class="pager">
          <button
            class="btn small"
            type="button"
            :disabled="versionPage <= 1 || versionLoading"
            @click="goVersionPage(-1)"
          >
            ‹
          </button>
          <span>{{ t('websites.historyPage', { page: versionPage, pages: versionPages }) }}</span>
          <button
            class="btn small"
            type="button"
            :disabled="versionPage >= versionPages || versionLoading"
            @click="goVersionPage(1)"
          >
            ›
          </button>
        </div>
      </div>

      <template #footer>
        <button class="btn" type="button" @click="showHistory = false">
          {{ t('common.close') }}
        </button>
      </template>
    </AppModal>
  </div>
</template>
