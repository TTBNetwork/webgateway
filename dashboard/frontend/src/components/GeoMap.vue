<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import EChart from './EChart.vue'
import worldData from '../assets/world-map.json'
import type { GeoNode } from '../api'
import { chartTheme } from '../charts'
import { formatNumber } from '../format'
import { t } from '../i18n'
import { prefs } from '../prefs'

interface WorldCountry {
  iso: string | null
  name: string
  nameZh: string
  coord: [number, number] | null
}

interface WorldMap {
  countries: WorldCountry[]
}

const world = worldData as unknown as WorldMap

// The bundled Apache ECharts Natural Earth world map uses short names that
// differ from our ISO lookup for these eight countries.
const ECHARTS_ALIASES: Record<string, string> = {
  US: 'United States',
  SZ: 'Swaziland',
  LA: 'Lao PDR',
  KP: 'Dem. Rep. Korea',
  KR: 'Korea',
  CZ: 'Czech Rep.',
  MK: 'Macedonia',
  XK: 'Kosovo',
}

function countryName(country: WorldCountry): string {
  return prefs.locale === 'zh' && country.nameZh ? country.nameZh : country.name
}

function worldMapName(country: WorldCountry): string {
  const alias = country.iso ? ECHARTS_ALIASES[country.iso] : undefined
  return alias ?? country.name
}

/** Reject missing and (0, 0) coordinates so nothing is plotted off Africa. */
function usableCoord(coord: [number, number] | null | undefined): coord is [number, number] {
  return (
    Array.isArray(coord) &&
    Number.isFinite(coord[0]) &&
    Number.isFinite(coord[1]) &&
    !(coord[0] === 0 && coord[1] === 0)
  )
}

const props = withDefaults(
  defineProps<{
    countries: Record<string, number>
    provinces?: Record<string, number>
    nodes: GeoNode[]
    configured?: boolean
    unknown?: number
    source?: string | null
    databaseDate?: string | null
  }>(),
  {
    provinces: () => ({}),
    configured: false,
    unknown: 0,
    source: null,
    databaseDate: null,
  },
)
const scope = ref<'world' | 'china'>('world')
const scopeOptions = computed(() => [
  { value: 'world' as const, label: t('dashboard.geoWorld') },
  { value: 'china' as const, label: t('dashboard.geoChina') },
])

const mapName = computed(() => (scope.value === 'china' ? 'china' : 'world'))
const isChina = computed(() => scope.value === 'china')

// Raw (unfiltered) aggregates for the active scope.
const rawCountries = computed(() => {
  const result: { code: string; count: number; feature: WorldCountry }[] = []
  for (const [rawCode, count] of Object.entries(props.countries)) {
    const code = rawCode.toUpperCase()
    if (!(count > 0)) continue
    const feature = world.countries.find(
      (country) => country.iso === code && usableCoord(country.coord),
    )
    if (feature) result.push({ code, count, feature })
  }
  return result.sort((a, b) => b.count - a.count)
})

const rawProvinces = computed(() =>
  Object.entries(props.provinces)
    .filter(([, count]) => count > 0)
    .map(([name, count]) => ({ name, count }))
    .sort((a, b) => b.count - a.count),
)

// Numeric request-count range filter (not map zoom): only regions whose
// request count falls inside [min, max] are drawn. The data is already
// aggregated client-side, so filtering does not add a request (A-03/D-A3).
const range = ref<[number, number] | null>(null)
const scopeMax = computed(() =>
  Math.max(
    1,
    ...(isChina.value
      ? rawProvinces.value.map((item) => item.count)
      : rawCountries.value.map((item) => item.count)),
  ),
)
const rangeMin = computed(() => Math.min(range.value?.[0] ?? 0, scopeMax.value))
const rangeMax = computed(() =>
  Math.max(rangeMin.value, Math.min(range.value?.[1] ?? scopeMax.value, scopeMax.value)),
)
// The range UI is ECharts' continuous visualMap. Its handles are the source of
// truth; we keep a separate `range` only to keep the ranking/footer in sync.
const visualMapRange = ref<[number, number]>([0, 1])

