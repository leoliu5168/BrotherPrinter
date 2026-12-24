<!--
  The user's own printer, drawn from the front and alive: its LCD shows the real text, paper comes
  out while it prints, the lamp travels while it scans, it breathes while it sleeps. Every wait in
  the app is explained here. Only transform and opacity are animated.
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
  let { activity = 'idle', text = null, label }: { activity?: Activity; text?: string | null; label: string } = $props();

  /** The display has two lines of 16 characters; break where the machine would. */
  const lines = $derived.by(() => {
    const words = (text ?? '').split(' ').filter(Boolean);
    const out = ['', ''];
    for (const w of words) {
      const at = !out[1] && (out[0] + ' ' + w).trim().length <= 16 ? 0 : 1;
      out[at] = (out[at] + ' ' + w).trim();
    }
    return out.map((l) => l.slice(0, 16));
  });
  const uid = $props.id();
</script>

<svg class="machine {activity}" viewBox="0 0 520 372" role="img" aria-label={label}>
  <defs>
    <linearGradient id="{uid}-body" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0" stop-color="var(--m-body)" />
      <stop offset="1" stop-color="var(--m-body-2)" />
    </linearGradient>
    <linearGradient id="{uid}-lid" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0" stop-color="var(--m-body-2)" />
      <stop offset="0.35" stop-color="var(--m-body)" />
      <stop offset="1" stop-color="var(--m-body-2)" />
    </linearGradient>
    <linearGradient id="{uid}-panel" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0" stop-color="var(--m-black-3)" />
      <stop offset="0.16" stop-color="var(--m-black)" />
      <stop offset="1" stop-color="var(--m-black-2)" />
    </linearGradient>
    <linearGradient id="{uid}-beam" x1="0" y1="0" x2="1" y2="0">
      <stop offset="0" stop-color="#dfffe9" stop-opacity="0" />
      <stop offset="0.5" stop-color="#f4fff8" />
      <stop offset="1" stop-color="#dfffe9" stop-opacity="0" />
    </linearGradient>
    <clipPath id="{uid}-out"><rect x="140" y="206" width="240" height="160" /></clipPath>
    <clipPath id="{uid}-gap"><rect x="66" y="95" width="388" height="9" rx="2" /></clipPath>
  </defs>

  <ellipse cx="260" cy="350" rx="226" ry="11" fill="var(--m-shadow)" opacity="0.55" />

  <!-- paper cassette at the bottom, sticking out as on the real one -->
  <g class="tray">
    <rect x="122" y="296" width="276" height="44" rx="6" fill="var(--m-tray)" />
    <rect x="122" y="332" width="276" height="10" rx="4" fill="var(--m-tray-2)" />
    <g class="stack">
      <rect x="136" y="290" width="248" height="36" rx="1.5" fill="var(--m-paper)" stroke="var(--m-paper-edge)" />
      <path d="M136 320h248M136 323.5h248" stroke="var(--m-paper-edge)" stroke-width="0.8" />
    </g>
    <path d="M240 336h40" stroke="var(--m-body-3)" stroke-width="3" stroke-linecap="round" />
  </g>

  <!-- housing -->
  <path d="M62 150h396v150a18 18 0 0 1-18 18H80a18 18 0 0 1-18-18z" fill="url(#{uid}-body)" stroke="var(--m-edge)" />
  <path d="M112 318v-22a10 10 0 0 1 10-10h276a10 10 0 0 1 10 10v22z" fill="var(--m-black-2)" opacity="0.9" />
  <path d="M78 262h40M402 262h40" stroke="var(--m-body-3)" stroke-width="1.2" />

  <!-- output slot and its flap -->
  <path d="M74 172h372v16c0 12-10 20-24 20H98c-14 0-24-8-24-20z" fill="var(--m-black-2)" />
  <path d="M150 206h220l22 52a5 5 0 0 1-5 7H133a5 5 0 0 1-5-7z" fill="var(--m-black)" />
  <path d="M190 212l-12 42M260 212v42M330 212l12 42" stroke="var(--m-key)" stroke-width="3" opacity="0.7" />
  <rect x="140" y="196" width="240" height="8" rx="3" fill="var(--m-key)" />

  <!-- a printed sheet sliding out -->
  <g clip-path="url(#{uid}-out)">
    <g class="sheet">
      <rect x="156" y="70" width="208" height="150" rx="1.5" fill="var(--m-paper)" stroke="var(--m-paper-edge)" />
      <path
        d="M176 92h92M176 108h168M176 120h168M176 132h150M176 150h168M176 162h168M176 174h110M176 192h168M176 204h140"
        stroke="var(--m-paper-ink)"
        stroke-width="4"
        stroke-linecap="round"
      />
    </g>
  </g>
  <g class="crumple">
    <path d="M168 204h184l-8 20-18-8-16 14-22-12-20 16-18-14-24 12-16-16-24 10z" fill="var(--m-paper)" stroke="var(--m-paper-edge)" />
  </g>

  <!-- lid over the glass -->
  <rect x="66" y="92" width="388" height="14" fill="var(--m-key)" />
  <g clip-path="url(#{uid}-gap)">
    <rect class="glow" x="66" y="95" width="388" height="9" fill="#cfeedd" />
    <rect class="beam" x="-60" y="93" width="120" height="13" fill="url(#{uid}-beam)" />
  </g>
  <g class="lid">
    <path d="M84 48h352a22 22 0 0 1 21 16l5 24a5 5 0 0 1-5 6H63a5 5 0 0 1-5-6l5-24a22 22 0 0 1 21-16z" fill="url(#{uid}-lid)" stroke="var(--m-edge)" />
  </g>

  <!-- control panel -->
  <path d="M54 104h412a6 6 0 0 1 6 6v44c0 14-10 22-26 22H74c-16 0-26-8-26-22v-44a6 6 0 0 1 6-6z" fill="url(#{uid}-panel)" />
  <text x="72" y="131" class="brand">DCP</text>
  <g class="lcd">
    <rect x="160" y="113" width="138" height="48" rx="6" fill="var(--m-key)" stroke="var(--m-black-3)" />
    <rect class="lit" x="167" y="120" width="124" height="34" rx="2" fill="var(--m-lcd)" />
    <rect class="dim" x="167" y="120" width="124" height="34" rx="2" fill="var(--m-lcd-dim)" />
    <text x="172" y="134" class="chars" textLength={lines[0]!.length > 1 ? lines[0]!.length * 7.1 : undefined}>{lines[0]}</text>
    <text x="172" y="149" class="chars" textLength={lines[1]!.length > 1 ? lines[1]!.length * 7.1 : undefined}>{lines[1]}</text>
  </g>
  <g fill="var(--m-key)" stroke="var(--m-black-3)">
    <rect x="312" y="118" width="22" height="9" rx="4.5" />
    <rect x="312" y="144" width="22" height="9" rx="4.5" />
    <circle cx="352" cy="122" r="6" />
    <circle cx="352" cy="149" r="6" />
    <rect x="374" y="118" width="22" height="9" rx="4.5" />
    <rect x="426" y="118" width="26" height="10" rx="5" />
    <rect x="426" y="144" width="26" height="10" rx="5" />
  </g>
  <path d="M432 123h14" stroke="#c94a50" stroke-width="2.4" stroke-linecap="round" />
  <path d="M432 149h14" stroke="#3aa76d" stroke-width="2.4" stroke-linecap="round" />
  <!-- the Wi-Fi key lights up lime on the real machine -->
  <rect class="lamp-halo" x="368" y="138" width="34" height="21" rx="9" fill="var(--lamp)" />
  <rect class="lamp-off" x="373" y="143" width="24" height="11" rx="4" fill="var(--m-black-3)" />
  <rect class="lamp" x="373" y="143" width="24" height="11" rx="4" fill="var(--lamp)" />

  <g class="mark">
    <circle cx="436" cy="70" r="17" fill="var(--amber)" />
    <path d="M436 61v10M436 77.5v.1" stroke="#2a1a00" stroke-width="3.6" stroke-linecap="round" />
  </g>
