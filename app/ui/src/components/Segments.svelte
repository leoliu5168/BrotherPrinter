<script lang="ts" generics="T extends string | number">
  let {
    label,
    options,
    value = $bindable(),
  }: { label: string; options: { value: T; title: string; hint?: string }[]; value: T } = $props();
  const name = $props.id();
  const hint = $derived(options.find((o) => o.value === value)?.hint);
</script>

<fieldset>
  <legend>{label}</legend>
  <div class="row">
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
    display: flex;
    border-radius: var(--r-md);
    background: var(--field);
    box-shadow: inset 0 0 0 1px var(--line-strong);
    padding: 3px;
    gap: 2px;
  }
  label {
    flex: 1 1 0;
    display: grid;
    place-items: center;
    min-height: calc(var(--tap) - 6px);
    padding: 0 6px;
    border-radius: 8px;
    text-align: center;
    line-height: 1.25;
    cursor: pointer;
    white-space: nowrap;
  }
  label.on {
    background: var(--go);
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
