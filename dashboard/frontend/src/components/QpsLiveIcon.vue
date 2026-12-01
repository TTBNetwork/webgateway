<script setup lang="ts">
withDefaults(defineProps<{ size?: number }>(), { size: 14 })
</script>

<template>
  <svg
    class="qps-live-icon"
    :width="size"
    :height="size"
    viewBox="0 0 24 24"
    fill="currentColor"
    aria-hidden="true"
  >
    <rect class="qps-live-bar bar-1" x="2.5" y="12" width="3.6" height="9.5" rx="1.8" />
    <rect class="qps-live-bar bar-2" x="8.2" y="7" width="3.6" height="14.5" rx="1.8" />
    <rect class="qps-live-bar bar-3" x="13.9" y="9.5" width="3.6" height="12" rx="1.8" />
    <rect class="qps-live-bar bar-4" x="19.6" y="4.5" width="3.6" height="17" rx="1.8" />
  </svg>
</template>

<style scoped>
.qps-live-icon {
  display: block;
  flex: 0 0 auto;
  overflow: visible;
}

.qps-live-bar {
  transform-box: fill-box;
  transform-origin: bottom;
  animation: qps-live 1.35s ease-in-out infinite alternate;
}

.bar-2 {
  animation-delay: 0.16s;
}

.bar-3 {
  animation-delay: 0.32s;
}

.bar-4 {
  animation-delay: 0.48s;
}

@keyframes qps-live {
  from {
    opacity: 0.45;
    transform: scaleY(0.38);
  }
  to {
    opacity: 1;
    transform: scaleY(1);
  }
}

@media (prefers-reduced-motion: reduce) {
  .qps-live-bar {
    animation: none;
  }
}
</style>
