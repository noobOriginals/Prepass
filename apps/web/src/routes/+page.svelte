<script lang="ts">
  import { onMount } from 'svelte';
  import { goto } from '$app/navigation';
  import { getToken } from '#lib/auth';

  // The landing page is just a doorway to the browse experience.
  onMount(() => {
    if (getToken()) {
      goto('/statements');
    }
  });
</script>

<svelte:head><title>Prepass</title></svelte:head>

<div class="card" style="text-align: center; padding: 60px 24px;">
  <h1 style="font-size: 2.2rem; margin-bottom: 4px;">Pre<span style="color: var(--color-accent);">pass</span></h1>
  <p class="muted" style="max-width: 46ch; margin: 0 auto 20px;">
    Browse short programming tasks, upload a single-file program,
    and get a score based on output, time performance, and memory.
  </p>
  <a class="btn" href="/statements">Browse statements</a>
</div>
