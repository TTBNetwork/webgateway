<script setup lang="ts">
import { computed } from 'vue'
import EChart from './EChart.vue'
import type { QpsPoint } from '../api'
import { chartTheme } from '../charts'
import { prefs } from '../prefs'
import { t } from '../i18n'

const props = defineProps<{ points: QpsPoint[] }>()

function timeLabel(bucket: string): string {
  const date = new Date(bucket)
  if (Number.isNaN(date.getTime())) return bucket
  return new Intl.DateTimeFormat(prefs.locale === 'en' ? 'en-US' : 'zh-CN', {
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
  }).format(date)
}

const option = computed<Record<string, unknown>>(() => {
  const theme = chartTheme()
  return {
    color: theme.palette,
    animationDuration: 500,
    animationEasing: 'cubicOut',
    animationDurationUpdate: 500,
    animationEasingUpdate: 'cubicOut',
    grid: { top: 10, bottom: 10, right: 0, left: 0, containLabel: false },
    tooltip: {
      trigger: 'axis',
      // A line pointer instead of a shadow band: the opaque shadow rect was
      // drawn over the hovered bar and made it look black.
      axisPointer: { type: 'line', lineStyle: { color: theme.border, type: 'dashed' } },
      backgroundColor: theme.panel,
      borderColor: theme.border,
      textStyle: { color: theme.text, fontSize: 11 },
      // Plain text keeps the tooltip on the ECharts theme instead of
      // hardcoding colors in an HTML string (A-12).
      formatter: (params: { name: string; value: number }[]) => {
        const first = params[0]
        if (!first) return ''
        const value = Number(first.value)
        return (
          first.name +
          '\n' +
          t('dashboard.qpsTitle') +
          ' ' +
          (Number.isFinite(value) ? value.toFixed(2) : '0.00')
        )
      },
    },
    xAxis: {
      type: 'category',
      show: false,
      data: props.points.map((point) => timeLabel(point.bucket)),
    },
    yAxis: {
      type: 'value',
      show: false,
    },
    series: [
      {
        name: 'QPS',
        type: 'bar',
        barGap: '0',
        barMinHeight: 4,
        z: 2,
        data: props.points.map((point) => point.qps),
        itemStyle: {
          color: theme.palette[0],
          borderRadius: [2, 2, 0, 0],
        },
        // Keep the hovered bar in the theme accent; the stock emphasis style
        // was darkening it to near-black in the dark theme.
        emphasis: {
          focus: 'none',
          itemStyle: { color: theme.accent },
        },
        blur: {
          itemStyle: { color: theme.accent },
        },
      },
    ],
  }
})
</script>

<template>
  <div class="qps-chart">
    <EChart v-if="points.length" :option="option" renderer="svg" class="qps-echart" />
    <div v-else class="qps-empty">{{ t('dashboard.qpsEmpty') }}</div>
  </div>
</template>
