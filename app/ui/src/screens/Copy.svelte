<script lang="ts">
  import Icon from '../components/Icon.svelte';
  import BothSides from '../components/BothSides.svelte';
  import CardCheck from '../components/CardCheck.svelte';
  import Dialog from '../components/Dialog.svelte';
  import Dock from '../components/Dock.svelte';
  import Glass from '../components/Glass.svelte';
  import PutBack from '../components/PutBack.svelte';
  import Segments from '../components/Segments.svelte';
  import Slider from '../components/Slider.svelte';
  import Stepper from '../components/Stepper.svelte';
  import TurnOver from '../components/TurnOver.svelte';
  import { cardCopy, copyDoing, copySteps, copyTurn, phaseCopy, qualityCopy, statusCopy, waitCopy } from '../lib/copy';
  import { activityOf, describe } from '../lib/machine';
  import { app, isFinal } from '../lib/store.svelte';
  import type { CardCopy, PrintQuality, Sides } from '../lib/types';

  let copies = $state(1);
  let darkness = $state(0);
  let zoomPercent = $state(100);
  let quality = $state<PrintQuality>('normal');
  let sides = $state<Sides>('one');
  /** What lies on the glass: a sheet of paper or an identity card. */
  let kind = $state<'paper' | 'card'>('paper');
  let layout = $state<CardCopy>('onePage');
  let sending = $state(false);
  const both = $derived(app.copying);
  const card = $derived(both ? !!both.request.card : kind === 'card');
  const later = () => app.copying && (app.copying.ask = false);

  const job = $derived(app.shown?.kind === 'copy' ? app.shown : null);
  const running = $derived(!!job && !isFinal(job));
  const doing = $derived(both ? copyDoing(both.step, both.scanned, both.request.card) : null);
  const at = $derived((doing?.nth ?? 1) - 1);
  const turn = $derived(both ? copyTurn(both.step, both.request.card) : null);
  const activity = $derived(activityOf(app.status, app.shown));
  const blocked = $derived(app.status?.alerts.some((a) => a.severity === 'error') || app.status?.state === 'offline');
  const seconds = $derived(job ? (app.now - job.since) / 1000 : 0);

  const tone = (v: number) => (v === 0 ? '標準' : v > 0 ? `加深 ${v}` : `調淡 ${-v}`);
  async function begin() {
    sending = true;
    // Always what is chosen on the screen right now.
    if (kind === 'card') await app.startCopy({ copies, paper: 'a4', quality, darkness, zoomPercent: 100, card: layout }, layout === 'oneSide' ? 'one' : 'long');
    else await app.startCopy({ copies, paper: 'a4', quality, darkness, zoomPercent, card: null }, sides);
    sending = false;
  }
  const stop = () => {
    if (both?.job) void app.run(app.api.cancelJob(both.job));
    app.copying = null;
  };
</script>

