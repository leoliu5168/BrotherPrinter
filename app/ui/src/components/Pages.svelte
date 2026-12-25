<!--
  The pages of a document side by side, to be swiped. The rail follows the finger and glides to a
  page when it is let go; only the page in view and its neighbours exist.
-->
<script lang="ts">
  import type { Snippet } from 'svelte';
  import Icon from './Icon.svelte';
  import Sheet from './Sheet.svelte';

  export interface Leaf {
    key: string;
    load: () => Promise<Blob>;
    alt: string;
    /** Its own shape, where there is no paper to put it on. */
    size?: { w: number; h: number };
  }
  let {
    count,
    leaf,
    paper = { w: 210, h: 297 },
    margins = false,
    tone = 'none',
    at = $bindable(0),
    onorganize,
    more,
  }: {
    count: number;
    leaf: (i: number) => Leaf;
    paper?: { w: number; h: number };
    margins?: boolean;
    tone?: string;
    at?: number;
    onorganize: () => void;
    /** What else can be done with the page in view. */
    more?: Snippet;
  } = $props();

  let track: HTMLElement;
  let rail: HTMLElement;
  const near = $derived(
    Array.from({ length: 5 }, (_, i) => at - 2 + i)
      .filter((i) => i >= 0 && i < count)
      .map((i) => ({ i, ...leaf(i) })),
  );

  // Pages were taken out: stay within what is there.
  $effect(() => {
    if (at >= count) at = Math.max(0, count - 1);
  });

  const go = (i: number) => (at = Math.min(count - 1, Math.max(0, i)));

  // --- the finger. It moves the rail directly; nothing else is calculated while it does.
  let grip: { id: number; x: number; y: number; from: number; dx: number; time: number; speed: number; on: boolean } | null = null;

  function down(e: PointerEvent) {
    if (grip || e.button !== 0 || count < 2) return;
    // Taken hold of while it still glides: go on from where it is.
    const from = new DOMMatrix(getComputedStyle(rail).transform).m41 + at * track.clientWidth;
    grip = { id: e.pointerId, x: e.clientX, y: e.clientY, from, dx: 0, time: e.timeStamp, speed: 0, on: Math.abs(from) > 2 };
    if (grip.on) hold();
  }
  function hold() {
    track.setPointerCapture(grip!.id);
    rail.style.transition = 'none';
    pull();
  }
  function pull() {
    let dx = grip!.from + grip!.dx;
    // Beyond the first and the last page it gives only a little.
    if ((at === 0 && dx > 0) || (at === count - 1 && dx < 0)) dx *= 0.3;
    rail.style.transform = `translate3d(calc(${-at * 100}% + ${dx}px), 0, 0)`;
  }
  function move(e: PointerEvent) {
    if (!grip || e.pointerId !== grip.id) return;
    const dx = e.clientX - grip.x;
    if (!grip.on) {
      if (Math.abs(dx) < 7) return;
      if (Math.abs(e.clientY - grip.y) > Math.abs(dx)) return void (grip = null);
      grip.on = true;
      hold();
    }
    const passed = Math.max(1, e.timeStamp - grip.time);
    grip.speed = 0.6 * ((dx - grip.dx) / passed) + 0.4 * grip.speed;
    grip.dx = dx;
    grip.time = e.timeStamp;
    pull();
  }
  function up(e: PointerEvent) {
    if (!grip || e.pointerId !== grip.id) return;
    const { on, dx, from, speed, time } = grip;
    grip = null;
    if (!on) return;
    // Held still before letting go: that was not a flick.
    const rested = e.timeStamp - time > 90 ? 0 : speed;
    const far = Math.abs(dx + from) > track.clientWidth * 0.22;
    const quick = Math.abs(rested) > 0.35 && Math.abs(dx) > 12;
    const way = quick ? -Math.sign(rested) : far ? -Math.sign(dx + from) : 0;
    // Back to the style sheet, which glides to the page.
    rail.style.transition = '';
    go(at + way);
    rail.style.transform = `translate3d(${-at * 100}%, 0, 0)`;
  }

  /** Two fingers on a touch pad: one page per gesture. */
  let wheeled = 0;
  function wheel(e: WheelEvent) {
    if (Math.abs(e.deltaX) <= Math.abs(e.deltaY) || Math.abs(e.deltaX) < 8) return;
    e.preventDefault();
    if (e.timeStamp - wheeled > 260) go(at + Math.sign(e.deltaX));
    wheeled = e.timeStamp;
  }
  function key(e: KeyboardEvent) {
    if (e.key === 'ArrowRight') go(at + 1);
    else if (e.key === 'ArrowLeft') go(at - 1);
    else return;
    e.preventDefault();
  }
