#!/usr/bin/env node
// Browser smoke test for the WebGateway panel.
//
// Requires puppeteer-core and a Chrome/Chromium binary; neither is a repository
// dependency because the smoke test runs against a local or test deployment:
//
//   PUPPETEER_DIR=/path/to/node_modules \
//   CHROME_PATH=/path/to/chrome \
//   SMOKE_BASE_URL=http://127.0.0.1:3000 \
//   SMOKE_TOTP_SECRET=... \
//   node scripts/smoke-browser.mjs
//
// It logs in with TOTP, walks the dashboard, websites list, the first site
// console (config/files/history), access logs and settings, and fails when a
// page error, console error or missing selector is observed. Screenshots are
// written to .work/smoke/<timestamp>/ for later inspection.

import crypto from 'node:crypto'
import fs from 'node:fs'
import path from 'node:path'
import { createRequire } from 'node:module'

const require = createRequire(import.meta.url)

function loadPuppeteer() {
  const candidates = [
    process.env.PUPPETEER_DIR,
    '/develop/site/node_modules',
    path.join(process.cwd(), 'dashboard/frontend/node_modules'),
  ].filter(Boolean)
  for (const dir of candidates) {
    try {
      return require(require.resolve('puppeteer-core', { paths: [dir] }))
    } catch {
      /* try the next candidate */
    }
  }
  throw new Error('puppeteer-core not found; set PUPPETEER_DIR to a node_modules directory')
}

const BASE = (process.env.SMOKE_BASE_URL ?? 'http://127.0.0.1:3000').replace(/\/+$/, '')
const SECRET = process.env.SMOKE_TOTP_SECRET ?? ''
const USERNAME = process.env.SMOKE_USERNAME ?? 'admin'
const CHROME =
  process.env.CHROME_PATH ?? '/develop/site/.work/puppeteer/chrome/linux-158.0.8127.91/chrome-linux64/chrome'
const TIMEOUT = Number(process.env.SMOKE_TIMEOUT_MS ?? 20000)
// Set to 0 for a deployment that predates the 2026-12-11 file manager.
const EXPECT_NEW_PANEL = process.env.SMOKE_EXPECT_NEW_PANEL !== '0'
const SHOTS = path.join(process.cwd(), '.work', 'smoke', new Date().toISOString().replace(/[:.]/g, '-'))

if (!SECRET) {
  console.error('SMOKE_TOTP_SECRET is required')
  process.exit(2)
}
if (!fs.existsSync(CHROME)) {
  console.error('Chrome binary not found: ' + CHROME)
  process.exit(2)
}
fs.mkdirSync(SHOTS, { recursive: true })

function base32Decode(input) {
  const alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567'
  const clean = input.replace(/=+$/, '').replace(/\s+/g, '').toUpperCase()
  let bits = 0
  let value = 0
  const out = []
  for (const char of clean) {
    const index = alphabet.indexOf(char)
    if (index < 0) throw new Error('invalid base32 TOTP secret')
    value = (value << 5) | index
    bits += 5
    if (bits >= 8) {
      out.push((value >>> (bits - 8)) & 0xff)
      bits -= 8
    }
  }
  return Buffer.from(out)
}

function totp(secret, step = 30, digits = 6) {
  const key = base32Decode(secret)
  const counter = Math.floor(Date.now() / 1000 / step)
  const buffer = Buffer.alloc(8)
  buffer.writeBigUInt64BE(BigInt(counter))
  const digest = crypto.createHmac('sha1', key).update(buffer).digest()
  const offset = digest[digest.length - 1] & 0x0f
  const code = (digest.readUInt32BE(offset) & 0x7fffffff) % 10 ** digits
  return code.toString().padStart(digits, '0')
}

const failures = []
const pageErrors = []
const consoleErrors = []

function check(condition, message) {
  if (condition) {
    console.log('  ok  ' + message)
  } else {
    failures.push(message)
    console.log('  FAIL ' + message)
  }
}

async function shot(page, name) {
  const file = path.join(SHOTS, name + '.png')
  await page.screenshot({ path: file, fullPage: false })
  return file
}

async function waitFor(page, selector, label) {
  try {
    await page.waitForSelector(selector, { timeout: TIMEOUT, visible: true })
    return true
  } catch {
    failures.push('missing ' + label + ' (' + selector + ')')
    console.log('  FAIL missing ' + label + ' (' + selector + ')')
    return false
  }
}

const puppeteer = loadPuppeteer()
const browser = await puppeteer.launch({
  executablePath: CHROME,
  headless: 'new',
  // A fresh profile per run keeps a previous session cookie from skipping login.
  userDataDir: fs.mkdtempSync(path.join(process.cwd(), '.work', 'chrome-smoke-')),
  // Chrome's crashpad handler needs a writable HOME; the process default may be
  // a read-only mount in this workspace.
  env: { ...process.env, HOME: process.env.SMOKE_HOME ?? path.join(process.cwd(), '.work', 'home') },
  args: ['--no-sandbox', '--disable-dev-shm-usage', '--disable-gpu', '--disable-setuid-sandbox'],
})
const page = await browser.newPage()
await page.setViewport({ width: 1600, height: 900 })

page.on('pageerror', (error) => pageErrors.push(String(error)))
page.on('console', (message) => {
  if (message.type() === 'error') consoleErrors.push(message.text())
})

