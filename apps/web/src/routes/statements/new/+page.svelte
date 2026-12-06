<script lang="ts">
  import { onMount } from 'svelte';
  import { goto } from '$app/navigation';
  import StatementForm from '#lib/components/StatementForm.svelte';
  import { getToken } from '#lib/auth';

  onMount(() => {
    if (!getToken()) goto('/login');
  });
</script>

<svelte:head><title>New statement — Prepass</title></svelte:head>

<h1>New statement</h1>
<p class="muted">Author a draft statement. It becomes visible in the browse tabs only once published.</p>

<StatementForm mode="create" />
