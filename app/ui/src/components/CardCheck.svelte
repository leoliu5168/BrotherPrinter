<!-- Both sides of a card before they are printed. One that lay upside down is put right with a tap. -->
<script lang="ts">
  import { app } from '../lib/store.svelte';
  import Icon from './Icon.svelte';
  import Picture from './Picture.svelte';

  let { turned = $bindable(), nonce }: { turned: [boolean, boolean]; nonce: string } = $props();
  const sides = [
    { side: 'front', title: '正面' },
    { side: 'back', title: '背面' },
  ] as const;
</script>

<div class="sides">
  {#each sides as { side, title }, i (side)}
    <div class="side">
      <div class={['card', { turned: turned[i] }]}><Picture key="card/{side}/{nonce}" load={() => app.api.cardPreview(side)} alt={title} eager /></div>
      <button class="btn btn-line" data-act="turn-{side}" aria-pressed={turned[i]} onclick={() => (turned[i] = !turned[i])}><Icon name="rotate" size={20} />{title}轉正</button>
    </div>
  {/each}
</div>
<p class="muted small">哪一面的字是倒的，就按它的「轉正」。</p>

<style>
  .sides {
    display: grid;
    gap: var(--s3);
  }
  .side {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto;
    align-items: center;
    gap: var(--s3);
  }
  /* Room for a card in either position, so that nothing moves when it appears. */
  .card {
    position: relative;
    justify-self: center;
    aspect-ratio: 1.56;
    width: min(100%, 200px, 27vh);
    overflow: hidden;
    border-radius: 10px;
    background: #fff;
    box-shadow: var(--shadow-card);
    transition: transform 260ms var(--ease);
  }
  .turned {
    transform: rotate(180deg);
  }
  .card :global(> *) {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    object-fit: contain;
  }
  .card :global(img) {
    width: 100%;
    height: 100%;
    object-fit: contain;
  }
  .side .btn {
    min-height: 54px;
    padding: 0 var(--s3);
  }
</style>
