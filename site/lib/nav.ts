export type NavItem = {
  /** anchor id in the page */
  id: string
  label: string
  /** right-aligned index count, like the paper index */
  count: string
}

export type NavGroup = {
  title: string
  items: NavItem[]
}

export const nav: NavGroup[] = [
  {
    title: 'start',
    items: [
      { id: 'install', label: 'install', count: '03' },
      { id: 'plugins', label: 'plugins', count: '03' },
    ],
  },
  {
    title: 'run',
    items: [
      { id: 'commands', label: 'commands', count: '06' },
      { id: 'how', label: 'how it works', count: '05' },
      { id: 'rotation', label: 'rotation', count: '05' },
      { id: 'thinking', label: 'thinking', count: '04' },
      { id: 'fallback', label: 'fallback', count: '04' },
    ],
  },
  {
    title: 'see',
    items: [
      { id: 'dashboard', label: 'dashboard', count: '06' },
      { id: 'api', label: 'api', count: '04' },
    ],
  },
  {
    title: 'build',
    items: [
      { id: 'workspace', label: 'workspace', count: '05' },
      { id: 'rollback', label: 'rollback', count: '03' },
    ],
  },
  {
    title: 'small print',
    items: [{ id: 'security', label: 'security & license', count: '02' }],
  },
]

export type NavLink = { label: string; href: string }

export const links: NavLink[] = [
  { label: 'repository', href: 'https://github.com/autcir/openvidia' },
  { label: 'releases', href: 'https://github.com/autcir/openvidia/releases' },
  { label: 'plugins', href: 'https://github.com/autcir/openvidia/tree/main/plugins' },
  { label: 'docs', href: 'https://github.com/autcir/openvidia/tree/main/docs' },
  { label: 'security policy', href: 'https://github.com/autcir/openvidia/blob/main/SECURITY.md' },
]

export const REPO = 'https://github.com/autcir/openvidia'