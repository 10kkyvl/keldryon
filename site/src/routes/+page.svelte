<script>
  import {
    ArrowRight,
    ArrowUpRight,
    Play,
    Terminal,
    BookOpen,
    Bot,
    Braces,
    RotateCcw
  } from '@lucide/svelte';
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
      'Clone the repository and run a three-client demo with stable Rust. No database or account required.',
      'git clone ' + repo + '.git\ncd keldryon\ncargo run --locked -- demo',
      'install'
    ],
    [
      'TypeScript',
      'From the checkout, test the Node 26 guest client against a temporary WebSocket server with Python 3.11+.',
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
    <img
      src="{base}/valley.png"
      fetchpriority="high"
      alt="Two pixel adventurers relay a message through a server tower in a mountain valley."
    />
    <svg viewBox="0 0 640 264" aria-hidden="true">
      <path class="route" d="M364 183V137H428M472 137H570V161" />
      {#if phase === 'playing'}<rect class="packet" width="6" height="6" x="-3" y="-3" />{/if}
    </svg>
    {#if phase !== 'idle'}<span class="bubble">{data.fixture.send.text}</span>{/if}
    <button class="replay" disabled={phase === 'playing'} onclick={replay} aria-live="polite">
      {#if phase === 'done'}<RotateCcw size={15} />Replay message{:else}<Play
          size={14}
          fill="currentColor"
        />{phase === 'idle' ? 'Play room demo' : 'Relaying hello…'}{/if}
    </button>
  </div>
  <div class="wrap hero-content">
    <div class="status"><span></span> v{data.version} <i></i> Local alpha</div>
    <h1>Multiplayer,<br />built in Rust.</h1>
    <p>
      Run a game backend on your own machine. Start with a WebSocket room, then add matchmaking, player
      accounts and dedicated servers.
    </p>
    <div class="actions">
      <a class="btn" href={guide('install')}>Get started <ArrowRight size={18} /></a>
      <a class="btn light" href={guide('')}><BookOpen size={18} /> Explore docs</a>
    </div>
  </div>
</section>
<section class="wrap start" id="quickstart">
  <div>
    <h2>Try it locally</h2>
    <p>{trial[1]}</p>
    <a class="link" href={guide(trial[3])}>Read the guide <ArrowRight size={16} /></a>
  </div>
  <div class="shell">
    <div class="shelltabs">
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
<section class="wrap paths">
  <h2>Build your game</h2>
  <div>
    <a href={guide('')}>
      <BookOpen />
      <h3>Documentation <ArrowUpRight /></h3>
      <p>{data.guides} guides on rooms, persistence, regional workers and recovery.</p>
    </a>
    <a href="{base}/api/">
      <Braces />
      <h3>API reference <ArrowUpRight /></h3>
      <p>Explore request and response types for all {data.count} RPCs.</p>
    </a>
    <a href="{base}/skills/">
      <Bot />
      <h3>AI skills <ArrowUpRight /></h3>
      <p>Give your assistant the steps for setup, clients and a dedicated match.</p>
    </a>
  </div>
</section>