watch(
  scopeMax,
  (max) => {
    range.value = null
    visualMapRange.value = [0, max]
  },
  { immediate: true },
)

function inRange(count: number): boolean {
  return count >= rangeMin.value && count <= rangeMax.value
}

function onVisualRange(selected: [number, number]): void {
  const min = Math.max(0, Math.round(selected[0]))
  const max = Math.min(scopeMax.value, Math.round(selected[1]))
  range.value = min <= 0 && max >= scopeMax.value ? null : [min, max]
}

watch(scope, () => {
  range.value = null
  visualMapRange.value = [0, scopeMax.value]
})

// The chart is re-created on theme/locale changes; reset the handles and the
// list filter together so they never disagree.
watch([() => prefs.theme, () => prefs.locale], () => {
  range.value = null
  visualMapRange.value = [0, scopeMax.value]
})

const normalized = computed(() => rawCountries.value.filter((item) => inRange(item.count)))
const provinceItems = computed(() => rawProvinces.value.filter((item) => inRange(item.count)))

const regionCount = computed(() =>
  isChina.value ? provinceItems.value.length : normalized.value.length,
)
const totalSources = computed(() =>
  isChina.value
    ? provinceItems.value.reduce((sum, item) => sum + item.count, 0)
    : normalized.value.reduce((sum, item) => sum + item.count, 0),
)
const maxSource = computed(() =>
  Math.max(
    1,
    ...(isChina.value
      ? provinceItems.value.map((item) => item.count)
      : normalized.value.map((item) => item.count)),
  ),
)

const ranking = computed(() => {
  if (isChina.value) {
    return provinceItems.value.slice(0, 6).map((item) => ({
      key: item.name,
      label: item.name,
      count: item.count,
    }))
  }
  return normalized.value.slice(0, 6).map((item) => ({
    key: item.code,
    label: countryName(item.feature),
    count: item.count,
  }))
})

// The visualMap filters/colours the map itself, so the map series keeps the
// full aggregate; ranking/footer use the selected `range` for consistency.
const mapData = computed(() =>
  isChina.value
    ? rawProvinces.value.map((item) => ({ name: item.name, value: item.count }))
    : rawCountries.value.map((item) => ({ name: worldMapName(item.feature), value: item.count })),
)

const onlineNodes = computed(() => props.nodes.filter((node) => node.online).length)

const option = computed<Record<string, unknown>>(() => {
  const theme = chartTheme()
  return {
    color: theme.palette,
    backgroundColor: 'transparent',
    animationDuration: 420,
    tooltip: {
      trigger: 'item',
      backgroundColor: theme.panel,
      borderColor: theme.border,
      textStyle: { color: theme.text, fontSize: 11 },
      formatter: (params: { name: string; value: number }) =>
        params.name +
        '<br/>' +
        formatNumber(Number(params.value) || 0) +
        ' ' +
        t('dashboard.requests'),
    },
    visualMap: {
      type: 'continuous',
      show: true,
      calculable: true,
      min: 0,
      max: scopeMax.value,
      range: visualMapRange.value,
      seriesIndex: 0,
      orient: 'vertical',
      left: 12,
      bottom: 14,
      itemWidth: 12,
      itemHeight: 96,
      text: [prefs.locale === 'zh' ? '高' : 'High', prefs.locale === 'zh' ? '低' : 'Low'],
      textStyle: { color: theme.muted, fontSize: 10 },
      // One accent hue in both themes (cream in dark, teal in light) instead
      // of unrelated blue/amber regions.
      inRange: {
        color: [theme.mapLand, theme.accent],
      },
      hoverLink: false,
      formatter: (value: number) => formatNumber(value),
    },
    geo: {
      map: mapName.value,
      roam: false,
      // No ECharts zoom: the range control filters the aggregated data.
      zoom: 1,
      left: 0,
      right: 0,
      top: 4,
      bottom: 0,
      itemStyle: {
        areaColor: theme.mapLand,
        borderColor: theme.mapStroke,
        borderWidth: 0.65,
      },
      emphasis: { disabled: true },
      select: { disabled: true },
    },
    series: [
      {
        type: 'map',
        map: mapName.value,
        geoIndex: 0,
        data: mapData.value,
        selectedMode: false,
        emphasis: { disabled: true },
        itemStyle: { borderColor: theme.mapStroke, borderWidth: 0.65 },
      },
    ],
  }
})
</script>

