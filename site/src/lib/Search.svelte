<script>
  import { onMount, tick } from 'svelte';
  import { Search, X, CornerDownLeft } from '@lucide/svelte';
  import { root } from './paths.js';
  let { ru } = $props();
  let dialog, field;
  let shortcut = $state('Ctrl K');
  onMount(() => {
    if (/Mac|iPad|iPhone/.test(navigator.platform)) shortcut = '⌘ K';
  });
  let query = $state('');
  let records = $state([]);
  let message = $state('');
  let selected = $state(0);
  let matches = $derived.by(() => {
    const q = query.trim().toLowerCase();
    const words = q.split(/\s+/);
    if (!q)
      return records.filter((r) =>
        [
          'Installation',
          'Установка',
          'Первое сохранение',
          'Save your first profile',
          'Комнаты WebSocket',
          'Вход и сессии',
          'Гонка в реальном времени',
          'WebSocket rooms',
          'TypeScript',
          'Authentication',
          'Godot',
          'Real-time race'
        ].includes(r.title)
      );
    return records
      .map((r) => {
        const title = r.title.toLowerCase();
        const hay = title + ' ' + r.type.toLowerCase() + ' ' + r.body.toLowerCase();
        const score =
          title === q
            ? 100
            : title.startsWith(q)
              ? 80
              : title.includes(q)
                ? 60
                : words.every((w) => hay.includes(w))
                  ? 1 + words.filter((w) => title.includes(w)).length
                  : 0;
        return { ...r, score };
      })
      .filter((r) => r.score)
      .sort((a, b) => b.score - a.score)
      .slice(0, 10);
  });
  async function open() {
    query = '';
    selected = 0;
    dialog.showModal();
    field.focus();
    if (!records.length) {
      message = ru ? 'Загружаем индекс…' : 'Loading the search index…';
      try {
        const res = await fetch(root(ru) + '/search.json');
        if (!res.ok) throw Error();
        records = await res.json();
        message = '';
      } catch {
        message = ru
          ? 'Поиск недоступен. Откройте его ещё раз.'
          : 'Search unavailable. Close and try again.';
      }
    }
  }
  async function key(event) {
    if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'k') {
      event.preventDefault();
      return dialog.open ? dialog.close() : open();
    }
    if (!dialog.open || !matches.length || event.target !== field) return;
    if (event.key === 'Enter') {
      event.preventDefault();
      dialog.querySelectorAll('a')[selected]?.click();
    }
    if (['ArrowUp', 'ArrowDown'].includes(event.key)) {
      event.preventDefault();
      selected = (selected + (event.key === 'ArrowDown' ? 1 : -1) + matches.length) % matches.length;
      await tick();
      dialog.querySelectorAll('a')[selected]?.scrollIntoView({ block: 'nearest' });
    }
  }
</script>

<svelte:window onkeydown={key} />
<button
  class="search"
  onclick={open}
  aria-label={ru ? 'Поиск по документации' : 'Search documentation'}
>
  <Search size={17} /><span>{ru ? 'Поиск' : 'Search'}</span><kbd>{shortcut}</kbd>
</button>
<dialog
  bind:this={dialog}
  aria-label={ru ? 'Поиск по руководствам, навыкам и RPC' : 'Search docs, skills and RPCs'}
>
  <div class="searchline">
    <Search size={21} /><input
      bind:this={field}
      type="search"
      placeholder={ru ? 'Руководства, RPC и навыки ИИ' : 'Search guides, RPCs and AI skills'}
      aria-label={ru ? 'Поисковый запрос' : 'Search query'}
      bind:value={query}
      oninput={() => (selected = 0)}
    />
    <button aria-label={ru ? 'Закрыть поиск' : 'Close search'} onclick={() => dialog.close()}>
      <X size={21} />
    </button>
  </div>
  <div class="hits">
    {#each matches as item, i}
      <a href={item.url} class={{ chosen: i === selected }} onclick={() => dialog.close()}>
        <span>{item.title}</span><small>{item.type}</small>{#if i === selected}<CornerDownLeft
            size={14}
          />{/if}
      </a>
    {:else}<p>
        {message ||
          (ru
            ? 'Ничего не найдено. Попробуйте «комнаты» или «match.move».'
            : 'No matches. Try “rooms” or “match.move”.')}
      </p>{/each}
  </div>
</dialog>
