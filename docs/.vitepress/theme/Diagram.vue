<script setup>
import { onMounted, ref, watch } from 'vue'
import { useData } from 'vitepress'

const props = defineProps({ code: String })
const { isDark } = useData()
const svg = ref('')

async function draw() {
  const { default: mermaid } = await import('mermaid')
  mermaid.initialize({ startOnLoad: false, theme: isDark.value ? 'dark' : 'neutral', themeVariables: { fontSize: '20px' } })
  svg.value = (await mermaid.render('diagram', decodeURIComponent(props.code))).svg
}
onMounted(draw)
watch(isDark, draw)
</script>

<template>
  <div class="diagram" v-html="svg" />
</template>
