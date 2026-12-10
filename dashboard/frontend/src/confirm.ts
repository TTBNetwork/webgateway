import { reactive } from 'vue'

export interface ConfirmOptions {
  message: string
  title?: string
  confirmLabel?: string
  cancelLabel?: string
  danger?: boolean
}

export const confirmState = reactive({
  open: false,
  title: '',
  message: '',
  confirmLabel: '',
  cancelLabel: '',
  danger: true,
})

let resolver: ((value: boolean) => void) | null = null

export function confirmAction(options: ConfirmOptions): Promise<boolean> {
  // A second confirmation replaces the first one; the previous promise resolves
  // false so no caller waits forever.
  resolver?.(false)
  confirmState.title = options.title ?? ''
  confirmState.message = options.message
  confirmState.confirmLabel = options.confirmLabel ?? ''
  confirmState.cancelLabel = options.cancelLabel ?? ''
  confirmState.danger = options.danger ?? true
  confirmState.open = true
  return new Promise<boolean>((resolve) => {
    resolver = resolve
  })
}

export function resolveConfirm(value: boolean): void {
  if (!confirmState.open) return
  const current = resolver
  resolver = null
  confirmState.open = false
  current?.(value)
}
