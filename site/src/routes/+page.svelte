<script>
  import { ArrowRight, Play, Terminal, RotateCcw } from '@lucide/svelte';
  import Room from '../lib/Room.svelte';
  import { base, guide, repo } from '../lib/paths.js';
  import Copy from '../lib/Copy.svelte';
  import { onDestroy } from 'svelte';
  let { data } = $props();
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
  const trials = [
    [
      'First room',
      'Use Git and stable Rust to run the demo. Two clients exchange a message while a third stays in a separate room.',
      'git clone ' + repo + '.git\ncd keldryon\ncargo run --locked -- demo',
      'install'
    ],
    [
      'TypeScript',
      'Connect a guest to a temporary WebSocket server. Run from the checkout with Node 26 and Python 3.11+.',
      'cargo build --locked\npython3 -B tools/guest.py',
      'sdk'
    ],
    [
      'Arena',
      'Run a two-player race in its own Rust process. Use Python 3.11+ from the project root on Linux or macOS.',
      'cargo build --locked\npython3 -B tools/arena.py',
      'arena'
    ],
    [
      'Godot',
      'From the checkout, start two headless Godot 4.7.2 clients. Install Python 3.11+ and PostgreSQL 16 tools first.',
      'cargo build --locked\npython3 -B tools/godot.py --require-engine',
      'godot'
    ]
  ];
  let trial = $derived(trials[tab]);
</script>

<svelte:head><title>Keldryon · Multiplayer game backend in Rust</title></svelte:head>
<section class="hero">
  <div class={['valley', { done: phase === 'done' }]}>
    <div
      class="landscape"
      role="img"
      aria-label="Two pixel adventurers relay a message through a server tower in a mountain valley."
    ></div>
    <svg viewBox="0 0 640 264" aria-hidden="true">
      <path class="route" d="M364 183V137H428M472 137H570V161" />
      {#if phase === 'playing'}<rect class="packet" width="6" height="6" x="-3" y="-3" />{/if}
    </svg>
    {#if phase !== 'idle'}<span class="bubble">{data.frames[2].send.text}</span>{/if}
    <button class="replay" disabled={phase === 'playing'} onclick={replay} aria-live="polite">
      {#if phase === 'done'}<RotateCcw size={15} />Replay message{:else}<Play
          size={14}
          fill="currentColor"
        />{phase === 'idle' ? 'Watch “hello” travel' : 'Relaying hello…'}{/if}
    </button>
  </div>
  <div class="wrap hero-content">
    <a class="status" href="{base}/changes/">
      <svg viewBox="0 0 17 16" width="21" height="20" aria-hidden="true" shape-rendering="crispEdges">
        <path fill="currentColor" d="M2 1H4V14H7V16H0V14H2Z" />
        <path fill="#f47b40" d="M4 2H9V3H13V2H16V9H13V10H9V9H4Z" />
        <path fill="#ffcb74" d="M4 2H9V3H4ZM13 2H16V3H13Z" />
      </svg>
      v{data.version} · Local alpha
    </a>
    <h1>Self-hosted<br />multiplayer<span>.</span></h1>
    <p>
      Keldryon is a Rust backend for games. Run your first room without a database, then add accounts,
      matchmaking and dedicated servers.
    </p>
    <div class="actions">
      <a class="btn" href={guide('install')}>Install Keldryon <ArrowRight size={18} /></a>
      <a class="manual" href={guide('')}>Read the docs</a>
    </div>
  </div>
</section>
<section class="wrap start" id="quickstart">
  <div>
    <h2>Run it locally</h2>
    <p>{trial[1]}</p>
    <a class="link" href={guide(trial[3])}>
      {tab === 0 ? 'Installation guide' : trial[0] + ' guide'}
      <ArrowRight size={16} />
    </a>
  </div>
  <div class="shell">
    <div class="shelltabs" role="group" aria-label="Choose a local example">
      {#each trials as t, i}
        <button aria-pressed={i === tab} onclick={() => (tab = i)}>{t[0]}</button>
      {/each}
    </div>
    <div class="screen">
      <div class="code-bar">
        <span><Terminal size={16} />Terminal</span>{#key tab}<Copy text={trial[2]} />{/key}
      </div>
      <pre>{#each trial[2].split('\n') as line}<span class="cmd"><b>$</b>{line}</span>{/each}</pre>
    </div>
  </div>
</section>
<Room frames={data.frames} />
