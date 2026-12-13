<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import AppIcon from '../components/AppIcon.vue'
import AuditLogsView from '../views/AuditLogsView.vue'
import NavIcon from '../components/NavIcon.vue'
import CertificatesView from '../views/CertificatesView.vue'
import DashboardView from '../views/DashboardView.vue'
import DnsProvidersView from '../views/DnsProvidersView.vue'
import GatewaysView from '../views/GatewaysView.vue'
import LogsView from '../views/LogsView.vue'
import NotFoundView from '../views/NotFoundView.vue'
import ProtectionConsoleView from '../views/ProtectionConsoleView.vue'
import ProtectionView from '../views/ProtectionView.vue'
import SettingsView from '../views/SettingsView.vue'
import UsersView from '../views/UsersView.vue'
import WebsiteConsoleView from '../views/WebsiteConsoleView.vue'
import WebsitesView from '../views/WebsitesView.vue'
import { api } from '../api'
import { t, type MessageKey } from '../i18n'
import { prefs } from '../prefs'
import { navigate, route } from '../router'
import { clearSession, session } from '../session'

interface NavItem {
  path: string
  key: MessageKey
}

interface NavGroup {
  key: MessageKey
  icon: string
  items: NavItem[]
}

const menuGroups: NavGroup[] = [
  {
    key: 'nav.groupOverview',
    icon: 'dashboard',
    items: [{ path: '/', key: 'nav.dashboard' }],
  },
  {
    key: 'nav.groupTraffic',
    icon: 'websites',
    items: [
      { path: '/websites', key: 'nav.websites' },
      { path: '/protection', key: 'nav.protection' },
      { path: '/certificates', key: 'nav.certificates' },
      { path: '/dns', key: 'nav.dns' },
    ],
  },
  {
    // Access records are not part of website management (D-A1): keep them as
    // an independent primary menu entry named "Access overview".
    key: 'nav.groupAccess',
    icon: 'logs',
    items: [{ path: '/logs', key: 'nav.logs' }],
  },
  {
    key: 'nav.groupInfra',
    icon: 'gateways',
    items: [{ path: '/gateways', key: 'nav.gateways' }],
  },
  {
    key: 'nav.groupSystem',
    icon: 'settings',
    items: [
      { path: '/users', key: 'nav.users' },
      { path: '/audit', key: 'nav.audit' },
      { path: '/settings', key: 'nav.settings' },
    ],
  },
]

const views = {
  '/': DashboardView,
  '/websites': WebsitesView,
  '/protection': ProtectionView,
  '/certificates': CertificatesView,
  '/dns': DnsProvidersView,
  '/gateways': GatewaysView,
  '/logs': LogsView,
  '/audit': AuditLogsView,
  '/users': UsersView,
  '/settings': SettingsView,
}

const drawerOpen = ref(false)
const isAdmin = computed(() => ['admin', 'service'].includes(session.user?.role ?? ''))
const groups = computed<NavGroup[]>(() =>
  menuGroups
    .map((group) => ({
      ...group,
      items: group.items.filter(
        (item) => !['/users', '/audit'].includes(item.path) || isAdmin.value,
      ),
    }))
    .filter((group) => group.items.length > 0),
)
const isWebsiteConsole = computed(
  () => route.path === '/websites/new' || route.path.startsWith('/websites/'),
)
const isProtectionConsole = computed(() => route.path.startsWith('/protection/'))
// Console pages are sub-pages of their list menu; keeping navPath on the list
// path preserves the sidebar selection and breadcrumb.
const navPath = computed(() => {
  if (isWebsiteConsole.value) return '/websites'
  if (isProtectionConsole.value) return '/protection'
  return route.path
})
const activeView = computed(() => {
  if (isWebsiteConsole.value) return WebsiteConsoleView
  if (isProtectionConsole.value) return ProtectionConsoleView
  return views[route.path as keyof typeof views] ?? NotFoundView
})
const activeGroup = computed(() =>
  groups.value.find((group) => group.items.some((item) => item.path === navPath.value)),
)
const activeItem = computed(() =>
  activeGroup.value?.items.find((item) => item.path === navPath.value),
)
const consoleCrumb = computed(() => {
  if (route.path === '/websites/new') return t('websites.createTitle')
  if (isWebsiteConsole.value) return t('websites.console')
  if (isProtectionConsole.value) return t('protection.console')
  return ''
})
const openMenu = ref<MessageKey | null>(null)

watch(
  activeGroup,
  (group) => {
    if (!group) return
    // In the icon rail the submenu is a flyout opened on demand, so do not
    // reopen it automatically after navigation.
    openMenu.value = group.items.length > 1 && !prefs.sidebarCollapsed ? group.key : null
  },
  { immediate: true },
)

watch(
  () => prefs.sidebarCollapsed,
  () => {
    openMenu.value = null
  },
)

watch(
  () => route.path,
  () => {
    drawerOpen.value = false
  },
)

function groupForPath(path: string): NavGroup | undefined {
  return groups.value.find((group) => group.items.some((item) => item.path === path))
}

function firstItem(group: NavGroup): NavItem {
  return group.items[0] as NavItem
}

function toggleGroup(key: MessageKey): void {
  const group = groups.value.find((candidate) => candidate.key === key)
  if (!group) return
  if (openMenu.value === key) {
    openMenu.value = null
    return
  }
  openMenu.value = key
  if (!prefs.sidebarCollapsed && !group.items.some((item) => item.path === route.path)) {
    const first = group.items[0]
    if (first) go(first.path)
  }
}

function go(path: string): void {
  drawerOpen.value = false
  const group = groupForPath(path)
  openMenu.value = !prefs.sidebarCollapsed && group && group.items.length > 1 ? group.key : null
  navigate(path)
}

