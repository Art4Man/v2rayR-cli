<script setup>
import { onMounted, ref } from 'vue'
import { withBase } from 'vitepress'

const RELEASE = 'https://github.com/Art4Man/v2rayR-cli/releases/latest/download/v2rayr-cli-installer'
const ways = [
  { name: 'macOS and Linux', command: `curl -LsSf ${RELEASE}.sh | sh` },
  { name: 'Windows', command: `powershell -c "irm ${RELEASE}.ps1 | iex"` },
  { name: 'Homebrew', command: 'brew install Art4Man/tap/v2rayr-cli' },
]
const way = ref(0)
const copied = ref(false)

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
  ['Zurich', 141],
  ['Helsinki', 158],
  ['Stockholm', 163],
  ['Istanbul', 187],
]
const visits = [
  ['15:28:53', 'github.com:443', 'through the server'],
  ['15:28:55', 'www.wikipedia.org:443', 'through the server'],
  ['15:28:57', 'intranet.example.com:443', 'direct'],
  ['15:28:58', 'ads.example.net:443', 'blocked'],
]
const features = [
  ['Always know if it works', 'v2rayr opens a real page through the server every 30 seconds. It tells you when the connection stops, restarts a crashed core, and can move to another server.', '/guides/reliability'],
  ['Choose what goes where', 'Send local sites directly, block ads, and keep the rest on the server. Start with a ruleset for China, Iran or Russia, or bring your rules from v2rayN.', '/guides/routing'],
  ['For browsers or for everything', 'Use the system proxy for browsers and most apps, TUN mode for every program, or share the connection with your local network.', '/guides/proxy-modes'],
  ['Large lists stay useful', 'Test all servers at once, connect to the fastest, and remove the dead ones. Subscriptions update by themselves.', '/guides/servers'],
]
const facts = [
  ['Protocols', 'VMess, VLESS, Shadowsocks, Trojan, Hysteria2, TUIC, WireGuard, AnyTLS, SOCKS, HTTP'],
  ['Security', 'TLS, Reality, pinned certificates'],
  ['Transports', 'TCP, WebSocket, gRPC, HTTP/2, HTTPUpgrade, XHTTP, mKCP, QUIC'],
  ['Cores', 'Xray and sing-box, chosen for each server'],
  ['Systems', 'macOS, Linux and Windows'],
]
</script>

<template>
  <div class="home">
    <section class="hero">
      <div class="inner">
        <div class="intro">
          <h1>A V2Ray and Xray client that lives in your terminal</h1>
          <p>
            Paste a link, and v2rayr finds the fastest server and keeps you connected, also after
            you close the window. Free and open source.
          </p>
          <div class="install">
            <div class="ways" role="group" aria-label="Way to install">
              <button v-for="(w, i) in ways" :key="w.name" :aria-pressed="way === i" @click="way = i">
                {{ w.name }}
              </button>
            </div>
            <div class="command">
              <code>{{ ways[way].command }}</code>
              <button @click="copy">{{ copied ? 'Copied' : 'Copy' }}</button>
            </div>
          </div>
          <div class="links">
            <a class="main" :href="withBase('/quickstart')">Quickstart</a>
            <a :href="withBase('/installation')">More ways to install</a>
          </div>
        </div>
        <figure>
          <div class="screen">
            <p><b class="ok">● CONNECTED</b> <b>Frankfurt</b><span>129 ms<i>, checked just now</i></span></p>
            <p class="dim">Used by browsers and most apps</p>
            <p class="tabs"><b>[Servers]</b> <i>Subscriptions</i> <i>Settings</i> <i>Updates</i> <i>Help</i></p>
            <p class="line dim">Name<span>Delay, fastest first</span></p>
            <p v-for="([name, ms], i) in servers" :key="name" :class="{ selected: !i }">
              {{ i ? '\u00a0' : '●' }} {{ name }}<span>{{ ms }} ms</span>
            </p>
            <p class="line dim">Log<span>live</span></p>
            <p v-for="[time, site, to] in visits" :key="time" class="visit">
              <i class="dim">{{ time }}</i> {{ site }}<span :class="to">{{ to }}</span>
            </p>
            <p class="line keys"><b>f</b> fastest <b>d</b> disconnect <b>/</b> search <b>?</b> all actions</p>
          </div>
          <figcaption>The terminal interface, with example servers</figcaption>
        </figure>
      </div>
    </section>

    <section class="features">
      <div class="inner">
        <a v-for="[title, text, link] in features" :key="title" :href="withBase(link)">
          <h2>{{ title }}</h2>
          <p>{{ text }}</p>
        </a>
      </div>
    </section>

    <section class="scripts">
      <div class="inner">
        <div>
          <h2>Everything also works as a command</h2>
          <p>
            Each command can print JSON and ends with a clear exit code, so scripts and AI agents
            can use v2rayr as well as you can.
          </p>
          <a :href="withBase('/guides/automation')">Automation guide</a>
        </div>
        <pre><code><i>$</i> v2rayr sub add https://example.com/sub
