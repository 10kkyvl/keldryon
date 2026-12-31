<script>
  import Article from '../../lib/Article.svelte';
  let { data } = $props();
</script>

<div class="wrap reading alone"><Article doc={data.doc} /></div>
