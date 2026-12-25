<!-- An image that is loaded when it comes near the screen and given back when it leaves. -->
<script lang="ts">
  import { line } from '../lib/line';

  let {
    load,
    key,
    alt,
    onshape,
    eager = false,
  }: { load: () => Promise<Blob>; key: string; alt: string; eager?: boolean; onshape?: (width: number, height: number) => void } = $props();
  let box: HTMLElement;
  let url = $state('');
  let failed = $state(false);

  $effect(() => {
    void key;
    let live = '';
    let visible = false;
    let turn = 0;
    const drop = () => {
      turn++;
      if (live) URL.revokeObjectURL(live);
      live = url = '';
    };
    const show = (on: boolean) => {
      if (on === visible) return;
      visible = on;
      if (!on) return drop();
      const mine = ++turn;
      failed = false;
      const wanted = () => mine === turn;
      line(wanted, () =>
        load().then(
          (blob) => {
            if (wanted()) url = live = URL.createObjectURL(blob);
          },
          () => {
            if (wanted()) failed = true;
          },
        ),
      );
    };
    // The page beside the one in view: ready before anybody swipes to it.
    if (eager) {
      show(true);
      return drop;
    }
    const seen = new IntersectionObserver(([entry]) => entry && show(entry.isIntersecting), { rootMargin: '300px' });
    seen.observe(box);
    return () => {
      seen.disconnect();
      drop();
    };
  });
</script>

<div class="box" bind:this={box}>
  {#if url}
    <img
      class="fade"
      src={url}
      {alt}
      draggable="false"
      onload={(e) => {
        const img = e.currentTarget as HTMLImageElement;
        onshape?.(img.naturalWidth, img.naturalHeight);
      }}
    />
  {:else if failed}
    <span class="small muted">無法預覽</span>
  {:else}
    <i class="wait"></i>
  {/if}
</div>

<style>
  .box {
    width: 100%;
    height: 100%;
    display: grid;
    place-items: center;
    overflow: hidden;
  }
  img {
    width: 100%;
    height: 100%;
    object-fit: contain;
  }
  .wait {
    width: 46%;
    height: 40%;
    background: repeating-linear-gradient(var(--m-paper-ink) 0 3px, transparent 3px 12px);
    opacity: 0.35;
    animation: pulse 1.1s ease-in-out infinite alternate;
  }
  @keyframes pulse {
    to {
      opacity: 0.12;
    }
  }
</style>
