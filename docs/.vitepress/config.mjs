import { defineConfig } from 'vitepress'

const REPO = 'https://github.com/Art4Man/v2rayR-cli'

export default defineConfig({
  title: 'v2rayR',
  description: 'A V2Ray and Xray client for the terminal on macOS, Linux and Windows.',
  lang: 'en',
  cleanUrls: true,
  lastUpdated: true,
  // Contents page for readers on GitHub, the site has its sidebar
  srcExclude: ['README.md'],
  sitemap: { hostname: 'https://v2rayr-cli.github.io/' },
  head: [
    ['link', { rel: 'icon', type: 'image/svg+xml', href: '/logo.svg' }],
    ['meta', { name: 'theme-color', content: '#0a5563' }],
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
    },
  },
  themeConfig: {
    logo: '/logo.svg',
    nav: [
      { text: 'Docs', link: '/quickstart', activeMatch: '^/(quickstart|installation|how|guides|trouble)' },
      { text: 'Reference', link: '/reference/commands', activeMatch: '^/reference/' },
      { text: 'Releases', link: `${REPO}/releases` },
    ],
    sidebar: [
      {
        text: 'Get started',
        items: [
          { text: 'Quickstart', link: '/quickstart' },
          { text: 'Installation', link: '/installation' },
          { text: 'How it works', link: '/how-it-works' },
        ],
      },
      {
        text: 'Guides',
        items: [
          { text: 'Terminal interface', link: '/guides/tui' },
          { text: 'Servers', link: '/guides/servers' },
          { text: 'Subscriptions', link: '/guides/subscriptions' },
          { text: 'Routing', link: '/guides/routing' },
          { text: 'System proxy, TUN and LAN', link: '/guides/proxy-modes' },
          { text: 'Reliability', link: '/guides/reliability' },
          { text: 'Automation', link: '/guides/automation' },
        ],
      },
      {
        text: 'Reference',
        items: [
          { text: 'Commands', link: '/reference/commands' },
          { text: 'Settings', link: '/reference/settings' },
          { text: 'Files and environment', link: '/reference/files' },
        ],
      },
      { text: 'Help', items: [{ text: 'Troubleshooting', link: '/troubleshooting' }] },
    ],
    outline: [2, 3],
    search: { provider: 'local' },
    socialLinks: [{ icon: 'github', link: REPO }],
    editLink: { pattern: `${REPO}/edit/master/docs/:path`, text: 'Edit this page on GitHub' },
  },
})
