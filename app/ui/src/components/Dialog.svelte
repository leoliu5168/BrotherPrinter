<!-- Floats above everything. The page behind it stays exactly where it is, also when the keyboard comes. -->
<script lang="ts">
  import { onMount, type Snippet } from 'svelte';
  import { app } from '../lib/store.svelte';

  let { title, onclose, children }: { title: string; onclose: () => void; children: Snippet } = $props();
  let box: HTMLDialogElement;

  onMount(() => {
    app.hold();
    box.showModal();
    return () => {
      box.close();
      app.release();
    };
  });
</script>

<dialog bind:this={box} aria-label={title} oncancel={(e) => (e.preventDefault(), onclose())} onclick={(e) => e.target === box && onclose()}>
  <div class="card">
    <h2>{title}</h2>
    {@render children()}
  </div>
</dialog>

<style>
  dialog {
    position: fixed;
    inset: 0;
    width: min(400px, calc(100vw - 32px));
    max-width: none;
    max-height: calc(100% - 32px - var(--safe-t));
    height: fit-content;
    margin: auto;
    padding: 0;
    border: 0;
    border-radius: 18px;
    background: var(--body);
    color: var(--ink);
    box-shadow: var(--shadow-float);
    overflow: auto;
    animation: pop var(--slow) var(--ease);
  }
  dialog::backdrop {
    background: rgb(10 14 14 / 55%);
    animation: dim var(--slow) var(--ease);
  }
  .card {
    display: grid;
    gap: var(--s3);
    padding: var(--s5);
  }
  h2 {
    font-size: var(--t-xl);
  }
  .card :global(.acts) {
    display: grid;
    gap: var(--s2);
    margin-top: var(--s2);
  }
  @keyframes pop {
    from {
      opacity: 0;
      transform: scale(0.96) translateY(8px);
    }
  }
  @keyframes dim {
    from {
      opacity: 0;
    }
  }
</style>
