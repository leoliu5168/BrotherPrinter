<!-- Windows only: make the machine available to every other program. -->
<script lang="ts">
  import Icon from '../components/Icon.svelte';
  import { errorCopy, setupCopy, setupOrder } from '../lib/copy';
  import { app, isFinal } from '../lib/store.svelte';

  let setDefault = $state(true);
  let last = $state('');
  const job = $derived(app.jobs.findLast((j) => j.kind === 'setup') ?? null);
  const running = $derived(!!app.setupJob);
  const steps = $derived(setupOrder.filter((id) => id !== 'setDefault' || setDefault).map((id) => ({ id, step: app.steps.get(id) ?? null })));
  const error = $derived(job?.phase === 'failed' ? job.error : null);
  const needsDriver = $derived(error?.code === 'driverMissing' || (running && app.steps.get('findDriver')?.outcome === 'warn'));
  const finished = $derived(job?.phase === 'done' && job.id === last);

  async function start(driverPath: string | null = null) {
    if (!app.printer) return app.choose();
    app.steps.clear();
    const id = await app.run(app.api.startSetup({ printer: $state.snapshot(app.printer), setDefault, driverPath }));
    if (id) {
      last = id;
      if (!app.jobs.some((j) => j.id === id && isFinal(j))) app.setupJob = id;
    }
  }
  async function pick() {
    const path = await app.run(app.api.pickDriver());
    if (!path) return;
    // The running setup is only waiting for a download; the file at hand replaces it.
    if (app.setupJob) await app.run(app.api.cancelJob(app.setupJob));
    app.setupJob = null;
    void start(path);
  }
</script>

<div class="page scroll">
  <header>
    <div aria-live="polite">
      {#if finished}
        <h1>裝好了</h1>
        <p class="muted">現在 Word、Excel、瀏覽器按列印，就會看到「{app.printer?.name}」。</p>
      {:else}
        <h1>讓每個程式都能用這台印表機</h1>
        <p class="muted">一鍵把 {app.printer?.name ?? '印表機'} 的列印和掃描都裝進 Windows。需要的驅動程式會自動從 Microsoft 下載（約 33 MB）。</p>
      {/if}
    </div>
    <button class="btn btn-go btn-big" data-act="start-setup" disabled={running} onclick={() => start()}>{needsDriver && running ? '等待下載' : running ? '安裝中' : finished ? '重新安裝' : '一鍵安裝'}</button>
  </header>

  {#if needsDriver}
    <section class="need rise">
      <h2>需要 Brother 的驅動程式</h2>
      <p>這台電腦上沒有找到。請從 Brother 官方網站下載 DCP-1610W 的「完整驅動程式與軟體」，下載完成後安裝會自動繼續。</p>
      <div class="row">
        <button class="btn btn-go" onclick={() => app.run(app.api.openDriverPage())}>開啟官方下載頁</button>
        <button class="btn btn-line" onclick={pick}>我已經有檔案</button>
      </div>
    </section>
  {:else if error}
    <section class="need bad rise" role="alert">
      <h2>{errorCopy[error.code].title}</h2>
      <p>{errorCopy[error.code].hint}</p>
      {#if error.detail}<details><summary>技術資訊</summary><code class="selectable">{error.detail}</code></details>{/if}
    </section>
  {/if}

  <ol>
    {#each steps as { id, step } (id)}
      <li class={step?.outcome ?? 'idle'}>
        <span class="mark" aria-hidden="true">
          {#if step?.outcome === 'pass'}<Icon name="ok" size={20} />{:else if step?.outcome === 'fail'}<Icon name="close" size={20} />{:else if step?.outcome === 'warn'}<Icon name="warn" size={20} />{:else if step?.outcome === 'running'}<i class="spin"></i>{:else}<i class="blank"></i>{/if}
        </span>
        <span><strong>{setupCopy[id].title}</strong><small>{step?.detail ?? setupCopy[id].hint}</small></span>
      </li>
    {/each}
  </ol>
  <label class="check"><input type="checkbox" bind:checked={setDefault} disabled={running} />設為預設印表機</label>
</div>

<style>
  .page {
    height: 100%;
    padding: var(--s6) max(var(--gutter), calc((100% - 760px) / 2));
  }
  header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--s5);
    margin-bottom: var(--s5);
  }
  h1 {
    font-size: var(--t-2xl);
    margin-bottom: var(--s1);
  }
  header .btn {
    flex: none;
  }
  .need {
    padding: var(--s4) var(--s5);
    margin-bottom: var(--s4);
    border-radius: 12px;
    background: var(--amber-soft);
  }
  .need.bad {
    background: var(--red-soft);
  }
  .need h2 {
    font-size: var(--t-lg);
  }
  .row {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2);
    margin-top: var(--s3);
  }
  code {
    display: block;
    font: 12px/1.5 var(--font-mono);
    word-break: break-all;
  }
  summary {
    min-height: 36px;
    display: flex;
    align-items: center;
    cursor: pointer;
  }
  li {
    display: flex;
    align-items: center;
    gap: var(--s4);
    min-height: 60px;
    border-bottom: 1px solid var(--line);
  }
  li span:last-child {
    display: grid;
    line-height: 1.45;
  }
  small {
    color: var(--ink-2);
    font-size: var(--t-sm);
  }
  .idle strong {
    font-weight: 400;
    color: var(--ink-2);
  }
  .mark {
    flex: none;
    width: 32px;
    height: 32px;
    display: grid;
    place-items: center;
    border-radius: 50%;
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
  .check {
    display: inline-flex;
    align-items: center;
    gap: var(--s3);
    min-height: var(--tap);
    margin-top: var(--s4);
    cursor: pointer;
  }
  .check input {
    width: 20px;
    height: 20px;
    accent-color: var(--go);
  }
  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }
  @media (max-width: 719.98px) {
    .page {
      padding: var(--s5) var(--gutter);
    }
    header {
      display: grid;
    }
  }
</style>
