<script>
  import { root } from './paths.js';
  let { ru } = $props();
</script>

<a class="brand" href="{root(ru)}/" aria-label={ru ? 'Главная Keldryon' : 'Keldryon home'}>
  <svg width="36" height="33" viewBox="0 0 35 32" aria-hidden="true">
    <path fill="currentColor" d="M0 29 15 2h4l-8 15h4L23 3h5L18 21h-8l-5 8Z" />
    <path fill="#f37d46" d="M9 29 12 24h8l7-12 8 17h-6l-3-6-3 6Z" />
  </svg>Keldryon
</a>
