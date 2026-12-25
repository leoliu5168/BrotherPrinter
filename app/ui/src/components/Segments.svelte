<script lang="ts" generics="T extends string | number">
  let {
    label,
    options,
    value = $bindable(),
  }: { label: string; options: { value: T; title: string; hint?: string }[]; value: T } = $props();
  const name = $props.id();
  const at = $derived(Math.max(0, options.findIndex((o) => o.value === value)));
  const hint = $derived(options.find((o) => o.value === value)?.hint);
</script>

<fieldset>
  <legend>{label}</legend>
  <div class={['row', { full: options.length > 4 }]} style:--n={options.length}>
    <span class="thumb" aria-hidden="true" style:transform="translateX({at * 100}%)"></span>
    {#each options as o (o.value)}
      <label class={{ on: o.value === value }}>
        <input class="sr-only" type="radio" {name} value={o.value} checked={o.value === value} onchange={() => (value = o.value)} />
        {o.title}
      </label>
    {/each}
  </div>
  {#if hint}<p class="small muted">{hint}</p>{/if}
</fieldset>

<style>
  fieldset {
    min-width: 0;
  }
  legend {
    padding: 0;
    margin-bottom: 6px;
    font-weight: 600;
    font-size: var(--t-sm);
  }
  .row {
    position: relative;
    display: grid;
    grid-template-columns: repeat(var(--n), minmax(0, 1fr));
    border-radius: var(--r-md);
    background: var(--sunk);
    padding: 4px;
  }
  .thumb {
    position: absolute;
    inset: 4px auto 4px 4px;
    width: calc((100% - 8px) / var(--n));
    border-radius: 10px;
    background: linear-gradient(180deg, var(--go-2), var(--go));
    box-shadow: 0 2px 8px rgb(0 0 0 / 16%);
    transition: transform 260ms var(--ease);
  }
  label {
    position: relative;
    display: grid;
    place-items: center;
    min-height: calc(var(--tap) - 6px);
    padding: 0 2px;
    border-radius: 8px;
    text-align: center;
    line-height: 1.25;
    cursor: pointer;
    white-space: nowrap;
    transition: color var(--mid) linear;
  }
  /* Five or more next to each other. */
  .full label {
    font-size: min(var(--t-md), 17px);
  }
  label.on {
    color: var(--go-ink);
    font-weight: 600;
  }
  label:has(:focus-visible) {
    outline: 2px solid var(--focus);
    outline-offset: 2px;
  }
  label:active:not(.on) {
    background: var(--hover);
  }
  p {
    margin-top: 6px;
  }
</style>
