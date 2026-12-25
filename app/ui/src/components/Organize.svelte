<!--
  All pages at a glance, to take some out of this print. The file itself is never touched.
  Only the rows in view exist, so thousands of pages are no more work than twenty.
-->
<script lang="ts">
  import { SvelteSet } from 'svelte/reactivity';
  import { app, type OpenDoc } from '../lib/store.svelte';
  import Icon from './Icon.svelte';
  import Picture from './Picture.svelte';

  let { doc, onclose, onopen }: { doc: OpenDoc; onclose: () => void; onopen: (page: number) => void } = $props();
  const total = $derived(doc.info?.pages ?? 0);
  const path = $derived(doc.info?.path ?? '');
  const gone = $derived(new Set(doc.removed));
  const pages = $derived(Array.from({ length: total }, (_, i) => i + 1).filter((p) => !gone.has(p)));
  const marked = new SvelteSet<number>();
  let last = 0;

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

  function toggle(p: number, range: boolean) {
    if (range && last) {
      const [a, b] = [pages.indexOf(last), pages.indexOf(p)].sort((x, y) => x - y);
      if (a! >= 0) pages.slice(a, b! + 1).forEach((x) => marked.add(x));
    } else if (marked.has(p)) marked.delete(p);
    else marked.add(p);
    last = p;
  }
  /** Holding a page selects everything from the last one to here. */
  let hold = 0;
  let held = false;
  function press(p: number) {
    held = false;
    clearTimeout(hold);
    hold = window.setTimeout(() => {
      held = true;
      toggle(p, true);
    }, 450);
  }
  const letGo = () => clearTimeout(hold);

  function drop(list: number[]) {
    doc.removed = [...doc.removed, ...list];
    marked.clear();
    last = 0;
  }
  const others = $derived(pages.filter((p) => !marked.has(p)));
</script>

<svelte:window onkeydown={(e) => e.key === 'Escape' && onclose()} />

<div class="organize" role="dialog" aria-label="整理頁面">
  <header>
    <button class="icon-btn" aria-label="關閉" onclick={onclose}><Icon name="close" /></button>
    <div>
      <h2>{marked.size ? `已選 ${marked.size} 頁` : `${pages.length} 頁`}</h2>
      <small>{doc.removed.length ? `已拿掉 ${doc.removed.length} 頁，原檔不變` : '點選頁面，長按可連續選取'}</small>
    </div>
    <button class="btn btn-quiet" onclick={() => (marked.size === pages.length ? marked.clear() : pages.forEach((p) => marked.add(p)))}>{marked.size === pages.length && pages.length ? '全不選' : '全選'}</button>
  </header>

  <div class="wall scroll" bind:clientWidth={width} bind:clientHeight={height} onscroll={(e) => (top = e.currentTarget.scrollTop)}>
    <div class="tall" style:height="{rows * row + GAP}px">
      {#each shown as { p, n } (p)}
        <button
          class={['cell', { on: marked.has(p) }]}
          aria-pressed={marked.has(p)}
          aria-label="第 {p} 頁"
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
          <span class="thumb" style:height="{Math.round(cell * 1.414)}px"><Picture key="{path}#{p}/s" load={() => app.api.documentPreview(path, p, 320)} alt="" /></span>
          <span class="tick"><Icon name="ok" size={18} /></span>
          <span class="no num">{p}</span>
        </button>
      {/each}
    </div>
  </div>

  <footer>
    {#if marked.size}
      <button class="btn btn-big danger" data-act="remove-pages" disabled={!others.length} onclick={() => drop([...marked])}><Icon name="trash" size={20} />拿掉 {marked.size} 頁</button>
      <button class="btn btn-line btn-big" data-act="keep-pages" disabled={!others.length} onclick={() => drop(others)}>只留這 {marked.size} 頁</button>
    {:else}
      {#if doc.removed.length}
        <button class="btn btn-line btn-big" data-act="restore-pages" disabled={app.exporting} onclick={() => (doc.removed = [])}>全部復原</button>
        <button class="btn btn-line btn-big" data-act="export-pages" disabled={app.exporting} onclick={() => app.exportDoc(doc)}>{app.exporting ? '匯出中' : '另存 PDF'}</button>
      {/if}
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
  footer .btn {
    flex: 1;
    max-width: 280px;
    padding: 0 var(--s3);
  }
  .danger {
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
