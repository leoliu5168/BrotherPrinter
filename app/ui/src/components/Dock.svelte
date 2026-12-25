<!--
  The same bottom for printing, copying and scanning, as in a camera: the choices as a row of chips,
  one large start key. A chip opens only its own setting. Wide windows have room for all of them
  at once, so there it is a panel at the side.
-->
<script lang="ts" module>
  export interface Chip {
    id: string;
    /** What it is, for people who listen instead of look, and as the title of its sheet. */
    name: string;
    value: string;
  }
</script>

<script lang="ts">
  import type { Snippet } from 'svelte';
  import Icon from './Icon.svelte';

  let {
    chips,
    setting,
    start,
    above,
    open = $bindable(''),
  }: { chips: Chip[]; setting: Snippet<[string]>; start: Snippet; above?: Snippet; open?: string } = $props();
  const shown = $derived(chips.find((c) => c.id === open));
</script>

<svelte:window onkeydown={(e) => e.key === 'Escape' && (open = '')} />

<aside class="panel scroll">
  <div class="all">
    {#each chips as c (c.id)}<div class="one">{@render setting(c.id)}</div>{/each}
  </div>
  <div class="foot">{@render above?.()}{@render start()}</div>
</aside>

<div class="dock">
  {@render above?.()}
  <div class="chips" role="group" aria-label="設定" style:--c={chips.length % 3 && chips.length !== 5 ? 2 : 3}>
    {#each chips as c (c.id)}
      <button class={{ on: c.id === open }} data-chip={c.id} aria-label="{c.name}：{c.value}" aria-expanded={c.id === open} onclick={() => (open = open === c.id ? '' : c.id)}>
        {c.value}<Icon name="down" size={15} />
      </button>
    {/each}
  </div>
  {@render start()}
</div>

{#if shown}
  <button class="veil fade" aria-label="關閉設定" onclick={() => (open = '')}></button>
  <div class="sheet" role="dialog" aria-label={shown.name} data-sheet>
    <i class="grip" aria-hidden="true"></i>
    {#key shown.id}<div class="body">{@render setting(shown.id)}</div>{/key}
    <button class="btn btn-go btn-big btn-wide" data-act="sheet-done" onclick={() => (open = '')}>完成</button>
  </div>
{/if}

<style>
  .panel {
    display: flex;
    flex-direction: column;
    min-height: 0;
    margin: var(--s4) var(--s4) var(--s4) 0;
    border-radius: var(--r-lg);
    background: var(--paper);
    box-shadow: var(--shadow-card);
  }
  .all {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: var(--s5);
    padding: var(--s5) var(--s5) 0;
  }
  .foot {
    position: sticky;
    bottom: 0;
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: var(--s2);
    margin-top: auto;
    padding: var(--s4) var(--s5) var(--s5);
    background: var(--paper);
  }
  .dock,
  .veil,
  .sheet {
    display: none;
  }
  @media (max-width: 719.98px) {
    .panel {
      display: none;
    }
    .dock {
      position: relative;
      display: grid;
      grid-template-columns: minmax(0, 1fr);
      gap: var(--s3);
      margin: 0 12px;
      padding: var(--s3);
      border-radius: 27px;
      background: var(--paper);
      box-shadow: var(--shadow-card);
    }
    .chips {
      display: grid;
      grid-template-columns: repeat(var(--c), minmax(0, 1fr));
      gap: var(--s2);
    }
    .chips button {
      display: flex;
      align-items: center;
      justify-content: center;
      gap: 5px;
      min-height: 44px;
      min-width: 0;
      padding: 0 8px;
      border-radius: 22px;
      background: var(--sunk);
      font-weight: 600;
      font-size: 15px;
      white-space: nowrap;
      transition: transform var(--mid) var(--ease);
    }
    .chips button :global(svg) {
      color: var(--ink-3);
      transition: transform var(--slow) var(--ease);
    }
    .chips button:active {
      transform: scale(0.95);
      transition-duration: 0ms;
    }
    .chips .on {
      background: var(--go-soft);
      color: var(--go-text);
    }
    .chips .on :global(svg) {
      transform: rotate(180deg);
    }
    .veil {
      display: block;
      position: fixed;
      inset: 0;
      z-index: 10;
      background: rgb(10 14 14 / 50%);
    }
    .sheet {
      display: grid;
      gap: var(--s4);
      position: fixed;
      inset: auto 0 0;
      z-index: 11;
      max-height: 88%;
      overflow: auto;
      padding: var(--s3) var(--s5) calc(var(--s5) + var(--safe-b));
      border-radius: 28px 28px 0 0;
      background: var(--paper);
      box-shadow: var(--shadow-float);
      animation: up 280ms var(--ease);
    }
    .grip {
      justify-self: center;
      width: 40px;
      height: 5px;
      border-radius: 3px;
      background: var(--line-strong);
      opacity: 0.5;
    }
    .body {
      display: grid;
      gap: var(--s4);
      min-height: 92px;
      align-content: center;
    }
  }
  @keyframes up {
    from {
      transform: translateY(100%);
    }
  }
</style>
