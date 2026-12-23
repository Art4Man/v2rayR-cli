import DefaultTheme from 'vitepress/theme-without-fonts'
import Diagram from './Diagram.vue'
import Home from './Home.vue'
import './style.css'

export default {
  extends: DefaultTheme,
  enhanceApp({ app }) {
    app.component('Diagram', Diagram)
    app.component('Home', Home)
  },
}