function toggleTheme(): void {
  prefs.theme = prefs.theme === 'dark' ? 'light' : 'dark'
}

function toggleLocale(): void {
  prefs.locale = prefs.locale === 'zh' ? 'en' : 'zh'
}

function toggleSidebar(): void {
  prefs.sidebarCollapsed = !prefs.sidebarCollapsed
}

async function logout(): Promise<void> {
  try {
    await api.logout()
  } catch {
    // The session may already be invalid; dropping the local state is enough.
  }
  clearSession()
  navigate('/login', { skipGuard: true })
}

function onKeydown(event: KeyboardEvent): void {
  if (event.key === 'Escape') drawerOpen.value = false
}

onMounted(() => document.addEventListener('keydown', onKeydown))
onUnmounted(() => document.removeEventListener('keydown', onKeydown))
</script>

<template>
  <div class="app-shell" :class="{ 'is-collapsed': prefs.sidebarCollapsed }">
    <header class="app-header">
      <button
        class="icon-btn menu-btn"
        type="button"
        :aria-label="t('common.actions')"
        :aria-expanded="drawerOpen"
        @click="drawerOpen = !drawerOpen"
      >
        <AppIcon name="menu" :size="19" />
      </button>

      <button class="brand" type="button" :aria-label="t('app.name')" @click="go('/')">
        <span class="brand-mark"><NavIcon name="shield" :size="18" /></span>
        <span class="brand-name">{{ t('app.name') }}</span>
      </button>

      <span class="header-divider" aria-hidden="true"></span>

      <nav class="breadcrumb" aria-label="Breadcrumb">
        <span v-if="activeGroup" class="breadcrumb-group">{{ t(activeGroup.key) }}</span>
        <AppIcon
          v-if="activeItem && activeGroup && activeGroup.items.length > 1"
          name="chevron"
          :size="12"
        />
        <span
          v-if="activeItem && activeGroup && activeGroup.items.length > 1"
          class="breadcrumb-page"
        >
          {{ t(activeItem.key) }}
        </span>
        <template v-if="consoleCrumb">
          <AppIcon name="chevron" :size="12" />
          <span class="breadcrumb-page">{{ consoleCrumb }}</span>
        </template>
      </nav>

      <div class="header-actions">
        <button
          class="icon-btn collapse-btn"
          type="button"
          :title="prefs.sidebarCollapsed ? t('common.expandSidebar') : t('common.collapseSidebar')"
          :aria-label="
            prefs.sidebarCollapsed ? t('common.expandSidebar') : t('common.collapseSidebar')
          "
          :aria-pressed="prefs.sidebarCollapsed"
          @click="toggleSidebar"
        >
          <AppIcon name="panel" :size="17" />
        </button>
        <button
          class="icon-btn"
          type="button"
          :title="t('common.theme')"
          :aria-label="t('common.theme')"
          @click="toggleTheme"
        >
          <AppIcon :name="prefs.theme === 'dark' ? 'sun' : 'moon'" :size="17" />
        </button>
        <button
          class="lang-btn"
          type="button"
          :title="t('common.language')"
          :aria-label="t('common.language')"
          @click="toggleLocale"
        >
          {{ prefs.locale === 'zh' ? 'EN' : '中' }}
        </button>
        <button
          class="icon-btn"
          type="button"
          :title="t('common.logout')"
          :aria-label="t('common.logout')"
          @click="logout"
        >
          <AppIcon name="logout" :size="17" />
        </button>
      </div>
    </header>

    <aside class="sidebar" :class="{ 'is-open': drawerOpen }">
      <nav class="nav" aria-label="Main navigation">
        <div v-for="group in groups" :key="group.key" class="nav-block">
          <button
            v-if="group.items.length === 1"
            type="button"
            class="nav-item"
            :class="{ active: navPath === firstItem(group).path }"
            :title="t(group.key)"
            :aria-current="navPath === firstItem(group).path ? 'page' : undefined"
            @click="go(firstItem(group).path)"
          >
            <NavIcon :name="group.icon" :size="18" />
            <span>{{ t(group.key) }}</span>
          </button>

          <template v-else>
            <button
              type="button"
              class="nav-item nav-parent"
              :class="{ active: group.items.some((item) => item.path === navPath) }"
              :title="t(group.key)"
              :aria-expanded="openMenu === group.key"
              @click="toggleGroup(group.key)"
            >
              <NavIcon :name="group.icon" :size="18" />
              <span>{{ t(group.key) }}</span>
              <AppIcon class="nav-caret" name="chevron" :size="13" />
            </button>
            <div class="nav-sub-wrap" :class="{ open: openMenu === group.key }">
              <div class="nav-sub-clip">
                <div class="nav-sub">
                  <button
                    v-for="item in group.items"
                    :key="item.path"
                    type="button"
                    class="nav-subitem"
                    :class="{ active: navPath === item.path }"
                    :title="t(item.key)"
                    :aria-current="navPath === item.path ? 'page' : undefined"
                    @click="go(item.path)"
                  >
                    <span class="nav-dot" aria-hidden="true"></span>
                    <span>{{ t(item.key) }}</span>
                  </button>
                </div>
              </div>
            </div>
          </template>
        </div>
      </nav>

      <div class="sidebar-footer">
        <span class="user-avatar">{{
          (session.user?.username ?? '?').slice(0, 1).toUpperCase()
        }}</span>
        <span class="user-copy">
          <strong>{{ session.user?.username ?? '—' }}</strong>
          <small>{{ session.user?.role ?? '—' }}</small>
        </span>
      </div>
    </aside>

    <div class="app-main">
      <main class="content">
        <component :is="activeView" />
      </main>
    </div>

    <div v-if="drawerOpen" class="sidebar-backdrop" @click="drawerOpen = false"></div>
  </div>
</template>
