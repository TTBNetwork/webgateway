import { clearSession, type SessionUser } from './session'
import { navigate } from './router'
import { notifyError } from './toast'

// The dashboard serves the panel itself, so the same-origin `/api` prefix is
// the default. Deployments that mount the panel under another base can set
// `VITE_API_BASE` at build time.
const API_BASE = (import.meta.env.VITE_API_BASE ?? '/api').replace(/\/+$/, '')

export interface TrafficPoint {
  bucket: string
  requests: number
}

export interface IpPoint {
  bucket: string
  ips: number
}

export interface QpsPoint {
  bucket: string
  qps: number
}

export interface QpsResponse {
  current_time: string
  series: QpsPoint[]
}

export interface GeoNode {
  id: string
  name: string | null
  country: string | null
  city: string | null
  status: string
  online: boolean
}

export interface GeoSummary {
  configured: boolean
  source?: string | null
  database_date?: string | null
  databases?: {
    mmdb?: string | null
    xdb_v4?: string | null
    xdb_v6?: string | null
  }
  days: number
  retention_days: number
  countries: Record<string, number>
  provinces: Record<string, number>
  unknown: number
  nodes: GeoNode[]
}

export interface WafCount {
  ip: number
  ua: number
  cc: number
  total: number
}

export interface WafSummary {
  days: number
  totals: WafCount
  sites: Record<string, WafCount>
}

export interface Summary {
  websites: number
  certificates: number
  gateways_online: number
  gateways_total: number
  requests_today: number
  responses_today: number
  e4xx_today: number
  e5xx_today: number
  backend_errors_today: number
  uv_today: number
  unique_ips_today: number
  requests_size_today: string
  response_size_today: string
  ip_traffic: IpPoint[]
  retention_days: number
}

/** Persisted website configuration; shared by the list and console pages. */
export interface WebsiteConfig {
  id: string
  name: string | null
  hosts: string[]
  ports: number[]
  backends: unknown
  config: unknown
  created_at: string
  updated_at: string
}

export interface Website extends WebsiteConfig {
  today_requests: number
  today_traffic: string
}

/** One stored configuration snapshot in website_versions. */
export interface WebsiteSnapshot {
  id: string
  name: string | null
  hosts: string[]
  ports: number[]
  backends: unknown
  config: unknown
  created_at: string
  updated_at: string
}

export type WebsiteVersionAction = 'create' | 'update' | 'delete' | 'rollback'

export interface WebsiteVersion {
  id: string
  action: WebsiteVersionAction | string
  created_by: string | null
  /** Resolved users.username; null for service tokens and deleted users. */
  created_by_username: string | null
  created_at: string
  /** Compact summary copied out of the snapshot. */
  name: string | null
  hosts: string[]
  ports: number[]
}

export interface WebsiteVersionList {
  items: WebsiteVersion[]
  total: number
  page: number
  page_size: number
}

export type CertificateStatus = 'pending' | 'valid' | 'expiring' | 'expired'

export interface Certificate {
  id: string
  name: string | null
  hostnames: string[]
  email: string | null
  dns_provider_id: string | null
  auto_renew: boolean
  dns_zone: string | null
  last_error: string | null
  status: CertificateStatus
  signing_started_at: string | null
  /** ACME step currently running; null for uploaded or unclaimed rows. */
  issuance_stage: string | null
  issuance_stage_at: string | null
  expires_at: string | null
  created_at: string
}

export interface DnsProvider {
  id: string
  name: string | null
  domains: string[]
  kind: string
  from_env: boolean
}

export interface UploadCertificatePayload {
  name?: string
  hostnames?: string[]
  fullchain: string
  private_key: string
  email?: string
}

export interface IssueCertificatePayload {
  name?: string
  hostnames: string[]
  email?: string
  dns_provider_id?: string
  dns_zone?: string
}

export interface UserSummary {
  id: string
  username: string
  role: string
  token_version: number
  last_login: string | null
  last_ip: string | null
  created_at: string
}

export interface CreateUserResult {
  user: UserSummary
  totp_secret: string
}

export interface WebsiteInput {
  name?: string
  hosts: string[]
  ports: number[]
  backends: unknown
  config: unknown
}

export interface Gateway {
  id: string
  name: string | null
  country: string | null
  city: string | null
  version: string | null
  status: string
  last_seen_at: string | null
  started_at: string | null
  online: boolean
}

export interface GeoLocation {
  country: string
  country_name: string | null
  province: string | null
  city: string | null
  isp: string | null
}

