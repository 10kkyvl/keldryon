<script>
  import Copy from '../../../lib/Copy.svelte';
  import { guide, repo } from '../../../lib/paths.js';
  import { afterNavigate } from '$app/navigation';
  import { List } from '@lucide/svelte';
  let { data } = $props();
  let selected = $derived(data.selected);
  let query = $state('');
  let show = $state(false);
  let list = $derived(data.methods.filter((m) => m.name.includes(query.toLowerCase().trim())));
  afterNavigate(() => (show = false));
</script>

<svelte:head><title>{selected.name} · RPC reference · Keldryon</title></svelte:head>
<div class="wrap docgrid rpc">
  <button class="sidemenu" aria-expanded={show} onclick={() => (show = !show)}>
    <List size={18} />Browse {data.methods.length} operations
  </button>
  <aside class={{ show }} aria-label="Operations">
    <div class="filter">
      <input
        type="search"
        aria-label="Filter operations"
        placeholder="Filter {data.methods.length} RPCs"
        bind:value={query}
      />
    </div>
    {#each list as method, i}
      {#if list[i - 1]?.module !== method.module}<h3>{method.module}</h3>{/if}
      <a
        class={{ active: selected.name === method.name }}
        href={method.url}
        onclick={() => (show = false)}
      >
        {method.name}
      </a>
    {:else}<p>No matching operations.</p>{/each}
  </aside>
  <div class="reading">
    <div class="docbar">
      <span>API reference</span><a href="{repo}/blob/main/api/{selected.module}.json">
        Source schema ↗
      </a>
    </div>
    <article>
      <h1>{selected.name}</h1>
      <div class="request">
        <strong>POST</strong> <code>/v1/rpc/{selected.name}</code><Copy
          compact
          text={'/v1/rpc/' + selected.name}
          label="Copy endpoint"
        />
      </div>
      <p>
        Send JSON to your local server. Check <a href={guide('api')}>credentials and errors</a> before
        making a request. Read the
        <a
          href={guide(
            selected.module === 'admin'
              ? 'console'
              : selected.module === 'stream'
                ? 'notifications'
                : selected.module
          )}
        >
          {selected.module} guide
        </a> for behavior.
      </p>
      {#each Object.entries(selected.schema) as [key, shape]}
        <h2>{key === 'input' ? 'Request' : 'Response'} schema</h2>
        <div class="snippet">
          <div class="code-bar">JSON shape <Copy text={JSON.stringify(shape, null, 2)} /></div>
          <pre><code>{JSON.stringify(shape, null, 2)}</code></pre>
        </div>
      {/each}
      <p>
        These are types. A <code>?</code> after a key means the field is optional. After a type, it allows
        null. A one-item array describes each element.
      </p>
    </article>
  </div>
</div>
