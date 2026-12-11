import { reactive } from 'vue'

function normalize(path: string): string {
  const value = path.replace(/\/+$/, '')
  return value === '' ? '/' : value
}

/**
 * A page can veto a same-document navigation (for example, a console with
 * unsaved changes). Returning false aborts the navigation; the URL and
 * `route.path` stay untouched.
 */
export type NavigationGuard = () => boolean | Promise<boolean>

let guard: NavigationGuard | null = null
let navigating = false
let currentPath = normalize(window.location.pathname)

export const route = reactive({ path: currentPath })

/** Install (or clear with null) the guard owned by the active page. */
export function setNavigationGuard(next: NavigationGuard | null): void {
  guard = next
}

async function guardAllows(): Promise<boolean> {
  if (!guard) return true
  try {
    return await guard()
  } catch {
    // A broken guard must not trap the user on the page.
    return true
  }
}

export interface NavigateOptions {
  /** Trust the caller to have already resolved unsaved changes. */
  skipGuard?: boolean
}

export async function navigate(path: string, options: NavigateOptions = {}): Promise<void> {
  const target = normalize(path)
  if (target === route.path || navigating) return
  if (!options.skipGuard) {
    navigating = true
    try {
      if (!(await guardAllows())) return
    } finally {
      navigating = false
    }
  }
  window.history.pushState({}, '', target)
  currentPath = target
  route.path = target
  window.scrollTo({ top: 0 })
}

// Browser back/forward already changed the URL by the time popstate fires, so
// restore the previous entry when the guard declines.
window.addEventListener('popstate', async () => {
  const target = normalize(window.location.pathname)
  if (target === route.path) return
  if (!(await guardAllows())) {
    window.history.pushState({}, '', currentPath)
    return
  }
  currentPath = target
  route.path = target
  window.scrollTo({ top: 0 })
})
