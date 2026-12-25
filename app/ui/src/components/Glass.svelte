<!--
  The scanner glass from above: shows where the sheet goes, and the lamp follows the real progress.
  One composited layer moves; nothing is repainted.
-->
<script lang="ts">
  let { running = false, progress = null, card = false, label }: { running?: boolean; progress?: number | null; card?: boolean; label: string } = $props();
</script>

<div class={['bed', { running, known: progress !== null }]} role="img" aria-label={label}>
  <div class="glass">
    <span class="corner" aria-hidden="true"></span>
    {#if card}<div class="id" aria-hidden="true"><b></b><i></i><i></i><i></i></div>{/if}
    <div class={['sheet', { gone: card }]} aria-hidden="true">
      <i class="h"></i><i></i><i></i><i class="s"></i><b></b><i></i><i class="s"></i>
    </div>
    <div class="lamp" aria-hidden="true" style:transform={running && progress !== null ? `translateY(${progress * 100}%)` : undefined}><i></i></div>
  </div>
</div>

<style>
  .bed {
    width: 100%;
    aspect-ratio: 1 / 1.16;
    padding: 7%;
    border-radius: 22px;
    background: linear-gradient(160deg, var(--m-black-3), var(--m-black) 22%, var(--m-black-2));
    box-shadow: var(--shadow-page);
  }
  .glass {
    position: relative;
    height: 100%;
    border-radius: 8px;
    background: linear-gradient(135deg, #b9d9e4 0%, #d9ecf1 38%, #a9cedb 100%);
    overflow: hidden;
  }
  :global([data-theme='dark']) .glass {
    background: linear-gradient(135deg, #3d5a66 0%, #55747f 38%, #334f5a 100%);
  }
  .corner {
    position: absolute;
    left: 7px;
    top: 7px;
    width: 18px;
    height: 18px;
    border: solid var(--scan);
    border-width: 4px 0 0 4px;
    border-radius: 4px 0 0 0;
    z-index: 2;
    animation: nudge 1.8s var(--ease) infinite alternate;
  }
  .gone {
    display: none !important;
  }
  /* A card in its real proportion to the glass, a little away from the edges. */
  .id {
    position: absolute;
    left: 22px;
    top: 22px;
    width: 46%;
    aspect-ratio: 85.6 / 54;
    display: grid;
    grid-template: repeat(3, 1fr) / 34% 1fr;
    gap: 8% 9%;
    padding: 5%;
    border-radius: 9px;
    background: #fff;
    box-shadow: 0 6px 18px rgb(0 0 0 / 22%);
  }
  .id b {
    grid-row: 1 / 4;
    border-radius: 5px;
    background: #c4d3cd;
  }
  .id i {
    align-self: center;
    height: 6px;
    border-radius: 3px;
    background: #b9c6c1;
  }
  .sheet {
    position: absolute;
    left: 14px;
    top: 14px;
    width: 72%;
    height: 82%;
    display: grid;
    align-content: start;
    gap: 7%;
    padding: 12% 10%;
    border-radius: 3px;
    background: var(--m-paper);
    box-shadow: 0 2px 10px rgb(0 0 0 / 22%);
    animation: lay 520ms var(--ease) both;
  }
  .sheet i {
    height: 3px;
    border-radius: 2px;
    background: var(--m-paper-ink);
    opacity: 0.75;
  }
  .sheet .h {
    width: 46%;
    height: 6px;
    background: #4d9be0;
  }
  .sheet .s {
    width: 70%;
  }
  .sheet b {
    height: 26px;
    border-radius: 4px;
    background: linear-gradient(100deg, #cfe5f8, #fbdcc0);
  }
  /* As tall as the glass, with the light at its upper edge: moving it by percent is the progress. */
  .lamp {
    position: absolute;
    inset: 0;
    opacity: 0;
    transition: opacity var(--slow) linear;
    will-change: transform;
  }
  .lamp i {
    display: block;
    height: 64px;
    margin-top: -60px;
    background: linear-gradient(to bottom, transparent, rgb(190 255 226 / 55%) 88%, #f2fff9);
    box-shadow: 0 2px 14px 2px rgb(200 255 232 / 80%);
  }
  .running .lamp {
    opacity: 1;
  }
  .running.known .lamp {
    transition:
      opacity var(--slow) linear,
      transform 900ms linear;
  }
  .running:not(.known) .lamp {
    animation: sweep 2.2s ease-in-out infinite alternate;
  }
  .running .corner {
    animation: none;
  }
  @keyframes sweep {
    to {
      transform: translateY(100%);
    }
  }
  @keyframes nudge {
    to {
      transform: translate(3px, 3px);
    }
  }
  @keyframes lay {
    from {
      opacity: 0;
      transform: translate(16px, 22px) rotate(4deg);
    }
  }
</style>
