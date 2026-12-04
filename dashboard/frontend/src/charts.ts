import { prefs } from './prefs'

export interface ChartTheme {
  dark: boolean
  accent: string
  accentStrong: string
  text: string
  muted: string
  panel: string
  border: string
  teal: string
  danger: string
  warning: string
  success: string
  info: string
  mapLand: string
  mapStroke: string
  grid: string
  /** Shared series palette derived from the light/dark CSS variables. */
  palette: string[]
}

function cssValue(name: string, fallback: string): string {
  const value = getComputedStyle(document.documentElement).getPropertyValue(name).trim()
  return value || fallback
}

export function chartTheme(): ChartTheme {
  // Touch the reactive theme so computed chart options update on toggle.
  const dark = prefs.theme === 'dark'
  const fallback = dark
    ? ['#f4d1b4', '#38d6c7', '#6aa9ff', '#d8a23a', '#f06a6a', '#8e8e93']
    : ['#0fc6c2', '#2f6feb', '#b7791f', '#17a565', '#d4483b', '#6e6e73']
  return {
    dark,
    accent: cssValue('--accent', dark ? '#f4d1b4' : '#0f8f88'),
    accentStrong: cssValue('--accent-strong', dark ? '#ebbb97' : '#0a756f'),
    text: cssValue('--text', dark ? '#f3eee5' : '#1d1d1f'),
    muted: cssValue('--muted', dark ? '#9a9994' : '#6e6e73'),
    panel: cssValue('--panel-solid', dark ? '#17181b' : '#ffffff'),
    border: cssValue('--border', dark ? 'rgba(255,255,255,0.08)' : 'rgba(0,0,0,0.1)'),
    teal: cssValue('--teal', '#0fc6c2'),
    danger: cssValue('--danger', '#ff5c6c'),
    warning: cssValue('--warning', '#d8a23a'),
    success: cssValue('--success', '#3fb950'),
    info: cssValue('--info', '#6aa9ff'),
    mapLand: cssValue('--map-land', dark ? '#1d2023' : '#e5e5e5'),
    mapStroke: cssValue('--map-stroke', dark ? '#30343a' : '#d2d2d2'),
    grid: cssValue('--chart-grid', dark ? 'rgba(255,255,255,0.06)' : 'rgba(0,0,0,0.07)'),
    palette: fallback.map((color, index) => cssValue('--chart-' + (index + 1), color)),
  }
}
