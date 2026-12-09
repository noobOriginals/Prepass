<script lang="ts">
  // Landing (Phase 14 refresh). Auth-aware CTAs: signed-in users get
  // "Start authoring", everyone else gets "Sign in". The old auto-redirect
  // to /statements is gone on purpose — the landing is now a real front
  // door (hero, how-it-works, features, closing CTA).
  import { onMount } from 'svelte';
  import { getToken, me } from '#lib/auth';
  import type { AuthUser } from '#lib/types';
  import { Button } from '#lib/components/ui';

  let user = $state<AuthUser | null>(null);

  onMount(async () => {
    if (getToken()) {
      try {
        user = await me();
      } catch {
        user = null;
      }
    }
  });

  const isAuthed = $derived(!!user);

  const STEPS = [
    {
      title: 'Browse',
      text: 'Pick a problem from the Curated or User-created tabs. The example subtask shows you the input and expected output; the hidden subtasks never leave the server.'
    },
    {
      title: 'Upload',
      text: 'Write a single-file program and submit it. Every run happens in a fresh sandbox — no network, strict resource limits, untrusted code never touches the API host.'
    },
    {
      title: 'Get scored',
      text: 'Prepass compiles and runs your program against the hidden subtasks, then returns a weighted aggregate score plus per-subtask verdicts, time, and peak memory.'
    }
  ];

  const FEATURES = [
    {
      title: 'Hidden subtasks, aggregate score',
      text: 'Each problem shows exactly one example subtask; the rest stay hidden. Your score is a weighted aggregate over the hidden subtasks only — the example is a preview, not a test.',
      icon: 'eye'
    },
    {
      title: 'Time & memory curve',
      text: 'Hit a subtask’s time target for full credit; the score decays linearly toward the time limit. Exceed the memory cap and the subtask scores zero. Fast and lean wins.',
      icon: 'clock'
    },
    {
      title: 'Six languages',
      text: 'Python, C++, Java, Rust, C, and Go — each judged in a pinned, purpose-built sandbox image.',
      icon: 'code'
    },
    {
      title: 'Curated badge system',
      text: 'Curator-verified problems carry a badge. User-created statements are clearly labeled, carry a no-liability disclaimer, and pass a sandboxed reference-solution auto-check before a curator reviews them.',
      icon: 'verified'
    },
    {
      title: 'Sandboxed judging',
      text: 'Every submission runs in a fresh container: no network, read-only root filesystem, non-root user, CPU/memory/PID limits. The same isolation for every language.',
      icon: 'shield'
    },
    {
      title: 'Self-hosted',
      text: 'Run Prepass on your own infrastructure with Docker Compose — your problems, your users, your data. MIT-licensed and cloud-deployable.',
      icon: 'server'
    }
  ] as const;
</script>

<svelte:head>
  <title>Prepass — short programming problems, scored</title>
</svelte:head>

