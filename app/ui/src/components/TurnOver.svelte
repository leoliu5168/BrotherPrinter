<!-- The original on the glass is turned to its other side; its top stays where it was. -->
<script lang="ts">
  import Steps from './Steps.svelte';
</script>

<Steps label="把玻璃上的原稿翻到另一面" steps={['打開上蓋，拿起原稿', '翻到還沒掃的那一面，朝下放', '文字上方的朝向不變，對齊左上角']}>
  <rect x="50" y="20" width="220" height="150" rx="20" fill="var(--d-slot)" />
  <rect x="62" y="32" width="196" height="126" rx="12" fill="#a9d3dc" />
  <g class="sheet">
    <rect x="112" y="38" width="86" height="114" rx="5" fill="#fff" stroke="var(--d-edge)" stroke-width="2" />
    <path d="M124 56h40M124 72h62M124 86h62M124 100h50" stroke="#8fa39b" stroke-width="5" stroke-linecap="round" />
  </g>
</Steps>

<style>
  .sheet {
    transform-box: fill-box;
    transform-origin: center;
    animation: turn 2.6s var(--ease) infinite;
  }
  @keyframes turn {
    0%,
    20% {
      transform: none;
    }
    45% {
      transform: translateY(-8px) scale(0.02, 1.06);
    }
    70%,
    100% {
      transform: scaleX(-1);
    }
  }
</style>
