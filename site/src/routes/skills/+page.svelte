<script>
  import { Download, ArrowUpRight } from '@lucide/svelte';
  import Copy from '../../lib/Copy.svelte';
  import { base, guide, repo } from '../../lib/paths.js';
  let { data } = $props();
</script>

<svelte:head><title>AI skills · Keldryon</title></svelte:head>
<div class="wrap skills">
  <h1>AI skills</h1>
  <p class="lead">
    Give your coding agent a playbook for a specific integration. Read the Markdown first, then install
    the folder in your project.
  </p>
  <div class="actions">
    <a class="btn" href="{base}/skills.zip" download>Download all <Download size={17} /></a>
    <a class="link" href={guide('skills')}>Installation guide <ArrowUpRight size={16} /></a>
  </div>
  {#each data.skills as skill}
    <section id={skill.id}>
      <div class="docbar">
        <span>{skill.id}</span><a href="{repo}/blob/main/{skill.file}">Source ↗</a>
      </div>
      <h2>{skill.title}</h2>
      <p>{skill.description}</p>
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
