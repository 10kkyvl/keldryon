<script>
  import Copy from './Copy.svelte';
  import { onMount } from 'svelte';
  import { repo } from './paths.js';
  let { ru, code, full = false } = $props();
  const languages = [
    ['Lua', 'lua', 'profile.lua', 'Lua 5.4 · LuaSocket · dkjson'],
    ['TypeScript', 'ts', 'profile.mts', 'Node 26'],
    ['Go', 'go', 'profile.go', 'Go 1.26'],
    ['Rust', 'rust', 'rust/src/main.rs', 'Rust 2024 · ureq · serde_json']
  ];
  let index = $state(1);
  let item = $derived(languages[index]);
  onMount(() => {
    try {
      const saved = localStorage.getItem('keldryon.example');
      const found = languages.findIndex((l) => l[1] === saved);
      if (found >= 0) index = found;
    } catch {}
  });
  function select(i) {
    index = i;
    try {
      localStorage.setItem('keldryon.example', languages[i][1]);
    } catch {}
  }
</script>

<div class={['sample', { full }]}>
  <div class="shelltabs" role="group" aria-label={ru ? 'Язык примера' : 'Example language'}>
    {#each languages as lang, i}
      <button aria-pressed={index === i} onclick={() => select(i)}>{lang[0]}</button>
    {/each}
  </div>
  {#if full}
    <p>
      {item[3]} ·
      <a href="{repo}/blob/main/examples/http/{item[2]}">{ru ? 'Файл на GitHub' : 'File on GitHub'}</a>
    </p>
    <div class="snippet">
      <div class="code-bar">
        {ru ? 'Тестовая база' : 'Disposable database'}
        {#key index}<Copy
            {ru}
            text={'cargo build --locked\npython3 -B tools/examples.py ' + item[1]}
          />{/key}
      </div>
      <pre><code>cargo build --locked{'\n'}python3 -B tools/examples.py {item[1]}</code></pre>
    </div>
  {/if}
  {#key index}
    <div class="snippet">
      <div class="code-bar">{full ? item[2] : item[0]} <Copy {ru} text={code[index]} /></div>
      <pre><code
          >{#each code[index].split(/("[^"\n]*"|'[^'\n]*'|\b(?:async|function|fn|let|local|const|func|return|await|true|false|if|import|use|package)\b)/g) as word, i}{#if i % 2}<span
                class={{ quoted: word.startsWith('"') || word.startsWith("'") }}>{word}</span
              >{:else}{word}{/if}{/each}</code
        ></pre>
    </div>
  {/key}
</div>

<style>
  .sample {
    margin: 24px 0;
  }
  .sample p {
    margin: 10px 0 14px;
    font-size: 14px;
    color: var(--muted);
  }
  .sample a {
    color: var(--pine);
  }
  .shelltabs {
    justify-content: flex-start;
    gap: clamp(10px, 3vw, 28px);
    margin: 0 0 13px;
  }
  .snippet + .snippet {
    margin-top: 15px;
  }
  .sample pre {
    line-height: 1.65;
    tab-size: 2;
  }
  .sample:not(.full) pre {
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  span {
    color: #ffb57b;
  }
  .quoted {
    color: #98e5c7;
  }
</style>
