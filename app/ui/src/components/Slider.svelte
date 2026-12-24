<script lang="ts">
  let {
    label,
    value = $bindable(),
    min,
    max,
    step = 1,
    text,
  }: { label: string; value: number; min: number; max: number; step?: number; text: (v: number) => string } = $props();
  const id = $props.id();
</script>

<div>
  <div class="head"><label for={id}>{label}</label><output class="num" for={id}>{text(value)}</output></div>
  <input {id} type="range" {min} {max} {step} bind:value aria-valuetext={text(value)} />
</div>

<style>
  .head {
    display: flex;
    justify-content: space-between;
    font-size: var(--t-sm);
  }
  label {
    font-weight: 600;
  }
  input {
    width: 100%;
    height: 36px;
    margin: 0;
    accent-color: var(--go);
  }
</style>
