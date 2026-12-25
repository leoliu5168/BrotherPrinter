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
  <input {id} type="range" {min} {max} {step} bind:value aria-valuetext={text(value)} style:--p="{((value - min) / (max - min)) * 100}%" />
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
  output {
    font-weight: 600;
    color: var(--go-text);
  }
  input {
    appearance: none;
    width: 100%;
    height: 40px;
    margin: 0;
    background: none;
    cursor: pointer;
  }
  input::-webkit-slider-runnable-track {
    height: 8px;
    border-radius: 4px;
    background: linear-gradient(90deg, var(--go) var(--p), var(--sunk) var(--p));
  }
  input::-webkit-slider-thumb {
    appearance: none;
    width: 26px;
    height: 26px;
    margin-top: -9px;
    border-radius: 50%;
    border: 3px solid var(--paper);
    background: var(--go);
    box-shadow: 0 2px 8px rgb(0 0 0 / 28%);
    transition: transform var(--mid) var(--spring);
  }
  input:active::-webkit-slider-thumb {
    transform: scale(1.18);
  }
</style>
