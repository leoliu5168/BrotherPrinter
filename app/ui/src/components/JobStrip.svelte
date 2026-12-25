<!-- What the machine is doing for us right now. Stays out of the way and never blocks anything. -->
<script lang="ts">
  import { copyDoing, copyTurn, errorCopy, jobKindCopy, jobLine, jobTitle, statusCopy, stepsOf } from '../lib/copy';
  import { app, isFinal } from '../lib/store.svelte';
  import Icon, { type IconName } from './Icon.svelte';

  /** inside: part of the dock with the start key. There the screen itself tells some of it. */
  let { inside = false }: { inside?: boolean } = $props();

  const told = $derived(inside && !!app.shown && isFinal(app.shown) && app.shown.phase !== 'failed' && (app.shown.kind === 'scan' || !!app.batch || !!app.copying));
  const job = $derived(told ? null : app.shown);
  const seconds = $derived(job ? Math.max(0, (app.now - job.since) / 1000) : 0);
  const queued = $derived(app.active.filter((j) => j.id !== job?.id).length);
  /** Between two sides the machine is done but the user is not. */
  const turn = $derived(
    job?.phase !== 'done' ? null
    : job.kind === 'copy' && app.copying && !app.copying.job ? { text: copyTurn(app.copying.step, app.copying.request.card).before, go: () => (app.go('copy'), (app.copying!.ask = true)) }
    : job.kind === 'print' && app.batch?.left[0]?.reload && !app.batch.failed ? { text: '第一面印好了，把紙放回紙匣', go: () => (app.go('print'), (app.batch!.ask = true)) }
    : null,
  );
  /** Which part of something longer it is. */
  const doing = $derived.by(() => {
    if (job?.kind === 'copy' && app.copying?.job === job.id) return copyDoing(app.copying.step, app.copying.scanned, app.copying.request.card).text;
    const b = app.batch;
    if (!job || !b?.jobs.includes(job.id)) return '';
    return b.left[0]?.reload ? '第一面' : b.sent.at(-1)?.reload ? '第二面' : '';
  });
  const title = $derived(job ? [job.title || doing ? jobKindCopy[job.kind] : jobTitle(job), doing, job.title].filter(Boolean).join('　') : '');
  /** Out of paper or jammed: the job waits, and says for what. */
  const stuck = $derived(
    job?.phase === 'sending' && app.status?.alerts.some((a) => a.severity === 'error') ? `${statusCopy(app.status).title}，處理好就會繼續` : '',
  );
  const steps = $derived(job ? stepsOf(job) : { count: 1, at: 0 });
  const over = $derived(!!job && isFinal(job));
  const icons: Record<string, IconName> = { print: 'print', copy: 'copy', scan: 'scan', setup: 'setup' };
  const AROUND = 2 * Math.PI * 23;
  let details = $state(false);
  $effect(() => {
    void job?.id;
    details = false;
  });
</script>