let siteId = ''
try {
  console.log('BASE ' + BASE)
  console.log('shots ' + SHOTS)

  console.log('[login]')
  await page.goto(BASE + '/login', { waitUntil: 'networkidle2', timeout: TIMEOUT })
  await waitFor(page, '#username', 'username input')
  await waitFor(page, '#code', 'TOTP input')
  await page.$eval('#username', (element) => {
    element.value = ''
    element.dispatchEvent(new Event('input', { bubbles: true }))
  })
  await page.type('#username', USERNAME)
  await page.type('#code', totp(SECRET))
  await shot(page, '01-login')
  await Promise.all([
    page.waitForNavigation({ waitUntil: 'networkidle2', timeout: TIMEOUT }).catch(() => {}),
    page.click('button[type=submit]'),
  ])
  await waitFor(page, '.app-shell', 'application shell')
  check(new URL(page.url()).pathname === '/', 'login redirects to the dashboard')
  // The unauthenticated bootstrap probes /api/auth/me and expects a 401.
  pageErrors.length = 0
  consoleErrors.length = 0

  console.log('[dashboard]')
  await page.waitForSelector('.app-main .card', { timeout: TIMEOUT })
  check((await page.$$eval('.app-main .card', (nodes) => nodes.length)) >= 2, 'dashboard renders cards')
  await shot(page, '02-dashboard')

  console.log('[websites]')
  await page.goto(BASE + '/websites', { waitUntil: 'networkidle2', timeout: TIMEOUT })
  await waitFor(page, '.page-head', 'websites header')
  siteId = await page.evaluate(async () => {
    const response = await fetch('/api/websites?page=1&page_size=1', {
      credentials: 'same-origin',
      cache: 'no-store',
    })
    if (!response.ok) return ''
    const data = await response.json()
    return data.items?.[0]?.id ?? ''
  })
  check(Boolean(siteId), 'websites API returned a site')
  await shot(page, '03-websites')

  if (EXPECT_NEW_PANEL) {
    console.log('[protection]')
    await page.goto(BASE + '/protection', { waitUntil: 'networkidle2', timeout: TIMEOUT })
    await waitFor(page, '.protection-toolbar', 'protection toolbar')
    const protectionRows = await page.$$('table tbody tr')
    check(protectionRows.length > 0, 'protection page lists sites')
    if (protectionRows[0]) {
      await protectionRows[0].click()
      await waitFor(page, '[data-testid="waf-editor"]', 'protection editor')
      await waitFor(page, '[data-testid="waf-events"]', 'protection events')
      await shot(page, '04-protection-editor')
    }
  }

  if (siteId) {
    console.log('[site console]')
    await page.goto(BASE + '/websites/' + encodeURIComponent(siteId), {
      waitUntil: 'networkidle2',
      timeout: TIMEOUT,
    })
    await waitFor(page, '.website-console', 'site console')
    await waitFor(page, '.switch-bar-item', 'view switch')
    check((await page.$$eval('.switch-bar-item', (nodes) => nodes.length)) === 3, 'console has three views')
    await shot(page, '04-site-config')

    const segments = await page.$$('.switch-bar-item')
    if (segments[1]) {
      await segments[1].click()
      await waitFor(page, '.file-layout', 'file manager view')
      if (EXPECT_NEW_PANEL) {
        check(
          (await page.$$eval('.file-breadcrumbs .file-crumb', (nodes) => nodes.length)) >= 1,
          'file manager renders breadcrumbs',
        )
      } else {
        console.log('  skip file manager breadcrumbs (SMOKE_EXPECT_NEW_PANEL=0)')
      }
      await shot(page, '05-site-files')
    }
    if (segments[2]) {
      await segments[2].click()
      await waitFor(page, '.history-card', 'history view')
      await shot(page, '06-site-history')
    }
  }

  console.log('[logs]')
  await page.goto(BASE + '/logs', { waitUntil: 'networkidle2', timeout: TIMEOUT })
  await waitFor(page, '.log-filters', 'log filters')
  check((await page.$$eval('.log-filter-grid .field', (nodes) => nodes.length)) >= 8, 'log filters render')
  if (EXPECT_NEW_PANEL) {
    check((await page.$$('[data-testid="log-waf-filter"]')).length === 1, 'WAF log filter is present')
  }
  await shot(page, '07-logs')

  console.log('[settings]')
  await page.goto(BASE + '/settings', { waitUntil: 'networkidle2', timeout: TIMEOUT })
  await waitFor(page, '.page-head', 'settings header')
  await shot(page, '08-settings')

  check(pageErrors.length === 0, 'no uncaught page errors')
  check(consoleErrors.length === 0, 'no console errors')
} catch (error) {
  failures.push(String(error && error.stack ? error.stack : error))
  console.error(error)
} finally {
  await browser.close().catch(() => {})
}

if (pageErrors.length) console.log('page errors: ' + JSON.stringify(pageErrors, null, 2))
if (consoleErrors.length) console.log('console errors: ' + JSON.stringify(consoleErrors, null, 2))

if (failures.length) {
  console.error('SMOKE FAILED (' + failures.length + ')')
  process.exit(1)
}
console.log('SMOKE OK')
