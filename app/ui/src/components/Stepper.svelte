<script lang="ts">
  import Icon from './Icon.svelte';
  let { label, value = $bindable(), min = 1, max = 99, unit = '份' }: { label: string; value: number; min?: number; max?: number; unit?: string } =
    $props();
  const id = $props.id();
  const set = (n: number) => (value = Math.min(max, Math.max(min, Math.round(n) || min)));
</script>

<div>
  <label for={id}>{label}</label>
  <div class="row">
    <button class="icon-btn" type="button" aria-label="減少{label}" disabled={value <= min} onclick={() => set(value - 1)}><Icon name="minus" /></button>
    <input {id} class="num" inputmode="numeric" {value} onchange={(e) => { set(Number(e.currentTarget.value.normalize('NFKC'))); e.currentTarget.value = String(value); }} />
    <span class="muted">{unit}</span>
    <button class="icon-btn" type="button" aria-label="增加{label}" disabled={value >= max} onclick={() => set(value + 1)}><Icon name="plus" /></button>
  </div>
</div>

<style>
  label {
    display: block;
    margin-bottom: 6px;
    font-weight: 600;
    font-size: var(--t-sm);
  }
  .row {
    display: flex;
    align-items: center;
    border-radius: var(--r-md);
    background: var(--field);
    box-shadow: inset 0 0 0 1px var(--line-strong);
  }
  input {
    flex: 1;
    min-width: 0;
    height: var(--tap);
    border: 0;
    background: none;
    text-align: right;
    font-size: var(--t-xl);
    font-weight: 600;
    user-select: text;
    -webkit-user-select: text;
  }
  span {
    flex: 1;
    padding-left: 6px;
  }
</style>
