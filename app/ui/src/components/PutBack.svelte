<!--
  The printed stack goes back into the cassette as it came out. The machine prints on the side that
  faces up in the cassette and delivers face down, so nothing has to be turned.
-->
<script lang="ts">
  import Steps from './Steps.svelte';
</script>

<Steps label="把印好的整疊紙，直接放回下面的紙匣" steps={['等紙都出來，從上面拿起整疊紙', '不要翻面，也不要轉方向', '直接放進下面的紙匣，疊在最上層']}>
  <ellipse cx="150" cy="178" rx="126" ry="9" fill="var(--d-shadow)" />
  <rect x="42" y="38" width="196" height="92" rx="24" fill="var(--d-body)" />
  <rect x="42" y="62" width="196" height="3" fill="var(--d-line)" />
  <rect x="70" y="76" width="140" height="12" rx="6" fill="var(--d-slot)" />
  <path d="M56 130h168v26a12 12 0 0 1-12 12H68a12 12 0 0 1-12-12z" fill="var(--d-tray)" />
  <rect x="70" y="138" width="140" height="12" rx="6" fill="var(--d-slot)" />
  <g class="stack">
    <rect x="84" y="82" width="112" height="34" rx="6" fill="#fff" stroke="var(--d-edge)" stroke-width="2" />
    <rect x="84" y="77" width="112" height="34" rx="6" fill="#fff" stroke="var(--d-edge)" stroke-width="2" />
    <rect x="84" y="72" width="112" height="34" rx="6" fill="#fff" stroke="var(--d-edge)" stroke-width="2" />
  </g>
  <path class="arrow" d="M268 88v52m-15-15 15 16 15-16" fill="none" stroke="var(--go)" stroke-width="9" stroke-linecap="round" stroke-linejoin="round" />
</Steps>

<style>
  .stack {
    animation: back 3s var(--ease) infinite;
  }
  .arrow {
    animation: nod 750ms ease-in-out infinite alternate;
  }
  @keyframes back {
    0%,
    18% {
      transform: none;
      opacity: 1;
    }
    40% {
      transform: translateY(-14px);
    }
    72% {
      transform: translateY(58px);
      opacity: 1;
    }
    86%,
    100% {
      transform: translateY(66px);
      opacity: 0;
    }
  }
  @keyframes nod {
    to {
      transform: translateY(8px);
    }
  }
</style>
