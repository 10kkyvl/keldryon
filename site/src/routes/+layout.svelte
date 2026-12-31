<script>
  import '../styles.css';
  import '../content.css';
  import '../themes.css';
  import { onMount } from 'svelte';
  import { page } from '$app/state';
  import { afterNavigate } from '$app/navigation';
  import { Menu, X, ArrowUpRight, Sun, Moon } from '@lucide/svelte';
  import { base, repo, origin, guide } from '../lib/paths.js';
  import Brand from '../lib/Brand.svelte';
  import Search from '../lib/Search.svelte';
  let { data, children } = $props();
  let menu = $state(false);
  let dark = $state(true);
  onMount(() => {
    dark = document.documentElement.dataset.theme === 'dark';
  });
  function switchTheme() {
    dark = !dark;
    const theme = dark ? 'dark' : 'light';
    document.documentElement.dataset.theme = theme;
    document.querySelector('meta[name="theme-color"]').content = dark ? '#0b1821' : '#f9faf5';
    try {
      localStorage.setItem('keldryon.theme', theme);
    } catch {
      // Private sessions can restrict storage.
    }
  }
  afterNavigate(() => (menu = false));
  const nav = [
    ['Docs', '/docs/'],
    ['API', '/api/'],
    ['AI skills', '/skills/'],
    ['Changelog', '/changes/']
  ];
</script>

<svelte:head>
  <link rel="canonical" href={origin + page.url.pathname} />
  <meta
    name="description"
    content="Build multiplayer games with Keldryon, an Apache-2.0 Rust backend for local rooms, matchmaking, persistent accounts and dedicated game servers."
  />
</svelte:head>
<a href="#main" class="skip">Skip to content</a>
<header class="top">
  <div class="wrap bar">
    <Brand />
    <nav class={{ opened: menu }} aria-label="Main">
      {#each nav as [name, path]}
        <a
          href={base + path}
          aria-current={page.url.pathname.startsWith(base + path) ? 'page' : undefined}
          onclick={() => (menu = false)}
        >
          {name}
        </a>
      {/each}
    </nav>
    <div class="tools">
      <Search />
      <button
        class="theme"
        onclick={switchTheme}
        aria-label={dark ? 'Switch to light theme' : 'Switch to dark theme'}
        title={dark ? 'Switch to light theme' : 'Switch to dark theme'}
      >
        {#if dark}<Sun size={19} />{:else}<Moon size={19} />{/if}
      </button>
      <a class="github" href={repo}>GitHub <ArrowUpRight size={16} /></a>
      <button class="mobile" aria-expanded={menu} aria-label="Menu" onclick={() => (menu = !menu)}>
        {#if menu}<X />{:else}<Menu />{/if}
      </button>
    </div>
  </div>
</header>
<main id="main">{@render children()}</main>
<footer>
  <div class="wrap foot">
    <Brand />
    <span>v{data.version} · Local alpha</span>
    <a href={guide('install-ru')}>Установка на русском</a>
    <a href="{base}/llms.txt" data-sveltekit-reload>llms.txt</a>
    <a href={repo}>GitHub</a>
    <a href="{repo}/blob/main/PRIVACY.md">Privacy</a>
    <a href="{repo}/blob/main/SECURITY.md">Security</a>
    <a href="{repo}/blob/main/LICENSE">Apache-2.0</a>
    <a href="{base}/notices.txt" data-sveltekit-reload>Credits</a>
  </div>
</footer>
