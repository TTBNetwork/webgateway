// Apply the stored theme before the app bundle loads so light-theme users
// do not see a dark flash. Kept as an external file because the panel CSP
// only allows scripts from 'self' (no inline scripts).
try {
  if (localStorage.getItem('wg.theme') === 'light') {
    document.documentElement.dataset.theme = 'light'
  }
} catch {}
