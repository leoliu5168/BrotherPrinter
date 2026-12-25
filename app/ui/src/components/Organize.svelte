<!--
  All pages at a glance, to take some out of this print. The file itself is never touched.
  Only the rows in view exist, so thousands of pages are no more work than twenty.
-->
<script lang="ts" generics="Id extends string | number">
  import type { Snippet } from 'svelte';
  import { SvelteSet } from 'svelte/reactivity';
  import Icon from './Icon.svelte';
  import Picture from './Picture.svelte';

  let {
    pages,
    note = '',
    thumb,
    label = (id) => String(id),
    onclose,
    onopen,
    marks,
    rest,
  }: {
    /** What stands for each page; stays the same when others go. */
    pages: Id[];
    note?: string;
    thumb: (id: Id) => { key: string; load: () => Promise<Blob> };
    label?: (id: Id, n: number) => string;
    onclose: () => void;
    onopen: (id: Id) => void;
    /** Buttons for the marked pages. They get those, all others, and a way to unmark. */
    marks: Snippet<[Id[], Id[], () => void]>;
    /** Buttons while nothing is marked. */
    rest?: Snippet;
  } = $props();
  const marked = new SvelteSet<Id>();
  let last: Id | null = null;

  let width = $state(0);
  let height = $state(0);
  let top = $state(0);
  const GAP = 12;
  const columns = $derived(Math.max(3, Math.floor((width - GAP) / 132)));
  const cell = $derived((width - GAP * (columns + 1)) / columns);
  const row = $derived(Math.round(cell * 1.414) + 34 + GAP);
  const rows = $derived(Math.ceil(pages.length / columns));
  const from = $derived(Math.max(0, Math.floor(top / row) - 1));
  const shown = $derived(
    width ? pages.slice(from * columns, (Math.ceil((top + height) / row) + 1) * columns).map((p, i) => ({ p, n: from * columns + i })) : [],
  );

  function toggle(p: Id, range: boolean) {
    if (range && last !== null) {
      const [a, b] = [pages.indexOf(last), pages.indexOf(p)].sort((x, y) => x - y);
      if (a! >= 0) pages.slice(a, b! + 1).forEach((x) => marked.add(x));
    } else if (marked.has(p)) marked.delete(p);
    else marked.add(p);
    last = p;
  }
  /** Holding a page selects everything from the last one to here. */
  let hold = 0;
  let held = false;
  function press(p: Id) {
    held = false;
    clearTimeout(hold);
    hold = window.setTimeout(() => {
      held = true;
      toggle(p, true);
    }, 450);
  }
  const letGo = () => clearTimeout(hold);

  function unmark() {
    marked.clear();
    last = null;
  }
  const others = $derived(pages.filter((p) => !marked.has(p)));
</script>

<svelte:window onkeydown={(e) => e.key === 'Escape' && onclose()} />

<div class="organize" role="dialog" aria-label="整理頁面">
  <header>
    <button class="icon-btn" aria-label="關閉" onclick={onclose}><Icon name="close" /></button>
    <div>
      <h2>{marked.size ? `已選 ${marked.size} 頁` : `${pages.length} 頁`}</h2>
      <small>{note || '點選頁面，長按可連續選取'}</small>
    </div>
    <button class="btn btn-quiet" onclick={() => (marked.size === pages.length ? marked.clear() : pages.forEach((p) => marked.add(p)))}>{marked.size === pages.length && pages.length ? '全不選' : '全選'}</button>
  </header>

  <div class="wall scroll" bind:clientWidth={width} bind:clientHeight={height} onscroll={(e) => (top = e.currentTarget.scrollTop)}>
    <div class="tall" style:height="{rows * row + GAP}px">
      {#each shown as { p, n } (p)}
        <button
          class={['cell', { on: marked.has(p) }]}
          aria-pressed={marked.has(p)}
          aria-label="第 {label(p, n + 1)} 頁"
          style:width="{cell}px"
          style:transform="translate({GAP + (n % columns) * (cell + GAP)}px, {GAP + Math.floor(n / columns) * row}px)"
          onpointerdown={() => press(p)}
          onpointerup={letGo}
          onpointercancel={letGo}
          onpointerleave={letGo}
          oncontextmenu={(e) => e.preventDefault()}
          onclick={(e) => held || toggle(p, e.shiftKey)}
          ondblclick={() => onopen(p)}
        >
          <span class="thumb" style:height="{Math.round(cell * 1.414)}px"><Picture {...thumb(p)} alt="" /></span>
          <span class="tick"><Icon name="ok" size={18} /></span>
          <span class="no num">{label(p, n + 1)}</span>
        </button>
      {/each}
    </div>
  </div>

  <footer>
    {#if marked.size}{@render marks(
        pages.filter((p) => marked.has(p)),
        others,
        unmark,
      )}{:else}
      {@render rest?.()}
      <button class="btn btn-go btn-big" data-act="organize-done" onclick={onclose}>完成</button>
    {/if}
  </footer>
</div>

<style>
  .organize {
    position: fixed;
    inset: 0;
    z-index: 15;
    display: grid;
    grid-template-rows: auto minmax(0, 1fr) auto;
    padding-top: var(--safe-t);
    background: var(--ground);
    animation: up 260ms var(--ease);
  }
  header {
    display: flex;
    align-items: center;
    gap: var(--s2);
    padding: var(--s2) var(--s3);
  }
  header div {
    flex: 1;
    min-width: 0;
    display: grid;
    line-height: 1.35;
  }
  h2 {
    font-size: var(--t-lg);
  }
  small {
    color: var(--ink-2);
    font-size: var(--t-sm);
  }
  .tall {
    position: relative;
  }
  .cell {
    position: absolute;
    left: 0;
    top: 0;
    display: grid;
    gap: 6px;
    touch-action: pan-y;
  }
  .thumb {
    display: grid;
    align-items: center;
    overflow: hidden;
    border-radius: 6px;
    background: #fff;
    box-shadow: var(--shadow-card);
    transition: transform var(--mid) var(--ease);
  }
  .on .thumb {
    transform: scale(0.9);
    outline: 3px solid var(--go);
    outline-offset: 3px;
  }
  .no {
    justify-self: center;
    min-width: 32px;
    padding: 0 8px;
    border-radius: 11px;
    text-align: center;
    font-size: var(--t-sm);
    line-height: 22px;
    color: var(--ink-2);
  }
  .on .no {
    background: var(--go);
    color: var(--go-ink);
    font-weight: 600;
  }
  .tick {
    position: absolute;
    right: 4px;
    top: 4px;
    display: grid;
    place-items: center;
    width: 28px;
    height: 28px;
    border-radius: 50%;
    background: var(--go);
    color: var(--go-ink);
    opacity: 0;
    transform: scale(0.4);
    transition:
      opacity var(--fast) linear,
      transform var(--slow) var(--spring);
  }
  .on .tick {
    opacity: 1;
    transform: none;
  }
  footer {
    display: flex;
    gap: var(--s2);
    justify-content: center;
    padding: var(--s3) var(--s4) calc(var(--s4) + var(--safe-b));
    border-radius: 26px 26px 0 0;
    background: var(--paper);
    box-shadow: 0 -6px 24px rgb(0 0 0 / 10%);
  }
  footer :global(.btn) {
    flex: 1;
    max-width: 280px;
    padding: 0 var(--s3);
  }
  footer :global(.danger) {
    background: var(--red);
    color: #fff;
  }
  @keyframes up {
    from {
      transform: translateY(40px);
      opacity: 0;
    }
  }
</style>
