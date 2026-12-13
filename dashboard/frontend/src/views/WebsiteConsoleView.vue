<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, reactive, ref, watch } from 'vue'
import AppIcon from '../components/AppIcon.vue'
import AppModal from '../components/AppModal.vue'
import EmptyState from '../components/EmptyState.vue'
import InfoTip from '../components/InfoTip.vue'
import InputEdit from '../components/InputEdit.vue'
import SelectField from '../components/SelectField.vue'
import SwitchBar from '../components/SwitchBar.vue'
import ToggleSwitch from '../components/ToggleSwitch.vue'
import {
  api,
  type WebsiteAsset,
  type WebsiteConfig,
  type WebsiteInput,
  type WebsiteVersion,
} from '../api'
import { confirmAction } from '../confirm'
import { errorMessage, formatBytes, formatDateTime, formatNumber } from '../format'
import { t } from '../i18n'
import { navigate, route, setNavigationGuard } from '../router'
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

type Tab = 'config' | 'files' | 'history'
type PreviewMode = 'none' | 'image' | 'text' | 'pdf' | 'audio' | 'video' | 'download'
type UploadMode = 'single' | 'directory'
type AssetKindFilter = 'all' | 'text' | 'image' | 'media' | 'pdf' | 'other'
type PathDialogMode = 'folder' | 'rename' | 'move' | 'copy'
interface PathDialogState {
  mode: PathDialogMode
  from: string
  target: string
}

const TEXT_PREVIEW_LIMIT = 1024 * 1024

const siteId = computed(() => {
  const path = route.path
  if (path === '/websites/new') return 'new'
  if (path.startsWith('/websites/')) {
    return decodeURIComponent(path.slice('/websites/'.length).replace(/\/+$/, ''))
  }
  return ''
})
const isNew = computed(() => siteId.value === 'new')

const site = ref<WebsiteConfig | null>(null)
const loading = ref(true)
const loadError = ref('')
const notFound = ref(false)
const submitting = ref(false)
const formError = ref('')
const dirty = ref(false)
const activeTab = ref<Tab>('config')
const TAB_ORDER: Tab[] = ['config', 'files', 'history']
const tabLabels = computed(() => [
  t('websites.tabConfig'),
  t('websites.tabFiles'),
  t('websites.tabHistory'),
])
const tabIndex = computed({
  get: () => TAB_ORDER.indexOf(activeTab.value),
  set: (index: number) => {
    const tab = TAB_ORDER[index]
    if (!tab || (isNew.value && tab !== 'config')) return
    activeTab.value = tab
  },
})
const tabDisabled = computed(() => (isNew.value ? [1, 2] : []))

type HeaderMode = 'set' | 'remove'
const headerMode = ref<HeaderMode>('set')
const headerModeLabels = computed(() => [t('websites.headersSet'), t('websites.headersRemove')])
const wafModeOptions = computed(() => [
  { value: 'deny' as const, label: t('websites.wafModeDeny') },
  { value: 'allow' as const, label: t('websites.wafModeAllow') },
])
const wafStatusOptions = computed(() => [
  { value: 429, label: '429 Too Many Requests' },
  { value: 403, label: '403 Forbidden' },
])
const headerModeIndex = computed({
  get: () => (headerMode.value === 'set' ? 0 : 1),
  set: (index: number) => {
    headerMode.value = index === 1 ? 'remove' : 'set'
  },
})

let hydrating = false
let loadSeq = 0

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
  headersEnabled: false,
  headerSet: [] as Array<{ name: string; value: string }>,
  headerRemove: [] as string[],
  headersExtra: {} as Record<string, unknown>,
  wafEnabled: false,
  wafIpMode: 'deny' as 'deny' | 'allow',
  wafIpRules: '',
  wafUaMode: 'deny' as 'deny' | 'allow',
  wafUaRules: '',
  wafCcLimit: 0,
  wafCcWindow: 60,
  wafCcStatus: 429,
  staticEnabled: false,
  staticIndex: '/index.html',
  staticSpa: false,
  staticCacheControl: 'public, max-age=60',
  extraConfig: {} as Record<string, unknown>,
  errorPages: [] as Array<{ status: number; path: string }>,
})

watch(
  form,
  () => {
    if (!hydrating) dirty.value = true
  },
  { deep: true, flush: 'sync' },
)

const canAdmin = computed(() => ['admin', 'service'].includes(session.user?.role ?? ''))
const canWriteSites = computed(() =>
  ['admin', 'service', 'user'].includes(session.user?.role ?? ''),
)

const pageTitle = computed(() => {
  if (isNew.value) return t('websites.createTitle')
  return site.value?.name || site.value?.hosts[0] || site.value?.id || t('websites.console')
})

const pageSubtitle = computed(() => {
  if (isNew.value) return t('websites.subtitle')
  if (!site.value) return ''
  return [site.value.hosts.join(', '), formatPorts(site.value.ports)].filter(Boolean).join(' · ')
})

const backendsCount = computed(() => form.backends.filter((backend) => backend.url.trim()).length)

// ---- form helpers -------------------------------------------------------

