<script lang="ts">
  import Icon from '../components/Icon.svelte';
  import { checkLine, expectedChecks, fixCopy } from '../lib/copy';
  import { app } from '../lib/store.svelte';
  import type { CheckResult, FixId } from '../lib/types';

  let fixing = $state<FixId | null>(null);
  let place: HTMLElement;
  $effect(() => {
    if (app.showChecks) place.scrollIntoView({ block: 'start' });
  });
  const list = $derived(
    expectedChecks(app.info.os).map((id) => {
      const result = app.checks.get(id) ?? null;
      return { id, result, outcome: result?.outcome ?? null };
    }),
  );
  /** One button per remedy, on the first line that needs it. */
  const offers = $derived(list.filter((l, i) => l.result?.fix && list.findIndex((x) => x.result?.fix === l.result?.fix) === i).map((l) => l.id));
  const done = $derived(!app.checking && app.checks.size > 0);
  const results = $derived([...app.checks.values()]);
  const failed = $derived(results.filter((c) => c.outcome === 'fail'));
  const warned = $derived(results.filter((c) => c.outcome === 'warn'));
  const verdict = $derived.by(() => {
    if (app.checking) return { title: '正在檢查', hint: '大約 5 秒' };
    if (!done) return { title: '診斷', hint: '檢查網路、印表機和系統設定' };
    if (failed.length) return { title: `找到 ${failed.length} 個問題`, hint: '從最上面的開始處理' };
    if (warned.length) return { title: '可以使用，有地方要留意', hint: '黃色項目不影響列印' };
    return { title: '一切正常', hint: '印表機可以直接使用' };
  });

  async function fix(c: CheckResult) {
    if (!c.fix) return;
    if (c.fix === 'runSetup') return app.go('setup');
    fixing = c.fix;
    try {
      await app.api.applyFix(c.fix);
      fixing = null;
      if (c.fix !== 'openWifiSettings') app.check();
    } catch (e) {
      fixing = null;
      await app.run(Promise.reject(e));
    }
  }
  const report = $derived(app.report);
</script>

<section bind:this={place} id="checks" class="card">
  <div class="row">
    <Icon name="check" size={26} />
    <span class="grow" aria-live="polite">
      <strong class={{ bad: done && failed.length > 0 }}>{verdict.title}</strong>
      <small>{verdict.hint}</small>
    </span>
    <button class="btn btn-go" data-act="start-check" disabled={app.checking} onclick={() => app.check()}>{app.checking ? '檢查中' : done ? '再檢查' : '開始'}</button>
  </div>

  {#if app.checking || app.checks.size}
  <ol>
    {#each list as { id, result, outcome } (id)}
      <li class={outcome ?? 'idle'}>
        <span class="mark" aria-hidden="true">
          {#if outcome === 'pass'}<Icon name="ok" size={20} />{:else if outcome === 'fail'}<Icon name="close" size={20} />{:else if outcome === 'warn'}<Icon name="warn" size={20} />{:else if outcome === 'running' || (app.checking && !outcome)}<i class="spin"></i>{:else}<i class="blank"></i>{/if}
        </span>
        <span class="what">
          <strong>{checkLine(id, outcome)}</strong>
          {#if result?.detail && outcome !== 'running'}<small class="num selectable">{result.detail}</small>{/if}
          {#if outcome === 'skipped'}<small>前面的問題解決後才能檢查</small>{/if}
        </span>
        {#if result?.fix && offers.includes(id) && outcome !== 'running' && (outcome !== 'pass' || result.fix === 'wakePrinter')}
          <button class="btn {outcome === 'fail' ? 'btn-go' : 'btn-line'}" disabled={!!fixing || app.checking} onclick={() => fix(result)}>
            {fixing === result.fix ? fixCopy[result.fix].hint || '處理中' : fixCopy[result.fix].title}
          </button>
        {/if}
      </li>
    {/each}
  </ol>
  {/if}

  <div class="row">
    <Icon name="save" size={26} />
    <span class="grow">
      <strong>匯出報告</strong>
      {#if report?.place}
        <button class="place" data-act="open-report" onclick={() => app.run(app.api.openSaved())}>{report.place}</button>
      {:else if report}
        <span class="meter" role="progressbar" aria-label="匯出報告" aria-valuemin="0" aria-valuemax="100" aria-valuenow={Math.round(report.progress * 100)}>
          <i style:transform="scaleX({Math.max(0.03, report.progress)})"></i>
        </span>
      {:else}
        <small>查問題用，不含密碼和文件</small>
      {/if}
    </span>
    {#if report?.place}
      <button class="btn btn-go" onclick={() => app.run(app.api.openSaved())}>開啟</button>
    {:else}
      <button class="btn btn-line" data-act="export-report" disabled={!!report} onclick={() => app.exportReport()}>{report ? `${Math.round(report.progress * 100)}%` : '匯出'}</button>
    {/if}
  </div>
</section>

<style>
  section {
    scroll-margin-top: var(--s4);
  }
  ol {
    border-top: 1px solid var(--line);
  }
  .bad {
    color: var(--red-text);
  }
  .meter {
    height: 6px;
    margin: 9px 0 6px;
    border-radius: 3px;
    background: var(--go-soft);
    overflow: hidden;
  }
  .meter i {
    display: block;
    height: 100%;
    border-radius: 3px;
    background: var(--go);
    transform-origin: left;
    /* The slowest step takes about two seconds: glide there. */
    transition: transform 1.6s cubic-bezier(0.2, 0.6, 0.4, 1);
  }
  .place {
    text-align: left;
    color: var(--go-text);
    font-size: var(--t-sm);
    text-decoration: underline;
    text-underline-offset: 3px;
    line-height: 1.45;
    word-break: break-all;
  }
  li {
    display: flex;
    align-items: center;
    gap: var(--s4);
    min-height: 60px;
    padding: var(--s2) 0;
    border-bottom: 1px solid var(--line);
  }
  li:last-child {
    border: 0;
  }
  .mark {
    flex: none;
    width: 32px;
    height: 32px;
    display: grid;
    place-items: center;
    border-radius: 50%;
    color: var(--ink-3);
  }
  .pass .mark {
    background: var(--go-soft);
    color: var(--go-text);
  }
  .warn .mark {
    background: var(--amber-soft);
    color: var(--amber-text);
  }
  .fail .mark {
    background: var(--red-soft);
    color: var(--red-text);
  }
  .blank {
    width: 10px;
    height: 10px;
    border-radius: 50%;
    background: var(--line-strong);
    opacity: 0.5;
  }
  .spin {
    width: 20px;
    height: 20px;
    border-radius: 50%;
    border: 2.5px solid var(--go-soft);
    border-top-color: var(--go);
    animation: spin 800ms linear infinite;
  }
  .what {
    flex: 1;
    min-width: 0;
    display: grid;
    line-height: 1.45;
  }
  .idle strong,
  .skipped strong {
    font-weight: 400;
    color: var(--ink-2);
  }
  small {
    color: var(--ink-2);
    font-size: var(--t-sm);
  }
  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }
  @media (max-width: 719.98px) {
    li .btn {
      padding: 0 var(--s3);
      white-space: normal;
      max-width: 9em;
    }
  }
</style>
