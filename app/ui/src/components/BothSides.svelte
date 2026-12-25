<!-- One side or both. How to turn the sheets is only asked, and explained, for both. -->
<script lang="ts">
  import { sidesCopy } from '../lib/copy';
  import type { Sides } from '../lib/types';
  import Segments from './Segments.svelte';

  /** pages: there is an order to explain. */
  let { value = $bindable(), pages = false }: { value: Sides; pages?: boolean } = $props();
</script>

<div class="both">
  <Segments label="單面或雙面" options={[{ value: 0, title: '單面' }, { value: 1, title: '雙面' }]} bind:value={() => (value === 'one' ? 0 : 1), (v) => (value = v ? 'long' : 'one')} />
  {#if value !== 'one'}
    <Segments label="怎麼翻頁" options={(['long', 'short'] as const).map((side) => ({ value: side as Sides, ...sidesCopy[side] }))} bind:value />
    <p class="small muted">{#if pages}先印一面，再把紙放回去印另一面，畫面會教你怎麼放。會從最後一頁印起，這樣順序才會對。{:else}先掃好兩面，再印兩面。這台不會自己翻紙，中途要把紙放回去一次，畫面會教你。{/if}</p>
  {/if}
</div>

<style>
  .both {
    display: grid;
    gap: var(--s3);
  }
</style>
