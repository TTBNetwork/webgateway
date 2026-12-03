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
    <rect class="qps-live-bar bar-1" x="4" y="13" width="3.6" height="8" rx="1.2" />
    <rect class="qps-live-bar bar-2" x="10.2" y="6.5" width="3.6" height="14.5" rx="1.2" />
    <rect class="qps-live-bar bar-3" x="16.4" y="10" width="3.6" height="11" rx="1.2" />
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
  animation: qps-live 1.5s ease-in-out infinite alternate;
}

.bar-2 {
  animation-delay: 0.5s;
}

.bar-3 {
  animation-delay: 1s;
}

@keyframes qps-live {
  0% {
    opacity: 0.45;
    transform: scaleY(0.3);
  }
  50% {
    opacity: 1;
    transform: scaleY(1);
  }
  100% {
    opacity: 0.6;
    transform: scaleY(0.55);
  }
}

@media (prefers-reduced-motion: reduce) {
  .qps-live-bar {
    animation: none;
  }
}
</style>
