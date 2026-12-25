<script lang="ts">
  import { errorCopy } from '../lib/copy';
  import { app } from '../lib/store.svelte';
  import Icon from './Icon.svelte';
  const said = $derived(app.notice?.error ? errorCopy[app.notice.error.code] : null);
</script>

{#if app.notice}
  <div class={['notice rise', { bad: !!said }]} role={said ? 'alert' : 'status'}>
    <Icon name={said ? 'warn' : 'ok'} />
    <div>
      <strong>{said?.title ?? app.notice.text}</strong>
      {#if said}<span>{said.hint}</span>{/if}
      {#if app.notice.place}<button class="go" onclick={() => app.run(app.api.openSaved())}>開啟資料夾</button>{/if}
    </div>
    <button class="icon-btn" aria-label="關閉" onclick={() => (app.notice = null)}><Icon name="close" size={20} /></button>
  </div>
{/if}

<style>
  .notice {
    position: fixed;
    z-index: 20;
    top: calc(var(--s4) + var(--safe-t));
    right: var(--s4);
    max-width: min(420px, calc(100vw - 32px));
    display: flex;
    align-items: center;
    gap: var(--s3);
    padding: var(--s1) var(--s1) var(--s1) var(--s4);
    min-height: 56px;
    border-radius: 20px;
    background: var(--paper);
    box-shadow: var(--shadow-float);
    color: var(--go-text);
  }
  .go {
    padding: var(--s1) 0;
    font-weight: 600;
    text-decoration: underline;
    text-underline-offset: 3px;
  }
  .bad {
    color: var(--red-text);
  }
  div div {
    flex: 1;
    display: grid;
    padding: var(--s2) 0;
    color: var(--ink);
    line-height: 1.45;
  }
  span {
    color: var(--ink-2);
    font-size: var(--t-sm);
  }
  .icon-btn {
    color: var(--ink-3);
  }
</style>