<section class="hero">
  <h1>Short programming problems, scored on correctness, speed and memory.</h1>
  <p class="hero__lede muted">
    Browse a problem, upload a single-file program, and Prepass runs it against
    hidden subtasks in a sandbox — returning an aggregate score based on output
    correctness, time performance, and memory usage.
  </p>
  <div class="hero__actions">
    <Button href="/statements">Browse problems</Button>
    {#if isAuthed}
      <Button href="/statements/new" variant="secondary">Start authoring</Button>
    {:else}
      <Button href="/login" variant="secondary">Sign in</Button>
    {/if}
  </div>
</section>

<section class="section" aria-labelledby="how-it-works">
  <h2 id="how-it-works">How it works</h2>
  <ol class="steps">
    {#each STEPS as step, i}
      <li class="step">
        <span class="step__number" aria-hidden="true">{i + 1}</span>
        <h3>{step.title}</h3>
        <p class="muted">{step.text}</p>
      </li>
    {/each}
  </ol>
</section>

<section class="section" aria-labelledby="features">
  <h2 id="features">What you get</h2>
  <div class="features">
    {#each FEATURES as feature}
      <div class="feature">
        <span class="feature__icon" aria-hidden="true">
          {#if feature.icon === 'eye'}
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
              <path d="M2 12s3.5-6.5 10-6.5S22 12 22 12s-3.5 6.5-10 6.5S2 12 2 12z" />
              <circle cx="12" cy="12" r="2.8" />
              <path d="M4 4l16 16" />
            </svg>
          {:else if feature.icon === 'clock'}
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
              <circle cx="12" cy="12" r="9" />
              <path d="M12 7v5l3.2 2.4" />
            </svg>
          {:else if feature.icon === 'code'}
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
              <path d="M9 8l-4.5 4L9 16M15 8l4.5 4L15 16" />
            </svg>
          {:else if feature.icon === 'verified'}
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
              <circle cx="12" cy="12" r="9" />
              <path d="M8.3 12.4l2.5 2.5 5-5.4" />
            </svg>
          {:else if feature.icon === 'shield'}
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
              <path d="M12 3l7 2.8v5.4c0 4.4-2.9 7.4-7 8.8-4.1-1.4-7-4.4-7-8.8V5.8L12 3z" />
            </svg>
          {:else}
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
              <rect x="3" y="4.5" width="18" height="6.5" rx="1.8" />
              <rect x="3" y="13" width="18" height="6.5" rx="1.8" />
              <path d="M7 7.7h.01M7 16.2h.01" />
            </svg>
          {/if}
        </span>
        <h3>{feature.title}</h3>
        <p class="muted">{feature.text}</p>
      </div>
    {/each}
  </div>
</section>

<section class="cta" aria-labelledby="cta-heading">
  <h2 id="cta-heading">Ready when you are.</h2>
  <p class="muted">Pick a problem, write the program, see the score.</p>
  <div class="cta__actions">
    <Button href="/statements">Browse problems</Button>
    {#if isAuthed}
      <Button href="/statements/new" variant="secondary">Start authoring</Button>
    {:else}
      <Button href="/login?mode=register" variant="secondary">Create account</Button>
    {/if}
  </div>
</section>

<style>
  .hero {
    text-align: center;
    padding: var(--space-16) 0 var(--space-12);
    max-width: 62ch;
    margin: 0 auto;
  }
  .hero h1 {
    font-size: var(--text-3xl);
    line-height: var(--leading-tight);
    margin: 0 0 var(--space-4);
    text-wrap: balance;
  }
  .hero__lede {
    font-size: var(--text-lg);
    margin: 0 auto var(--space-6);
    max-width: 54ch;
  }
  .hero__actions,
  .cta__actions {
    display: flex;
    gap: var(--space-3);
    justify-content: center;
    flex-wrap: wrap;
  }

  .section {
    padding: var(--space-8) 0;
  }
  .section > h2 {
    text-align: center;
    margin-bottom: var(--space-8);
  }

  /* How it works — three numbered steps; collapses to one column on phones. */
  .steps {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    grid-template-columns: repeat(3, 1fr);
    gap: var(--space-5);
    counter-reset: step;
  }
  .step {
    text-align: center;
    padding: 0 var(--space-2);
  }
  .step__number {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 40px;
    height: 40px;
    border-radius: var(--radius-full);
    background: var(--color-accent-soft);
    color: var(--color-accent);
    font-weight: 700;
    font-size: var(--text-lg);
    margin-bottom: var(--space-3);
  }
  .step h3 {
    margin-bottom: var(--space-2);
  }
  .step p {
    margin: 0;
    font-size: var(--text-sm);
  }

  /* Feature grid — auto-fit so it collapses without a media query. */
  .features {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(260px, 1fr));
    gap: var(--space-4);
  }
  .feature {
    background: var(--color-surface);
    border: 1px solid var(--color-border);
    border-radius: var(--radius-xl);
    padding: var(--space-5);
  }
  .feature__icon {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 36px;
    height: 36px;
    border-radius: var(--radius-lg);
    background: var(--color-accent-soft);
    color: var(--color-accent);
    margin-bottom: var(--space-3);
  }
  .feature__icon svg {
    width: 20px;
    height: 20px;
  }
  .feature h3 {
    margin-bottom: var(--space-2);
  }
  .feature p {
    margin: 0;
    font-size: var(--text-sm);
  }

  .cta {
    text-align: center;
    padding: var(--space-12) 0 var(--space-8);
  }
  .cta h2 {
    margin-bottom: var(--space-2);
  }
  .cta p {
    margin: 0 0 var(--space-5);
  }

  @media (max-width: 767px) {
    .hero {
      padding: var(--space-10) 0 var(--space-8);
    }
    .hero h1 {
      font-size: var(--text-2xl);
    }
    .hero__lede {
      font-size: var(--text-base);
    }
    .steps {
      grid-template-columns: 1fr;
      gap: var(--space-6);
    }
  }
</style>