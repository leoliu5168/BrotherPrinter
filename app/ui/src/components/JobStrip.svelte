<!-- What the machine is doing for us right now. Stays out of the way and never blocks anything. -->
<script lang="ts">
  import { errorCopy, jobKindCopy, jobLine, jobTitle } from '../lib/copy';
  import { app, isFinal } from '../lib/store.svelte';
  import Icon from './Icon.svelte';

  const job = $derived(app.shown);
  const seconds = $derived(job ? Math.max(0, (app.now - job.since) / 1000) : 0);
  const queued = $derived(app.active.filter((j) => j.id !== job?.id).length);
  const title = $derived(job ? (job.title ? `${jobKindCopy[job.kind]}　${job.title}` : jobTitle(job)) : '');
  let details = $state(false);
  $effect(() => {
    void job?.id;
    details = false;
  });
</script>

{#if job}
  <section class={['strip rise', { bad: job.phase === 'failed' }]} aria-label="目前的工作">
    <div class={['bar', { busy: !isFinal(job) && job.progress === null }]}>
      <i style:transform="scaleX({isFinal(job) ? (job.phase === 'done' ? 1 : 0) : (job.progress ?? 0.35)})"></i>
    </div>
    <span class="dot {job.phase}"></span>
    <div class="text" aria-live="polite">
      <strong class="ellipsis">{title}</strong>
      <span class="line">{jobLine(job, seconds)}{#if queued}　<b class="num">後面還有 {queued} 份</b>{/if}</span>
      {#if job.phase === 'failed' && job.error}
        <span class="line">{errorCopy[job.error.code].hint}</span>
        {#if job.error.detail}
          <button class="more" onclick={() => (details = !details)}>{details ? '收起技術資訊' : '技術資訊'}</button>
          {#if details}<code class="selectable">{job.error.detail}</code>{/if}
        {/if}
      {/if}
    </div>
    {#if !isFinal(job)}
      {#if job.progress !== null}<span class="num pct">{Math.round(job.progress * 100)}%</span>{/if}
      <button class="btn act" onclick={() => app.api.cancelJob(job.id)}>取消</button>
    {:else}
      {#if job.phase === 'done' && job.kind === 'print' && app.docs.length && !app.batch}
        <button class="btn act" data-act="clear-printed" onclick={() => (app.dismiss(job.id), app.clearDocs())}>清空檔案</button>
      {/if}
      {#if job.phase === 'failed'}<button class="btn act" onclick={() => (app.dismiss(job.id), app.diagnose())}>診斷</button>{/if}
      <button class="icon-btn" aria-label="關閉" onclick={() => app.dismiss(job.id)}><Icon name="close" /></button>
    {/if}
  </section>
{/if}

<style>
  .strip {
    position: relative;
    display: flex;
    align-items: center;
    gap: var(--s3);
    min-height: 64px;
    padding: var(--s2) var(--s3) var(--s2) var(--s5);
    background: var(--panel);
    color: var(--panel-ink);
    border-left: 1px solid var(--panel-line);
  }
  .bar {
    position: absolute;
    inset: 0 0 auto;
    height: 3px;
    background: var(--panel-raised);
    overflow: hidden;
  }
  .bar i {
    display: block;
    height: 100%;
    background: var(--lamp);
    transform-origin: left;
    transition: transform 300ms linear;
  }
  .bar.busy i {
    animation: slide 1.4s ease-in-out infinite;
  }
  .bad .bar i {
    background: var(--red);
  }
  .dot {
    flex: none;
    width: 10px;
    height: 10px;
    border-radius: 50%;
    background: var(--lamp);
    animation: beat 1.1s ease-in-out infinite alternate;
  }
  .dot.done,
  .dot.failed,
  .dot.cancelled,
  .dot.queued {
    animation: none;
  }
  .dot.failed {
    background: #ff7a6b;
  }
  .dot.cancelled,
  .dot.queued {
    background: var(--panel-ink-2);
  }
  .text {
    flex: 1;
    min-width: 0;
    display: grid;
    line-height: 1.4;
  }
  .line {
    color: var(--panel-ink-2);
    font-size: var(--t-sm);
  }
  b {
    font-weight: 600;
    color: var(--panel-ink);
  }
  .pct {
    font-weight: 600;
  }
  .act {
    background: var(--panel-raised);
    --fg: var(--panel-ink);
    min-height: 40px;
  }
  .more {
    justify-self: start;
    font-size: var(--t-sm);
    text-decoration: underline;
    color: var(--panel-ink-2);
    min-height: 28px;
  }
  code {
    display: block;
    max-height: 88px;
    overflow: auto;
    font: 12px/1.5 var(--font-mono);
    color: var(--panel-ink-2);
    word-break: break-all;
  }
  @keyframes slide {
    0% {
      transform: translateX(-40%) scaleX(0.35);
    }
    100% {
      transform: translateX(105%) scaleX(0.35);
    }
  }
  @keyframes beat {
    to {
      opacity: 0.35;
    }
  }
  @media (max-width: 719.98px) {
    .strip {
      order: 2;
      padding-left: var(--s4);
      border-left: 0;
      border-bottom: 1px solid var(--panel-line);
    }
  }
</style>
