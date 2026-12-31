<script>
  import Copy from '../../../../lib/Copy.svelte';
  import CodeTabs from '../../../../lib/CodeTabs.svelte';
  import { guide, repo } from '../../../../lib/paths.js';
  import { afterNavigate } from '$app/navigation';
  import { List } from '@lucide/svelte';
  let { data } = $props();
  let ru = $derived(data.ru);
  let selected = $derived(data.selected);
  let method = $derived(data.methods.find((m) => m.name === selected.name));
  let query = $state('');
  let show = $state(false);
  let list = $derived(
    data.methods.filter((m) =>
      (m.name + ' ' + m.module).toLowerCase().includes(query.toLowerCase().trim())
    )
  );
  afterNavigate(() => (show = false));
</script>

<svelte:head>
  <title>{selected.name} · {ru ? 'Справочник RPC' : 'RPC reference'} · Keldryon</title>
</svelte:head>
<div class="wrap docgrid rpc">
  <button class="sidemenu" aria-expanded={show} onclick={() => (show = !show)}>
    <List size={18} />{ru ? 'Все операции' : 'Browse operations'} ({data.methods.length})
  </button>
  <aside class={{ show }} aria-label={ru ? 'Операции' : 'Operations'}>
    <div class="filter">
      <input
        type="search"
        aria-label={ru ? 'Фильтр операций' : 'Filter operations'}
        placeholder={(ru ? 'Поиск по RPC' : 'Filter operations') + ' (' + data.methods.length + ')'}
        bind:value={query}
      />
    </div>
    {#each list as m, i}
      {#if list[i - 1]?.module !== m.module}<h3>{m.module}</h3>{/if}
      <a class={{ active: selected.name === m.name }} href={m.url} onclick={() => (show = false)}>
        {m.name}
      </a>
    {:else}<p>{ru ? 'Операций не найдено.' : 'No matching operations.'}</p>{/each}
  </aside>
  <div class="reading">
    <div class="docbar">
      <a href={guide(method.id, ru)}>{method.module}</a>
      <a href="{repo}/blob/main/api/{selected.module}.json">
        {ru ? 'Схема на GitHub' : 'Source schema'} ↗
      </a>
    </div>
    <article>
      <h1>{selected.name}</h1>
      <p>{data.summary}</p>
      <div class="request">
        <strong>POST</strong> <code>/v1/rpc/{selected.name}</code>
        {#key selected.name}<Copy
            compact
            {ru}
            text={'/v1/rpc/' + selected.name}
            label={ru ? 'Скопировать путь' : 'Copy endpoint'}
          />{/key}
      </div>
      <p>
        {#if data.example.auth === 'admin_token'}{ru
            ? 'Используйте admin_token с нужными правами только на доверенном сервере.'
            : 'Use admin_token with the required permission in a trusted service.'}
        {:else if data.example.auth === 'server_token'}{ru
            ? 'Используйте server_token, выданный для этого матча.'
            : 'Use the server_token issued for this match.'}
        {:else if data.example.auth}{ru
            ? 'Нужен токен сессии игрока.'
            : 'Use the player’s session token.'}
        {:else}{ru
            ? 'Вход не требуется. Нужна подключённая база PostgreSQL.'
            : 'No session token is required. The server needs PostgreSQL.'}{/if}
        <a href={guide('api', ru)}>{ru ? 'Заголовки и ошибки' : 'Headers and errors'}</a>
      </p>
      <h2>{ru ? 'Пример вызова' : 'Example call'}</h2>
      <p>
        {ru ? 'Используйте функцию' : 'Use the'}
        <a href={guide('clients', ru) + '#example'}>
          {ru ? 'rpc из примера' : 'example rpc function'}
        </a>{ru ? '. Замените тестовые значения своими.' : '. Replace sample values before running.'}
        {#if data.example.variables.length}{ru ? 'Подставьте из вашего сценария' : 'Supply your own'}
          <code>{data.example.variables.join(', ')}</code>.{/if}
      </p>
      {#key selected.name}<CodeTabs {ru} code={data.example.code} />{/key}
      <details class="types">
        <summary>{ru ? 'Как читать схему' : 'Reading the schema'}</summary>
        <p>
          {ru
            ? 'Знак ? после имени поля означает, что его можно пропустить. После типа он разрешает null. В массиве показан тип одного элемента.'
            : 'A ? after a key makes it optional. After a type it allows null. An array shows the type of one element.'}
        </p>
      </details>
      {#each Object.entries(selected.schema) as [key, shape]}
        <h2>
          {key === 'input'
            ? ru
              ? 'Поля запроса'
              : 'Request schema'
            : ru
              ? 'Поля ответа'
              : 'Response schema'}
        </h2>
        <div class="snippet schema">
          <div class="code-bar">JSON <Copy {ru} text={JSON.stringify(shape, null, 2)} /></div>
          <pre><code>{JSON.stringify(shape, null, 2)}</code></pre>
        </div>
      {/each}
    </article>
  </div>
</div>