function formatPorts(ports: number[]): string {
  if (ports.length === 0) return t('websites.portNone')
  return ports.map((port) => (port === 443 ? '443/HTTPS' : String(port))).join(' · ')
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

function defaultHeaderRows(): Array<{ name: string; value: string }> {
  return [
    { name: 'X-Real-IP', value: '$remote_addr' },
    { name: 'X-Forwarded-For', value: '$remote_addr' },
    { name: 'X-Forwarded-Proto', value: '$scheme' },
    { name: 'X-Forwarded-Host', value: '$host' },
  ]
}

function toggleHeaders(enabled: boolean): void {
  form.headersEnabled = enabled
  if (enabled && form.headerSet.length === 0 && form.headerRemove.length === 0) {
    form.headerSet = defaultHeaderRows()
  }
}

function restoreDefaultHeaders(): void {
  form.headerSet = defaultHeaderRows()
  form.headerRemove = []
  form.headersExtra = {}
  headerMode.value = 'set'
}

function addHeaderSet(): void {
  form.headerSet.push({ name: '', value: '' })
}

function addHeaderRemove(): void {
  form.headerRemove.push('')
}

function removeHeaderSet(index: number): void {
  form.headerSet.splice(index, 1)
}

function removeHeaderRemove(index: number): void {
  form.headerRemove.splice(index, 1)
}

function resetFormValues(): void {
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
  form.headersEnabled = false
  form.headerSet = []
  form.headerRemove = []
  form.headersExtra = {}
  form.wafEnabled = false
  form.wafIpMode = 'deny'
  form.wafIpRules = ''
  form.wafUaMode = 'deny'
  form.wafUaRules = ''
  form.wafCcLimit = 0
  form.wafCcWindow = 60
  form.wafCcStatus = 429
  form.staticEnabled = false
  form.staticIndex = '/index.html'
  form.staticSpa = false
  form.staticCacheControl = 'public, max-age=60'
  form.extraConfig = {}
  form.errorPages = []
  formError.value = ''
}

function applySite(item: WebsiteConfig | null): void {
  hydrating = true
  resetFormValues()
  site.value = item
  if (item) {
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

    const headers = config.headers
    if (headers && typeof headers === 'object' && !Array.isArray(headers)) {
      const headerConfig = headers as Record<string, unknown>
      const setHeaders = headerConfig.set
      const removeHeaders = headerConfig.remove
      form.headersEnabled = true
      form.headerSet =
        setHeaders && typeof setHeaders === 'object' && !Array.isArray(setHeaders)
          ? Object.entries(setHeaders as Record<string, unknown>).map(([name, value]) => ({
              name,
              value: String(value ?? ''),
            }))
          : []
      form.headerRemove = Array.isArray(removeHeaders) ? removeHeaders.map(String) : []
      const headerExtra = { ...headerConfig }
      delete headerExtra.set
      delete headerExtra.remove
      form.headersExtra = headerExtra
    } else {
      form.headersEnabled = false
      form.headerSet = []
      form.headerRemove = []
      form.headersExtra = {}
    }
    headerMode.value = 'set'

    const waf = config.waf
    if (waf && typeof waf === 'object' && !Array.isArray(waf)) {
      const value = waf as Record<string, unknown>
      form.wafEnabled = Boolean(value.enabled)
      const ip = (value.ip ?? {}) as Record<string, unknown>
      form.wafIpMode = ip.mode === 'allow' ? 'allow' : 'deny'
      form.wafIpRules = Array.isArray(ip.rules) ? ip.rules.map(String).join('\n') : ''
      const ua = (value.ua ?? {}) as Record<string, unknown>
      form.wafUaMode = ua.mode === 'allow' ? 'allow' : 'deny'
      form.wafUaRules = Array.isArray(ua.rules) ? ua.rules.map(String).join('\n') : ''
      const cc = (value.cc ?? {}) as Record<string, unknown>
      form.wafCcLimit = Number(cc.limit ?? 0) || 0
      form.wafCcWindow = Number(cc.window_secs ?? 60) || 60
      form.wafCcStatus = Number(cc.status) === 403 ? 403 : 429
    } else {
      form.wafEnabled = false
      form.wafIpMode = 'deny'
      form.wafIpRules = ''
      form.wafUaMode = 'deny'
      form.wafUaRules = ''
      form.wafCcLimit = 0
      form.wafCcWindow = 60
      form.wafCcStatus = 429
    }

    const extra = { ...config }
    delete extra.cache
    delete extra.health_check
    delete extra.error_pages
    delete extra.static
    delete extra.rewrites
    delete extra.headers
    delete extra.waf
    form.extraConfig = extra
  }
  hydrating = false
  dirty.value = false
  resetAssets()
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

function addErrorPage(): void {
  form.errorPages.push({ status: 404, path: '/.wg/404.html' })
}

function removeErrorPage(index: number): void {
  form.errorPages.splice(index, 1)
}

// ---- loading / saving ---------------------------------------------------

async function loadSite(): Promise<void> {
  const target = siteId.value
  if (!target) {
    notFound.value = true
    loading.value = false
    return
  }
  if (target === 'new') {
    applySite(null)
    loading.value = false
    loadError.value = ''
    notFound.value = false
    return
  }

  const seq = ++loadSeq
  loading.value = true
  loadError.value = ''
  notFound.value = false
  try {
    const item = await api.website(target)
    if (seq !== loadSeq) return
    applySite(item)
    await loadAssets()
  } catch (reason) {
    if (seq !== loadSeq) return
    const message = errorMessage(reason)
    if (message.toLowerCase().includes('not found') || message.includes('404')) {
      notFound.value = true
    } else {
      loadError.value = message
    }
  } finally {
    if (seq === loadSeq) loading.value = false
  }
}

async function goBack(): Promise<void> {
  if (
    dirty.value &&
    !(await confirmAction({
      message: t('websites.discardConfirm'),
      confirmLabel: t('common.discardChanges'),
      danger: true,
    }))
  )
    return
  await navigate('/websites', { skipGuard: true })
}

async function refreshSite(): Promise<void> {
  if (
    dirty.value &&
    !(await confirmAction({
      message: t('websites.discardConfirm'),
      confirmLabel: t('common.discardChanges'),
      danger: true,
    }))
  )
    return
  void loadSite()
}

async function copySiteId(): Promise<void> {
  if (!site.value) return
  try {
    await navigator.clipboard.writeText(site.value.id)
    notifySuccess(t('common.copied'))
  } catch {
    // Clipboard access may be denied; the ID is still visible and selectable.
  }
}

async function submit(): Promise<void> {
  if (!canAdmin.value) return
  formError.value = ''
  submitting.value = true
  try {
    const hosts = parseHosts(form.hosts)
    const ports = parsePorts(form.ports)
    if (hosts.length === 0) {
      throw new Error(t('websites.hosts'))
    }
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

    if (form.headersEnabled) {
      const headerName = /^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$/
      const setHeaders: Record<string, string> = {}
      const removeHeaders: string[] = []
      const seen = new Map<string, 'set' | 'remove'>()
      for (const row of form.headerSet) {
        const name = row.name.trim()
        if (!headerName.test(name)) {
          throw new Error(t('websites.headersNameInvalid', { name: name || '—' }))
        }
        const key = name.toLowerCase()
        if (seen.has(key)) {
          throw new Error(t('websites.headersDuplicate', { name }))
        }
        seen.set(key, 'set')
        if (row.value.includes('\r') || row.value.includes('\n')) {
          throw new Error(t('websites.headersValueInvalid', { name }))
        }
        setHeaders[name] = row.value
      }
      for (const value of form.headerRemove) {
        const name = value.trim()
        if (!headerName.test(name)) {
          throw new Error(t('websites.headersNameInvalid', { name: name || '—' }))
        }
        const key = name.toLowerCase()
        if (seen.has(key)) {
          throw new Error(
            seen.get(key) === 'set'
              ? t('websites.headersOverlap', { name })
              : t('websites.headersDuplicate', { name }),
          )
        }
        seen.set(key, 'remove')
        removeHeaders.push(name)
      }
      config.headers = {
        ...form.headersExtra,
        set: setHeaders,
        remove: removeHeaders,
      }
    } else {
      delete config.headers
    }

    if (form.wafEnabled) {
      const parseRules = (value: string): string[] =>
        value
          .split(/\r?\n/)
          .map((rule) => rule.trim())
          .filter(Boolean)
      const waf: Record<string, unknown> = { enabled: true }
      const ipRules = parseRules(form.wafIpRules)
      if (ipRules.length > 0) waf.ip = { mode: form.wafIpMode, rules: ipRules }
      const uaRules = parseRules(form.wafUaRules)
      if (uaRules.length > 0) waf.ua = { mode: form.wafUaMode, rules: uaRules }
      const ccLimit = Math.max(0, Math.round(form.wafCcLimit) || 0)
      if (ccLimit > 0) {
        waf.cc = {
          limit: Math.min(1_000_000, ccLimit),
          window_secs: Math.min(3600, Math.max(1, Math.round(form.wafCcWindow) || 60)),
          status: form.wafCcStatus === 403 ? 403 : 429,
        }
      }
      config.waf = waf
    } else {
      delete config.waf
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
    if (isNew.value) {
      const result = await api.createWebsite(payload)
      dirty.value = false
      notifySuccess(t('websites.saved'))
      navigate('/websites/' + encodeURIComponent(result.id))
      return
    }
    if (!site.value) throw new Error(t('websites.notFound'))
    await api.updateWebsite(site.value.id, payload)
    notifySuccess(t('websites.saved'))
    await loadSite()
  } catch (reason) {
    formError.value = errorMessage(reason)
  } finally {
    submitting.value = false
  }
}

// ---- assets / file manager ---------------------------------------------

const assets = ref<WebsiteAsset[]>([])
const assetUsage = ref(0)
const assetQuota = ref(16 * 1024 * 1024)
const assetLoading = ref(false)
const assetError = ref('')
const assetFolder = ref('')
const assetSearch = ref('')
const selectedAsset = ref<WebsiteAsset | null>(null)

const previewMode = ref<PreviewMode>('none')
const previewText = ref('')
const previewNotice = ref('')
const previewError = ref('')
const previewLoading = ref(false)
let previewSeq = 0

const uploadOpen = ref(false)
const uploadMode = ref<UploadMode>('single')
const uploadPath = ref('')
const uploadFile = ref<File | null>(null)
const uploadFileInput = ref<HTMLInputElement | null>(null)
const uploadDirPath = ref('/')
const uploadDirFiles = ref<File[]>([])
const uploadDirInput = ref<HTMLInputElement | null>(null)
const uploadKind = ref<UploadMode | null>(null)
const uploadDone = ref(0)
const uploadTotal = ref(0)
const assetUploading = ref(false)

const historyItems = ref<WebsiteVersion[]>([])
const historyTotal = ref(0)
const historyPage = ref(1)
const historyPageSize = 10
const historyLoading = ref(false)
const historyError = ref('')
const restoringId = ref('')

const assetPercent = computed(() =>
  Math.min(100, Math.round((assetUsage.value / Math.max(1, assetQuota.value)) * 100)),
)
const uploadDirTotal = computed(() =>
  uploadDirFiles.value.reduce((total, file) => total + file.size, 0),
)
const historyPages = computed(() => Math.max(1, Math.ceil(historyTotal.value / historyPageSize)))

function directoryOf(path: string): string {
  const index = path.lastIndexOf('/')
  return index <= 0 ? '/' : path.slice(0, index)
}

function baseName(path: string): string {
  const index = path.lastIndexOf('/')
  return index < 0 ? path : path.slice(index + 1)
}

const FOLDER_MARKER = '.wg-folder'
const assetKindFilter = ref<AssetKindFilter>('all')
const selectedPaths = ref<string[]>([])
const dragActive = ref(false)
const editorOpen = ref(false)
const editorPath = ref('')
const editorEtag = ref('')
const editorOriginal = ref('')
const editorText = ref('')
const editorSaving = ref(false)
const editorError = ref('')
const pathDialog = ref<PathDialogState | null>(null)
const pathDialogError = ref('')
const pathDialogBusy = ref(false)

const kindOptions = computed<Array<{ value: AssetKindFilter; label: string }>>(() => [
  { value: 'all', label: t('websites.fileKindAll') },
  { value: 'text', label: t('websites.fileKindText') },
  { value: 'image', label: t('websites.fileKindImage') },
  { value: 'media', label: t('websites.fileKindMedia') },
  { value: 'pdf', label: t('websites.fileKindPdf') },
  { value: 'other', label: t('websites.fileKindOther') },
])

function isFolderMarker(item: WebsiteAsset): boolean {
  return baseName(item.path) === FOLDER_MARKER
}

// The marker only exists so an empty folder can be represented; it is never
// shown as a file and never previewed.
const visibleAssets = computed(() => assets.value.filter((item) => !isFolderMarker(item)))

const folderOptions = computed<Array<{ value: string; label: string }>>(() => {
  const folders = new Set<string>()
  for (const item of assets.value) {
    let folder = directoryOf(item.path)
    for (;;) {
      folders.add(folder)
      if (folder === '/') break
      const parent = directoryOf(folder)
      if (parent === folder) break
      folder = parent
    }
  }
  return [
    { value: '', label: t('websites.fileAll') },
    ...[...folders].sort().map((folder) => ({
      value: folder,
      label: folder === '/' ? t('websites.fileRoot') : folder,
    })),
  ]
})

const breadcrumbs = computed<Array<{ label: string; path: string }>>(() => {
  if (assetFolder.value === '') return [{ label: t('websites.fileAll'), path: '' }]
  const items: Array<{ label: string; path: string }> = [
    { label: t('websites.fileRoot'), path: '/' },
  ]
  let accumulated = ''
  for (const part of assetFolder.value.split('/').filter(Boolean)) {
    accumulated += '/' + part
    items.push({ label: part, path: accumulated })
  }
  return items
})

// Direct subfolders of the current directory, shown as their own tiles so the
// console does not require using the folder dropdown for navigation.
const childFolders = computed<string[]>(() => {
  const current = assetFolder.value
  const folders = new Set<string>()
  for (const item of assets.value) {
    let folder = directoryOf(item.path)
    while (folder !== '/') {
      const parent = directoryOf(folder)
      if (current === '' ? parent === '/' : parent === current) {
        folders.add(folder)
        break
      }
      folder = parent
    }
  }
  return [...folders].sort()
})

function assetKind(item: WebsiteAsset): AssetKindFilter {
  const type = (item.content_type.split(';')[0] ?? '').trim().toLowerCase()
  if (type.startsWith('image/')) return 'image'
  if (type === 'application/pdf') return 'pdf'
  if (type.startsWith('audio/') || type.startsWith('video/')) return 'media'
  if (
    type.startsWith('text/') ||
    type.includes('json') ||
    type.includes('xml') ||
    type.includes('javascript') ||
    type.includes('yaml')
  ) {
    return 'text'
  }
  return 'other'
}

const filteredAssets = computed(() => {
  const needle = assetSearch.value.trim().toLowerCase()
  const kind = assetKindFilter.value
  return visibleAssets.value
    .filter((item) => {
      if (assetFolder.value && directoryOf(item.path) !== assetFolder.value) return false
      if (kind !== 'all' && assetKind(item) !== kind) return false
      return !needle || item.path.toLowerCase().includes(needle)
    })
    .sort((left, right) => left.path.localeCompare(right.path))
})

const currentFileCount = computed(() => filteredAssets.value.length)
const totalFileCount = computed(() => visibleAssets.value.length)
const selectedCount = computed(() => selectedPaths.value.length)
const allSelected = computed(
  () =>
    filteredAssets.value.length > 0 &&
    filteredAssets.value.every((item) => selectedPaths.value.includes(item.path)),
)
const someSelected = computed(
  () =>
    !allSelected.value &&
    filteredAssets.value.some((item) => selectedPaths.value.includes(item.path)),
)
const editorDirty = computed(() => editorText.value !== editorOriginal.value)
const editorLineCount = computed(() => (editorText.value ? editorText.value.split('\n').length : 0))
const pathDialogTitle = computed(() => {
  switch (pathDialog.value?.mode) {
    case 'folder':
      return t('websites.folderNew')
    case 'rename':
      return t('websites.fileRename')
    case 'move':
      return t('websites.fileMove')
    case 'copy':
      return t('websites.fileCopy')
    default:
      return ''
  }
})
const pathDialogFrom = computed(() => (pathDialog.value?.from ?? '').replace(/\/+$/, ''))

function isSelected(path: string): boolean {
  return selectedPaths.value.includes(path)
}

function toggleSelected(path: string): void {
  selectedPaths.value = isSelected(path)
    ? selectedPaths.value.filter((item) => item !== path)
    : [...selectedPaths.value, path]
}

function toggleSelectAll(): void {
  selectedPaths.value = allSelected.value ? [] : filteredAssets.value.map((item) => item.path)
}

function enterFolder(path: string): void {
  assetFolder.value = path
  assetSearch.value = ''
  selectedPaths.value = []
}

function goToBreadcrumb(path: string): void {
  enterFolder(path)
}

const previewUrl = computed(() =>
  site.value && selectedAsset.value
    ? api.websiteAssetUrl(site.value.id, selectedAsset.value.path)
    : '',
)
const previewFilename = computed(() =>
  selectedAsset.value ? baseName(selectedAsset.value.path) : '',
)
const previewLines = computed(() => (previewText.value ? previewText.value.split('\n').length : 0))

function resetPreview(): void {
  previewSeq += 1
  selectedAsset.value = null
  previewMode.value = 'none'
  previewText.value = ''
  previewNotice.value = ''
  previewError.value = ''
  previewLoading.value = false
}

function resetAssets(): void {
  assets.value = []
  assetUsage.value = 0
  assetQuota.value = 16 * 1024 * 1024
  assetError.value = ''
  assetLoading.value = false
  assetFolder.value = '/'
  assetSearch.value = ''
  assetKindFilter.value = 'all'
  selectedPaths.value = []
  closeEditor()
  pathDialog.value = null
  resetPreview()
}

async function loadAssets(): Promise<void> {
  if (!site.value || isNew.value) return
  const target = site.value.id
  assetLoading.value = true
  assetError.value = ''
  try {
    const result = await api.websiteAssets(target)
    if (!site.value || site.value.id !== target) return
    assets.value = result.items
    assetUsage.value = result.usage
    assetQuota.value = result.quota
    if (
      assetFolder.value &&
      !folderOptions.value.some((option) => option.value === assetFolder.value)
    ) {
      assetFolder.value = ''
    }
    if (selectedAsset.value) {
      const current = assets.value.find((item) => item.path === selectedAsset.value?.path)
      if (!current) resetPreview()
      else selectedAsset.value = current
    }
    const known = new Set(assets.value.map((item) => item.path))
    selectedPaths.value = selectedPaths.value.filter((path) => known.has(path))
  } catch (reason) {
    assetError.value = errorMessage(reason)
  } finally {
    assetLoading.value = false
  }
}

function previewKindFor(item: WebsiteAsset): PreviewMode {
  const type = (item.content_type.split(';')[0] ?? '').trim().toLowerCase()
  if (type.startsWith('image/')) return 'image'
  if (type === 'application/pdf') return 'pdf'
  if (
    type.startsWith('text/') ||
    type.includes('json') ||
    type.includes('xml') ||
    type.includes('javascript') ||
    type.includes('yaml')
  ) {
    return 'text'
  }
  if (type.startsWith('audio/')) return 'audio'
  if (type.startsWith('video/')) return 'video'
  return 'download'
}

async function selectAsset(item: WebsiteAsset): Promise<void> {
  if (!site.value) return
  const seq = ++previewSeq
  selectedAsset.value = item
  previewText.value = ''
  previewNotice.value = ''
  previewError.value = ''
  previewLoading.value = false
  const mode = previewKindFor(item)
  if (mode === 'download') {
    previewMode.value = 'download'
    previewNotice.value = t('websites.previewUnsupported')
    return
  }
  if (mode === 'text' && item.size > TEXT_PREVIEW_LIMIT) {
    previewMode.value = 'download'
    previewNotice.value = t('websites.previewTooLarge')
    return
  }
  previewMode.value = mode
  if (mode !== 'text') return
  previewLoading.value = true
  try {
    const text = await api.websiteAssetText(site.value.id, item.path)
    if (seq === previewSeq) previewText.value = text
  } catch (reason) {
    if (seq === previewSeq) previewError.value = errorMessage(reason)
  } finally {
    if (seq === previewSeq) previewLoading.value = false
  }
}

function markPreviewImageError(): void {
  previewError.value = t('websites.previewLoadFailed')
}

async function removeAsset(item: WebsiteAsset): Promise<void> {
  if (!site.value || !canWriteSites.value) return
  if (
    !(await confirmAction({
      message: t('websites.assetDeleteConfirm', { path: item.path }),
      confirmLabel: t('common.delete'),
      danger: true,
    }))
  )
    return
  assetError.value = ''
  try {
    await api.deleteWebsiteAsset(site.value.id, item.path)
    if (selectedAsset.value?.path === item.path) resetPreview()
    selectedPaths.value = selectedPaths.value.filter((path) => path !== item.path)
    await loadAssets()
  } catch (reason) {
    assetError.value = errorMessage(reason)
  }
}

async function removeSelected(): Promise<void> {
  if (!site.value || !canWriteSites.value || selectedPaths.value.length === 0) return
  const paths = [...selectedPaths.value]
  if (
    !(await confirmAction({
      message: t('websites.assetsDeleteConfirm', { count: paths.length }),
      confirmLabel: t('common.delete'),
      danger: true,
    }))
  )
    return
  assetError.value = ''
  try {
    await api.deleteWebsiteAssets(site.value.id, paths)
    if (selectedAsset.value && paths.includes(selectedAsset.value.path)) resetPreview()
    selectedPaths.value = []
    notifySuccess(t('websites.assetsDeleted', { count: paths.length }))
    await loadAssets()
  } catch (reason) {
    assetError.value = errorMessage(reason)
  }
}

function downloadSelected(): void {
  if (!site.value) return
  for (const path of selectedPaths.value) {
    const link = document.createElement('a')
    link.href = api.websiteAssetUrl(site.value.id, path)
    link.download = baseName(path)
    document.body.appendChild(link)
    link.click()
    link.remove()
  }
}

function openUpload(mode: UploadMode): void {
  if (!canWriteSites.value || !site.value || isNew.value) return
  uploadMode.value = mode
  assetError.value = ''
  uploadPath.value = ''
  uploadFile.value = null
  uploadDirPath.value = assetFolder.value || '/'
  uploadDirFiles.value = []
  uploadDone.value = 0
  uploadTotal.value = 0
  if (uploadFileInput.value) uploadFileInput.value.value = ''
  if (uploadDirInput.value) uploadDirInput.value.value = ''
  uploadOpen.value = true
}

function closeUpload(): void {
  if (assetUploading.value) return
  uploadOpen.value = false
}

function safeName(name: string): string {
  const clean = Array.from(name)
    .map((character) => {
      const code = character.codePointAt(0) ?? 0
      return character === '/' || character === '\\' || code < 0x20 || code === 0x7f
        ? '_'
        : character
    })
    .join('')
  return clean || 'file'
}

function joinPath(base: string, relative: string): string {
  const cleanBase = base === '/' ? '' : base.replace(/\/+$/, '')
  const cleanRelative = relative.replace(/^\/+/, '')
  return cleanBase + '/' + cleanRelative
}

function pickUploadFile(event: Event): void {
  const input = event.target as HTMLInputElement
  const file = input.files?.[0] ?? null
  uploadFile.value = file
  if (file) {
    uploadPath.value = joinPath(assetFolder.value || '/', safeName(file.name))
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
  if (parts.length > 1) parts.shift()
  return parts.join('/')
}

function joinDirectoryAssetPath(base: string, relative: string): string {
  const cleanBase = normalizeDirectoryBase(base)
  const cleanRelative = relative.replace(/^\/+/, '')
  return cleanBase === '/' ? '/' + cleanRelative : cleanBase + '/' + cleanRelative
}

function pickUploadDirectory(event: Event): void {
  const input = event.target as HTMLInputElement
  uploadDirFiles.value = Array.from(input.files ?? [])
  assetError.value = ''
}

// ---- path dialogs (new folder / rename / move / copy) -------------------

function normalizeFolder(value: string): string {
  let path = value.trim()
  if (!path.startsWith('/')) path = '/' + path
  path = path.replace(/\/+$/, '')
  return path || '/'
}

function assetsUnder(folder: string): WebsiteAsset[] {
  const prefix = folder.replace(/\/+$/, '')
  return assets.value.filter((item) => item.path === prefix || item.path.startsWith(prefix + '/'))
}

function openPathDialog(mode: PathDialogMode, from = '', target = ''): void {
  if (!canWriteSites.value || !site.value || isNew.value) return
  pathDialog.value = { mode, from, target }
  pathDialogError.value = ''
}

function closePathDialog(): void {
  if (pathDialogBusy.value) return
  pathDialog.value = null
  pathDialogError.value = ''
}

async function removeFolder(folder: string): Promise<void> {
  if (!site.value || !canWriteSites.value) return
  const items = assetsUnder(folder)
  if (items.length === 0) return
  if (
    !(await confirmAction({
      message: t('websites.folderDeleteConfirm', { path: folder, count: items.length }),
      confirmLabel: t('common.delete'),
      danger: true,
    }))
  )
    return
  assetError.value = ''
  try {
    await api.deleteWebsiteAssets(
      site.value.id,
      items.map((item) => item.path),
    )
    if (assetFolder.value === folder) assetFolder.value = directoryOf(folder)
    notifySuccess(t('websites.folderDeleted'))
    await loadAssets()
  } catch (reason) {
    assetError.value = errorMessage(reason)
  }
}

async function submitPathDialog(): Promise<void> {
  const dialog = pathDialog.value
  if (!dialog || !site.value) return
  pathDialogBusy.value = true
  pathDialogError.value = ''
  try {
    if (dialog.mode === 'folder') {
      const folder = normalizeFolder(dialog.target)
      if (folder === '/') throw new Error(t('websites.folderNameRequired'))
      if (assets.value.some((item) => item.path === folder + '/' + FOLDER_MARKER)) {
        throw new Error(t('websites.pathExists'))
      }
      await api.uploadWebsiteAsset(
        site.value.id,
        folder + '/' + FOLDER_MARKER,
        new Blob([], { type: 'application/x-webgateway-folder' }),
        { ifNoneMatch: true },
      )
      notifySuccess(t('websites.folderCreated'))
      pathDialog.value = null
      enterFolder(folder)
      await loadAssets()
      return
    }

    const isFolder = dialog.from.endsWith('/')
    const source = dialog.from.replace(/\/+$/, '')
    const target = normalizeFolder(dialog.target)
    if (isFolder) {
      if (target === source || target.startsWith(source + '/')) {
        throw new Error(t('websites.folderTargetInvalid'))
      }
      const items = assetsUnder(source)
      if (items.length === 0) throw new Error(t('websites.folderEmpty'))
      const occupied = new Set(assets.value.map((item) => item.path))
      const destinations = items.map((item) => target + item.path.slice(source.length))
      if (destinations.some((path) => occupied.has(path))) {
        throw new Error(t('websites.pathExists'))
      }
      for (const [index, item] of items.entries()) {
        const next = destinations[index] as string
        if (dialog.mode === 'copy') {
          await api.copyWebsiteAsset(site.value.id, item.path, next)
        } else {
          await api.moveWebsiteAsset(site.value.id, item.path, next)
        }
      }
      notifySuccess(dialog.mode === 'copy' ? t('websites.folderCopied') : t('websites.folderMoved'))
      pathDialog.value = null
      enterFolder(target)
      await loadAssets()
      return
    }

    if (source === target) {
      pathDialog.value = null
      return
    }
    if (dialog.mode === 'copy') {
      await api.copyWebsiteAsset(site.value.id, source, target)
    } else {
      await api.moveWebsiteAsset(site.value.id, source, target)
    }
    notifySuccess(dialog.mode === 'copy' ? t('websites.fileCopied') : t('websites.fileMoved'))
    if (selectedAsset.value?.path === source) resetPreview()
    pathDialog.value = null
    await loadAssets()
  } catch (reason) {
    pathDialogError.value = errorMessage(reason)
  } finally {
    pathDialogBusy.value = false
  }
}

// ---- inline text editor --------------------------------------------------

function diffSummary(original: string, next: string): { added: number; removed: number } {
  const before = original.split('\n')
  const after = next.split('\n')
  const counts = new Map<string, number>()
  for (const line of before) counts.set(line, (counts.get(line) ?? 0) + 1)
  let added = 0
  for (const line of after) {
    const remaining = counts.get(line) ?? 0
    if (remaining > 0) counts.set(line, remaining - 1)
    else added += 1
  }
  let removed = 0
  for (const remaining of counts.values()) removed += remaining
  return { added, removed }
}

async function openEditor(item: WebsiteAsset): Promise<void> {
  if (!site.value || !canWriteSites.value) return
  if (item.size > TEXT_PREVIEW_LIMIT) {
    assetError.value = t('websites.previewTooLarge')
    return
  }
  editorError.value = ''
  try {
    const text = await api.websiteAssetText(site.value.id, item.path)
    editorPath.value = item.path
    editorEtag.value = item.etag
    editorOriginal.value = text
    editorText.value = text
    editorOpen.value = true
  } catch (reason) {
    assetError.value = errorMessage(reason)
  }
}

function closeEditor(): void {
  editorOpen.value = false
  editorPath.value = ''
  editorEtag.value = ''
  editorOriginal.value = ''
  editorText.value = ''
  editorError.value = ''
}

async function saveEditor(force = false): Promise<void> {
  if (!site.value || !editorPath.value || editorSaving.value) return
  if (!editorDirty.value && !force) {
    closeEditor()
    return
  }
  if (!force) {
    const summary = diffSummary(editorOriginal.value, editorText.value)
    const confirmed = await confirmAction({
      message: t('websites.editorConfirm', { added: summary.added, removed: summary.removed }),
      confirmLabel: t('common.save'),
    })
    if (!confirmed) return
  }
  editorSaving.value = true
  editorError.value = ''
  const path = editorPath.value
  try {
    await api.saveWebsiteAssetText(
      site.value.id,
      path,
      editorText.value,
      force ? {} : { ifMatch: editorEtag.value },
    )
    notifySuccess(t('websites.editorSaved'))
    closeEditor()
    if (selectedAsset.value?.path === path) resetPreview()
    await loadAssets()
  } catch (reason) {
    const status = (reason as { status?: number }).status
    if (status === 409 && !force) {
      editorSaving.value = false
      const overwrite = await confirmAction({
        message: t('websites.editorConflict'),
        confirmLabel: t('common.overwrite'),
        danger: true,
      })
      if (overwrite) {
        await saveEditor(true)
        return
      }
      editorError.value = errorMessage(reason)
    } else {
      editorError.value = errorMessage(reason)
    }
  } finally {
    editorSaving.value = false
  }
}

// ---- uploads, overwrite handling and drag & drop -------------------------

function conflictStatus(reason: unknown): boolean {
  return (reason as { status?: number }).status === 409
}

async function uploadWithOverwrite(path: string, file: Blob): Promise<boolean> {
  if (!site.value) return false
  try {
    await api.uploadWebsiteAsset(site.value.id, path, file, { ifNoneMatch: true })
    return true
  } catch (reason) {
    if (!conflictStatus(reason)) throw reason
    const overwrite = await confirmAction({
      message: t('websites.assetOverwriteConfirm', { path }),
      confirmLabel: t('common.overwrite'),
      danger: true,
    })
    if (!overwrite) return false
    await api.uploadWebsiteAsset(site.value.id, path, file)
    return true
  }
}

function setDragActive(active: boolean): void {
  dragActive.value = active && canWriteSites.value && !isNew.value
}

async function handleDrop(event: DragEvent): Promise<void> {
  dragActive.value = false
  const files = Array.from(event.dataTransfer?.files ?? [])
  if (!site.value || !canWriteSites.value || isNew.value || files.length === 0) return
  const folder = assetFolder.value || '/'
  assetUploading.value = true
  uploadKind.value = 'directory'
  uploadDone.value = 0
  uploadTotal.value = files.length
  assetError.value = ''
  let uploaded = 0
  try {
    for (const file of files) {
      const target = joinDirectoryAssetPath(folder, safeName(file.name))
      if (await uploadWithOverwrite(target, file)) uploaded += 1
      uploadDone.value = uploaded
    }
    if (uploaded > 0) notifySuccess(t('websites.assetDropped', { count: uploaded }))
    await loadAssets()
  } catch (reason) {
    assetError.value = errorMessage(reason)
  } finally {
    assetUploading.value = false
    uploadKind.value = null
    uploadDone.value = 0
    uploadTotal.value = 0
  }
}

async function uploadSingle(): Promise<void> {
  if (!site.value || !uploadFile.value || assetUploading.value) return
  const path = uploadPath.value.trim()
  if (!path) {
    assetError.value = t('websites.assetPathRequired')
    return
  }
  if (!path.startsWith('/')) {
    assetError.value = t('websites.assetPathInvalid')
    return
  }
  assetUploading.value = true
  uploadKind.value = 'single'
  uploadDone.value = 0
  uploadTotal.value = 1
  assetError.value = ''
  try {
    const uploaded = await uploadWithOverwrite(path, uploadFile.value)
    if (!uploaded) return
    uploadDone.value = 1
    notifySuccess(t('websites.assetUploaded'))
    uploadOpen.value = false
    uploadFile.value = null
    uploadPath.value = ''
    if (uploadFileInput.value) uploadFileInput.value.value = ''
    await loadAssets()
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
  if (!site.value || uploadDirFiles.value.length === 0 || assetUploading.value) {
    assetError.value = t('websites.assetDirectoryEmpty')
    return
  }
  const files = [...uploadDirFiles.value]
  const existing = new Map(assets.value.map((item) => [item.path, item.size]))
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
  let conflicts = 0
  for (const file of files) {
    const relative = directoryRelativePath(file)
    if (!relative) continue
    const target = joinDirectoryAssetPath(uploadDirPath.value, relative)
    if (existing.has(target) && (existing.get(target) ?? 0) >= 0) conflicts += 1
  }
  if (
    conflicts > 0 &&
    !(await confirmAction({
      message: t('websites.directoryOverwriteConfirm', { count: conflicts }),
      confirmLabel: t('common.overwrite'),
      danger: true,
    }))
  )
    return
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
        await api.uploadWebsiteAsset(site.value.id, target, file)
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
    uploadOpen.value = false
    uploadDirFiles.value = []
    if (uploadDirInput.value) uploadDirInput.value.value = ''
    await loadAssets()
  } catch (reason) {
    assetError.value = errorMessage(reason)
  } finally {
    assetUploading.value = false
    uploadKind.value = null
    uploadDone.value = 0
    uploadTotal.value = 0
  }
}

// ---- history ------------------------------------------------------------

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

async function loadHistory(): Promise<void> {
  if (!site.value || isNew.value) return
  historyLoading.value = true
  historyError.value = ''
  try {
    const result = await api.websiteVersions(site.value.id, historyPage.value, historyPageSize)
    historyItems.value = result.items
    historyTotal.value = result.total
    historyPage.value = result.page
  } catch (reason) {
    historyError.value = errorMessage(reason)
  } finally {
    historyLoading.value = false
  }
}

function goHistoryPage(delta: number): void {
  const next = historyPage.value + delta
  if (next < 1 || next > historyPages.value || historyLoading.value) return
  historyPage.value = next
  void loadHistory()
}

async function restoreVersion(version: WebsiteVersion): Promise<void> {
  if (!site.value || !canWriteSites.value) return
  const label = version.created_at ? formatDateTime(version.created_at) : version.id
  if (
    !(await confirmAction({
      message: t('websites.historyRestoreConfirm', { time: label }),
      confirmLabel: t('websites.historyRestore'),
      danger: true,
    }))
  )
    return
  restoringId.value = version.id
  historyError.value = ''
  try {
    await api.rollbackWebsite(site.value.id, version.id)
    notifySuccess(t('websites.historyRestored'))
    historyPage.value = 1
    await loadSite()
    await loadHistory()
  } catch (reason) {
    historyError.value = errorMessage(reason)
  } finally {
    restoringId.value = ''
  }
}

// ---- lifecycle ----------------------------------------------------------

function handleBeforeUnload(event: BeforeUnloadEvent): void {
  if (!dirty.value) return
  event.preventDefault()
  event.returnValue = ''
}

watch(siteId, () => {
  if (activeTab.value !== 'config') activeTab.value = 'config'
  void loadSite()
})

watch(activeTab, (tab) => {
  if (tab === 'history' && !isNew.value) void loadHistory()
})

onMounted(() => {
  window.addEventListener('beforeunload', handleBeforeUnload)
  // Every same-document navigation (sidebar, breadcrumbs, browser back) goes
  // through this guard, so unsaved edits are never dropped silently.
  setNavigationGuard(async () => {
    if (!dirty.value) return true
    return await confirmAction({
      message: t('websites.discardConfirm'),
      confirmLabel: t('common.discardChanges'),
      danger: true,
    })
  })
  void loadSite()
})

onBeforeUnmount(() => {
  setNavigationGuard(null)
  window.removeEventListener('beforeunload', handleBeforeUnload)
  previewSeq += 1
})
</script>

<template>
  <div class="page website-console">
    <header class="page-head console-head">
      <div class="console-head-main">
        <button class="btn text console-back" type="button" @click="goBack">
          <AppIcon name="back" :size="15" />
          {{ t('websites.back') }}
        </button>
        <div class="console-title">
          <h2>{{ pageTitle }}</h2>
          <p v-if="pageSubtitle" class="page-subtitle">{{ pageSubtitle }}</p>
        </div>
      </div>
      <div class="page-actions">
        <SwitchBar
          v-model="tabIndex"
          :data="tabLabels"
          :disabled="tabDisabled"
          :aria-label="t('websites.console')"
          class="console-switch"
        />
        <span v-if="dirty" class="dirty-pill">{{ t('websites.dirty') }}</span>
        <button v-if="!isNew" class="btn" type="button" :disabled="loading" @click="refreshSite">
          <AppIcon name="refresh" :size="14" />
          {{ t('common.refresh') }}
        </button>
        <button
          v-if="canAdmin"
          class="btn primary"
          type="button"
          :disabled="submitting || (!dirty && !isNew)"
          @click="submit"
        >
          {{ submitting ? t('websites.saving') : t('websites.save') }}
        </button>
      </div>
    </header>

    <div v-if="loadError" class="error-banner">
      <AppIcon name="alert" :size="16" />
      <span>{{ loadError }}</span>
      <button class="btn small" type="button" @click="refreshSite">{{ t('common.retry') }}</button>
    </div>

    <div v-if="loading && !site" class="loading">{{ t('common.loading') }}…</div>

    <section v-else-if="notFound || (!site && !isNew)" class="card empty console-missing">
      <AppIcon name="websites" :size="28" />
      <h3>{{ notFound ? t('websites.notFound') : loadError || t('common.error') }}</h3>
      <button class="btn" type="button" @click="goBack">{{ t('websites.back') }}</button>
    </section>

    <template v-else>
      <div v-if="!canAdmin" class="readonly-banner">
        <AppIcon name="alert" :size="15" />
        <span>{{ t('common.readonly') }}</span>
      </div>

      <div v-if="activeTab === 'config'" class="console-layout">
        <fieldset class="console-stack plain-fieldset" :disabled="!canAdmin">
          <section class="card console-card">
            <div class="console-card-head">
              <div>
                <h3>{{ t('websites.basics') }}</h3>
                <p class="field-note">{{ t('websites.basicsHint') }}</p>
              </div>
            </div>
            <div class="form-grid">
              <InputEdit
                v-model="form.name"
                input-name="website-name"
                :placeholder="t('websites.name')"
                :title="t('websites.nameHint')"
              />
              <InputEdit
                v-model="form.ports"
                input-name="website-ports"
                :placeholder="t('websites.ports')"
                :title="t('websites.portsHint')"
                input-class="mono"
              />
              <InputEdit
                v-model="form.hosts"
                input-name="website-hosts"
                wrapper-class="field-wide"
                :placeholder="t('websites.hosts')"
                :title="t('websites.hostsHint')"
                input-class="mono"
              />
            </div>
          </section>

          <section class="card console-card">
            <div class="console-card-head">
              <div>
                <h3 class="label-with-tip">
                  {{ t('websites.backends') }}
                  <InfoTip :text="t('websites.backendsHint')" />
                </h3>
                <p class="field-note">{{ t('websites.matchRulesHint') }}</p>
              </div>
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
                    <input
                      v-model="backend.url"
                      class="input"
                      placeholder="http://127.0.0.1:8080"
                    />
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
          </section>

          <section class="card console-card">
            <div class="console-card-head">
              <div>
                <h3 class="label-with-tip">
                  {{ t('websites.rewrites') }}
                  <InfoTip :text="t('websites.rewritesHint')" />
                </h3>
                <p class="field-note">{{ t('websites.rewritesEmpty') }}</p>
              </div>
              <button class="btn small" type="button" @click="addRewrite">
                <AppIcon name="plus" :size="13" />
                {{ t('websites.addRewrite') }}
              </button>
            </div>
            <div v-if="form.rewrites.length === 0" class="muted small-text">
              {{ t('websites.rewritesEmpty') }}
            </div>
            <div v-for="(rule, index) in form.rewrites" :key="index" class="backend-card">
              <div class="backend-row rewrite-row">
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
          </section>

          <section class="card console-card">
            <div class="section-head">
              <div>
                <h3 class="label-with-tip">
                  {{ t('websites.headers') }}
                  <InfoTip :text="t('websites.headersHint')" />
                </h3>
                <p class="field-note">{{ t('websites.headersValueHint') }}</p>
              </div>
              <ToggleSwitch
                :model-value="form.headersEnabled"
                :label="t('websites.headersEnabled')"
                @update:model-value="toggleHeaders"
              />
            </div>

            <template v-if="form.headersEnabled">
              <div class="header-editor-head">
                <SwitchBar
                  v-model="headerModeIndex"
                  :data="headerModeLabels"
                  :aria-label="t('websites.headers')"
                />
                <button class="btn small" type="button" @click="restoreDefaultHeaders">
                  <AppIcon name="refresh" :size="13" />
                  {{ t('websites.headersRestoreDefaults') }}
                </button>
              </div>

              <template v-if="headerMode === 'set'">
                <div v-if="form.headerSet.length === 0" class="muted small-text">
                  {{ t('websites.headersEmptySet') }}
                </div>
                <div v-else class="header-list">
                  <div v-for="(row, index) in form.headerSet" :key="index" class="header-row">
                    <InputEdit
                      v-model="row.name"
                      :input-name="'header-name-' + index"
                      :placeholder="t('websites.headersName')"
                      input-class="mono"
                    />
                    <InputEdit
                      v-model="row.value"
                      :input-name="'header-value-' + index"
                      :placeholder="t('websites.headersValue')"
                      :title="t('websites.headersValueHint')"
                      input-class="mono"
                    />
                    <button
                      class="icon-btn"
                      type="button"
                      :aria-label="t('websites.delete')"
                      @click="removeHeaderSet(index)"
                    >
                      <AppIcon name="close" :size="15" />
                    </button>
                  </div>
                </div>
                <button class="btn small" type="button" @click="addHeaderSet">
                  <AppIcon name="plus" :size="13" />
                  {{ t('websites.headersAddSet') }}
                </button>
              </template>

              <template v-else>
                <div v-if="form.headerRemove.length === 0" class="muted small-text">
                  {{ t('websites.headersEmptyRemove') }}
                </div>
                <div v-else class="header-list">
                  <div
                    v-for="(name, index) in form.headerRemove"
                    :key="index"
                    class="header-row header-row-remove"
                  >
                    <InputEdit
                      v-model="form.headerRemove[index]"
                      :input-name="'header-remove-' + index"
                      :placeholder="t('websites.headersName')"
                      input-class="mono"
                    />
                    <button
                      class="icon-btn"
                      type="button"
                      :aria-label="t('websites.delete')"
                      @click="removeHeaderRemove(index)"
                    >
                      <AppIcon name="close" :size="15" />
                    </button>
                  </div>
                </div>
                <button class="btn small" type="button" @click="addHeaderRemove">
                  <AppIcon name="plus" :size="13" />
                  {{ t('websites.headersAddRemove') }}
                </button>
              </template>
            </template>
            <p v-else class="muted small-text">{{ t('websites.headersHint') }}</p>
          </section>

          <section class="card console-card" data-testid="waf-section">
            <div class="section-head">
              <div>
                <h3 class="label-with-tip">
                  {{ t('websites.waf') }}
                  <InfoTip :text="t('websites.wafHint')" />
                </h3>
                <p class="field-note">{{ t('websites.wafSubtitle') }}</p>
              </div>
              <ToggleSwitch v-model="form.wafEnabled" :label="t('websites.wafEnabled')" />
            </div>

            <template v-if="form.wafEnabled">
              <div class="form-grid">
                <label class="field">
                  <span class="field-label">{{ t('websites.wafIpMode') }}</span>
                  <SelectField v-model="form.wafIpMode" :options="wafModeOptions" />
                </label>
                <label class="field">
                  <span class="field-label">{{ t('websites.wafUaMode') }}</span>
                  <SelectField v-model="form.wafUaMode" :options="wafModeOptions" />
                </label>
              </div>

              <label class="field">
                <span class="field-label">{{ t('websites.wafIpRules') }}</span>
                <textarea
                  v-model="form.wafIpRules"
                  class="input mono waf-rules"
                  :placeholder="t('websites.wafIpPlaceholder')"
                ></textarea>
                <span class="field-note">{{ t('websites.wafIpHint') }}</span>
              </label>

              <label class="field">
                <span class="field-label">{{ t('websites.wafUaRules') }}</span>
                <textarea
                  v-model="form.wafUaRules"
                  class="input mono waf-rules"
                  :placeholder="t('websites.wafUaPlaceholder')"
                ></textarea>
                <span class="field-note">{{ t('websites.wafUaHint') }}</span>
              </label>

              <div class="form-grid">
                <label class="field">
                  <span class="field-label">{{ t('websites.wafCcLimit') }}</span>
                  <input
                    v-model.number="form.wafCcLimit"
                    class="input"
                    type="number"
                    min="0"
                    max="1000000"
                  />
                </label>
                <label class="field">
                  <span class="field-label">{{ t('websites.wafCcWindow') }}</span>
                  <input
                    v-model.number="form.wafCcWindow"
                    class="input"
                    type="number"
                    min="1"
                    max="3600"
                  />
                </label>
                <label class="field">
                  <span class="field-label">{{ t('websites.wafCcStatus') }}</span>
                  <SelectField v-model="form.wafCcStatus" :options="wafStatusOptions" />
                </label>
              </div>
              <p class="field-note">{{ t('websites.wafCcHint') }}</p>
            </template>
            <p v-else class="muted small-text">{{ t('websites.wafHint') }}</p>
          </section>

          <div class="console-split">
            <section class="card console-card">
              <div class="section-head">
                <h3 class="label-with-tip">
                  {{ t('websites.cache') }}
                  <InfoTip :text="t('websites.cacheTypesHint')" />
                </h3>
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
            </section>

            <section class="card console-card">
              <div class="section-head">
                <h3 class="label-with-tip">
                  {{ t('websites.health') }}
                  <InfoTip :text="t('websites.healthEnableHint')" />
                </h3>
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
            </section>
          </div>

          <section class="card console-card">
            <div class="section-head">
              <div>
                <h3 class="label-with-tip">
                  {{ t('websites.static') }}
                  <InfoTip :text="t('websites.staticHint')" />
                </h3>
              </div>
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
          </section>

          <section class="card console-card">
            <div class="console-card-head">
              <div>
                <h3 class="label-with-tip">
                  {{ t('websites.errorPages') }}
                  <InfoTip :text="t('websites.errorPagesHint')" />
                </h3>
              </div>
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
                  <input
                    v-model.number="row.status"
                    class="input"
                    type="number"
                    min="400"
                    max="599"
                  />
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
          </section>

          <div v-if="formError" class="form-error">{{ formError }}</div>
        </fieldset>

        <aside class="console-side">
          <section class="card console-card summary-card">
            <div class="console-card-head">
              <h3>{{ t('websites.summary') }}</h3>
              <span v-if="isNew" class="site-pill">{{ t('websites.createTitle') }}</span>
            </div>
            <div v-if="site" class="summary-list">
              <div class="summary-row">
                <span>{{ t('websites.siteId') }}</span>
                <div class="summary-id">
                  <code>{{ site.id }}</code>
                  <button
                    class="icon-btn"
                    type="button"
                    :aria-label="t('common.copy')"
                    :title="t('common.copy')"
                    @click="copySiteId"
                  >
                    <AppIcon name="copy" :size="14" />
                  </button>
                </div>
              </div>
              <div class="summary-row">
                <span>{{ t('websites.created') }}</span>
                <strong>{{ formatDateTime(site.created_at) }}</strong>
              </div>
              <div class="summary-row">
                <span>{{ t('websites.updated') }}</span>
                <strong>{{ formatDateTime(site.updated_at) }}</strong>
              </div>
              <div class="summary-row">
                <span>{{ t('websites.backends') }}</span>
                <strong>{{ formatNumber(backendsCount) }}</strong>
              </div>
            </div>
            <div v-else class="muted small-text">{{ t('websites.assetsSaveFirst') }}</div>

            <div class="summary-pills">
              <span v-if="form.staticEnabled" class="site-pill">{{ t('websites.static') }}</span>
              <span v-if="form.cacheEnabled" class="site-pill">{{ t('websites.cache') }}</span>
              <span v-if="form.healthEnabled" class="site-pill">{{ t('websites.health') }}</span>
            </div>

            <div class="summary-actions">
              <button
                class="btn small"
                type="button"
                :disabled="isNew"
                @click="activeTab = 'files'"
              >
                <AppIcon name="folder" :size="13" />
                {{ t('websites.quickFiles') }}
              </button>
              <button
                class="btn small"
                type="button"
                :disabled="isNew"
                @click="activeTab = 'history'"
              >
                <AppIcon name="refresh" :size="13" />
                {{ t('websites.quickHistory') }}
              </button>
            </div>

            <div v-if="site" class="summary-assets">
              <div class="summary-assets-head">
                <span>{{ t('websites.assets') }}</span>
                <span class="muted small-text">
                  {{ formatBytes(assetUsage) }} / {{ formatBytes(assetQuota) }}
                </span>
              </div>
              <div class="asset-bar"><i :style="{ width: assetPercent + '%' }"></i></div>
            </div>
          </section>

          <section class="card console-card summary-note">
            <div class="console-card-head">
              <h3>{{ t('websites.configHintTitle') }}</h3>
            </div>
            <p class="muted small-text">{{ t('websites.configHint') }}</p>
          </section>
        </aside>
      </div>

      <div v-else-if="activeTab === 'files'" class="file-layout">
        <section
          class="card file-main"
          :class="{ 'is-dragging': dragActive }"
          @dragover.prevent="setDragActive(true)"
          @dragleave.self="setDragActive(false)"
          @drop.prevent="handleDrop"
        >
          <div v-if="dragActive" class="file-drop-hint">{{ t('websites.fileDropHint') }}</div>
          <div class="file-toolbar">
            <div class="file-toolbar-title">
              <h3>{{ t('websites.files') }}</h3>
              <p class="field-note">{{ t('websites.filesHint') }}</p>
            </div>
            <div class="file-toolbar-actions">
              <label class="search-box file-search">
                <AppIcon name="search" :size="15" />
                <input
                  v-model="assetSearch"
                  type="search"
                  :placeholder="t('websites.fileSearch')"
                />
              </label>
              <div class="file-folder-select">
                <SelectField v-model="assetFolder" :options="folderOptions" />
              </div>
              <div class="file-folder-select">
                <SelectField v-model="assetKindFilter" :options="kindOptions" />
              </div>
              <button
                v-if="canWriteSites"
                class="btn small"
                type="button"
                @click="openPathDialog('folder')"
              >
                <AppIcon name="plus" :size="13" />
                {{ t('websites.folderNew') }}
              </button>
              <button
                v-if="canWriteSites"
                class="btn small primary"
                type="button"
                @click="openUpload('single')"
              >
                <AppIcon name="upload" :size="13" />
                {{ t('websites.fileUpload') }}
              </button>
              <button
                v-if="canWriteSites"
                class="btn small"
                type="button"
                @click="openUpload('directory')"
              >
                <AppIcon name="folder" :size="13" />
                {{ t('websites.fileUploadDir') }}
              </button>
            </div>
          </div>

          <nav class="file-breadcrumbs" :aria-label="t('websites.filePath')">
            <template v-for="(crumb, index) in breadcrumbs" :key="crumb.path || 'all'">
              <span v-if="index > 0" class="file-crumb-sep">/</span>
              <button
                class="file-crumb"
                :class="{ current: index === breadcrumbs.length - 1 }"
                type="button"
                @click="goToBreadcrumb(crumb.path)"
              >
                {{ crumb.label }}
              </button>
            </template>
          </nav>

          <div class="asset-usage">
            <span>{{
              t('websites.fileCountCurrent', {
                current: formatNumber(currentFileCount),
                total: formatNumber(totalFileCount),
              })
            }}</span>
            <span class="muted small-text">
              {{ formatBytes(assetUsage) }} / {{ formatBytes(assetQuota) }}
            </span>
          </div>
          <div class="asset-bar"><i :style="{ width: assetPercent + '%' }"></i></div>

          <div v-if="selectedCount > 0" class="file-batch">
            <span>{{ t('websites.filesSelected', { count: formatNumber(selectedCount) }) }}</span>
            <button class="btn small" type="button" @click="downloadSelected">
              <AppIcon name="download" :size="13" />
              {{ t('websites.download') }}
            </button>
            <button
              v-if="canWriteSites"
              class="btn small danger"
              type="button"
              @click="removeSelected"
            >
              <AppIcon name="close" :size="13" />
              {{ t('websites.delete') }}
            </button>
            <button class="btn small text" type="button" @click="selectedPaths = []">
              {{ t('common.cancel') }}
            </button>
          </div>

          <div v-if="childFolders.length" class="file-folders">
            <div v-for="folder in childFolders" :key="folder" class="file-folder-tile">
              <button class="file-folder-open" type="button" @click="enterFolder(folder)">
                <AppIcon name="folder" :size="15" />
                <span class="mono">{{ baseName(folder) }}</span>
              </button>
              <span v-if="canWriteSites" class="file-folder-actions" @click.stop>
                <button
                  class="icon-btn"
                  type="button"
                  :title="t('websites.fileRename')"
                  :aria-label="t('websites.fileRename')"
                  @click="openPathDialog('rename', folder + '/', folder)"
                >
                  <AppIcon name="file" :size="14" />
                </button>
                <button
                  class="icon-btn"
                  type="button"
                  :title="t('websites.fileCopy')"
                  :aria-label="t('websites.fileCopy')"
                  @click="openPathDialog('copy', folder + '/', folder)"
                >
                  <AppIcon name="copy" :size="14" />
                </button>
                <button
                  class="icon-btn"
                  type="button"
                  :title="t('websites.fileMove')"
                  :aria-label="t('websites.fileMove')"
                  @click="openPathDialog('move', folder + '/', folder)"
                >
                  <AppIcon name="arrow" :size="14" />
                </button>
                <button
                  class="icon-btn danger"
                  type="button"
                  :title="t('common.delete')"
                  :aria-label="t('common.delete')"
                  @click="removeFolder(folder)"
                >
                  <AppIcon name="close" :size="14" />
                </button>
              </span>
            </div>
          </div>

          <div v-if="assetError" class="form-error">{{ assetError }}</div>
          <div v-if="assetLoading" class="muted small-text">{{ t('common.loading') }}…</div>

          <div v-else-if="filteredAssets.length === 0" class="file-empty">
            <EmptyState icon="folder" :title="t('websites.fileEmpty')" />
          </div>

          <div v-else class="file-table">
            <div class="file-table-head">
              <span class="file-check-cell">
                <input
                  type="checkbox"
                  class="file-check"
                  :checked="allSelected"
                  :indeterminate="someSelected"
                  :aria-label="t('websites.selectAll')"
                  @change="toggleSelectAll"
                />
                <span>{{ t('websites.filePath') }}</span>
              </span>
              <span>{{ t('websites.fileType') }}</span>
              <span>{{ t('websites.fileSize') }}</span>
              <span>{{ t('websites.fileUpdated') }}</span>
              <span></span>
            </div>
            <div
              v-for="item in filteredAssets"
              :key="item.path"
              class="file-row"
              :class="{
                active: selectedAsset?.path === item.path,
                selected: isSelected(item.path),
              }"
              role="button"
              tabindex="0"
              @click="selectAsset(item)"
              @keydown.enter.prevent="selectAsset(item)"
              @keydown.space.prevent="selectAsset(item)"
            >
              <span class="file-name">
                <input
                  type="checkbox"
                  class="file-check"
                  :checked="isSelected(item.path)"
                  :aria-label="t('websites.selectFileLabel', { path: item.path })"
                  @click.stop
                  @change="toggleSelected(item.path)"
                />
                <AppIcon name="file" :size="15" />
                <span class="mono">{{ baseName(item.path) }}</span>
                <small v-if="directoryOf(item.path) !== '/'" class="muted">
                  {{ directoryOf(item.path) }}
                </small>
              </span>
              <span class="muted small-text file-type">{{ item.content_type }}</span>
              <span class="muted small-text">{{ formatBytes(item.size) }}</span>
              <span class="muted small-text file-time">{{ formatDateTime(item.updated_at) }}</span>
              <span class="file-actions" @click.stop @keydown.stop>
                <button
                  v-if="canWriteSites"
                  class="icon-btn"
                  type="button"
                  :aria-label="t('websites.fileRename')"
                  :title="t('websites.fileRename')"
                  @click="openPathDialog('rename', item.path, item.path)"
                >
                  <AppIcon name="file" :size="15" />
                </button>
                <button
                  v-if="canWriteSites"
                  class="icon-btn"
                  type="button"
                  :aria-label="t('websites.fileCopy')"
                  :title="t('websites.fileCopy')"
                  @click="openPathDialog('copy', item.path, item.path)"
                >
                  <AppIcon name="copy" :size="15" />
                </button>
                <button
                  v-if="canWriteSites"
                  class="icon-btn"
                  type="button"
                  :aria-label="t('websites.fileMove')"
                  :title="t('websites.fileMove')"
                  @click="openPathDialog('move', item.path, item.path)"
                >
                  <AppIcon name="arrow" :size="15" />
                </button>
                <a
                  class="icon-btn"
                  :href="api.websiteAssetUrl(site?.id ?? '', item.path)"
                  :download="baseName(item.path)"
                  :aria-label="t('websites.download')"
                  :title="t('websites.download')"
                >
                  <AppIcon name="download" :size="15" />
                </a>
                <button
                  v-if="canWriteSites"
                  class="icon-btn danger"
                  type="button"
                  :aria-label="t('websites.delete')"
                  :title="t('websites.delete')"
                  @click="removeAsset(item)"
                >
                  <AppIcon name="close" :size="15" />
                </button>
              </span>
            </div>
          </div>
        </section>

        <aside class="card file-preview-panel">
          <template v-if="selectedAsset">
            <div class="file-preview-head">
              <div class="file-preview-title">
                <strong>{{ previewFilename }}</strong>
                <span class="mono muted small-text">{{ selectedAsset.path }}</span>
              </div>
              <div class="file-preview-actions">
                <button
                  v-if="canWriteSites && previewMode === 'text'"
                  class="icon-btn"
                  type="button"
                  :aria-label="t('websites.editorOpen')"
                  :title="t('websites.editorOpen')"
                  @click="openEditor(selectedAsset)"
                >
                  <AppIcon name="preview" :size="15" />
                </button>
                <a
                  class="icon-btn"
                  :href="previewUrl"
                  :download="previewFilename"
                  :aria-label="t('websites.download')"
                  :title="t('websites.download')"
                >
                  <AppIcon name="download" :size="15" />
                </a>
                <button
                  class="icon-btn"
                  type="button"
                  :aria-label="t('common.close')"
                  @click="resetPreview"
                >
                  <AppIcon name="close" :size="15" />
                </button>
              </div>
            </div>
            <div class="file-preview-body">
              <div v-if="previewLoading" class="muted small-text">{{ t('common.loading') }}…</div>
              <div v-else-if="previewError" class="form-error">{{ previewError }}</div>
              <img
                v-else-if="previewMode === 'image'"
                :src="previewUrl"
                :alt="selectedAsset.path"
                @error="markPreviewImageError"
              />
              <iframe
                v-else-if="previewMode === 'pdf'"
                :src="previewUrl"
                :title="selectedAsset.path"
                class="file-preview-pdf"
              ></iframe>
              <div v-else-if="previewMode === 'text' && !previewText" class="asset-preview-empty">
                {{ t('websites.previewEmpty') }}
              </div>
              <pre v-else-if="previewMode === 'text'" class="asset-preview-text">{{
                previewText
              }}</pre>
              <audio
                v-else-if="previewMode === 'audio'"
                :src="previewUrl"
                controls
                class="file-preview-media"
              ></audio>
              <video
                v-else-if="previewMode === 'video'"
                :src="previewUrl"
                controls
                class="file-preview-media"
              ></video>
              <div v-else class="asset-preview-empty">{{ previewNotice }}</div>
            </div>
            <div class="file-preview-meta">
              <span>{{ selectedAsset.content_type }}</span>
              <span>{{ formatBytes(selectedAsset.size) }}</span>
              <span v-if="previewMode === 'text'">
                {{ t('websites.previewLines', { count: formatNumber(previewLines) }) }}
              </span>
              <span class="mono" :title="selectedAsset.etag">
                ETag {{ selectedAsset.etag.slice(0, 12) }}
              </span>
            </div>
          </template>
          <div v-else class="file-preview-placeholder">
            <AppIcon name="preview" :size="30" />
            <p>{{ t('websites.selectFile') }}</p>
            <p class="muted small-text">{{ t('websites.filesHint') }}</p>
          </div>
        </aside>

        <AppModal v-if="pathDialog" :title="pathDialogTitle" @close="closePathDialog">
          <form class="path-dialog" @submit.prevent="submitPathDialog">
            <p v-if="pathDialog.mode !== 'folder'" class="muted small-text mono">
              {{ pathDialogFrom }}
            </p>
            <label class="field">
              <span class="field-label">{{ t('websites.pathTarget') }}</span>
              <input
                v-model="pathDialog.target"
                class="input mono"
                :placeholder="t('websites.pathPlaceholder')"
                autofocus
              />
            </label>
            <p class="field-note">{{ t('websites.pathDialogHint') }}</p>
            <p v-if="pathDialogError" class="form-error">{{ pathDialogError }}</p>
            <div class="modal-actions">
              <button class="btn text" type="button" @click="closePathDialog">
                {{ t('common.cancel') }}
              </button>
              <button class="btn primary" type="submit" :disabled="pathDialogBusy">
                {{ t('common.save') }}
              </button>
            </div>
          </form>
        </AppModal>

        <AppModal
          v-if="editorOpen"
          :title="t('websites.editorTitle', { path: editorPath })"
          wide
          @close="closeEditor"
        >
          <div class="file-editor">
            <textarea
              v-model="editorText"
              class="input mono file-editor-text"
              spellcheck="false"
            ></textarea>
            <div class="file-editor-meta">
              <span class="muted small-text">
                {{ t('websites.previewLines', { count: formatNumber(editorLineCount) }) }}
              </span>
              <span v-if="editorDirty" class="dirty-pill">{{ t('common.unsaved') }}</span>
              <span class="muted small-text mono">ETag {{ editorEtag.slice(0, 12) }}</span>
            </div>
            <p v-if="editorError" class="form-error">{{ editorError }}</p>
            <div class="modal-actions">
              <button class="btn text" type="button" :disabled="editorSaving" @click="closeEditor">
                {{ t('common.cancel') }}
              </button>
              <button
                class="btn primary"
                type="button"
                :disabled="editorSaving || !editorDirty"
                @click="saveEditor()"
              >
                {{ editorSaving ? t('common.saving') : t('common.save') }}
              </button>
            </div>
          </div>
        </AppModal>
      </div>

      <section v-else class="card console-card history-card">
        <div class="console-card-head">
          <div>
            <h3>{{ t('websites.history') }}</h3>
            <p class="field-note">{{ t('websites.historyHint') }}</p>
          </div>
          <button class="btn small" type="button" :disabled="historyLoading" @click="loadHistory">
            <AppIcon name="refresh" :size="13" />
            {{ t('common.refresh') }}
          </button>
        </div>
        <div v-if="historyError" class="form-error">{{ historyError }}</div>
        <div v-if="historyLoading" class="muted small-text">{{ t('common.loading') }}…</div>
        <div v-else-if="historyItems.length === 0" class="muted small-text">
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
              <tr v-for="version in historyItems" :key="version.id">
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
        <div v-if="historyPages > 1" class="pager">
          <button
            class="btn small"
            type="button"
            :disabled="historyPage <= 1 || historyLoading"
            @click="goHistoryPage(-1)"
          >
            ‹
          </button>
          <span>{{ t('websites.historyPage', { page: historyPage, pages: historyPages }) }}</span>
          <button
            class="btn small"
            type="button"
            :disabled="historyPage >= historyPages || historyLoading"
            @click="goHistoryPage(1)"
          >
            ›
          </button>
        </div>
      </section>
    </template>

    <AppModal v-if="uploadOpen" :title="t('websites.uploadTitle')" wide @close="closeUpload">
      <div class="upload-mode-tabs">
        <button
          class="btn small"
          :class="{ primary: uploadMode === 'single' }"
          type="button"
          :disabled="assetUploading"
          @click="uploadMode = 'single'"
        >
          {{ t('websites.uploadSingle') }}
        </button>
        <button
          class="btn small"
          :class="{ primary: uploadMode === 'directory' }"
          type="button"
          :disabled="assetUploading"
          @click="uploadMode = 'directory'"
        >
          {{ t('websites.uploadDirectory') }}
        </button>
      </div>

      <div v-if="uploadMode === 'single'" class="form-grid upload-form">
        <label class="field">
          <span class="field-label">{{ t('websites.assetPath') }}</span>
          <input v-model="uploadPath" class="input mono" placeholder="/.wg/404.html" />
        </label>
        <label class="field">
          <span class="field-label">{{ t('websites.assetFile') }}</span>
          <input ref="uploadFileInput" class="input" type="file" @change="pickUploadFile" />
        </label>
      </div>

      <div v-else>
        <div class="form-grid upload-form">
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
              @change="pickUploadDirectory"
            />
          </label>
        </div>
        <p class="field-note">{{ t('websites.assetDirectoryHint') }}</p>
        <div v-if="uploadDirFiles.length" class="muted small-text asset-dir-summary">
          {{
            t('websites.assetDirectorySelected', {
              count: uploadDirFiles.length,
              size: formatBytes(uploadDirTotal),
            })
          }}
        </div>
      </div>

      <div v-if="assetUploading && uploadKind === 'directory'" class="asset-bar upload-progress">
        <i :style="{ width: (uploadTotal ? (uploadDone / uploadTotal) * 100 : 0) + '%' }"></i>
      </div>
      <div v-if="assetError" class="form-error">{{ assetError }}</div>
      <p class="field-note">{{ t('websites.uploadHint') }}</p>

      <template #footer>
        <button class="btn" type="button" :disabled="assetUploading" @click="closeUpload">
          {{ t('certs.cancel') }}
        </button>
        <button
          class="btn primary"
          type="button"
          :disabled="
            assetUploading || (uploadMode === 'single' ? !uploadFile : uploadDirFiles.length === 0)
          "
          @click="uploadMode === 'single' ? uploadSingle() : uploadDirectory()"
        >
          {{
            assetUploading
              ? uploadKind === 'directory'
                ? t('websites.assetDirectoryUploading', { done: uploadDone, total: uploadTotal })
                : t('websites.uploading')
              : uploadMode === 'single'
                ? t('websites.upload')
                : t('websites.assetDirectoryUpload')
          }}
        </button>
      </template>
    </AppModal>
  </div>
</template>
