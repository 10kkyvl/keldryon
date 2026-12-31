<script>
  import Article from '../../../lib/Article.svelte';
  import { guide } from '../../../lib/paths.js';
  import { afterNavigate } from '$app/navigation';
  import { List, ArrowLeft, ArrowRight } from '@lucide/svelte';
  let { data } = $props();
  let show = $state(false);
  afterNavigate(() => (show = false));
</script>

<div class="wrap docgrid">
  <button class="sidemenu" onclick={() => (show = !show)} aria-expanded={show}>
    <List size={18} />Browse guides
  </button>
  <aside class={{ show }} aria-label="Guides">
    {#each data.groups as [title, links]}
      <h3>{title}</h3>
      {#each Object.entries(links) as [id, label]}
        <a class={{ active: id === data.doc.id }} href={guide(id)} onclick={() => (show = false)}>
          {label}
        </a>
      {/each}
    {/each}
  </aside>
  <div class="reading">
    <Article doc={data.doc} />
    <div class="pager">
      {#if data.prev}<a href={data.prev.url}><ArrowLeft size={16} />{data.prev.label}</a>{/if}
      {#if data.next}<a class="next" href={data.next.url}>
          {data.next.label}<ArrowRight size={16} />
        </a>{/if}
    </div>
  </div>
  <aside class="toc" aria-label="Page headings">
    {#if data.doc.toc.length}<h3>On this page</h3>{/if}
    {#each data.doc.toc as item}<a href="#{item.id}">{item.text}</a>{/each}
  </aside>
</div>
