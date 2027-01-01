<script>
  import '../styles.css';
  import '../content.css';
  import '../themes.css';
  import { onMount } from 'svelte';
  import { page } from '$app/state';
  import { afterNavigate } from '$app/navigation';
  import { Menu, X, ArrowUpRight, Sun, Moon, Globe } from '@lucide/svelte';
  import { root, repo, origin } from '../lib/paths.js';
  import Brand from '../lib/Brand.svelte';
  import Search from '../lib/Search.svelte';
  let { data, children } = $props();
  let ru = $derived(data.ru);
  let base = $derived(root(ru));
  let path = $derived(page.url.pathname.slice(base.length));
  let menu = $state(false);
  let dark = $state(true);
  onMount(() => {
    dark = document.documentElement.dataset.theme === 'dark';
  });
  function save(key, value) {
    try {
      localStorage.setItem('keldryon.' + key, value);
    } catch {
      /* Optional preference. */
    }
  }
  function switchTheme() {
    dark = !dark;
    const theme = dark ? 'dark' : 'light';
    document.documentElement.dataset.theme = theme;
    document.querySelector('meta[name="theme-color"]').content = dark ? '#0b1821' : '#f9faf5';
    save('theme', theme);
  }
  afterNavigate(() => (menu = false));
  let themeTitle = $derived(
    dark
      ? ru
        ? 'Включить светлую тему'
        : 'Switch to light theme'
      : ru
        ? 'Включить тёмную тему'
        : 'Switch to dark theme'
  );
  const nav = [
    ['Docs', 'Документация', '/docs/'],
    ['API', 'API', '/api/'],
    ['AI skills', 'Навыки ИИ', '/skills/'],
    ['Examples', 'Примеры', '/docs/clients/#example']
  ];
</script>

<svelte:head>
  <link rel="canonical" href={origin + page.url.pathname} />
  <link rel="alternate" hreflang="en" href={origin + root(false) + path} />
  <link rel="alternate" hreflang="ru" href={origin + root(true) + path} />
  <meta
    name="description"
    content={ru
      ? 'Keldryon — сервер на Rust для многопользовательских игр. Комнаты, подбор игроков, сохранения и выделенные серверы. Лицензия Apache-2.0.'
      : 'Host multiplayer games with Keldryon, an Apache-2.0 Rust backend for rooms, matchmaking, player accounts and dedicated game servers.'}
  />
</svelte:head>
<a href="#main" class="skip">{ru ? 'К содержанию' : 'Skip to content'}</a>
<header class="top">
  <div class="wrap bar">
    <Brand {ru} />
    <nav class={{ opened: menu }} aria-label={ru ? 'Основное меню' : 'Main'}>
      {#each nav as [en, rus, href]}
        <a
          href={base + href}
          aria-current={(
            href.includes('#')
              ? path + page.url.hash === href
              : path.startsWith(href) && path !== '/docs/clients/'
          )
            ? 'page'
            : undefined}
          onclick={() => (menu = false)}
        >
          {ru ? rus : en}
        </a>
      {/each}
    </nav>
    <div class="tools">
      {#key ru}<Search {ru} />{/key}
      <a
        class="language"
        href={root(!ru) +
          path +
          ((path.startsWith('/docs/') && page.url.hash !== '#example') || path === '/changes/'
            ? ''
            : page.url.hash)}
        data-sveltekit-reload
        hreflang={ru ? 'en' : 'ru'}
        aria-label={ru ? 'Переключить на английский' : 'Switch to Russian'}
        title={ru ? 'Переключить на английский' : 'Switch to Russian'}
        onclick={() => save('lang', ru ? 'en' : 'ru')}
      >
        <Globe size={16} />{ru ? 'EN' : 'RU'}
      </a>
      <button class="theme" onclick={switchTheme} aria-label={themeTitle} title={themeTitle}>
        {#if dark}<Sun size={19} />{:else}<Moon size={19} />{/if}
      </button>
      <a class="github" href={repo}>GitHub <ArrowUpRight size={16} /></a>
      <button
        class="mobile"
        aria-expanded={menu}
        aria-label={ru ? 'Меню' : 'Menu'}
        onclick={() => (menu = !menu)}
      >
        {#if menu}<X />{:else}<Menu />{/if}
      </button>
    </div>
  </div>
</header>
<main id="main">{@render children()}</main>
<footer>
  <div class="wrap foot">
    <Brand {ru} />
    <span>v{data.version} · {ru ? 'Публичная альфа' : 'Public alpha'}</span>
    <a href={base + '/changes/'}>{ru ? 'Изменения' : 'Changelog'}</a>
    <a href={base + '/llms.txt'} data-sveltekit-reload>llms.txt</a>
    <a href={repo}>GitHub</a>
    <a href="{repo}/blob/main/PRIVACY.md">{ru ? 'Конфиденциальность' : 'Privacy'}</a>
    <a href="{repo}/blob/main/SECURITY.md">{ru ? 'Безопасность' : 'Security'}</a>
    <a href="{repo}/blob/main/LICENSE">Apache-2.0</a>
    <a href="{root(false)}/notices.txt" data-sveltekit-reload>{ru ? 'Лицензии' : 'Credits'}</a>
  </div>
</footer>