<template>
  <section class="card geo-card">
    <div class="card-header geo-header">
      <h3>{{ t('dashboard.geoTitle') }}</h3>
      <div class="geo-modes">
        <div class="segmented geo-scope-switch" role="group">
          <button
            v-for="option in scopeOptions"
            :key="option.value"
            class="segment"
            :class="{ active: scope === option.value }"
            type="button"
            :aria-pressed="scope === option.value"
            @click="scope = option.value"
          >
            {{ option.label }}
          </button>
        </div>
        <span class="geo-mode is-active">2D</span>
      </div>
    </div>

    <div class="geo-body">
      <div class="geo-canvas">
        <EChart
          :option="option"
          :map-name="mapName"
          class="geo-echart"
          @visual-range="onVisualRange"
        />

        <div v-if="!configured" class="geo-notice">
          <strong>{{ t('dashboard.geoUnconfigured') }}</strong>
          <span>{{ t('dashboard.geoUnconfiguredHint') }}</span>
        </div>
        <div v-else-if="range !== null && !totalSources" class="geo-notice">
          <strong>{{ t('dashboard.geoRangeEmpty') }}</strong>
          <span>{{ t('dashboard.geoRangeReset') }}</span>
        </div>
        <div v-else-if="!totalSources" class="geo-notice">
          <strong>{{ isChina ? t('dashboard.geoEmptyChina') : t('dashboard.geoEmpty') }}</strong>
          <span>{{
            isChina ? t('dashboard.geoEmptyHintChina') : t('dashboard.geoEmptyHint')
          }}</span>
        </div>
      </div>

      <aside v-if="ranking.length" class="geo-ranking">
        <p class="geo-ranking-title">{{ t('dashboard.geoSources') }}</p>
        <div v-for="item in ranking" :key="item.key" class="geo-ranking-row">
          <span class="geo-ranking-name">{{ item.label }}</span>
          <strong>{{ formatNumber(item.count) }}</strong>
          <i :style="{ width: (item.count / maxSource) * 100 + '%' }"></i>
        </div>
      </aside>
    </div>

    <footer class="geo-footer">
      <span>
        {{ isChina ? t('dashboard.geoProvinces') : t('dashboard.geoCountries') }}
        {{ formatNumber(regionCount) }}
        <template v-if="totalSources > 0">
          · {{ formatNumber(totalSources) }} {{ t('dashboard.requests') }}
        </template>
        <template v-if="unknown > 0">
          · {{ t('dashboard.geoUnknown') }} {{ formatNumber(unknown) }}</template
        >
      </span>
      <span v-if="!isChina"
        >{{ t('dashboard.geoNodes') }} {{ onlineNodes }} / {{ nodes.length }}</span
      >
      <span v-if="source || databaseDate" class="geo-dataset">
        {{ source || t('dashboard.geoUnknown') }}
        <template v-if="databaseDate"> · {{ databaseDate }}</template>
      </span>
      <span class="geo-attribution">
        <template v-if="source?.includes('ip2region')">
          <a
            href="https://github.com/lionsoul2014/ip2region"
            target="_blank"
            rel="noopener noreferrer"
            >ip2region</a
          >
          ·
        </template>
        <template v-if="source?.includes('mmdb')">
          <a href="https://db-ip.com" target="_blank" rel="noopener noreferrer"
            >DB-IP (CC BY 4.0)</a
          >
          ·
        </template>
        Apache ECharts
      </span>
    </footer>
  </section>
</template>