{#if job}
  <section class={['strip', job.phase, { inside }]} aria-label="目前的工作">
    <div class="ring">
      {#if job.phase === 'done'}<span class="mark ok"><Icon name="ok" size={26} /></span>
      {:else if job.phase === 'failed'}<span class="mark no"><Icon name="warn" size={26} /></span>
      {:else if over}<span class="mark"><Icon name="close" size={22} /></span>
      {:else}
        <svg class={{ turning: job.progress === null }} viewBox="0 0 54 54" width="54" height="54" aria-hidden="true">
          <circle cx="27" cy="27" r="23" />
          <circle class="arc" cx="27" cy="27" r="23" stroke-dasharray={AROUND} stroke-dashoffset={AROUND * (1 - (job.progress ?? 0.26))} />
        </svg>
        {#if job.progress !== null}<b class="num pct">{Math.round(job.progress * 100)}<small>%</small></b>{:else}<Icon name={icons[job.kind]!} size={22} />{/if}
      {/if}
    </div>
    <div class="text" aria-live="polite">
      {#if job.phase === 'failed' && job.error}
        <strong>{jobKindCopy[job.kind]}沒有完成：{errorCopy[job.error.code].title}</strong>
        <span class="line">{errorCopy[job.error.code].hint}</span>
        {#if job.error.detail}
          <button class="more" onclick={() => (details = !details)}>{details ? '收起技術資訊' : '技術資訊'}</button>
          {#if details}<code class="selectable">{job.error.detail}</code>{/if}
        {/if}
      {:else}
        <strong class="ellipsis">{title}</strong>
        <span class="line">{turn ? turn.text : stuck || jobLine(job, seconds)}{#if queued}　<b class="num">後面還有 {queued} 份</b>{:else if !over && seconds >= 4}　<span class="num">{Math.floor(seconds)} 秒</span>{/if}</span>
      {/if}
      {#if !over && steps.count > 1}
        <span class="steps" aria-hidden="true">{#each { length: steps.count }, i}<i class={{ past: i < steps.at, now: i === steps.at }}></i>{/each}</span>
      {/if}
    </div>
    {#if !over}
      <button class="btn act" onclick={() => app.api.cancelJob(job.id)}>取消</button>
    {:else}
      {#if turn}<button class="btn act" onclick={() => (app.dismiss(job.id), turn.go())}>繼續</button>
      {:else if job.phase === 'done' && job.kind === 'print' && app.docs.length && !app.batch}
        <button class="btn act" data-act="clear-printed" onclick={() => (app.dismiss(job.id), app.clearDocs())}>清空檔案</button>
      {/if}
      {#if job.phase === 'failed'}<button class="btn act" onclick={() => (app.dismiss(job.id), app.diagnose())}>找出原因</button>{/if}
      <button class="icon-btn" aria-label="關閉" onclick={() => app.dismiss(job.id)}><Icon name="close" size={20} /></button>
    {/if}
  </section>
{/if}

<style>
  /* A card that floats in when there is news and says it in one glance. */
  .strip {
    --tone: var(--go);
    display: flex;
    align-items: center;
    gap: var(--s3);
    width: min(100% - 2 * var(--s4), 760px);
    margin: 0 auto var(--s4);
    min-height: 78px;
    padding: var(--s3) var(--s3) var(--s3) var(--s3);
    border-radius: 26px;
    background: var(--paper);
    box-shadow: var(--shadow-float);
    animation: come 380ms var(--spring);
  }
  .done {
    background: linear-gradient(90deg, var(--go-soft), var(--paper) 70%);
  }
  .failed {
    --tone: var(--red);
    background: linear-gradient(90deg, var(--red-soft), var(--paper) 80%);
  }
  /* Bad news needs room: the words get the full width, the way out a row of its own. */
  .failed {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr) auto;
    align-items: start;
    padding: var(--s4);
  }
  .failed .act {
    grid-area: 2 / 1 / 3 / 4;
    min-height: 50px;
    --bg: var(--red);
    --fg: #fff;
  }
  .failed .icon-btn {
    grid-area: 1 / 3 / 2 / 4;
    margin: -8px -8px 0 0;
  }
  .ring {
    position: relative;
    flex: none;
    display: grid;
    place-items: center;
    width: 54px;
    height: 54px;
    color: var(--go-text);
  }
  .ring svg:first-child {
    position: absolute;
    inset: 0;
    transform: rotate(-90deg);
  }
  circle {
    fill: none;
    stroke: var(--sunk);
    stroke-width: 6;
  }
  .arc {
    stroke: var(--go);
    stroke-linecap: round;
    transition: stroke-dashoffset 400ms linear;
  }
  .ring .turning {
    animation: spin 1s linear infinite;
  }
  .pct {
    font-size: 16px;
    font-weight: 700;
    color: var(--ink);
  }
  .pct small {
    font-size: 10px;
  }
  .mark {
    display: grid;
    place-items: center;
    width: 50px;
    height: 50px;
    border-radius: 50%;
    background: var(--sunk);
    color: var(--ink-2);
    animation: land 420ms var(--spring);
  }
  .mark.ok {
    background: linear-gradient(160deg, var(--go-2), var(--go));
    color: var(--go-ink);
  }
  .mark.no {
    background: var(--red);
    color: #fff;
  }
  .text {
    flex: 1;
    min-width: 0;
    display: grid;
    line-height: 1.4;
  }
  .line {
    color: var(--ink-2);
    font-size: var(--t-sm);
  }
  .line b {
    font-weight: 600;
    color: var(--ink);
  }
  .steps {
    display: flex;
    gap: 5px;
    margin-top: 7px;
    max-width: 220px;
  }
  .steps i {
    flex: 1;
    height: 5px;
    border-radius: 3px;
    background: var(--sunk);
  }
  .steps .past {
    background: var(--go);
  }
  .steps .now {
    background: var(--go);
    animation: beat 800ms ease-in-out infinite alternate;
  }
  .act {
    flex: none;
    --bg: var(--sunk);
    min-height: 46px;
    border-radius: 23px;
  }
  .more {
    justify-self: start;
    font-size: var(--t-sm);
    text-decoration: underline;
    color: var(--ink-2);
    min-height: 28px;
  }
  code {
    display: block;
    max-height: 88px;
    overflow: auto;
    font: 12px/1.5 var(--font-mono);
    color: var(--ink-2);
    word-break: break-all;
  }
  @media (max-width: 719.98px) {
    .strip {
      order: 2;
      width: calc(100% - 24px);
      margin: 10px 12px 0;
    }
  }
  .strip.inside {
    order: 0;
    width: 100%;
    margin: 0;
    border-radius: 20px;
    background-color: var(--sunk);
    box-shadow: none;
    --shade: var(--paper);
  }
  @media (min-width: 720px) and (max-height: 700px) {
    :global(:root[data-size='huge']) .failed.inside .line {
      display: none;
    }
  }
  /* The smallest screens with the largest letters: what happened and what to do, no more. */
  @media (max-height: 700px) {
    :global(:root[data-size='huge']) .inside .more {
      display: none;
    }
    :global(:root[data-size='huge'] .dock:has(.strip.failed) .portion .small) {
      display: none;
    }
  }
  .inside:not(.failed) .icon-btn {
    height: 46px;
    min-height: 0;
  }
  /* The same height whatever it says: the page above must not jump with every word. */
  .inside:not(.failed) .text {
    align-content: center;
    min-height: calc(1.4 * var(--t-md) + 2.8 * var(--t-sm) + 13px);
  }
  .inside:not(.failed) .line {
    display: -webkit-box;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    overflow: hidden;
  }
  /* Larger letters: the words get the whole width, the keys a row of their own. */
  @media (max-width: 719.98px) {
    :global(:root:is([data-size='large'], [data-size='huge'])) .inside:not(.failed) {
      flex-wrap: wrap;
    }
    :global(:root:is([data-size='large'], [data-size='huge'])) .inside:not(.failed) .text {
      flex-basis: calc(100% - 54px - var(--s3));
    }
    :global(:root:is([data-size='large'], [data-size='huge'])) .inside:not(.failed) .act {
      flex: 1;
    }
  }
  .inside .steps i:not(.past, .now) {
    background: var(--line-strong);
  }
  .inside:not(.failed) .act {
    --bg: var(--paper);
  }
  @keyframes come {
    from {
      opacity: 0;
      transform: translateY(24px) scale(0.97);
    }
  }
  @keyframes spin {
    from {
      transform: rotate(-90deg);
    }
    to {
      transform: rotate(270deg);
    }
  }
  @keyframes land {
    from {
      transform: scale(0.4);
      opacity: 0;
    }
  }
  @keyframes beat {
    to {
      opacity: 0.35;
    }
  }
</style>
