<script lang="ts">
  // About (Phase 14): aligned with the refreshed landing + design system.
  // Content stays truthful to the shipped product (docs/PLAN.md §1–§2, §5–§6).
  import { Badge, Button, Card } from '#lib/components/ui';
</script>

<svelte:head>
  <title>About — Prepass</title>
</svelte:head>

<h1>About Prepass</h1>
<p class="about__intro">
  Prepass hosts short programming tasks. Users receive an example input set,
  upload a single-file program, and Prepass compiles and runs it against
  hidden subtasks — then returns an aggregate score based on output
  correctness, time performance, and memory usage.
</p>

<section class="about__section" aria-labelledby="about-flow">
  <h2 id="about-flow">How it works</h2>
  <ol class="about__steps">
    <li><strong>Browse</strong> — pick a problem; its example subtask shows the input and expected output.</li>
    <li><strong>Upload</strong> — submit a single-file program; it is judged in a fresh sandbox, never on the API host.</li>
    <li><strong>Get scored</strong> — receive an aggregate percentage plus per-subtask verdicts, time, and peak memory.</li>
  </ol>
</section>

<div class="about__grid">
  <Card>
    <h2>Scoring</h2>
    <p class="muted">
      Every statement is decomposed into subtasks. Exactly one — the
      <strong>example</strong> — is visible to everyone; the rest are hidden and
      never leave the server.
    </p>
    <ul class="muted">
      <li>Output correctness is compared per subtask (exact, numeric tolerance, unordered lines, file diff, or a custom evaluator).</li>
      <li>Time: meeting the target scores 1.0; between target and limit the score decays linearly to 0.25; beyond the limit the run is killed.</li>
      <li>Memory is a hard gate: exceed the subtask's limit and it scores 0.</li>
      <li>The aggregate is a weighted mean over the <strong>hidden</strong> subtasks — the example is excluded.</li>
    </ul>
  </Card>

  <Card>
    <h2>Curation &amp; trust</h2>
    <p class="muted">
      Statements come in two flavors, and the badge always tells you which:
    </p>
    <p>
      <Badge tone="success">Curator-verified</Badge>
      <span class="muted"> — reviewed and approved by a curator. User-created statements earn this badge only after curation approval; until then they appear in the User-created tab as "not curator-verified".</span>
    </p>
    <p>
      <Badge tone="warning">Not curator-verified</Badge>
      <span class="muted"> — user-created statements, shown with a no-liability disclaimer wherever they appear.</span>
    </p>
    <p class="muted">
      User-created statements can be submitted for curation: their reference
      solutions are first run against every subtask in the sandbox (an
      auto-check), then a curator reviews the statement text, scorer, and
      subtasks. Reference solutions are never shown by default — only behind an
      explicit spoiler-warning prompt.
    </p>
  </Card>

  <Card>
    <h2>Languages &amp; I/O</h2>
    <p class="muted">
      Six languages are supported by the judge: Python, C++, Java, Rust, C, and
      Go — each compiled and run in a pinned, purpose-built sandbox image.
      Programs read stdin and write stdout in the UI today; file-based I/O is
      supported by the API and lands in the authoring UI in a later phase.
    </p>
  </Card>

  <Card>
    <h2>Self-hosted</h2>
    <p class="muted">
      Prepass is designed to be self-hosted: Docker Compose brings up the API,
      workers, Postgres, and Redis on your own infrastructure — your problems,
      your users, your data. It is cloud-deployable and MIT-licensed.
    </p>
  </Card>
</div>

<section class="about__cta">
  <Button href="/statements">Browse problems</Button>
  <Button href="/login?mode=register" variant="secondary">Create account</Button>
</section>

<style>
  .about__intro {
    max-width: 68ch;
    font-size: var(--text-base);
  }
  .about__section {
    margin: var(--space-8) 0;
  }
  .about__steps {
    margin: 0;
    padding-left: var(--space-5);
    display: grid;
    gap: var(--space-2);
    max-width: 68ch;
  }
  .about__grid {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: var(--space-4);
    margin: var(--space-6) 0;
  }
  .about__grid h2 {
    margin-top: 0;
  }
  .about__grid ul {
    margin: 0;
    padding-left: var(--space-5);
    display: grid;
    gap: var(--space-1);
    font-size: var(--text-sm);
  }
  .about__grid p {
    font-size: var(--text-sm);
  }
  .about__cta {
    display: flex;
    gap: var(--space-3);
    flex-wrap: wrap;
    margin-top: var(--space-8);
  }
  @media (max-width: 767px) {
    .about__grid {
      grid-template-columns: 1fr;
    }
  }
</style>