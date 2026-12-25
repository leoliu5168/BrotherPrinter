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
    if (app.checking) return { title: '正在檢查', hint: '全部看完大約 5 秒。' };
    if (!done) return { title: '哪裡不對勁？', hint: '按一下，從網路、印表機到系統設定一次看完，找到問題就能直接修。' };
    if (failed.length) return { title: `找到 ${failed.length} 個問題`, hint: '從最上面的開始處理，修好後會自動再檢查一次。' };
    if (warned.length) return { title: '可以使用，有地方要留意', hint: '下面標成黃色的項目不影響列印。' };
    return { title: '一切正常', hint: '印表機可以直接使用。' };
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
  async function report() {
    const place = await app.run(app.api.exportReport());
    if (place) app.tell(`報告已存到 ${place}`);
  }
</script>

<section bind:this={place} id="checks">
  <h2>診斷</h2>
  <header>
    <div aria-live="polite">
      <strong class={['verdict', { bad: done && failed.length > 0 }]}>{verdict.title}</strong>
      <p class="muted">{verdict.hint}</p>
    </div>
    <button class="btn btn-go" data-act="start-check" disabled={app.checking} onclick={() => app.check()}>{app.checking ? '檢查中' : done ? '再檢查一次' : '開始檢查'}</button>
  </header>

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

  <footer>
    <div>
      <strong>還是不行？</strong>
      <p class="small muted">匯出技術報告給開發者看。裡面有印表機型號、連線結果和網路名稱，不含密碼和你的文件。</p>
    </div>
    <button class="btn btn-line" onclick={report}><Icon name="save" size={20} />匯出報告</button>
  </footer>
</section>

<style>
  section {
    padding: var(--s5) 0;
    border-bottom: 1px solid var(--line);
    scroll-margin-top: 0;
  }
  h2 {
    font-size: var(--t-lg);
    margin-bottom: var(--s2);
  }
  header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--s5);
  }
  .verdict {
    font-size: var(--t-lg);
  }
  ol {
    margin-top: var(--s3);
  }
  .bad {
    color: var(--red-text);
  }
  header .btn {
    flex: none;
  }
  li {
    display: flex;
    align-items: center;
    gap: var(--s4);
    min-height: 60px;
    padding: var(--s2) 0;
    border-bottom: 1px solid var(--line);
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
  footer {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--s4);
    margin-top: var(--s4);
  }
  footer .btn {
    flex: none;
  }
  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }
  @media (max-width: 719.98px) {
    header {
      display: grid;
    }
    footer {
      display: grid;
    }
    li .btn {
      padding: 0 var(--s3);
      white-space: normal;
      max-width: 9em;
    }
  }
</style>
