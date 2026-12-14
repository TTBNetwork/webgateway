export const FOLDER_MARKER = '.wg-folder'

export type AssetKindFilter = 'all' | 'text' | 'image' | 'media' | 'pdf' | 'other'

export interface RelativeFile {
  name: string
  webkitRelativePath?: string
}

export function directoryOf(path: string): string {
  const index = path.lastIndexOf('/')
  return index <= 0 ? '/' : path.slice(0, index)
}

export function baseName(path: string): string {
  const index = path.lastIndexOf('/')
  return index < 0 ? path : path.slice(index + 1)
}

export function safeName(name: string): string {
  const clean = Array.from(name)
    .map((character) => {
      const code = character.codePointAt(0) ?? 0
      return character === '/' || character === '\\' || code < 0x20 || code === 0x7f
        ? '_'
        : character
    })
    .join('')
  return clean || 'file'
}

export function normalizeFolder(value: string): string {
  let path = value.trim()
  if (!path.startsWith('/')) path = '/' + path
  path = path.replace(/\/+$/, '')
  return path || '/'
}

export function joinPath(base: string, relative: string): string {
  const cleanBase = base === '/' ? '' : base.replace(/\/+$/, '')
  const cleanRelative = relative.replace(/^\/+/, '')
  return cleanBase + '/' + cleanRelative
}

export function joinDirectoryAssetPath(base: string, relative: string): string {
  const cleanBase = normalizeFolder(base)
  const cleanRelative = relative.replace(/^\/+/, '')
  return cleanBase === '/' ? '/' + cleanRelative : cleanBase + '/' + cleanRelative
}

export function directoryRelativePath(file: RelativeFile): string {
  const raw = (file.webkitRelativePath || file.name).replace(/\\/g, '/')
  const parts = raw.split('/').filter(Boolean)
  if (parts.length > 1) parts.shift()
  return parts.join('/')
}

export function isFolderMarker(path: string): boolean {
  return baseName(path) === FOLDER_MARKER
}

export function assetKind(contentType: string): AssetKindFilter {
  const type = (contentType.split(';')[0] ?? '').trim().toLowerCase()
  if (type.startsWith('image/')) return 'image'
  if (type === 'application/pdf') return 'pdf'
  if (type.startsWith('audio/') || type.startsWith('video/')) return 'media'
  if (
    type.startsWith('text/') ||
    type.includes('json') ||
    type.includes('xml') ||
    type.includes('javascript') ||
    type.includes('yaml')
  ) {
    return 'text'
  }
  return 'other'
}

export function diffSummary(original: string, next: string): { added: number; removed: number } {
  const before = original.split('\n')
  const after = next.split('\n')
  const counts = new Map<string, number>()
  for (const line of before) counts.set(line, (counts.get(line) ?? 0) + 1)
  let added = 0
  for (const line of after) {
    const remaining = counts.get(line) ?? 0
    if (remaining > 0) counts.set(line, remaining - 1)
    else added += 1
  }
  let removed = 0
  for (const remaining of counts.values()) removed += remaining
  return { added, removed }
}
