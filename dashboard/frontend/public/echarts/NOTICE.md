# Vendored chart assets

- echarts/echarts.min.js: Apache ECharts 5.4.1 (Apache License 2.0).
- echarts/world.js: Apache ECharts world map data, served by SafeLine WAF demo;
  the file retains its Apache license header.
- echarts/china.js: China province map data from python-openbmclapi (MIT),
  derived from Apache ECharts map data (Apache License 2.0).

These are loaded from /echarts/ by the dashboard; they are not bundled into the
Vue entry.