<div class="split">
  <section class="stage">
    <div class={['kind', { held: !!both }]}>
      {#each [['paper', '文件'], ['card', '證件']] as const as [value, title] (value)}
        <button class={{ on: kind === value }} data-act="copy-{value}" aria-pressed={kind === value} disabled={!!both} onclick={() => (kind = value)}>{title}</button>
      {/each}
    </div>
    <div class="middle">
    <div class="art"><Glass {card} running={activity === 'scanning'} progress={job?.phase === 'scanning' ? job.progress : null} label={describe(app.status)} /></div>
    <div class="say" aria-live="polite">
      {#if running && job}
        <h1>{both?.job && doing ? doing.text : phaseCopy[job.phase]}</h1>
        <p class="muted">{waitCopy(job.phase, seconds) ?? '可以離開這個畫面，影印會繼續。'}</p>
      {:else if blocked}
        <h1 class="bad">{statusCopy(app.status).title}</h1>
        <p class="muted">{statusCopy(app.status).hint}</p>
      {:else}
        <h1>{card ? '把證件放在左上角' : '把原稿放上玻璃'}</h1>
        <p class="muted">{card ? '正面朝下，離邊約半公分' : '要印的那面朝下，對齊左上角'}</p>
      {/if}
    </div>
    </div>
  </section>
  <Dock
    quiet={!!both}
    chips={[
      { id: 'copies', name: '份數', value: `${copies} 份` },
      ...(card
        ? [{ id: 'layout', name: '正反面怎麼排', value: cardCopy[layout].title }]
        : [
            { id: 'sides', name: '單面或雙面', value: sides === 'one' ? '單面' : '雙面' },
            { id: 'zoom', name: '縮放', value: zoomPercent === 100 ? '原尺寸' : `${zoomPercent}%` },
          ]),
      { id: 'tone', name: '濃淡', value: darkness ? tone(darkness) : '濃淡標準' },
      { id: 'quality', name: '品質', value: `${qualityCopy[quality].title}品質` },
    ]}
  >
    {#snippet setting(id)}
      {#if id === 'copies'}<Stepper label="份數" bind:value={copies} />
      {:else if id === 'layout'}<Segments label="正反面怎麼排" options={Object.entries(cardCopy).map(([value, c]) => ({ value: value as CardCopy, ...c }))} bind:value={layout} />
      {:else if id === 'sides'}<BothSides bind:value={sides} />
      {:else if id === 'zoom'}<Slider label="縮放" min={50} max={200} step={5} bind:value={zoomPercent} text={(v) => (v === 100 ? '原尺寸' : `${v}%`)} />
      {:else if id === 'tone'}<Slider label="濃淡" min={-50} max={50} step={5} bind:value={darkness} text={tone} />
      {:else}<Segments label="品質" options={Object.entries(qualityCopy).map(([value, c]) => ({ value: value as PrintQuality, ...c }))} bind:value={quality} />{/if}
    {/snippet}
    {#snippet start()}
      {#if both}
        {#if !both.job}<div class="portion" role="status">
          <span class="dots" aria-hidden="true">{#each { length: copySteps(both.request.card) }, i}<i class={{ past: i < at, now: i === at }}></i>{/each}</span>
          <strong>{both.failed ? '這一步沒有完成' : turn?.before}</strong>
          <span class="small">{both.failed ? '掃好的第一面還在。確認印表機和紙張後再試一次。' : `${card ? '證件影印' : '雙面影印'}，第 ${at + 1} 步，共 ${copySteps(both.request.card)} 步`}</span>
        </div>{/if}
        <div class="pair">
        <button class="btn btn-line btn-big" data-act="copy-stop" onclick={stop}>不印了</button>
        <button class="btn btn-go btn-big btn-wide btn-start" data-act="copy-step" disabled={!!both.job} onclick={() => (both.failed ? app.copyStep() : (both.ask = true))}>
          <Icon name="copy" />{both.job ? '進行中' : both.failed ? '再試一次' : turn?.key}
        </button>
        </div>
      {:else}
        <button class="btn btn-go btn-big btn-wide btn-start" data-act="start-copy" disabled={sending} onclick={begin}>
          <Icon name="copy" />{running ? '再影印一次' : card ? '影印證件' : sides === 'one' ? '開始影印' : '開始雙面影印'}{copies > 1 ? ` ${copies} 份` : ''}
        </button>
      {/if}
    {/snippet}
  </Dock>
</div>

{#if both?.ask && !both.job}
  <Dialog title={turn?.before ?? ''} onclose={later}>
    {#if both.step === 'back'}<TurnOver {card} />
    {:else if both.step === 'print'}<CardCheck bind:turned={both.upsideDown} nonce={String(app.copySeen)} />
    {:else}<PutBack />{/if}
    <div class="acts">
      <button class="btn btn-go btn-big btn-start" data-act="copy-go" onclick={() => app.copyStep()}>{turn?.go}</button>
      {#if both.step === 'print'}<button class="btn btn-line btn-big" data-act="scan-back-again" onclick={() => app.scanBackAgain()}>重掃背面</button>
      {:else}<button class="btn btn-line btn-big" onclick={later}>等一下</button>{/if}
    </div>
  </Dialog>
{/if}

<style>
  .pair {
    display: flex;
    gap: var(--s2);
  }
  .pair .btn-line {
    flex: none;
    min-height: 68px;
    padding: 0 var(--s4);
    border-radius: 24px;
  }
  .pair .btn-start {
    flex: 1;
    width: auto;
    min-width: 0;
    padding: 0 var(--s3);
  }
  /* Too low for both: the words matter more than the picture. */
  @container (max-height: 230px) {
    .art {
      display: none;
    }
  }
  :global(:root[data-size='huge']) .pair .btn-start :global(svg) {
    display: none;
  }
  /* As high as the card of the running job that it takes turns with. */
  .portion {
    align-content: center;
    min-height: calc(1.4 * var(--t-md) + 2.8 * var(--t-sm) + 13px + 2 * var(--s3));
    padding: var(--s3) var(--s4);
    border-radius: 16px;
    background: var(--amber-soft);
    display: grid;
    gap: 2px;
    text-align: center;
  }
  .dots {
    display: flex;
    justify-content: center;
    gap: 6px;
    margin-bottom: 4px;
  }
  .dots i {
    width: 34px;
    height: 6px;
    border-radius: 3px;
    background: var(--line);
  }
  .dots .past,
  .dots .now {
    background: var(--go);
  }
  .dots .now {
    opacity: 0.55;
  }
  .split {
    height: 100%;
    display: grid;
    grid-template-columns: minmax(0, 1fr) clamp(320px, 34vw, 344px);
    background: radial-gradient(closest-side, var(--copy-soft), transparent) 8% 40% / 70% 80% no-repeat var(--ground);
  }
  .stage {
    display: grid;
    grid-template: auto minmax(0, 1fr) / minmax(0, 1fr);
    min-height: 0;
    padding: var(--s4) var(--gutter) var(--s5);
    text-align: center;
  }
  .kind {
    justify-self: center;
    display: flex;
    gap: 4px;
    padding: 4px;
    border-radius: 27px;
    background: var(--paper);
    box-shadow: var(--shadow-card);
  }
  .kind button {
    min-width: 104px;
    min-height: 46px;
    padding: 0 var(--s4);
    border-radius: 23px;
    font-weight: 600;
    transition: background var(--mid) linear;
  }
  .kind .on {
    background: linear-gradient(180deg, var(--go-2), var(--go));
    color: var(--go-ink);
  }
  /* In the middle of it: the place stays, so nothing moves. */
  .held {
    opacity: 0.45;
  }
  .middle {
    display: grid;
    align-content: center;
    justify-items: center;
    gap: var(--s4);
    min-height: 0;
    container-type: size;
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
      padding: var(--s3) var(--gutter);
    }
    .art {
      width: min(74cqw, 50cqh);
    }
    .say {
      min-height: 84px;
    }
  }
</style>
