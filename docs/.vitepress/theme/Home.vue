<script setup>
import { onMounted, ref } from 'vue'
import { useData, withBase } from 'vitepress'

const RELEASE = 'https://github.com/Art4Man/v2rayR-cli/releases/latest/download/v2rayr-cli-installer'
const ways = [
  { name: 'macOS, Linux', command: `curl -LsSf ${RELEASE}.sh | sh` },
  { name: 'Windows', command: `powershell -c "irm ${RELEASE}.ps1 | iex"` },
  { name: 'Homebrew', command: 'brew install Art4Man/tap/v2rayr-cli' },
]
const way = ref(0)
const copied = ref(false)
const { theme } = useData()

onMounted(() => {
  if (navigator.userAgent.includes('Windows')) way.value = 1
})

async function copy() {
  await navigator.clipboard.writeText(ways[way.value].command)
  copied.value = true
  setTimeout(() => (copied.value = false), 1500)
}

const servers = [
  ['Frankfurt', 129],
  ['Amsterdam', 134],
  ['Helsinki', 158],
  ['Istanbul', 187],
]
const visits = [
  ['github.com:443', 'through the server'],
  ['intranet.example.com:443', 'direct'],
  ['ads.example.net:443', 'blocked'],
]
</script>

<template>
  <div class="home">
    <h1>v2rayr</h1>
    <p>
      A V2Ray and Xray client for your terminal. Paste a link, and it connects to the fastest
      server and keeps running after you close the window.
    </p>

    <div class="ways" role="group" aria-label="Way to install">
      <button v-for="(w, i) in ways" :key="w.name" :aria-pressed="way === i" @click="way = i">
        {{ w.name }}
      </button>
    </div>
    <div class="command">
      <code><i>$ </i>{{ ways[way].command }}</code>
      <button @click="copy">{{ copied ? 'copied' : 'copy' }}</button>
    </div>

    <p class="prompt"><i>$ </i>v2rayr</p>
    <div class="screen" role="img" aria-label="The terminal interface, connected to an example server">
      <p><b class="ok">● CONNECTED</b> <b>Frankfurt</b><span>129 ms</span></p>
      <p class="tabs"><b>[Servers]</b> <i>Subscriptions</i> <i>Settings</i> <i>Updates</i> <i>Help</i></p>
      <hr />
      <p v-for="([name, ms], i) in servers" :key="name" :class="{ selected: !i }">
        {{ i ? '\u00a0' : '●' }} {{ name }}<span>{{ ms }} ms</span>
      </p>
      <hr />
      <p v-for="[site, to] in visits" :key="site">
        {{ site }}<span :class="to">{{ to }}</span>
      </p>
      <hr />
      <p class="keys"><i><b>f</b> fastest</i> <i><b>d</b> disconnect</i> <i><b>/</b> search</i> <i><b>?</b> all actions</i></p>
    </div>

    <p class="prompt"><i>$ </i>v2rayr help</p>
    <section v-for="group in theme.sidebar" :key="group.text">
      <h2>{{ group.text }}</h2>
      <a v-for="page in group.items" :key="page.link" :href="withBase(page.link)">
        <b>{{ page.text }}</b> <span>{{ page.about }}</span>
      </a>
    </section>

    <p class="end">Free software, GPL-3.0. A client only, servers are not included.</p>
    <p class="prompt"><i>$ </i><span class="cursor" /></p>
  </div>
</template>

<style scoped>
.home { max-width: 780px; margin: 0 auto; padding: clamp(32px, 7vw, 72px) 20px 64px; font-size: 15px; line-height: 1.7; }
h1 { font-size: 32px; line-height: 1.2; font-weight: 700; }
h1 + p { margin-top: 12px; max-width: 60ch; }
p { margin: 0; }
i { font-style: normal; }
hr { border: 0; border-top: 1px solid var(--vp-c-divider); margin: 8px 0; }

.ways { display: flex; flex-wrap: wrap; gap: 0 24px; margin-top: 28px; }
.ways button { min-height: 44px; color: var(--vp-c-text-2); }
.ways button:hover { color: var(--vp-c-text-1); }
.ways button[aria-pressed='true'] { color: var(--vp-c-brand-1); font-weight: 700; }
.command { display: flex; border: 1px solid var(--vp-c-divider); }
.command code { flex: 1; min-width: 0; overflow-x: auto; white-space: nowrap; padding: 10px 14px; }
.command button { flex: none; min-height: 44px; padding: 0 16px; color: var(--vp-c-brand-1); border-left: 1px solid var(--vp-c-divider); }
.command i, .prompt i { color: var(--vp-c-text-2); }
a:focus-visible, button:focus-visible { outline: 2px solid var(--vp-c-brand-1); outline-offset: 2px; }

.prompt { margin-top: 40px; }
.screen { margin-top: 10px; padding: 12px 0; border: 1px solid var(--vp-c-divider); }
.screen p { display: flex; gap: 0 1ch; padding-inline: 14px; white-space: nowrap; }
.screen span { margin-left: auto; }
.screen .ok { color: var(--ok); }
.screen .tabs, .screen .keys { gap: 0 2ch; overflow: hidden; }
.screen .tabs i, .screen .keys i { color: var(--vp-c-text-2); }
.screen .keys { flex-wrap: wrap; }
.screen .keys b, .screen .direct { color: var(--vp-c-brand-1); }
.screen .selected { background: var(--vp-c-brand-1); color: var(--vp-c-bg); font-weight: 700; }
.screen .blocked { color: var(--bad); }

section { margin-top: 20px; }
h2 { font-size: 15px; font-weight: 400; color: var(--vp-c-text-2); }
section a { display: grid; grid-template-columns: 28ch minmax(0, 1fr); padding: 5px 1ch 5px 2ch; }
section a b { font-weight: 400; color: var(--vp-c-brand-1); }
section a:hover { background: var(--vp-c-brand-1); color: var(--vp-c-bg); }
section a:hover b { color: inherit; }

.end { margin-top: 40px; color: var(--vp-c-text-2); }
.end + .prompt { margin-top: 12px; }
.cursor { display: inline-block; width: 1ch; height: 1.2em; vertical-align: text-bottom; background: var(--vp-c-text-1); animation: blink 1.1s steps(1) infinite; }
@keyframes blink { 50% { opacity: 0; } }
@media (prefers-reduced-motion: reduce) { .cursor { animation: none; } }

@media (max-width: 640px) {
  .home { font-size: 14px; }
  .screen { font-size: 12.5px; }
  .screen .tabs i:nth-of-type(n + 3) { display: none; }
  section a { grid-template-columns: minmax(0, 1fr); padding-block: 8px; }
  section a span { color: var(--vp-c-text-2); }
  section a:hover span { color: inherit; }
}
</style>
