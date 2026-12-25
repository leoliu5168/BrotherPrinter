<!--
  The printer as a friendly sign, in the style of the app's own icon. The sheet in front says how
  things are with one large symbol, so nobody has to read to know; every wait moves. Only transform
  and opacity are animated.
-->
<script lang="ts" module>
  export type Activity =
    | 'idle'
    | 'sleeping'
    | 'waking'
    | 'printing'
    | 'scanning'
    | 'working'
    | 'searching'
    | 'offline'
    | 'noPaper'
    | 'coverOpen'
    | 'jam';
</script>

<script lang="ts">
  let { activity = 'idle', label }: { activity?: Activity; label: string } = $props();
  const uid = $props.id();
  const waits = $derived(activity === 'waking' || activity === 'working' || activity === 'searching');
</script>

<svg class="machine {activity}" viewBox="0 0 360 292" role="img" aria-label={label}>
  <defs>
    <linearGradient id="{uid}-body" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0" stop-color="var(--d-body)" />
      <stop offset="1" stop-color="var(--d-body-2)" />
    </linearGradient>
    <linearGradient id="{uid}-beam" x1="0" y1="0" x2="1" y2="0">
      <stop offset="0" stop-color="#7ff0b8" stop-opacity="0" />
      <stop offset="0.5" stop-color="#7ff0b8" />
      <stop offset="1" stop-color="#7ff0b8" stop-opacity="0" />
    </linearGradient>
    <clipPath id="{uid}-out"><rect x="90" y="172" width="180" height="120" /></clipPath>
    <clipPath id="{uid}-seam"><rect x="50" y="118" width="260" height="8" rx="4" /></clipPath>
  </defs>

  <ellipse cx="180" cy="232" rx="142" ry="13" fill="var(--d-shadow)" />

  {#if activity === 'searching'}
    <g class="waves" fill="none" stroke="var(--go)" stroke-width="7" stroke-linecap="round">
      <path d="M160 62a28 28 0 0 1 40 0" /><path d="M140 42a56 56 0 0 1 80 0" /><path d="M120 22a84 84 0 0 1 120 0" />
    </g>
  {:else}
    <g class="stock">
      <rect x="112" y="30" width="136" height="100" rx="14" fill="var(--d-stock)" />
      {#if activity === 'noPaper'}<rect class="hint" x="112" y="30" width="136" height="100" rx="14" fill="none" stroke="var(--amber)" stroke-width="5" stroke-dasharray="14 11" />{/if}
    </g>
  {/if}

  <g class="lid"><rect x="50" y="84" width="260" height="52" rx="26" fill="url(#{uid}-body)" /></g>
  <rect x="50" y="98" width="260" height="126" rx="32" fill="url(#{uid}-body)" />
  <rect x="50" y="118" width="260" height="3" fill="var(--d-line)" />
  <g clip-path="url(#{uid}-seam)"><rect class="beam" x="-60" y="116" width="120" height="8" fill="url(#{uid}-beam)" /></g>
  <circle class="ping" cx="274" cy="146" r="9" />
  <circle class="led" cx="274" cy="146" r="9" />
  <rect x="90" y="166" width="180" height="15" rx="7.500" fill="var(--d-slot)" />

  <g clip-path="url(#{uid}-out)">
    <g class="sheet">
      <path d="M106 160h148v106a14 14 0 0 1-14 14H120a14 14 0 0 1-14-14z" fill="var(--d-paper)" />
      <path d="M106 173h148v9H106z" fill="#0b1615" opacity="0.1" />
      {#if activity === 'printing'}
        <g fill="var(--d-ink)"><rect x="126" y="198" width="70" height="9" rx="4.500" fill="var(--go)" /><rect x="126" y="216" width="108" height="7" rx="3.500" /><rect x="126" y="232" width="108" height="7" rx="3.500" /><rect x="126" y="248" width="74" height="7" rx="3.500" /></g>
      {:else if waits}
        <g class="dots" fill="var(--go)"><circle cx="150" cy="228" r="9" /><circle cx="180" cy="228" r="9" /><circle cx="210" cy="228" r="9" /></g>
      {:else if activity === 'scanning'}
        <g class="dots" fill="var(--scan)"><circle cx="150" cy="228" r="9" /><circle cx="180" cy="228" r="9" /><circle cx="210" cy="228" r="9" /></g>
      {:else}
        <g class="sign" fill="none" stroke-width="13" stroke-linecap="round" stroke-linejoin="round">
          {#if activity === 'idle'}<path class="tick" pathLength="1" d="m154 229 18 18 35-38" stroke="var(--go)" />
          {:else if activity === 'sleeping'}<path d="M197 246a26 26 0 1 1-20-44 21 21 0 0 0 20 44Z" fill="var(--scan)" stroke="none" />
          {:else if activity === 'offline'}<path d="m160 208 40 40M200 208l-40 40" stroke="var(--red)" />
          {:else}<path d="M180 202v26M180 249h.01" stroke="var(--amber)" />{/if}
        </g>
      {/if}
    </g>
  </g>
</svg>

<style>
  svg {
    --light: var(--go-2);
    --d-body: #ffffff;
    --d-body-2: #e6edea;
    --d-line: rgb(20 40 34 / 10%);
    --d-stock: #cfe7db;
    --d-slot: #1c2624;
    --d-paper: #ffffff;
    --d-ink: #c3cecb;
    --d-shadow: rgb(16 50 38 / 14%);
    display: block;
    width: 100%;
    height: auto;
    overflow: visible;
  }
  :global([data-theme='dark']) svg {
    --d-body: #f2f6f4;
    --d-body-2: #c4d0cb;
    --d-line: rgb(20 40 34 / 16%);
    --d-stock: #7fae98;
    --d-paper: #fbfdfc;
    --d-shadow: rgb(0 0 0 / 45%);
    /* the signs lie on white paper in both themes */
    --go: #0c8a57;
    --scan: #1673c4;
    --red: #d3362a;
    --amber: #dd8a06;
  }
  .led,
  .ping {
    fill: var(--light);
  }
  .ping {
    transform-origin: 274px 146px;
    animation: ping 2.4s ease-out infinite;
  }
  .sleeping {
    --light: var(--scan);
  }
  .offline {
    --light: var(--red);
  }
  .noPaper,
  .coverOpen,
  .jam {
    --light: var(--amber);
  }
  .sleeping .led {
    animation: breathe 3.2s ease-in-out infinite alternate;
  }
  .sleeping .ping,
  .offline .ping {
    display: none;
  }
  .offline .stock,
  .noPaper .stock > rect:first-child {
    opacity: 0.35;
  }
  .hint {
    animation: breathe 900ms ease-in-out infinite alternate;
  }
  .lid {
    transform-origin: 300px 118px;
    transition: transform 420ms var(--ease);
  }
  .coverOpen .lid {
    transform: rotate(16deg);
  }
  .beam {
    opacity: 0;
  }
  .scanning .beam {
    opacity: 1;
    animation: beam 1.7s ease-in-out infinite alternate;
  }
  .printing .sheet {
    animation: feed 1.9s var(--ease) infinite;
  }
  .printing .stock {
    animation: take 1.9s var(--ease) infinite;
  }
  .jam .sheet {
    animation: shake 900ms ease-in-out infinite alternate;
  }
  .tick {
    stroke-dasharray: 1;
    animation: draw 520ms 120ms var(--ease) backwards;
  }
  .sign {
    transform-origin: 180px 228px;
    animation: pop 380ms var(--spring);
  }
  .dots circle {
    animation: hop 620ms ease-in-out infinite alternate;
  }
  .dots circle:nth-child(2) {
    animation-delay: 160ms;
  }
  .dots circle:nth-child(3) {
    animation-delay: 320ms;
  }
  .waves path {
    animation: breathe 760ms ease-in-out infinite alternate;
  }
  .waves path:nth-child(2) {
    animation-delay: 180ms;
  }
  .waves path:nth-child(3) {
    animation-delay: 360ms;
  }
  @keyframes ping {
    from {
      transform: scale(1);
      opacity: 0.55;
    }
    70%,
    to {
      transform: scale(2.7);
      opacity: 0;
    }
  }
  @keyframes breathe {
    from {
      opacity: 1;
    }
    to {
      opacity: 0.25;
    }
  }
  @keyframes beam {
    to {
      transform: translateX(300px);
    }
  }
  @keyframes feed {
    0% {
      transform: translateY(-112px);
    }
    72%,
    88% {
      transform: none;
      opacity: 1;
    }
    100% {
      transform: translateY(14px);
      opacity: 0;
    }
  }
  @keyframes take {
    50%,
    to {
      transform: translateY(10px);
    }
  }
  @keyframes shake {
    from {
      transform: translate(-3px, -22px) rotate(-2deg);
    }
    to {
      transform: translate(3px, -26px) rotate(2deg);
    }
  }
  @keyframes draw {
    from {
      stroke-dashoffset: 1;
    }
  }
  @keyframes pop {
    from {
      transform: scale(0.6);
      opacity: 0;
    }
  }
  @keyframes hop {
    from {
      transform: translateY(5px);
      opacity: 0.35;
    }
    to {
      transform: translateY(-5px);
    }
  }
</style>
