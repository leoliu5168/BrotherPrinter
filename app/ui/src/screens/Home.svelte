<script lang="ts">
  import Icon from '../components/Icon.svelte';
  import Machine from '../components/Machine.svelte';
  import { jobKindCopy, phaseCopy, statusCopy, supplyCopy, waitCopy } from '../lib/copy';
  import { activityOf, describe } from '../lib/machine';
  import { app, isFinal } from '../lib/store.svelte';
  import type { Supply } from '../lib/types';

  const s = $derived(app.status);
  const job = $derived(app.shown && !isFinal(app.shown) && app.shown.phase !== 'queued' ? app.shown : null);
  const stuck = $derived(!!s?.alerts.some((a) => a.severity === 'error'));
  /** Our own job is the news, unless the machine needs a hand. */
  const said = $derived(
    job && !stuck
      ? {
          title: job.phase === 'sending' ? '正在列印' : phaseCopy[job.phase],
          hint: waitCopy(job.phase, (app.now - job.since) / 1000) ?? `${jobKindCopy[job.kind]}進行中，可以繼續做別的事。`,
        }
      : statusCopy(s),
  );
  const activity = $derived(activityOf(s, app.shown));
  const warning = $derived(s?.alerts.find((a) => a.severity !== 'error'));
  const bad = $derived(!!s && (stuck || (!job && (s.state === 'offline' || s.state === 'attention'))));
  const online = $derived(!!s && s.state !== 'offline');
  let refreshing = $state(false);

  async function refresh() {
    refreshing = true;
    void app.run(app.api.refreshStatus());
    await app.run(app.api.getNetworkInfo());
    refreshing = false;
  }
  const amount = (x: Supply | undefined) => (x?.percent != null ? `約 ${x.percent}%` : supplyCopy[x?.level ?? 'unknown']);
  const time = $derived(s ? new Date(s.updatedAt).toLocaleTimeString('zh-TW', { hour: 'numeric', minute: '2-digit', second: '2-digit' }) : '');
  const n = $derived(app.network);
  const same = $derived.by(() => {
    if (!n) return null;
    if (n.printer.ssid && n.host.ssid) return n.printer.ssid === n.host.ssid || n.sameSubnet === true;
    return n.sameSubnet;
  });
</script>

