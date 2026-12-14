export interface WafForm {
  enabled: boolean
  ipMode: string
  ipRules: string
  uaMode: string
  uaRules: string
  ccLimit: number
  ccWindow: number
  ccStatus: number
}

export interface WafSummary {
  enabled: boolean
  ipMode: string
  ipCount: number
  uaMode: string
  uaCount: number
  ccLimit: number
  ccWindow: number
}

export function objectValue(value: unknown): Record<string, unknown> {
  return value && typeof value === 'object' && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : {}
}

export function emptyWafForm(): WafForm {
  return {
    enabled: false,
    ipMode: 'deny',
    ipRules: '',
    uaMode: 'deny',
    uaRules: '',
    ccLimit: 0,
    ccWindow: 60,
    ccStatus: 429,
  }
}

export function splitRules(value: string): string[] {
  return value
    .split(/\r?\n/)
    .map((rule) => rule.trim())
    .filter(Boolean)
}

export function wafFromConfig(config: unknown): WafForm {
  const waf = objectValue(objectValue(config).waf)
  const ip = objectValue(waf.ip)
  const ua = objectValue(waf.ua)
  const cc = objectValue(waf.cc)
  return {
    enabled: Boolean(waf.enabled),
    ipMode: ip.mode === 'allow' ? 'allow' : 'deny',
    ipRules: Array.isArray(ip.rules) ? ip.rules.map(String).join('\n') : '',
    uaMode: ua.mode === 'allow' ? 'allow' : 'deny',
    uaRules: Array.isArray(ua.rules) ? ua.rules.map(String).join('\n') : '',
    ccLimit: Number(cc.limit ?? 0) || 0,
    ccWindow: Number(cc.window_secs ?? 60) || 60,
    ccStatus: Number(cc.status) === 403 ? 403 : 429,
  }
}

export function wafSummary(config: unknown): WafSummary {
  const waf = objectValue(objectValue(config).waf)
  const ip = objectValue(waf.ip)
  const ua = objectValue(waf.ua)
  const cc = objectValue(waf.cc)
  const count = (rules: unknown): number => (Array.isArray(rules) ? rules.length : 0)
  return {
    enabled: Boolean(waf.enabled),
    ipMode: ip.mode === 'allow' ? 'allow' : 'deny',
    ipCount: count(ip.rules),
    uaMode: ua.mode === 'allow' ? 'allow' : 'deny',
    uaCount: count(ua.rules),
    ccLimit: Number(cc.limit ?? 0) || 0,
    ccWindow: Number(cc.window_secs ?? 60) || 60,
  }
}

/**
 * Build the persisted config object. Only config.waf is replaced; every other
 * site setting is copied verbatim. When disabled, waf is removed entirely.
 */
export function applyWafToConfig(config: unknown, form: WafForm): Record<string, unknown> {
  const next = { ...objectValue(config) }
  if (!form.enabled) {
    delete next.waf
    return next
  }
  const waf: Record<string, unknown> = { enabled: true }
  const ipRules = splitRules(form.ipRules)
  if (ipRules.length > 0) {
    waf.ip = { mode: form.ipMode === 'allow' ? 'allow' : 'deny', rules: ipRules }
  }
  const uaRules = splitRules(form.uaRules)
  if (uaRules.length > 0) {
    waf.ua = { mode: form.uaMode === 'allow' ? 'allow' : 'deny', rules: uaRules }
  }
  const ccLimit = Math.max(0, Math.round(form.ccLimit) || 0)
  if (ccLimit > 0) {
    waf.cc = {
      limit: Math.min(1_000_000, ccLimit),
      window_secs: Math.min(3600, Math.max(1, Math.round(form.ccWindow) || 60)),
      status: form.ccStatus === 403 ? 403 : 429,
    }
  }
  next.waf = waf
  return next
}
