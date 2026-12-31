<script>
  import CodeTabs from '../../../../lib/CodeTabs.svelte';
  import Article from '../../../../lib/Article.svelte';
  import { guide } from '../../../../lib/paths.js';
  import { afterNavigate } from '$app/navigation';
  import { List, ArrowLeft, ArrowRight } from '@lucide/svelte';
  let { data } = $props();
  let ru = $derived(data.ru);
  let show = $state(false);
  afterNavigate(() => (show = false));
</script>

<div class="wrap docgrid">
  <button class="sidemenu" onclick={() => (show = !show)} aria-expanded={show}>
    <List size={18} />{ru ? 'Все руководства' : 'Browse guides'}
  </button>
  <aside class={{ show }} aria-label={ru ? 'Руководства' : 'Guides'}>
    {#each data.groups as [title, links]}
      <h3>{title}</h3>
      {#each Object.entries(links) as [id, label]}
        <a class={{ active: id === data.doc.id }} href={guide(id, ru)} onclick={() => (show = false)}>
          {label}
        </a>
      {/each}
    {/each}
  </aside>
  <div class="reading">
    <Article {ru} doc={data.doc} />
    {#if data.examples}<section id="example">
        <h2>{ru ? 'Примеры с запуском' : 'Runnable examples'}</h2>
        <CodeTabs {ru} full code={data.examples} />
      </section>
      <article>{@html data.doc.after}</article>
    {:else if data.sample}
      <section id="example">
        <h2>{ru ? 'Пример' : 'Example'} · <a href={data.sample.url}>{data.sample.name}</a></h2>
        <p>
          {data.sample.summary}
          <a href={guide('clients', ru) + '#example'}>
            {ru ? 'Пример с запуском' : 'Run the full program'}
          </a>
        </p>
        {#key data.sample.name}<CodeTabs {ru} code={data.sample.code} />{/key}
      </section>
    {/if}
    {#if data.exercise}
      <section id="exercise">
        <h2>
          {data.exercise.name === 'rotation'
            ? ru
              ? 'Сбой при смене секрета'
              : 'Interrupted secret rotation'
            : ru
              ? 'Повтор сохранения'
              : 'Repeat a save'}
        </h2>
        <p>
          {data.exercise.name === 'rotation'
            ? ru
              ? 'Пример прерывает запись после подтверждения и восстанавливает доступ. Отзывать вторую сессию можно только у созданного здесь тестового игрока.'
              : 'Interrupt the local write after confirmation and recover access. Only the new test account is known to have no other devices.'
            : ru
              ? 'Отправьте один набор изменений дважды. Номер версии и квитанция должны совпасть.'
              : 'Send the same batch twice. Verify that both the version and the receipt match.'}
        </p>
        {#key data.exercise.name}<CodeTabs {ru} full code={data.exercise.code} />{/key}
      </section>
    {/if}
    <div class="pager">
      {#if data.prev}<a href={data.prev.url}><ArrowLeft size={16} />{data.prev.label}</a>{/if}
      {#if data.next}<a class="next" href={data.next.url}>
          {data.next.label}<ArrowRight size={16} />
        </a>{/if}
    </div>
  </div>
  <aside class="toc" aria-label={ru ? 'Разделы страницы' : 'Page headings'}>
    {#if data.doc.toc.length}<h3>{ru ? 'На этой странице' : 'On this page'}</h3>{/if}
    {#each data.doc.toc as item}<a href="#{item.id}">{item.text}</a>{/each}
    {#if data.sample}<a href="#example">{ru ? 'Пример' : 'Example'} · {data.sample.name}</a>{/if}
    {#if data.exercise}<a href="#exercise">
        {data.exercise.name === 'rotation'
          ? ru
            ? 'Сбой при смене секрета'
            : 'Interrupted secret rotation'
          : ru
            ? 'Повтор сохранения'
            : 'Repeat a save'}
      </a>{/if}
  </aside>
</div>
