import { defineConfig } from 'vitepress'

const REPO = 'https://github.com/Art4Man/v2rayR-cli'
const BASE = '/v2rayR-cli/'

export default defineConfig({
  title: 'v2rayR',
  description: 'A V2Ray and Xray client for the terminal on macOS, Linux and Windows.',
  lang: 'en',
  base: BASE,
  appearance: 'dark',
  cleanUrls: true,
  lastUpdated: true,
  // Contents page for readers on GitHub, the site has its sidebar
  srcExclude: ['README.md'],
  sitemap: { hostname: `https://art4man.github.io${BASE}` },
  head: [
    ['link', { rel: 'icon', type: 'image/svg+xml', href: `${BASE}logo.svg` }],
    ['meta', { name: 'theme-color', content: '#0e1010' }],
    ['meta', { property: 'og:title', content: 'v2rayR' }],
    ['meta', { property: 'og:description', content: 'A V2Ray and Xray client for the terminal.' }],
  ],
  markdown: {
    config(md) {
      const fence = md.renderer.rules.fence
      md.renderer.rules.fence = (tokens, i, ...rest) =>
        tokens[i].info.trim() === 'mermaid'
          ? `<Diagram code="${encodeURIComponent(tokens[i].content)}" />`
          : fence(tokens, i, ...rest)
      // Phones show table rows as blocks, where each cell needs its column name
      md.core.ruler.push('cell-labels', ({ tokens }) => {
        let names = []
        let column = 0
        tokens.forEach((token, i) => {
          if (token.type === 'thead_open') names = []
          if (token.type === 'tr_open') column = 0
          if (token.type === 'th_open') names.push(tokens[i + 1].content)
          if (token.type === 'td_open') token.attrSet('data-label', names[column++] ?? '')
        })
      })
    },
  },
  themeConfig: {
    siteTitle: 'v2rayr',
    nav: [
      { text: 'Docs', link: '/quickstart', activeMatch: '^/(quickstart|installation|how|guides|trouble)' },
      { text: 'Reference', link: '/reference/commands', activeMatch: '^/(reference/|benchmark)' },
      { text: 'Releases', link: `${REPO}/releases` },
    ],
    sidebar: [
      {
        text: 'Get started',
        items: [
          { text: 'Quickstart', link: '/quickstart', about: 'Install, add a server, connect' },
          { text: 'Installation', link: '/installation', about: 'All systems, offline archive, updates' },
          { text: 'How it works', link: '/how-it-works', about: 'Processes, ports and cores' },
        ],
      },
      {
        text: 'Guides',
        items: [
          { text: 'Terminal interface', link: '/guides/tui', about: 'Tabs, keys and the log' },
          { text: 'Servers', link: '/guides/servers', about: 'Import, test, group and chain' },
          { text: 'Subscriptions', link: '/guides/subscriptions', about: 'Updates, filters and quota' },
          { text: 'Routing', link: '/guides/routing', about: 'What goes through, direct or nowhere' },
          { text: 'System proxy, TUN and LAN', link: '/guides/proxy-modes', about: 'For browsers, every program or your network' },
          { text: 'Reliability', link: '/guides/reliability', about: 'Monitoring, fallback servers and autostart' },
          { text: 'Automation', link: '/guides/automation', about: 'JSON and exit codes for scripts and AI agents' },
        ],
      },
      {
        text: 'Reference',
        items: [
          { text: 'Commands', link: '/reference/commands', about: 'Every command and argument' },
          { text: 'Settings', link: '/reference/settings', about: 'Every setting with its default' },
          { text: 'Files and environment', link: '/reference/files', about: 'Folders, variables, network requests' },
          { text: 'Benchmark', link: '/benchmark', about: 'Memory, start time and speed next to v2rayN' },
        ],
      },
      { text: 'Help', items: [{ text: 'Troubleshooting', link: '/troubleshooting', about: 'Start from what you see on the screen' }] },
    ],
    outline: [2, 3],
    search: { provider: 'local' },
    socialLinks: [{ icon: 'github', link: REPO }],
    editLink: { pattern: `${REPO}/edit/master/docs/:path`, text: 'Edit this page on GitHub' },
  },
})
