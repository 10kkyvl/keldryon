<script>
  import { Download, ArrowUpRight } from '@lucide/svelte';
  import Copy from '../../../lib/Copy.svelte';
  import { root, guide, repo } from '../../../lib/paths.js';
  let { data } = $props();
  let ru = $derived(data.ru);
  let base = $derived(root(ru));
  let examples = $derived(
    ru
      ? {
          'keldryon-start':
            'запусти три клиента. Кто из них не получил сообщение? Проверь, что все комнаты закрылись.',
          'keldryon-sdk':
            'проверь сохранение в SDK для Rust и повтори запись с тем же идентификатором.',
          'keldryon-typescript':
            'подключи двух локальных гостей через TypeScript и проверь доставку сообщения.',
          'keldryon-godot':
            'запусти сцену Godot для двоих без окон. Сравни итоговое состояние у обоих игроков.',
          'keldryon-unity':
            'проверь установку Unity SDK и сыграй против Godot. Укажи, где запускалась сцена.',
          'keldryon-arena':
            'запусти локальную гонку для двоих. Убедись, что каждый билет работает один раз.'
        }
      : {
          'keldryon-start':
            'run the three-client room demo. Which client was isolated? Check that all rooms closed.',
          'keldryon-sdk':
            'verify a save using the Rust SDK and repeat the write with the same request ID.',
          'keldryon-typescript':
            'connect two local guests with the TypeScript SDK and verify message delivery.',
          'keldryon-godot':
            'run the two-player Godot scene headlessly. Compare the clients’ final match states.',
          'keldryon-unity':
            'verify the Unity SDK installation and play against Godot. Say where the scene ran.',
          'keldryon-arena':
            'run a two-player race locally. Check that each seat ticket works only once.'
        }
  );
  const request = (id) => (ru ? 'Используй ' + id + ' и ' : 'Use ' + id + ' to ') + examples[id];
</script>

<svelte:head><title>{ru ? 'Навыки ИИ' : 'AI skills'} · Keldryon</title></svelte:head>
<div class="wrap skills">
  <h1>{ru ? 'Навыки ИИ' : 'AI skills'}</h1>
  <p class="lead">
    {ru
      ? 'Выберите задачу и прочитайте инструкцию. Сохраните папку навыка в проекте и отправьте пример запроса своему ИИ-помощнику.'
      : 'Pick a task and read its instructions. Install the folder in your project, then try the sample request with your coding agent.'}
  </p>
  <div class="actions">
    <a class="btn" href="{base}/skills.zip" download>
      {ru ? 'Скачать все' : 'Download all'}
      <Download size={17} />
    </a>
    <a class="link" href={guide('skills', ru)}>
      {ru ? 'Как установить' : 'Installation guide'}
      <ArrowUpRight size={16} />
    </a>
  </div>
  <div class="contents">
    {#each data.skills as skill}
      <a href="#{skill.id}">{skill.title}</a>
    {/each}
  </div>
  {#each data.skills as skill}
    <section id={skill.id}>
      <div class="docbar">
        <span>{skill.id}</span><a href="{repo}/blob/main/{skill.source}">
          {ru ? 'Исходник' : 'Source'} ↗
        </a>
      </div>
      <h2>{skill.title}</h2>
      {#if examples[skill.id]}
        <div class="example">
          <p>{request(skill.id)}</p>
          <Copy {ru} text={request(skill.id)} label={ru ? 'Скопировать запрос' : 'Copy request'} />
        </div>
      {:else}
        <p>{skill.description}</p>
      {/if}
      <div class="actions">
        <Copy {ru} text={skill.raw} label={ru ? 'Скопировать навык' : 'Copy skill'} /><a
          href="{base}/{skill.file}"
          download="SKILL.md"
        >
          {ru ? 'Скачать SKILL.md' : 'Download SKILL.md'}
          <Download size={15} />
        </a>
      </div>
      <details>
        <summary>{ru ? 'Прочитать инструкцию' : 'Read instructions'}</summary>
        <pre class="syntax">{@html skill.html}</pre>
      </details>
    </section>
  {/each}
  <p>
    {ru ? 'Для ИИ доступны' : 'For context tools, use the'}
    <a href="{base}/llms.txt" data-sveltekit-reload>
      {ru ? 'указатель документации' : 'documentation index'}
    </a>
    {ru ? 'и' : 'or'}
    <a href="{base}/llms-full.txt" data-sveltekit-reload>
      {ru ? 'все руководства одним файлом' : 'all guides as text'}
    </a>. {ru ? 'Установленные навыки обновляйте вручную.' : 'Update installed copies manually.'}
  </p>
</div>