export interface AccessLog {
  id: string
  host: string
  method: string
  path: string
  remote_addr: string
  geo: GeoLocation | null
  waf_reason: string | null
  http_version: string
  website_id: string | null
  request_headers: Record<string, unknown> | null
  response_headers: Record<string, unknown> | null
  request_size: string
  response_size: string | null
  requested_at: string
  status: number | null
}

export interface DnsProviderInput {
  name?: string
  domains: string[]
  kind?: string
  from_env: boolean
  secret_id?: string
  secret_key?: string
}

export interface AcmeProxy {
  url: string | null
}

export interface TotpStatus {
  bound: boolean
  enrolled_at: string | null
  devices: number
}

export interface TotpBindResult {
  /** Always false: the secret is only staged until confirmTotp() succeeds. */
  bound: boolean
  secret: string
  otpauth_url: string
  /** ISO timestamp after which the staged secret is rejected. */
  expires_at: string
  /** otpauth URL rendered as an SVG QR code by the backend. */
  qr_svg: string
}

export interface WebsiteAsset {
  path: string
  content_type: string
  etag: string
  size: number
  updated_at: string
}

export interface WebsiteAssetList {
  items: WebsiteAsset[]
  usage: number
  quota: number
}

export interface AssetWriteOptions {
  /** Require the stored ETag to match (409 on a concurrent edit). */
  ifMatch?: string
  /** Refuse to overwrite an existing asset. */
  ifNoneMatch?: boolean
}

async function putWebsiteAsset(
  id: string,
  path: string,
  file: Blob,
  options: AssetWriteOptions = {},
): Promise<WebsiteAsset> {
  const headers: Record<string, string> = {}
  // Let the server infer types it knows better (xml, webmanifest, ...) when
  // the browser does not provide one.
  if (file.type) headers['Content-Type'] = file.type
  if (options.ifMatch) headers['If-Match'] = '"' + options.ifMatch + '"'
  if (options.ifNoneMatch) headers['If-None-Match'] = '*'
  const response = await fetch(websiteAssetUrl(id, path), {
    method: 'PUT',
    headers,
    credentials: 'same-origin',
    cache: 'no-store',
    body: file,
  })
  if (response.status === 401) {
    clearSession()
    navigate('/login', { skipGuard: true })
    throw new Error('Unauthorized')
  }
  if (!response.ok) {
    const error = new Error(await errorText(response)) as Error & { status?: number }
    error.status = response.status
    throw error
  }
  return (await response.json()) as WebsiteAsset
}

export interface AuditLog {
  id: string
  user_id: string | null
  username: string
  role: string | null
  action: string
  method: string | null
  path: string | null
  status: number | null
  address: string | null
  details: unknown
  created_at: string
}

export interface AuditFilters {
  q?: string
  action?: string
  user?: string
  from?: string
  to?: string
}

export interface LogFilters {
  status?: number
  host?: string
  remote_addr?: string
  path?: string
  website_id?: string
  invalid_host?: boolean
  header?: string
  blocked?: boolean
  waf?: string
  from?: string
  to?: string
}

export interface LoginResponse {
  user: SessionUser
  expires_in: number
}

interface Items<T> {
  items: T[]
}

interface Paged<T> extends Items<T> {
  total: number
  page: number
  page_size: number
}

async function errorText(response: Response): Promise<string> {
  try {
    const body = (await response.json()) as { error?: string }
    return body.error ?? 'HTTP ' + response.status
  } catch {
    return 'HTTP ' + response.status
  }
}

async function send<T>(path: string, method: string, body?: unknown): Promise<T> {
  const headers: Record<string, string> = {}
  if (body !== undefined) headers['Content-Type'] = 'application/json'

  // The session travels in an HttpOnly cookie, which the browser attaches to
  // same-origin requests automatically; no token is kept in JavaScript.
  const response = await fetch(API_BASE + '/' + path, {
    method,
    headers,
    credentials: 'same-origin',
    cache: 'no-store',
    body: body === undefined ? undefined : JSON.stringify(body),
  })

  if (response.status === 401) {
    clearSession()
    navigate('/login', { skipGuard: true })
    throw new Error('Unauthorized')
  }
  if (!response.ok) {
    const message = await errorText(response)
    notifyError(message)
    throw new Error(message)
  }

  return (await response.json()) as T
}

async function request<T>(path: string): Promise<T> {
  return send<T>(path, 'GET')
}

function assetPathSuffix(path: string): string {
  const clean = path.startsWith('/') ? path : '/' + path
  return clean
    .split('/')
    .map((segment) => encodeURIComponent(segment))
    .join('/')
}

function websiteAssetUrl(id: string, path: string): string {
  return API_BASE + '/websites/' + encodeURIComponent(id) + '/assets' + assetPathSuffix(path)
}