<i>$</i> v2rayr connect --fastest
<i>$</i> v2rayr status --check --output json
{
  "state": "connected",
  "server": "Frankfurt",
  "delay_ms": 129,
  "working": true,
  <i>...</i>
}</code></pre>
      </div>
    </section>

    <section class="facts">
      <div class="inner">
        <h2>What it supports</h2>
        <dl>
          <div v-for="[name, text] in facts" :key="name">
            <dt>{{ name }}</dt>
            <dd>{{ text }}</dd>
          </div>
        </dl>
      </div>
    </section>

    <footer>
      <div class="inner">
        <span>v2rayR is free software under the GPL-3.0. It is a client and does not include servers.</span>
        <a href="https://github.com/Art4Man/v2rayR-cli">GitHub</a>
        <a :href="withBase('/troubleshooting')">Troubleshooting</a>
      </div>
    </footer>
  </div>
</template>

<style scoped>
.home { --field: #0a5563; --deep: #073b46; --sun: #ffc845; }
.inner { max-width: 1240px; margin: 0 auto; padding-inline: max(5vw, 16px); }
h1, h2 { font-weight: 700; letter-spacing: -0.02em; text-wrap: balance; }
h2 { font-size: 24px; line-height: 1.2; }
p { margin: 0; }
i { font-style: normal; }

.hero { background: var(--field); color: #fff; overflow: hidden; }
.hero .inner { display: grid; grid-template-columns: minmax(0, 1fr) minmax(0, 1.1fr); gap: 56px; align-items: center; padding-block: clamp(40px, 6vw, 88px); }
h1 { font-size: clamp(34px, 4.2vw, 52px); line-height: 1.06; }
.intro > p { margin-top: 20px; font-size: 18px; line-height: 1.55; color: #d9eaed; max-width: 34em; }

.install { margin-top: 28px; }
.ways { display: flex; flex-wrap: wrap; gap: 4px 20px; }
.ways button { min-height: 44px; font-size: 15px; color: #d9eaed; border-bottom: 3px solid transparent; }
.ways button[aria-pressed='true'] { color: #fff; font-weight: 600; border-color: var(--sun); }
.command { display: flex; align-items: center; margin-top: 8px; background: var(--deep); border-radius: 8px; }
.command code { flex: 1; min-width: 0; overflow-x: auto; white-space: nowrap; padding: 14px 16px; font-size: 14px; color: #fff; }
.command button { flex: none; min-height: 48px; padding: 0 18px; font-weight: 600; font-size: 14px; color: var(--sun); }

.links { display: flex; flex-wrap: wrap; align-items: center; gap: 12px 24px; margin-top: 24px; }
.links a { min-height: 44px; display: inline-flex; align-items: center; color: #fff; font-weight: 600; text-decoration: underline; text-underline-offset: 4px; }
.links .main { background: var(--sun); color: #1d1a10; padding: 0 22px; border-radius: 8px; text-decoration: none; }
a:focus-visible, button:focus-visible { outline: 3px solid var(--sun); outline-offset: 2px; }

figure { margin: 0; }
figcaption { margin-top: 12px; font-size: 14px; color: #d9eaed; }
.screen { background: #101a1c; color: #e6eeef; border-radius: 10px; padding: 18px 0; font: 14px/1.75 var(--vp-font-family-mono); box-shadow: 0 24px 0 -8px var(--deep); }
.screen p { display: flex; gap: 0 1ch; padding-inline: 20px; white-space: nowrap; }
.screen span { margin-left: auto; padding-left: 1ch; }
.screen .ok { color: #5fd38d; }
.screen .dim { color: #93a7aa; }
.screen .tabs { gap: 2ch; margin-top: 8px; overflow: hidden; }
.screen .line { border-top: 1px solid #34474a; margin-top: 8px; padding-top: 6px; }
.screen .selected { background: #6fd0dd; color: #0b1a1c; font-weight: 600; }
.screen .visit { overflow: hidden; }
.screen .direct { color: #6fd0dd; }
.screen .blocked { color: #ff9b8a; }
.screen .keys { flex-wrap: wrap; }
.screen .keys b { color: #6fd0dd; }

.features .inner { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); column-gap: 56px; padding-block: clamp(32px, 5vw, 72px); }
.features a { display: block; padding-block: 28px; border-top: 1px solid var(--vp-c-divider); }
.features a:nth-child(-n + 2) { border-top: 0; }
.features a:hover h2 { color: var(--vp-c-brand-1); text-decoration: underline; text-underline-offset: 5px; }
.features p { margin-top: 10px; font-size: 17px; line-height: 1.6; color: var(--vp-c-text-2); max-width: 36em; }

.scripts { background: var(--sun); color: #1d1a10; }
.scripts .inner { display: grid; grid-template-columns: minmax(0, 1fr) minmax(0, 1.1fr); gap: 56px; align-items: center; padding-block: clamp(32px, 5vw, 72px); }
.scripts h2, .facts h2 { font-size: clamp(26px, 3vw, 36px); line-height: 1.1; }
.scripts p { margin-top: 14px; font-size: 17px; line-height: 1.6; }
.scripts a { display: inline-flex; align-items: center; min-height: 44px; margin-top: 8px; font-weight: 600; text-decoration: underline; text-underline-offset: 4px; }
.scripts a:focus-visible { outline-color: #1d1a10; }
.scripts pre { margin: 0; overflow-x: auto; background: #101a1c; color: #e6eeef; border-radius: 10px; padding: 20px; font: 14px/1.7 var(--vp-font-family-mono); }
.scripts pre i { color: #93a7aa; }

.facts .inner { padding-block: clamp(32px, 5vw, 72px); }
dl { margin: 20px 0 0; }
dl div { display: grid; grid-template-columns: 11em minmax(0, 1fr); gap: 4px 24px; padding-block: 14px; border-top: 1px solid var(--vp-c-divider); font-size: 17px; line-height: 1.55; }
dt { font-weight: 600; }
dd { margin: 0; color: var(--vp-c-text-2); }

footer { background: var(--deep); color: #d9eaed; font-size: 15px; }
footer .inner { display: flex; flex-wrap: wrap; align-items: center; gap: 4px 28px; padding-block: 24px; }
footer span { margin-right: auto; }
footer a { min-height: 44px; display: inline-flex; align-items: center; text-decoration: underline; text-underline-offset: 4px; }

@media (max-width: 960px) {
  .hero .inner, .scripts .inner { grid-template-columns: minmax(0, 1fr); gap: 36px; }
}
@media (max-width: 640px) {
  .features .inner { grid-template-columns: minmax(0, 1fr); }
  .features a:nth-child(2) { border-top: 1px solid var(--vp-c-divider); }
  .screen { font-size: 12px; }
  .screen p { padding-inline: 12px; }
  .screen .visit i, .screen span i, .screen .tabs i:nth-of-type(n + 3) { display: none; }
  dl div { grid-template-columns: minmax(0, 1fr); }
}
</style>
