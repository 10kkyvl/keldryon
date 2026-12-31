<script>
  import { Copy, Check } from '@lucide/svelte';
  let { text, label, compact = false, ru = false } = $props();
  let state = $state('');
  let name = $derived(state || label || (ru ? 'Копировать' : 'Copy'));
  async function copy() {
    try {
      await navigator.clipboard.writeText(text);
      state = ru ? 'Скопировано' : 'Copied';
    } catch {
      state = ru ? 'Скопируйте вручную' : 'Select and copy manually';
    }
    setTimeout(() => (state = ''), 2000);
  }
</script>

<button class="copy" aria-label={name} title={name} onclick={copy}>
  {#if state === 'Copied' || state === 'Скопировано'}<Check size={16} />{:else}<Copy size={16} />{/if}
  {#if !compact || state}<span aria-live="polite">{name}</span>{/if}
</button>
