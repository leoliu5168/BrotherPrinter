<script lang="ts">
  import Icon from '../components/Icon.svelte';
  import Dock from '../components/Dock.svelte';
  import Glass from '../components/Glass.svelte';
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

  const tone = (v: number) => (v === 0 ? '標準' : v > 0 ? `加深 ${v}` : `調淡 ${-v}`);
  async function begin() {
    sending = true;
    await app.run(app.api.startCopy({ copies, paper: 'a4', quality, darkness, zoomPercent }));
    sending = false;
  }
</script>

<div class="split">
  <section class="stage">
    <div class="art"><Glass running={activity === 'scanning'} progress={job?.phase === 'scanning' ? job.progress : null} label={describe(app.status)} /></div>
    <div class="say" aria-live="polite">
      {#if running && job}
        <h1>{phaseCopy[job.phase]}</h1>
        <p class="muted">{waitCopy(job.phase, seconds) ?? '可以離開這個畫面，影印會繼續。'}</p>
      {:else if blocked}
        <h1 class="bad">{statusCopy(app.status).title}</h1>
        <p class="muted">{statusCopy(app.status).hint}</p>
      {:else}
        <h1>把原稿放上玻璃</h1>
        <p class="muted">要印的那面朝下，對齊左上角</p>
      {/if}
    </div>
  </section>
  <Dock
    chips={[
      { id: 'copies', name: '份數', value: `${copies} 份` },
      { id: 'zoom', name: '縮放', value: zoomPercent === 100 ? '原尺寸' : `${zoomPercent}%` },
      { id: 'tone', name: '濃淡', value: darkness ? tone(darkness) : '濃淡標準' },
      { id: 'quality', name: '品質', value: `${qualityCopy[quality].title}品質` },
    ]}
  >
    {#snippet setting(id)}
      {#if id === 'copies'}<Stepper label="份數" bind:value={copies} />
      {:else if id === 'zoom'}<Slider label="縮放" min={50} max={200} step={5} bind:value={zoomPercent} text={(v) => (v === 100 ? '原尺寸' : `${v}%`)} />
      {:else if id === 'tone'}<Slider label="濃淡" min={-50} max={50} step={5} bind:value={darkness} text={tone} />
      {:else}<Segments label="品質" options={Object.entries(qualityCopy).map(([value, c]) => ({ value: value as PrintQuality, ...c }))} bind:value={quality} />{/if}
    {/snippet}
    {#snippet start()}
      <button class="btn btn-go btn-big btn-wide btn-start" data-act="start-copy" disabled={sending} onclick={begin}>
        <Icon name="copy" />{running ? '再影印一次' : '開始影印'}{copies > 1 ? ` ${copies} 份` : ''}
      </button>
    {/snippet}
  </Dock>
</div>

<style>
  .split {
    height: 100%;
    display: grid;
    grid-template-columns: minmax(0, 1fr) 344px;
    background: radial-gradient(closest-side, var(--copy-soft), transparent) 8% 40% / 70% 80% no-repeat var(--ground);
  }
  .stage {
    display: grid;
    align-content: center;
    justify-items: center;
    gap: var(--s5);
    min-height: 0;
    container-type: size;
    padding: var(--s5) var(--gutter);
    text-align: center;
  }
  .art {
    width: min(86cqw, 380px, 56cqh);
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
  @media (max-width: 719.98px) {
    .split {
      grid-template: minmax(0, 1fr) auto / minmax(0, 1fr);
      background-position: 50% 10%;
      background-size: 160% 80%;
    }
    .stage {
      padding: var(--s4) var(--gutter);
      gap: var(--s4);
    }
    .art {
      width: min(74cqw, 50cqh);
    }
    .say {
      min-height: 84px;
    }
  }
</style>