</script>

<div class="pages">
  <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
  <div
    class="track"
    bind:this={track}
    onpointerdown={down}
    onpointermove={move}
    onpointerup={up}
    onpointercancel={up}
    onwheel={wheel}
    onkeydown={key}
    tabindex="0"
    role="region"
    aria-label="頁面預覽"
  >
    <div class="rail" bind:this={rail} style:transform="translate3d({-at * 100}%, 0, 0)">
      {#each near as { i, key, load, alt, size } (key)}
        <div class="slide" style:left="{i * 100}%">
          <Sheet paper={size ?? paper} {margins} {tone} {key} {load} {alt} turn={!size} eager={Math.abs(i - at) <= 1} />
        </div>
      {/each}
    </div>
    {#if count > 1}
      <button class="turn back" aria-label="上一頁" disabled={at <= 0} onclick={() => go(at - 1)}><Icon name="left" size={26} /></button>
      <button class="turn on" aria-label="下一頁" disabled={at >= count - 1} onclick={() => go(at + 1)}><Icon name="right" size={26} /></button>
    {/if}
  </div>
  <div class="pager">
    {#if count > 1}
      <button class="where" data-act="organize" aria-label="第 {at + 1} 頁，共 {count} 頁。整理頁面" onclick={onorganize}>
        <Icon name="grid" size={18} /><span class="num" style:min-width="{2 * String(count).length + 3}ch">{at + 1} / {count}</span>
      </button>
    {/if}
    {@render more?.()}
  </div>
</div>

<style>
  .pages {
    align-self: stretch;
    width: 100%;
    display: grid;
    grid-template-rows: minmax(0, 1fr) auto;
    gap: var(--s2);
    min-height: 0;
  }
  .track {
    position: relative;
    overflow: hidden;
    border-radius: 4px;
    outline-offset: -2px;
    /* Sideways belongs to us. */
    touch-action: pan-y pinch-zoom;
    cursor: grab;
  }
  .rail {
    position: absolute;
    inset: 0;
    transition: transform 280ms var(--ease);
    will-change: transform;
  }
  .slide {
    position: absolute;
    top: 0;
    bottom: 0;
    width: 100%;
    display: grid;
    place-items: center;
    /* Room for the keys at both sides: they never lie on the page. */
    padding: 6px 60px 14px;
    container-type: size;
  }
  .turn {
    position: absolute;
    top: 50%;
    display: grid;
    place-items: center;
    width: 48px;
    height: 48px;
    margin-top: -28px;
    border-radius: 50%;
    background: var(--paper);
    color: var(--go-text);
    box-shadow: var(--shadow-card);
    transition: opacity var(--mid);
  }
  .turn:disabled {
    opacity: 0;
  }
  .turn:active {
    transform: scale(0.92);
  }
  .back {
    left: 6px;
  }
  .on {
    right: 6px;
  }
  .pager {
    justify-self: center;
    display: flex;
    align-items: center;
    gap: var(--s2);
    height: 48px;
    white-space: nowrap;
  }
  .where .num {
    text-align: center;
  }
  .where {
    display: flex;
    align-items: center;
    gap: var(--s2);
    min-height: 40px;
    padding: 0 var(--s4);
    border-radius: 20px;
    background: var(--paper);
    box-shadow: var(--shadow-card);
    font-weight: 600;
    transition: transform var(--mid) var(--ease);
  }
  .where:active {
    transform: scale(0.95);
  }
  .where :global(svg) {
    color: var(--go-text);
  }
</style>
