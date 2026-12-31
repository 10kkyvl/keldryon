<script>
  import { onMount } from 'svelte';
  import { repo } from './paths.js';
  let { doc } = $props();
  let body;
  onMount(() => {
    async function copy(event) {
      const button = event.target.closest('[data-copy]');
      if (!button) return;
      try {
        await navigator.clipboard.writeText(
          button.closest('.snippet').querySelector('code').textContent
        );
        button.textContent = 'Copied';
      } catch {
        button.textContent = 'Select manually';
      }
      setTimeout(() => (button.textContent = 'Copy'), 2000);
    }
    body.addEventListener('click', copy);
    return () => body.removeEventListener('click', copy);
  });
</script>

<svelte:head><title>{doc.title} · Keldryon</title></svelte:head>
<div class="docbar">
  <span>{doc.section}</span><a href="{repo}/blob/main/{doc.file}">View source ↗</a>
</div>
<article lang={doc.id === 'install-ru' ? 'ru' : 'en'} bind:this={body}>{@html doc.html}</article>
