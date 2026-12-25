<!-- How much is left, as a ring that fills when it comes into view. -->
<script lang="ts">
  let { label, percent, text, low = false }: { label: string; percent: number | null; text: string; low?: boolean } = $props();
  const R = 30;
  const round = 2 * Math.PI * R;
</script>

<div class={['ring', { low }]}>
  <svg viewBox="0 0 76 76" width="76" height="76" aria-hidden="true">
    <circle class="track" cx="38" cy="38" r={R} />
    {#if percent !== null}
      <circle class="fill" cx="38" cy="38" r={R} stroke-dasharray={round} stroke-dashoffset={round * (1 - percent / 100)} style:--all={round} transform="rotate(-90 38 38)" />
    {/if}
  </svg>
  <span class="num">{percent !== null ? percent : '–'}{#if percent !== null}<small>%</small>{/if}</span>
  <p><strong>{label}</strong><em>{text}</em></p>
</div>

<style>
  .ring {
    position: relative;
    display: flex;
    align-items: center;
    gap: var(--s3);
    min-width: 0;
  }
  svg {
    flex: none;
  }
  circle {
    fill: none;
    stroke-width: 8;
    stroke-linecap: round;
  }
  .track {
    stroke: var(--line);
  }
  .fill {
    stroke: var(--go);
    transition: stroke-dashoffset 600ms var(--ease);
    animation: fill 900ms var(--ease) both;
  }
  .low .fill {
    stroke: var(--amber);
  }
  span {
    position: absolute;
    left: 0;
    width: 76px;
    text-align: center;
    font-weight: 700;
    font-size: var(--t-lg);
  }
  small {
    font-size: 11px;
    font-weight: 600;
    color: var(--ink-3);
  }
  p {
    display: grid;
    line-height: 1.35;
    min-width: 0;
  }
  em {
    font-style: normal;
    font-size: var(--t-sm);
    color: var(--ink-2);
  }
  .low em {
    color: var(--amber-text);
    font-weight: 600;
  }
  @keyframes fill {
    from {
      stroke-dashoffset: var(--all);
    }
  }
</style>
