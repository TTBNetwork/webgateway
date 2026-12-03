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
    animationDuration: 500,
    animationEasing: 'cubicOut',
    animationDurationUpdate: 500,
    animationEasingUpdate: 'cubicOut',
    grid: { top: 10, bottom: 10, right: 0, left: 0, containLabel: false },
    tooltip: {
      trigger: 'axis',
      axisPointer: { type: 'shadow', shadowStyle: { color: theme.border } },
      backgroundColor: theme.panel,
      borderColor: theme.border,
      textStyle: { color: theme.text, fontSize: 11 },
      formatter: (params: { name: string; value: number }[]) => {
        const first = params[0]
        if (!first) return ''
        const value = Number(first.value)
        return (
          '<div style="font-size:11px;color:' +
          theme.muted +
          ';line-height:1.4">' +
          first.name +
          '</div><div style="margin-top:6px;display:flex;align-items:center;gap:6px;font-size:12px">' +
          '<span style="width:7px;height:7px;border-radius:50%;background:' +
          theme.accent +
          ';display:inline-block"></span>' +
          '<span>QPS</span>' +
          '<strong style="margin-left:18px">' +
          (Number.isFinite(value) ? value.toFixed(2) : '0.00') +
          '</strong>' +
          '</div>'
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
          color: theme.accent,
          borderRadius: [2, 2, 0, 0],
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
