<script>
  import { ArrowRight, Play, Terminal, RotateCcw } from '@lucide/svelte';
  import Room from '../../lib/Room.svelte';
  import { root, guide, repo } from '../../lib/paths.js';
  import Copy from '../../lib/Copy.svelte';
  import { onDestroy } from 'svelte';
  let { data } = $props();
  let ru = $derived(data.ru);
  let base = $derived(root(ru));
  let phase = $state('idle');
  let timer;
  function replay() {
    phase = 'playing';
    timer = setTimeout(
      () => (phase = 'done'),
      matchMedia('(prefers-reduced-motion: reduce)').matches ? 0 : 1800
    );
  }
  onDestroy(() => clearTimeout(timer));
  let tab = $state(0);
  let trials = $derived([
    [
      ru ? 'Комната' : 'First room',
      ru
        ? 'Нужны только Git и стабильный Rust. Два игрока обменяются сообщением. Третий в соседней комнате его не получит.'
        : 'All you need is Git and stable Rust. Two players exchange a message. A third player in the next room never sees it.',
      'git clone ' + repo + '.git\ncd keldryon\ncargo run --locked -- demo',
      'install'
    ],
    [
      'TypeScript',
      ru
        ? 'Запустите гостевой клиент из папки проекта. Нужны Node 26 и Python 3.11+ для тестового сервера.'
        : 'Connect a guest to a temporary WebSocket server. Run from the checkout with Node 26 and Python 3.11+.',
      'cargo build --locked\npython3 -B tools/guest.py',
      'sdk'
    ],
    [
      'Arena',
      ru
        ? 'На Linux или macOS запустите гонку для двух игроков. Python 3.11+ запускает клиентов, а сервер на Rust ведёт гонку.'
        : 'Run a two-player race in its own Rust process. Use Python 3.11+ from the project root on Linux or macOS.',
      'cargo build --locked\npython3 -B tools/arena.py',
      'arena'
    ],
    [
      'Godot',
      ru
        ? 'Два клиента Godot 4.8 сыграют матч без окон. Для проверки нужны Python 3.11+ и утилиты PostgreSQL 16.'
        : 'Run two Godot 4.8 clients headlessly. The test launcher needs Python 3.11+ and PostgreSQL 16 tools.',
      'cargo build --locked\npython3 -B tools/godot.py --require-engine',
      'godot'
    ]
  ]);
  let trial = $derived(trials[tab]);
</script>

<svelte:head>
  <title>Keldryon · {ru ? 'Игровой сервер на Rust' : 'Multiplayer game backend in Rust'}</title>
</svelte:head>
<section class="hero">
  <div class={['valley', { done: phase === 'done' }]}>
    <div
      class="landscape"
      role="img"
      aria-label={ru
        ? 'Два игрока обмениваются сообщением через башню-сервер в горах.'
        : 'Two players relay a message through a server tower in a mountain valley.'}
    ></div>
    <svg viewBox="0 0 640 264" aria-hidden="true">
      <path class="route" d="M364 183V137H428M472 137H570V161" />
      {#if phase === 'playing'}<rect class="packet" width="6" height="6" x="-3" y="-3" />{/if}
    </svg>
    {#if phase !== 'idle'}<span class="bubble">{data.frames[2].send.text}</span>{/if}
    <button class="replay" disabled={phase === 'playing'} onclick={replay} aria-live="polite">
      {#if phase === 'done'}<RotateCcw size={15} />{ru ? 'Повторить' : 'Replay message'}{:else}<Play
          size={14}
          fill="currentColor"
        />{phase === 'idle'
          ? ru
            ? 'Путь сообщения'
            : 'Watch “hello” travel'
          : ru
            ? 'Передаём…'
            : 'Relaying hello…'}{/if}
    </button>
  </div>
  <div class="wrap hero-content">
    <a class="status" href="{base}/changes/">
      <svg viewBox="0 0 17 16" width="21" height="20" aria-hidden="true" shape-rendering="crispEdges">
        <path fill="currentColor" d="M2 1H4V14H7V16H0V14H2Z" />
        <path fill="#f47b40" d="M4 2H9V3H13V2H16V9H13V10H9V9H4Z" />
        <path fill="#ffcb74" d="M4 2H9V3H4ZM13 2H16V3H13Z" />
      </svg>
      v{data.version} · {ru ? 'Локальная альфа' : 'Local alpha'}
    </a>
    <h1>
      {#if ru}Свой сервер<br />для игры{:else}Self-hosted<br />multiplayer{/if}<span>.</span>
    </h1>
    <p>
      {ru
        ? 'Keldryon — игровой сервер на Rust. Запустите комнату без базы данных. Добавьте PostgreSQL для аккаунтов, подбора игроков и сохранений.'
        : 'Keldryon is a Rust backend for games. Run your first room without a database. Add PostgreSQL when you need accounts, matchmaking and saves.'}
    </p>
    <div class="actions">
      <a class="btn" href={guide('install', ru)}>
        {ru ? 'Установить' : 'Install Keldryon'}
        <ArrowRight size={18} />
      </a>
      <a class="manual" href={guide('', ru)}>{ru ? 'Документация' : 'Read the docs'}</a>
    </div>
  </div>
</section>
<section class="wrap start" id="quickstart">
  <div>
    <h2>{ru ? 'Локальный запуск' : 'Run it locally'}</h2>
    <p>{trial[1]}</p>
    <a class="link" href={guide(trial[3], ru)}>
      {ru
        ? ['Как установить', 'Подключение TypeScript', 'Правила гонки', 'Настройка Godot'][tab]
        : tab === 0
          ? 'Installation guide'
          : trial[0] + ' guide'}
      <ArrowRight size={16} />
    </a>
  </div>
  <div class="shell">
    <div class="shelltabs" role="group" aria-label={ru ? 'Выберите пример' : 'Choose a local example'}>
      {#each trials as t, i}
        <button aria-pressed={i === tab} onclick={() => (tab = i)}>{t[0]}</button>
      {/each}
    </div>
    <div class="screen">
      <div class="code-bar">
        <span><Terminal size={16} />{ru ? 'Терминал' : 'Terminal'}</span>{#key tab}<Copy
            {ru}
            text={trial[2]}
          />{/key}
      </div>
      <pre>{#each trial[2].split('\n') as line}<span class="cmd"><b>$</b>{line}</span>{/each}</pre>
    </div>
  </div>
</section>
<Room {ru} frames={data.frames} />
