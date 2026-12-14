import { describe, expect, it } from 'vitest'
import {
  FOLDER_MARKER,
  assetKind,
  baseName,
  diffSummary,
  directoryOf,
  directoryRelativePath,
  isFolderMarker,
  joinDirectoryAssetPath,
  joinPath,
  normalizeFolder,
  safeName,
} from './files'

describe('file path helpers', () => {
  it('splits directories and basenames', () => {
    expect(directoryOf('/index.html')).toBe('/')
    expect(directoryOf('/docs/guide.md')).toBe('/docs')
    expect(baseName('/docs/guide.md')).toBe('guide.md')
    expect(baseName('root.txt')).toBe('root.txt')
  })

  it('sanitizes upload names but keeps unicode', () => {
    expect(safeName('a/b\\c.txt')).toBe('a_b_c.txt')
    expect(safeName('中文.txt')).toBe('中文.txt')
    expect(safeName('')).toBe('file')
  })

  it('normalizes folder paths', () => {
    expect(normalizeFolder('docs/')).toBe('/docs')
    expect(normalizeFolder('/')).toBe('/')
    expect(normalizeFolder('')).toBe('/')
    expect(normalizeFolder('/a//b/')).toBe('/a//b')
  })

  it('joins upload and directory paths', () => {
    expect(joinPath('/', 'index.html')).toBe('/index.html')
    expect(joinPath('/docs', 'a.txt')).toBe('/docs/a.txt')
    expect(joinDirectoryAssetPath('/', 'docs/a.txt')).toBe('/docs/a.txt')
    expect(joinDirectoryAssetPath('/site', 'docs/a.txt')).toBe('/site/docs/a.txt')
  })

  it('drops the selected directory name from relative paths', () => {
    expect(directoryRelativePath({ name: 'a.txt', webkitRelativePath: 'site/a.txt' })).toBe('a.txt')
    expect(directoryRelativePath({ name: 'a.txt', webkitRelativePath: 'site/sub/a.txt' })).toBe(
      'sub/a.txt',
    )
    expect(directoryRelativePath({ name: 'a.txt' })).toBe('a.txt')
  })

  it('recognizes folder markers', () => {
    expect(isFolderMarker('/docs/' + FOLDER_MARKER)).toBe(true)
    expect(isFolderMarker('/docs/readme.md')).toBe(false)
  })
})

describe('asset kinds and diffs', () => {
  it('classifies content types', () => {
    expect(assetKind('text/html; charset=utf-8')).toBe('text')
    expect(assetKind('application/json')).toBe('text')
    expect(assetKind('image/png')).toBe('image')
    expect(assetKind('audio/mpeg')).toBe('media')
    expect(assetKind('video/mp4')).toBe('media')
    expect(assetKind('application/pdf')).toBe('pdf')
    expect(assetKind('application/octet-stream')).toBe('other')
  })

  it('summarizes added and removed lines', () => {
    expect(diffSummary('a\nb', 'a\nc')).toEqual({ added: 1, removed: 1 })
    expect(diffSummary('same', 'same')).toEqual({ added: 0, removed: 0 })
    expect(diffSummary('', 'new')).toEqual({ added: 1, removed: 1 })
  })
})
