<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref, watch } from 'vue'

interface EChartsInstance {
  setOption(option: Record<string, unknown>, notMerge?: boolean): void
  on(event: string, handler: (params: unknown) => void): void
  resize(): void
  dispose(): void
}

interface EChartsStatic {
  init(
    element: HTMLElement,
    theme?: string | null,
    options?: { renderer?: 'canvas' | 'svg' },
  ): EChartsInstance
  getMap(name: string): unknown
}

declare global {
  interface Window {
    echarts?: EChartsStatic
  }
}

const props = withDefaults(
  defineProps<{
    option: Record<string, unknown>
    mapName?: string
    renderer?: 'canvas' | 'svg'
  }>(),
  { mapName: '', renderer: 'canvas' },
)
const emit = defineEmits<{ 'visual-range': [range: [number, number]] }>()

const element = ref<HTMLDivElement | null>(null)
let chart: EChartsInstance | null = null
let echartsInstance: EChartsStatic | null = null
let observer: ResizeObserver | null = null
let mounted = true
let updateSequence = 0

let echartsPromise: Promise<EChartsStatic> | null = null
const mapPromises = new Map<string, Promise<void>>()

function loadScript(src: string): Promise<void> {
  return new Promise((resolve, reject) => {
    const existing = document.querySelector<HTMLScriptElement>('script[data-wg-src="' + src + '"]')
    if (existing) {
      if (existing.dataset.loaded === 'true') resolve()
      else {
        existing.addEventListener('load', () => resolve(), { once: true })
        existing.addEventListener('error', () => reject(new Error('failed to load ' + src)), {
          once: true,
        })
      }
      return
    }
    const script = document.createElement('script')
    script.src = src
    script.async = true
    script.dataset.wgSrc = src
    script.addEventListener(
      'load',
      () => {
        script.dataset.loaded = 'true'
        resolve()
      },
      { once: true },
    )
    script.addEventListener('error', () => reject(new Error('failed to load ' + src)), {
      once: true,
    })
    document.head.appendChild(script)
  })
}

async function getECharts(): Promise<EChartsStatic> {
  if (window.echarts) return window.echarts
  if (!echartsPromise) {
    echartsPromise = loadScript('/echarts/echarts.min.js').then(() => {
      if (!window.echarts) throw new Error('ECharts did not initialize')
      return window.echarts
    })
  }
  return echartsPromise
}

async function ensureMap(echarts: EChartsStatic, name: string): Promise<void> {
  if (echarts.getMap(name)) return
  let promise = mapPromises.get(name)
  if (!promise) {
    promise = loadScript('/echarts/' + name + '.js')
    mapPromises.set(name, promise)
  }
  await promise
  if (!echarts.getMap(name)) throw new Error('map did not register: ' + name)
}

async function ensureChart(): Promise<void> {
  if (!element.value || chart) return
  const echarts = await getECharts()
  echartsInstance = echarts
  if (props.mapName) await ensureMap(echarts, props.mapName)
  if (!mounted || !element.value) return
  chart = echarts.init(element.value, null, { renderer: props.renderer })
  chart.setOption(props.option, true)
  // Continuous visualMap drags emit datarangeselected with the selected
  // [min, max] array; the parent uses it to keep lists/footers in sync.
  chart.on('datarangeselected', (params: unknown) => {
    const selected = (params as { selected?: unknown }).selected
    if (
      Array.isArray(selected) &&
      selected.length === 2 &&
      typeof selected[0] === 'number' &&
      typeof selected[1] === 'number'
    ) {
      emit('visual-range', [selected[0], selected[1]])
    }
  })
  observer = new ResizeObserver(() => chart?.resize())
  observer.observe(element.value)
}

onMounted(() => {
  void ensureChart().catch((error) => {
    console.error('ECharts init failed', error)
  })
})

watch(
  () => [props.option, props.mapName] as const,
  async ([option, mapName]) => {
    const sequence = ++updateSequence
    if (!chart) {
      void ensureChart().catch((error) => console.error('ECharts init failed', error))
      return
    }
    if (mapName && echartsInstance) {
      try {
        await ensureMap(echartsInstance, mapName)
      } catch (error) {
        console.error('ECharts map failed', error)
        return
      }
      if (sequence !== updateSequence) return
    }
    chart.setOption(option, true)
  },
  { deep: true },
)

onBeforeUnmount(() => {
  mounted = false
  observer?.disconnect()
  chart?.dispose()
  chart = null
})
</script>

<template>
  <div ref="element" class="echart"></div>
</template>

<style scoped>
.echart {
  width: 100%;
  height: 100%;
  min-height: 120px;
}
</style>
