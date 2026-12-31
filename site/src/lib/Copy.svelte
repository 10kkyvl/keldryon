<script>
  import { Copy, Check } from '@lucide/svelte';
  let { text, label = 'Copy', compact = false } = $props();
  let state = $state('');
  async function copy() {
    try {
      await navigator.clipboard.writeText(text);
      state = 'Copied';
    } catch {
      state = 'Select and copy manually';
    }
    setTimeout(() => (state = ''), 2000);
  }
</script>

<button class="copy" aria-label={state || label} title={state || label} onclick={copy}>
  {#if state === 'Copied'}<Check size={16} />{:else}<Copy size={16} />{/if}
  {#if !compact || state}<span aria-live="polite">{state || label}</span>{/if}
</button>
