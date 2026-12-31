<script>
  import Copy from './Copy.svelte';
  import { onMount } from 'svelte';
  import { repo, guide } from './paths.js';
  let { ru, code, full = false } = $props();
  const languages = [
    ['Lua', 'lua', 'Lua 5.4 · LuaSocket · dkjson'],
    ['TypeScript', 'ts', 'Node 26'],
    ['Go', 'go', 'Go 1.26'],
    ['Rust', 'rust', 'Rust 2024 · Cargo'],
    ['Godot', 'godot', 'Godot 4.8 · GDScript']
  ];
  const modes = { sdk: 'SDK', guest: 'WebSocket', http: 'HTTP' };
  let mode = $state('sdk');
  let chosen = $state(1);
  let index = $derived(chosen < code[mode].length ? chosen : 1);
  let item = $derived(code[mode][index]);
  let lang = $derived(languages[index]);
  onMount(() => {
    const update = (event) => {
      chosen = event.detail;
    };
    window.addEventListener('keldryon:language', update);
    try {
      const saved = localStorage.getItem('keldryon.example');
      const found = languages.findIndex((l) => l[1] === saved);
      if (found >= 0) chosen = found;
    } catch {
      /* Preferences are optional. */
    }
    return () => window.removeEventListener('keldryon:language', update);
  });
  function select(i) {
    window.dispatchEvent(new CustomEvent('keldryon:language', { detail: i }));
    try {
      localStorage.setItem('keldryon.example', languages[i][1]);
    } catch {
      /* Optional. */
    }
  }
</script>

{#snippet block(label, source)}
  <div class="snippet">
    <div class="code-bar"><span>{label}</span><Copy {ru} text={source.text} /></div>
    <pre><code class="syntax">{@html source.html}</code></pre>
  </div>
{/snippet}

<div class={['sample', { full }]}>
  <div class="switches">
    <div class="shelltabs" role="group" aria-label={ru ? 'Язык примера' : 'Example language'}>
      {#each languages.slice(0, code[mode].length) as language, i}
        <button aria-pressed={index === i} onclick={() => select(i)}>{language[0]}</button>
      {/each}
    </div>
    {#if Object.keys(code).length > 1}<div
        class="modes"
        role="group"
        aria-label={ru ? 'Способ подключения' : 'Connection method'}
      >
        {#each Object.keys(code) as key}
          <button aria-pressed={mode === key} onclick={() => (mode = key)}>{modes[key]}</button>
        {/each}
      </div>{/if}
  </div>
  {#key item}
    {#if full}
      <p>
        {lang[2]}{mode === 'guest' && index === 0 ? ' · luaossl' : ''} ·
        <a href="{repo}/blob/main/{item.file}">{ru ? 'Файл на GitHub' : 'File on GitHub'}</a>
      </p>
      {@render block(
        mode === 'guest'
          ? ru
            ? 'Без базы данных'
            : 'No database'
          : ru
            ? 'Тестовая база'
            : 'Disposable database',
        item.command
      )}
      {@render block(item.file.split('/').at(-1), item)}
    {:else}
      {@render block(lang[0] + ' · ' + modes[mode], item)}
      {#if item.setup}
        <details>
          <summary>{ru ? 'Как создать клиент' : 'Create the client'}</summary>
          {@render block(lang[0], item.setup)}
        </details>
      {:else}
        <a class="helper" href={guide('clients', ru) + '#example'}>
          {ru ? 'Вкладка HTTP содержит функцию rpc' : 'Find the rpc helper on the HTTP tab'}
        </a>
      {/if}
    {/if}
  {/key}
</div>

<style>
  .sample {
    margin: 22px 0;
    min-width: 0;
  }
  .sample p,
  .helper,
  summary {
    font-size: 14px;
  }
  .sample p {
    margin: 10px 0 14px;
    color: var(--muted);
  }
  .sample a,
  summary {
    color: var(--pine);
  }
  .switches {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px 22px;
    flex-wrap: wrap;
    border-bottom: 1px solid var(--line);
    margin-bottom: 16px;
  }
  .shelltabs {
    justify-content: flex-start;
    gap: clamp(10px, 1.8vw, 23px);
    margin: 0;
    border: 0;
  }
  .shelltabs button {
    font-size: clamp(12px, 3.6vw, 14px);
    padding-inline: 0;
  }
  .modes {
    display: flex;
    border-radius: 7px;
    padding: 3px;
    background: var(--line);
    margin-bottom: 8px;
  }
  .modes button {
    font: bold 12px var(--display);
    border-radius: 5px;
    padding: 5px 9px;
    color: var(--muted);
  }
  .modes button[aria-pressed='true'] {
    background: var(--pine);
    color: var(--bg, #fff);
  }
  :global(html[data-theme='dark']) .modes button[aria-pressed='true'] {
    color: #081721;
  }
  :global(html[data-theme='light']) .modes button[aria-pressed='true'] {
    color: white;
  }
  .snippet + .snippet {
    margin-top: 15px;
  }
  .sample pre {
    line-height: 1.68;
    tab-size: 4;
  }
  .sample:not(.full) pre {
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  summary {
    cursor: pointer;
    font-weight: 650;
  }
  details,
  .helper {
    display: block;
    margin-top: 12px;
  }
  details[open] summary {
    margin-bottom: 12px;
  }
  @media (max-width: 690px) {
    .switches {
      align-items: flex-start;
      flex-direction: column-reverse;
      gap: 0;
    }
    .shelltabs {
      width: 100%;
      justify-content: space-between;
    }
  }
</style>
