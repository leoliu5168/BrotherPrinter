<!-- What can be printed, as a small fan of sheets. -->
<script lang="ts">
  const kinds = [
    { mark: 'W', name: 'word' },
    { mark: 'PDF', name: 'pdf' },
    { mark: 'P', name: 'slides' },
  ];
</script>

<div class="fan" aria-hidden="true">
  {#each kinds as k (k.name)}
    <div class="sheet {k.name}">
      <b>{k.mark}</b>
      <i></i><i></i><i class="s"></i><i></i><i class="s"></i>
    </div>
  {/each}
</div>

<style>
  .fan {
    position: relative;
    width: 236px;
    height: 190px;
    margin: 0 auto;
  }
  .sheet {
    position: absolute;
    left: 50%;
    bottom: 0;
    width: 118px;
    height: 158px;
    margin-left: -59px;
    padding: 14px 13px;
    display: grid;
    align-content: start;
    gap: 9px;
    border-radius: 10px;
    background: var(--m-paper);
    box-shadow: var(--shadow-page);
    transform-origin: 50% 120%;
    transform: rotate(var(--r));
    animation: spread 620ms var(--spring) both;
  }
  .word {
    --r: -17deg;
    --c: #2f6fd6;
  }
  .pdf {
    --r: 0deg;
    --c: #d6443a;
    z-index: 2;
    height: 172px;
    animation-delay: 60ms;
  }
  .slides {
    --r: 17deg;
    --c: #d9762b;
    animation-delay: 30ms;
  }
  b {
    justify-self: start;
    padding: 3px 9px;
    border-radius: 7px;
    background: var(--c);
    color: #fff;
    font-size: 13px;
    line-height: 1.4;
    margin-bottom: 4px;
  }
  i {
    height: 4px;
    border-radius: 2px;
    background: var(--m-paper-ink);
    opacity: 0.55;
  }
  .s {
    width: 62%;
  }
  @keyframes spread {
    from {
      opacity: 0;
      transform: rotate(0deg) translateY(26px);
    }
  }
</style>
