<script lang="ts">
  import Icon from '../components/Icon.svelte';
  import Machine from '../components/Machine.svelte';
  import Segments from '../components/Segments.svelte';
  import Slider from '../components/Slider.svelte';
  import Stepper from '../components/Stepper.svelte';
  import { phaseCopy, qualityCopy, statusCopy, waitCopy } from '../lib/copy';
  import { activityOf, describe } from '../lib/machine';
  import { app, isFinal } from '../lib/store.svelte';
  import type { PrintQuality } from '../lib/types';

  let copies = $state(1);
  let darkness = $state(0);
  let zoomPercent = $state(100);
  let quality = $state<PrintQuality>('normal');
  let sending = $state(false);

  const job = $derived(app.shown?.kind === 'copy' ? app.shown : null);
  const running = $derived(!!job && !isFinal(job));
  const activity = $derived(activityOf(app.status, app.shown));
  const blocked = $derived(app.status?.alerts.some((a) => a.severity === 'error') || app.status?.state === 'offline');
  const seconds = $derived(job ? (app.now - job.since) / 1000 : 0);

  async function start() {
    sending = true;
    await app.run(app.api.startCopy({ copies, paper: 'a4', quality, darkness, zoomPercent }));
    sending = false;
  }
</script>

<div class="split">
  <section class="stage">
    <div class="art"><Machine {activity} text={app.status?.panelText} label={describe(app.status)} /></div>
    <div class="say" aria-live="polite">
      {#if running && job}
        <h1>{phaseCopy[job.phase]}</h1>
        <p class="muted">{waitCopy(job.phase, seconds) ?? '可以離開這個畫面，影印會繼續。'}</p>
      {:else if blocked}
        <h1 class="bad">{statusCopy(app.status).title}</h1>
        <p class="muted">{statusCopy(app.status).hint}</p>
      {:else}
        <h1>把原稿放上玻璃</h1>
        <p class="muted">要印的那一面朝下，對齊玻璃左上角的箭頭，再蓋上上蓋。</p>
      {/if}
    </div>
  </section>
  <aside class="scroll">
    <Stepper label="份數" bind:value={copies} />
    <Slider label="濃淡" min={-50} max={50} step={5} bind:value={darkness} text={(v) => (v === 0 ? '標準' : v > 0 ? `深 ${v}` : `淡 ${-v}`)} />
    <Slider label="縮放" min={50} max={200} step={5} bind:value={zoomPercent} text={(v) => (v === 100 ? '原尺寸' : `${v}%`)} />
    <Segments label="品質" options={Object.entries(qualityCopy).map(([value, c]) => ({ value: value as PrintQuality, ...c }))} bind:value={quality} />
    <div class="foot">
      <button class="btn btn-go btn-big btn-wide" data-act="start-copy" disabled={sending} onclick={start}>
        <Icon name="copy" />{running ? '再影印一次' : '開始影印'}{copies > 1 ? ` ${copies} 份` : ''}
      </button>
    </div>
  </aside>
</div>

<style>
  .split {
    height: 100%;
    display: grid;
    grid-template-columns: minmax(0, 1fr) 328px;
  }
  .stage {
    display: grid;
    align-content: center;
    justify-items: center;
    gap: var(--s5);
    padding: var(--s6) var(--gutter);
    background: var(--ground);
    text-align: center;
  }
  .art {
    width: min(100%, 460px, 66vh);
  }
  .say {
    max-width: 30em;
    min-height: 92px;
  }
  h1 {
    font-size: var(--t-2xl);
    margin-bottom: var(--s1);
  }
  .bad {
    color: var(--red-text);
  }
  aside {
    display: flex;
    flex-direction: column;
    gap: var(--s5);
    padding: var(--s5) var(--s5) 0;
  }
  .foot {
    position: sticky;
    bottom: 0;
    margin-top: auto;
    padding: var(--s4) 0 var(--s5);
    background: var(--body);
  }
  @media (max-width: 719.98px) {
    .split {
      grid-template: auto minmax(0, 1fr) / minmax(0, 1fr);
    }
    .stage {
      padding: var(--s4) var(--gutter);
      gap: var(--s3);
    }
    .art {
      width: min(66%, 24vh * 1.4);
    }
    .say {
      min-height: 86px;
    }
    aside {
      padding: var(--s4) var(--gutter) 0;
      gap: var(--s4);
    }
    .foot {
      padding: var(--s3) 0 var(--s4);
    }
  }
</style>