<div class="home scroll">
  <section class="stage">
    <div class="machine"><Machine {activity} text={online ? s?.panelText : ''} label={describe(s)} /></div>
    <div class="say" aria-live="polite">
      <h1 class={{ bad }}>{said.title}</h1>
      <p class="muted">{said.hint}</p>
      {#if warning && !bad}<p class="warn"><Icon name="warn" size={20} />{statusCopy({ ...s!, state: 'attention', alerts: [warning] }).title}</p>{/if}
      {#if s?.state === 'offline' && !job}
        <button class="btn btn-line" onclick={() => (app.go('check'), app.check())}>找出原因</button>
      {/if}
    </div>
    <div class="actions">
      <button class="act" data-act="print" onclick={() => app.go('print')}><Icon name="print" size={30} /><strong>列印</strong><span>檔案、照片</span></button>
      <button class="act" data-act="copy" onclick={() => app.go('copy')}><Icon name="copy" size={30} /><strong>影印</strong><span>放上原稿就印</span></button>
      <button class="act" data-act="scan" onclick={() => app.go('scan')}><Icon name="scan" size={30} /><strong>掃描</strong><span>存成 PDF 或圖片</span></button>
    </div>
  </section>

  <section class="facts">
    <header>
      <h2 class="ellipsis">{app.printer?.name ?? '印表機'}</h2>
      <button class={['icon-btn', { refreshing }]} aria-label="重新整理狀態" onclick={refresh}><Icon name="refresh" size={20} /></button>
    </header>
    <dl>
      <div>
        <dt>碳粉</dt>
        <dd class={{ low: s?.toner.level === 'low' || s?.toner.level === 'empty' }}>
          {amount(s?.toner)}
          {#if s?.toner.percent != null}<i class="gauge"><b style:transform="scaleX({s.toner.percent / 100})"></b></i>{/if}
        </dd>
      </div>
      <div>
        <dt>感光鼓</dt>
        <dd class={{ low: s?.drum.level === 'low' || s?.drum.level === 'empty' }}>
          {amount(s?.drum)}
          {#if s?.drum.percent != null}<i class="gauge"><b style:transform="scaleX({s.drum.percent / 100})"></b></i>{/if}
        </dd>
      </div>
      <div><dt>已印頁數</dt><dd class="num">{s?.pageCount != null ? s.pageCount.toLocaleString('zh-TW') : '未提供'}</dd></div>
    </dl>

    <h3><Icon name="wifi" size={20} />Wi-Fi</h3>
    <dl>
      <div>
        <dt>印表機連到</dt>
        <dd class="ellipsis">{n?.printer.ssid ?? '未提供'}{#if n?.printer.ssid && n.printer.band}<small>{n.printer.band}</small>{/if}</dd>
      </div>
      <div>
        <dt>{app.android ? '這支手機連到' : '這台電腦連到'}</dt>
        <dd class="ellipsis">
          {#if n?.hostSsidNeedsPermission && !n.host.ssid}
            <button class="link" onclick={() => app.run(app.api.requestWifiName())}>允許後顯示名稱</button>
          {:else}
            {n?.host.ssid ?? '未提供'}{#if n?.host.band}<small>{n.host.band}</small>{/if}
          {/if}
        </dd>
      </div>
      <div><dt>印表機位址</dt><dd class="num selectable">{app.printer?.ip ?? ''}</dd></div>
    </dl>
    {#if same !== null}
      <p class={['same', { no: !same }]}><Icon name={same ? 'ok' : 'warn'} size={20} />{same ? '在同一個網路，可以直接使用' : '不在同一個網路，請讓兩邊連到同一個 Wi-Fi'}</p>
    {/if}
    {#if s}<p class="small muted num when">{time} 更新</p>{/if}
  </section>
</div>

<style>
  .home {
    height: 100%;
    display: grid;
    grid-template-columns: minmax(0, 1fr) 312px;
  }
  .stage {
    display: grid;
    grid-template-rows: minmax(0, 1fr) auto auto;
    justify-items: center;
    align-items: end;
    gap: var(--s5);
    padding: var(--s6) var(--gutter);
    background: var(--ground);
    min-height: 0;
  }
  .machine {
    width: min(100%, 520px, 74vh);
    align-self: center;
  }
  .say {
    text-align: center;
    display: grid;
    justify-items: center;
    gap: var(--s1);
    max-width: 34em;
    min-height: 74px;
  }
  h1 {
    font-size: var(--t-2xl);
    letter-spacing: 0.01em;
  }
  h1.bad {
    color: var(--red-text);
  }
  .say .btn {
    margin-top: var(--s2);
  }
  .warn {
    display: flex;
    align-items: center;
    gap: 6px;
    color: var(--amber-text);
    font-weight: 600;
  }
  .actions {
    display: grid;
    grid-template-columns: repeat(3, 1fr);
    gap: var(--s3);
    width: min(100%, 620px);
  }
  .act {
    display: grid;
    grid-template-columns: auto 1fr;
    column-gap: var(--s3);
    align-items: center;
    padding: var(--s3) var(--s4);
    border-radius: var(--r-lg);
    background: var(--go);
    color: var(--go-ink);
    transition: transform var(--mid) var(--ease);
  }
  .act:active {
    transform: scale(0.97);
    background: var(--go-press);
    transition-duration: 0ms;
  }
  .act :global(svg) {
    grid-row: 1 / 3;
  }
  .act strong {
    font-size: var(--t-lg);
    line-height: 1.3;
  }
  .act span {
    font-size: var(--t-sm);
    opacity: 0.88;
    line-height: 1.4;
  }
  @media (hover: hover) {
    .act:hover {
      background: var(--go-press);
    }
  }
  .facts {
    padding: var(--s5);
    overflow: hidden auto;
  }
  .facts header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    margin: -8px -8px var(--s2) 0;
  }
  h2 {
    font-size: var(--t-lg);
  }
  .refreshing :global(svg) {
    animation: turn 900ms linear infinite;
  }
  h3 {
    display: flex;
    align-items: center;
    gap: var(--s2);
    margin: var(--s5) 0 var(--s1);
    font-size: var(--t-md);
  }
  dl > div {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--s4);
    min-height: 44px;
    border-bottom: 1px solid var(--line);
  }
  dt {
    color: var(--ink-2);
    white-space: nowrap;
  }
  dd {
    font-weight: 600;
    text-align: right;
  }
  dd small {
    margin-left: 6px;
    font-weight: 400;
    font-size: var(--t-xs);
    color: var(--ink-3);
  }
  dd.low {
    color: var(--amber-text);
  }
  .gauge {
    display: block;
    width: 96px;
    height: 4px;
    margin-top: 3px;
    border-radius: 2px;
    background: var(--line);
    overflow: hidden;
  }
  .gauge b {
    display: block;
    height: 100%;
    background: var(--go);
    transform-origin: left;
    transition: transform 500ms var(--ease);
  }
  .low .gauge b {
    background: var(--amber);
  }
  .link {
    color: var(--go-text);
    font-weight: 600;
    text-decoration: underline;
    text-underline-offset: 3px;
    min-height: 44px;
  }
  .same {
    display: flex;
    gap: var(--s2);
    margin-top: var(--s3);
    font-size: var(--t-sm);
    font-weight: 600;
    color: var(--go-text);
  }
  .same :global(svg) {
    flex: none;
  }
  .same.no {
    color: var(--amber-text);
  }
  .when {
    margin-top: var(--s3);
  }
  @keyframes turn {
    to {
      transform: rotate(360deg);
    }
  }
  @media (max-width: 719.98px) {
    .home {
      display: block;
    }
    .stage {
      grid-template-rows: auto;
      padding: var(--s4) var(--gutter) var(--s5);
      gap: var(--s4);
    }
    .machine {
      width: min(100%, 340px);
    }
    .say {
      min-height: 0;
    }
    .actions {
      gap: var(--s2);
    }
    .act {
      grid-template-columns: 1fr;
      justify-items: center;
      gap: 4px;
      padding: var(--s4) var(--s1);
      text-align: center;
    }
    .act :global(svg) {
      grid-row: auto;
    }
    .act span {
      font-size: 12px;
    }
    .facts {
      padding: var(--s5) var(--gutter) var(--s6);
    }
  }
</style>
