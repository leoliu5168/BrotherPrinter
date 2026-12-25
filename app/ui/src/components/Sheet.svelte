<!-- One page as it will lie on the paper. The paper turns with the page: the printer does the same. -->
<script lang="ts">
  import Picture from './Picture.svelte';

  let {
    paper,
    margins,
    tone,
    key,
    load,
    alt,
    eager,
    turn = true,
  }: { paper: { w: number; h: number }; margins: boolean; tone: string; key: string; load: () => Promise<Blob>; alt: string; eager: boolean; turn?: boolean } = $props();
  let wide = $state(false);
  const size = $derived(wide ? { w: paper.h, h: paper.w } : paper);
  const border = $derived(margins ? `${(5.6 / size.h) * 100}% ${(2.8 / size.w) * 100}% ${(2.8 / size.h) * 100}%` : '0');
</script>

<div class="paper" style:aspect-ratio="{size.w} / {size.h}" style:--ratio={size.w / size.h} style:padding={border} style:filter={tone}>
  <Picture {key} {load} {alt} {eager} onshape={(w, h) => (wide = turn && w > h)} />
</div>

<style>
  .paper {
    width: min(100cqw - 2 * var(--s3), (100cqh - 20px) * var(--ratio));
    background: #fff;
    border-radius: 3px;
    box-shadow: var(--shadow-page);
  }
</style>
