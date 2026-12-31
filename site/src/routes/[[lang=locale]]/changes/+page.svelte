<script>
  import Article from '../../../lib/Article.svelte';
  let { data } = $props();
</script>

<div class="wrap reading alone"><Article ru={data.ru} doc={data.doc} /></div>
