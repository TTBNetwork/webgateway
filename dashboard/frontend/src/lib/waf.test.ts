import { describe, expect, it } from 'vitest'
import { applyWafToConfig, emptyWafForm, splitRules, wafFromConfig, wafSummary } from './waf'

describe('WAF config helpers', () => {
  it('returns defaults when config has no waf', () => {
    expect(wafFromConfig({})).toEqual(emptyWafForm())
    expect(wafSummary({})).toMatchObject({
      enabled: false,
      ipCount: 0,
      uaCount: 0,
      ccLimit: 0,
    })
  })

  it('reads rules, modes and cc from config', () => {
    const config = {
      waf: {
        enabled: true,
        ip: { mode: 'allow', rules: ['10.0.0.0/8', '192.0.2.1'] },
        ua: { mode: 'deny', rules: ['BadBot', 'curl'] },
        cc: { limit: 30, window_secs: 45, status: 403 },
      },
      static: { enabled: true },
    }
    const form = wafFromConfig(config)
    expect(form.enabled).toBe(true)
    expect(form.ipMode).toBe('allow')
    expect(form.ipRules).toBe('10.0.0.0/8\n192.0.2.1')
    expect(form.uaRules.split('\n')).toEqual(['BadBot', 'curl'])
    expect(form.ccLimit).toBe(30)
    expect(form.ccWindow).toBe(45)
    expect(form.ccStatus).toBe(403)
    expect(wafSummary(config)).toMatchObject({
      enabled: true,
      ipMode: 'allow',
      ipCount: 2,
      uaCount: 2,
      ccLimit: 30,
      ccWindow: 45,
    })
  })

  it('builds config while preserving unrelated settings', () => {
    const base = { static: { enabled: true, index: '/index.html' }, headers: { set: {} } }
    const form = {
      ...emptyWafForm(),
      enabled: true,
      ipMode: 'deny',
      ipRules: ' 192.0.2.0/24 \n\n 2001:db8::/32 ',
      uaRules: 'BadBot',
      ccLimit: 120,
      ccWindow: 30,
      ccStatus: 429,
    }
    const config = applyWafToConfig(base, form)
    expect(config.static).toEqual(base.static)
    expect(config.headers).toEqual(base.headers)
    expect(config.waf).toEqual({
      enabled: true,
      ip: { mode: 'deny', rules: ['192.0.2.0/24', '2001:db8::/32'] },
      ua: { mode: 'deny', rules: ['BadBot'] },
      cc: { limit: 120, window_secs: 30, status: 429 },
    })
  })

  it('removes waf when disabled and clamps values', () => {
    const base = { waf: { enabled: true }, static: { enabled: true } }
    const disabled = applyWafToConfig(base, { ...emptyWafForm(), enabled: false })
    expect('waf' in disabled).toBe(false)
    expect(disabled.static).toEqual({ enabled: true })

    const clamped = applyWafToConfig(
      {},
      {
        ...emptyWafForm(),
        enabled: true,
        ccLimit: 9_999_999,
        ccWindow: 99_999,
        ccStatus: 500,
      },
    )
    expect(clamped.waf).toEqual({
      enabled: true,
      cc: { limit: 1_000_000, window_secs: 3600, status: 429 },
    })
  })

  it('splits rule textarea lines', () => {
    expect(splitRules(' a \r\n b\n\n c ')).toEqual(['a', 'b', 'c'])
    expect(splitRules('')).toEqual([])
  })
})
