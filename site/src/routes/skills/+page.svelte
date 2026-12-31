<script>
  import { Download, ArrowUpRight } from '@lucide/svelte';
  import Copy from '../../lib/Copy.svelte';
  import { base, guide, repo } from '../../lib/paths.js';
  let { data } = $props();
  const examples = {
    'keldryon-start':
      'run the three-client room demo. Which client was isolated? Check that all rooms closed.',
    'keldryon-typescript':
      'connect two local guests with the TypeScript SDK and verify message delivery.',
    'keldryon-godot':
      'run the two-player Godot scene headlessly. Compare the clients’ final match states.',
    'keldryon-arena': 'run a two-player race locally. Check that each seat ticket works only once.'
  };
  const request = (id) => 'Use ' + id + ' to ' + examples[id];
</script>

<svelte:head><title>AI skills · Keldryon</title></svelte:head>
<div class="wrap skills">
  <h1>AI skills</h1>
  <p class="lead">
    Each skill is a Markdown file for your coding agent. Review the instructions, install the folder in
    your project and try the example request.
  </p>
  <div class="actions">
    <a class="btn" href="{base}/skills.zip" download>Download all <Download size={17} /></a>
    <a class="link" href={guide('skills')}>Installation guide <ArrowUpRight size={16} /></a>
  </div>
  <div class="contents">
    {#each data.skills as skill}
      <a href="#{skill.id}">{skill.title}</a>
    {/each}
  </div>
  {#each data.skills as skill}
    <section id={skill.id}>
      <div class="docbar">
        <span>{skill.id}</span><a href="{repo}/blob/main/{skill.file}">Source ↗</a>
      </div>
      <h2>{skill.title}</h2>
      {#if examples[skill.id]}
        <div class="example">
          <p>{request(skill.id)}</p>
          <Copy text={request(skill.id)} label="Copy request" />
        </div>
      {:else}
        <p>{skill.description}</p>
      {/if}
      <div class="actions">
        <Copy text={skill.raw} label="Copy skill" /><a href="{base}/{skill.file}" download="SKILL.md">
          Download SKILL.md <Download size={15} />
        </a>
      </div>
      <details>
        <summary>Read instructions</summary>
        <pre>{skill.raw}</pre>
      </details>
    </section>
  {/each}
  <p>
    For context tools, use the <a href="{base}/llms.txt" data-sveltekit-reload>documentation index</a>
    or <a href="{base}/llms-full.txt" data-sveltekit-reload>all guides as text</a>. Installed copies
    stay local until you update them.
  </p>
</div>