</svg>

<style>
  .machine {
    width: 100%;
    height: auto;
    overflow: visible;
  }
  .brand {
    font: italic 700 13px var(--font);
    letter-spacing: 0.5px;
    fill: #dfe5e4;
  }
  .chars {
    font: 600 11.5px var(--font-mono);
    fill: var(--m-lcd-ink);
    white-space: pre;
  }
  .sheet,
  .crumple,
  .mark,
  .beam,
  .glow,
  .lamp-halo,
  .dim {
    opacity: 0;
  }
  .sheet {
    transform: translateY(-20px);
  }
  .lid {
    transform-origin: 60px 94px;
    transition: transform 420ms var(--ease);
  }
  .stack {
    transition: transform 420ms var(--ease);
  }
  .lamp,
  .dim,
  .mark {
    transition: opacity var(--slow) linear;
  }

  /* asleep: the display dims and the lamp breathes */
  .sleeping .dim {
    opacity: 0.55;
  }
  .sleeping .lamp {
    animation: breathe 4.8s ease-in-out infinite;
  }
  /* waking: lamp blinks quickly, display comes back step by step */
  .waking .lamp {
    animation: blink 700ms steps(2, jump-none) infinite;
  }
  .waking .lamp-halo {
    animation: halo 1.4s ease-out infinite;
  }
  .waking .dim {
    animation: dawn 2.8s ease-in-out infinite;
  }
  .searching .lamp-halo,
  .working .lamp-halo {
    animation: halo 1.6s ease-out infinite;
  }
  .printing .sheet {
    animation: eject 2.6s linear infinite;
  }
  .printing .lamp-halo {
    animation: halo 1.3s ease-out infinite;
  }
  .scanning .glow {
    opacity: 0.45;
  }
  .scanning .beam {
    opacity: 1;
    animation: travel 2.8s cubic-bezier(0.45, 0.05, 0.55, 0.95) infinite alternate;
  }
  .offline .lamp {
    opacity: 0;
  }
  .offline .dim {
    opacity: 0.85;
  }
  .offline .chars {
    opacity: 0;
  }
  .noPaper .stack {
    transform: translateY(34px);
    opacity: 0;
  }
  .noPaper .tray {
    animation: nudge 1.8s var(--ease) infinite;
  }
  .coverOpen .lid {
    transform: rotate(-7deg);
  }
  .jam .crumple,
  .noPaper .mark,
  .coverOpen .mark,
  .jam .mark {
    opacity: 1;
  }
  @keyframes breathe {
    50% {
      opacity: 0.18;
    }
  }
  @keyframes blink {
    from {
      opacity: 0.2;
    }
    to {
      opacity: 1;
    }
  }
  @keyframes halo {
    from {
      opacity: 0.7;
    }
    to {
      opacity: 0;
    }
  }
  @keyframes dawn {
    from {
      opacity: 0.6;
    }
    to {
      opacity: 0;
    }
  }
  @keyframes eject {
    0% {
      opacity: 1;
      transform: translateY(-20px);
    }
    72% {
      opacity: 1;
      transform: translateY(134px);
    }
    86% {
      opacity: 0;
      transform: translateY(142px);
    }
    100% {
      opacity: 0;
      transform: translateY(142px);
    }
  }
  @keyframes travel {
    to {
      transform: translateX(520px);
    }
  }
  @keyframes nudge {
    30% {
      transform: translateY(7px);
    }
    60% {
      transform: translateY(0);
    }
  }
</style>
