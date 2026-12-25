<!-- A small moving picture and at most three short steps in large type. -->
<script lang="ts">
  import type { Snippet } from 'svelte';
  let { label, steps, children }: { label: string; steps: string[]; children: Snippet } = $props();
</script>

<div class="how">
  <svg viewBox="0 0 320 190" role="img" aria-label={label}>{@render children()}</svg>
  <ol>
    {#each steps as step (step)}<li>{step}</li>{/each}
  </ol>
</div>

<style>
  .how {
    display: grid;
    gap: var(--s3);
    justify-items: center;
  }
  svg {
    --d-body: #eef3f1;
    --d-line: rgb(20 40 34 / 12%);
    --d-slot: #1c2624;
    --d-tray: #c6d3cd;
    --d-edge: #b9c6c1;
    --d-shadow: rgb(16 50 38 / 14%);
    width: min(100%, 280px);
    height: auto;
  }
  :global([data-theme='dark']) svg {
    --d-body: #dfe7e3;
    --d-tray: #93a59d;
    --d-shadow: rgb(0 0 0 / 40%);
  }
  ol {
    display: grid;
    gap: var(--s2);
    justify-self: stretch;
    counter-reset: step;
    list-style: none;
    margin: 0;
    padding: 0;
  }
  li {
    counter-increment: step;
    position: relative;
    padding-left: 40px;
    min-height: 28px;
    line-height: 28px;
    font-size: var(--t-lg);
    font-weight: 600;
  }
  li::before {
    content: counter(step);
    position: absolute;
    left: 0;
    top: 0;
    width: 28px;
    border-radius: 50%;
    background: var(--go);
    color: var(--go-ink);
    font-size: 15px;
    text-align: center;
  }
</style>