async function websiteAssetText(id: string, path: string): Promise<string> {
  const response = await fetch(websiteAssetUrl(id, path), {
    credentials: 'same-origin',
    cache: 'no-store',
  })
  if (response.status === 401) {
    clearSession()
    navigate('/login', { skipGuard: true })
    throw new Error('Unauthorized')
  }
  if (!response.ok) throw new Error(await errorText(response))
  return response.text()
}

async function login(username: string, code: string): Promise<LoginResponse> {
  const response = await fetch(API_BASE + '/auth/login', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    credentials: 'same-origin',
    body: JSON.stringify({ username, code }),
  })
  if (!response.ok) {
    throw new Error(await errorText(response))
  }
  return (await response.json()) as LoginResponse
}

function scopeParams(websiteId?: string, onlySites = false): URLSearchParams {
  const params = new URLSearchParams()
  if (websiteId) params.set('website_id', websiteId)
  if (onlySites) params.set('only_sites', 'true')
  return params
}

export const api = {
  login,
  me: () => request<{ user: SessionUser }>('auth/me').then((value) => value.user),
  summary: (days = 1, websiteId?: string, onlySites = false) => {
    const params = scopeParams(websiteId, onlySites)
    params.set('days', String(days))
    return request<Summary>('summary?' + params.toString())
  },
  websites: () =>
    request<Items<Website>>(
      'websites?tz_offset_minutes=' + String(-new Date().getTimezoneOffset()),
    ).then((value) => value.items),
  geo: (days = 1, websiteId?: string, onlySites = false) => {
    const params = scopeParams(websiteId, onlySites)
    params.set('days', String(days))
    return request<GeoSummary>('geo?' + params.toString())
  },
  qps: (websiteId?: string, onlySites = false) => {
    const query = scopeParams(websiteId, onlySites).toString()
    return request<QpsResponse>('qps' + (query ? '?' + query : ''))
  },
  certificates: () => request<Items<Certificate>>('certificates').then((value) => value.items),
  uploadCertificate: (payload: UploadCertificatePayload) =>
    send<{ id: string; hostnames: string[] }>('certificates', 'POST', payload),
  issueCertificate: (payload: IssueCertificatePayload) =>
    send<{ id: string; status: string }>('certificates/issue', 'POST', payload),
  reissueCertificate: (id: string) =>
    send<{ id: string; status: string }>(
      'certificates/' + encodeURIComponent(id) + '/issue',
      'POST',
    ),
  deleteCertificate: (id: string) =>
    send<{ deleted: boolean }>('certificates/' + encodeURIComponent(id), 'DELETE'),
  dnsProviders: () => request<Items<DnsProvider>>('dns-providers').then((value) => value.items),
  createDnsProvider: (payload: DnsProviderInput) =>
    send<{ id: string }>('dns-providers', 'POST', payload),
  deleteDnsProvider: (id: string) =>
    send<{ deleted: boolean }>('dns-providers/' + encodeURIComponent(id), 'DELETE'),
  getAcmeProxy: () => request<AcmeProxy>('settings/acme-proxy'),
  updateAcmeProxy: (url: string | null) => send<AcmeProxy>('settings/acme-proxy', 'PUT', { url }),
  users: () => request<Items<UserSummary>>('users').then((value) => value.items),
  createUser: (username: string, role: string) =>
    send<CreateUserResult>('users', 'POST', { username, role }),
  updateUser: (id: string, payload: { username?: string; role?: string }) =>
    send<{ user: UserSummary }>('users/' + encodeURIComponent(id), 'PATCH', payload),
  deleteUser: (id: string) =>
    send<{ deleted: boolean }>('users/' + encodeURIComponent(id), 'DELETE'),
  resetUserTotp: (id: string) =>
    send<{ totp_secret: string }>('users/' + encodeURIComponent(id) + '/totp', 'POST'),
  revokeUser: (id: string) =>
    send<{ revoked: boolean }>('users/' + encodeURIComponent(id) + '/revoke', 'POST'),
  logout: () => send<{ status: string }>('auth/logout', 'POST'),
  website: (id: string) => request<WebsiteConfig>('websites/' + encodeURIComponent(id)),
  createWebsite: (payload: WebsiteInput) => send<{ id: string }>('websites', 'POST', payload),
  updateWebsite: (id: string, payload: WebsiteInput) =>
    send<{ updated: boolean }>('websites/' + encodeURIComponent(id), 'PUT', payload),
  deleteWebsite: (id: string) =>
    send<{ deleted: boolean }>('websites/' + encodeURIComponent(id), 'DELETE'),
  websiteVersions: (id: string, page = 1, pageSize = 20) => {
    const params = new URLSearchParams({
      page: String(page),
      page_size: String(pageSize),
    })
    return request<WebsiteVersionList>(
      'websites/' + encodeURIComponent(id) + '/versions?' + params.toString(),
    )
  },
  rollbackWebsite: (id: string, versionId: string) =>
    send<{ website: WebsiteSnapshot }>(
      'websites/' +
        encodeURIComponent(id) +
        '/versions/' +
        encodeURIComponent(versionId) +
        '/rollback',
      'POST',
    ),
  websiteAssets: (id: string) =>
    request<WebsiteAssetList>('websites/' + encodeURIComponent(id) + '/assets'),
  websiteAssetUrl,
  websiteAssetText,
  uploadWebsiteAsset: (id: string, path: string, file: Blob, options: AssetWriteOptions = {}) =>
    putWebsiteAsset(id, path, file, options),
  saveWebsiteAssetText: (id: string, path: string, text: string, options: AssetWriteOptions = {}) =>
    putWebsiteAsset(id, path, new Blob([text], { type: 'text/plain; charset=utf-8' }), options),
  moveWebsiteAsset: (id: string, from: string, to: string) =>
    send<WebsiteAsset>('websites/' + encodeURIComponent(id) + '/assets/move', 'POST', {
      from,
      to,
    }),
  copyWebsiteAsset: (id: string, from: string, to: string) =>
    send<WebsiteAsset>('websites/' + encodeURIComponent(id) + '/assets/copy', 'POST', {
      from,
      to,
    }),
  deleteWebsiteAssets: (id: string, paths: string[]) =>
    send<{ deleted: number }>('websites/' + encodeURIComponent(id) + '/assets/delete', 'POST', {
      paths,
    }),
  deleteWebsiteAsset: (id: string, path: string) =>
    send<{ status: string }>(
      'websites/' + encodeURIComponent(id) + '/assets' + assetPathSuffix(path),
      'DELETE',
    ),
  updateGateway: (
    id: string,
    payload: { name?: string; country?: string; city?: string; address?: string },
  ) => send<{ updated: boolean }>('gateways/' + encodeURIComponent(id), 'PATCH', payload),
  deleteGateway: (id: string) =>
    send<{ deleted: boolean }>('gateways/' + encodeURIComponent(id), 'DELETE'),
  gateways: (activeDays = 7) =>
    request<Items<Gateway> & { active_days: number }>(
      'gateways?active_days=' + String(activeDays),
    ).then((value) => value.items),
  logs: (limit: number) =>
    request<Items<AccessLog>>('logs?limit=' + String(limit)).then((value) => value.items),
  logsPage: (limit: number, page: number, filters: LogFilters = {}) => {
    const params = new URLSearchParams()
    params.set('limit', String(limit))
    params.set('page', String(page))
    const optional: Array<[string, string | number | boolean | undefined]> = [
      ['status', filters.status],
      ['host', filters.host],
      ['remote_addr', filters.remote_addr],
      ['path', filters.path],
      ['website_id', filters.website_id],
      ['invalid_host', filters.invalid_host === true ? 'true' : undefined],
      ['header', filters.header],
      ['blocked', filters.blocked === true ? 'true' : undefined],
      ['waf', filters.waf],
      ['from', filters.from],
      ['to', filters.to],
    ]
    for (const [key, value] of optional) {
      if (value !== undefined && value !== '') params.set(key, String(value))
    }
    return request<
      Paged<AccessLog> & {
        geo_configured: boolean
        geo_source?: string | null
        geo_database_date?: string | null
      }
    >('logs?' + params.toString())
  },
  wafSummary: (days = 1) => request<WafSummary>('waf/summary?days=' + String(days)),
  auditLogs: (page: number, pageSize: number, filters: AuditFilters = {}) => {
    const params = new URLSearchParams({
      page: String(page),
      page_size: String(pageSize),
    })
    const optional: Array<[string, string | undefined]> = [
      ['q', filters.q],
      ['action', filters.action],
      ['user', filters.user],
      ['from', filters.from],
      ['to', filters.to],
    ]
    for (const [key, value] of optional) {
      if (value) params.set(key, value)
    }
    return request<Paged<AuditLog>>('audit-logs?' + params.toString())
  },
  totpStatus: () => request<TotpStatus>('auth/totp/status'),
  bindTotp: () => send<TotpBindResult>('auth/totp/bind', 'POST'),
  confirmTotp: (code: string) => send<{ bound: boolean }>('auth/totp/confirm', 'POST', { code }),
  unbindTotp: () => send<{ unbound: boolean; bound: boolean }>('auth/totp/bind', 'DELETE'),
}
