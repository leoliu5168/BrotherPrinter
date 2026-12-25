<script lang="ts">
  import Icon from '../components/Icon.svelte';
  import Machine from '../components/Machine.svelte';
  import Ring from '../components/Ring.svelte';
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
  const mood = $derived(!s ? 'wait' : bad ? (s.state === 'offline' ? 'off' : 'help') : job ? 'busy' : s.state === 'sleeping' ? 'sleep' : 'ok');
  const moodText = { wait: '連線中', off: '離線', help: '需要處理', busy: '工作中', sleep: '休眠中', ok: '已就緒' };
  const time = $derived(s ? new Date(s.updatedAt).toLocaleTimeString('zh-TW', { hour: 'numeric', minute: '2-digit', second: '2-digit' }) : '');
  const n = $derived(app.network);
  const same = $derived.by(() => {
    if (!n) return null;
    if (n.printer.ssid && n.host.ssid) return n.printer.ssid === n.host.ssid || n.sameSubnet === true;
    return n.sameSubnet;
  });
</script>

<div class="home scroll">
  <section class="stage {mood}">
    <header>
      <h2 class="ellipsis">{app.printer?.name ?? '印表機'}</h2>
      <span class="state"><i></i>{moodText[mood]}</span>
    </header>
    <div class="machine"><Machine {activity} label={describe(s)} /></div>
    <div class="say" aria-live="polite">
      <h1 class={{ bad }}>{said.title}</h1>
      <p class="muted">{said.hint}</p>
      {#if warning && !bad}<p class="warn"><Icon name="warn" size={20} />{statusCopy({ ...s!, state: 'attention', alerts: [warning] }).title}</p>{/if}
      {#if s?.state === 'offline' && !job}
        <button class="btn btn-line" onclick={() => app.diagnose()}>找出原因</button>
      {/if}
    </div>
    <div class="actions">
      <button class="act print" data-act="print" onclick={() => app.go('print')}><span class="tile"><Icon name="print" size={34} /></span><strong>列印</strong><span class="next"><Icon name="right" size={26} /></span></button>
      <button class="act copy" data-act="copy" onclick={() => app.go('copy')}><span class="tile"><Icon name="copy" size={28} /></span><strong>影印</strong><span class="what">放上原稿就印</span></button>
      <button class="act scan" data-act="scan" onclick={() => app.go('scan')}><span class="tile"><Icon name="scan" size={28} /></span><strong>掃描</strong><span class="what">PDF 或圖片</span></button>
    </div>
  </section>

  <section class="facts">
    <div class="card">
      <div class="rings">
        <Ring label="碳粉" percent={s?.toner.percent ?? null} text={s?.toner.percent != null ? supplyCopy[s.toner.level] : amount(s?.toner)} low={s?.toner.level === 'low' || s?.toner.level === 'empty'} />
        <Ring label="感光鼓" percent={s?.drum.percent ?? null} text={s?.drum.percent != null ? supplyCopy[s.drum.level] : amount(s?.drum)} low={s?.drum.level === 'low' || s?.drum.level === 'empty'} />
      </div>
      <p class="count"><span>已印頁數</span><strong class="num">{s?.pageCount != null ? s.pageCount.toLocaleString('zh-TW') : '未提供'}</strong></p>
    </div>

    <details class="card net">
      <summary>
        <span class={['tile', { no: same === false }]}><Icon name="wifi" size={24} /></span>
        <span class="which">
          <strong class="ellipsis">{n?.printer.ssid ?? n?.host.ssid ?? 'Wi-Fi'}</strong>
          <small class={{ no: same === false }}>{same === null ? '查看網路資訊' : same ? '在同一個網路，可以直接使用' : '不在同一個網路，請連到同一個 Wi-Fi'}</small>
        </span>
        <span class="turn"><Icon name="down" size={20} /></span>
      </summary>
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
        {#if online && s?.panelText}<div><dt>面板顯示</dt><dd class="ellipsis">{s.panelText}</dd></div>{/if}
        <div><dt>印表機位址</dt><dd class="num selectable">{app.printer?.ip ?? ''}</dd></div>
      </dl>
    </details>

    <button class={['again', { refreshing }]} aria-label="重新整理狀態" onclick={refresh}>
      <Icon name="refresh" size={18} /><span class="num">{s ? `${time} 更新` : '重新整理'}</span>
    </button>
  </section>
</div>

<style>
  .home {
    height: 100%;
    display: grid;
    grid-template-columns: minmax(0, 1fr) 340px;
    background: var(--ground);
  }
  .stage {
    --glow: var(--print-soft);
    position: relative;
    display: grid;
    grid-template: auto minmax(0, 1fr) auto auto / minmax(0, 1fr);
    justify-items: center;
    gap: var(--s4);
    padding: var(--s5) var(--gutter) var(--s6);
    min-height: 0;
    container-type: inline-size;
    background: radial-gradient(closest-side, var(--glow), transparent) 50% 34% / min(150%, 900px) 78% no-repeat;
  }
  .help {
    --glow: var(--amber-soft);
  }
  .off {
    --glow: var(--red-soft);
  }
  .sleep,
  .wait {
    --glow: var(--scan-soft);
  }
  header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--s3);
    width: 100%;
    max-width: 660px;
  }
  h2 {
    font-size: var(--t-lg);
  }
  .state {
    flex: none;
    display: flex;
    align-items: center;
    gap: 8px;
    min-height: 34px;
    padding: 0 14px 0 12px;
    border-radius: 17px;
    background: var(--paper);
    box-shadow: var(--shadow-card);
    font-size: var(--t-sm);
    font-weight: 600;
  }
  .state i {
    --dot: var(--print);
    position: relative;
    width: 9px;
    height: 9px;
    border-radius: 50%;
    background: var(--dot);
  }
  .state i::after {
    content: '';
    position: absolute;
    inset: 0;
    border-radius: 50%;
    background: var(--dot);
    animation: ping 2.2s ease-out infinite;
  }
  .help .state i {
    --dot: var(--amber);
  }
  .off .state i {
    --dot: var(--red);
  }
  .sleep .state i,
  .wait .state i {
    --dot: var(--scan);
  }
  .machine {
    width: min(100%, 480px, 62vh);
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
    grid-template-columns: 1.6fr 1fr 1fr;
    gap: var(--s3);
    width: min(100%, 700px);
  }
  .act {
    --hue: var(--print);
    --tint: var(--print-soft);
    display: grid;
    grid-template-columns: auto 1fr;
    column-gap: var(--s3);
    align-items: center;
    padding: var(--s4);
    border-radius: var(--r-lg);
    background: var(--paper);
    box-shadow: var(--shadow-card);
    transition: transform var(--mid) var(--ease);
    animation: arrive 380ms var(--ease) backwards;
  }
  /* The words get the whole width of the key and stay on one line. */
  .act:not(.print) {
    grid-template-columns: 1fr;
    row-gap: 2px;
  }
  .act:not(.print) .tile {
    grid-row: auto;
    margin-bottom: var(--s2);
  }
  .what {
    text-wrap: balance;
  }
  /* Used most, so it is seen first. */
  .act.print {
    grid-template-columns: auto 1fr auto;
    background: linear-gradient(150deg, var(--go-2), var(--go) 70%);
    color: var(--go-ink);
    box-shadow: var(--shadow-go);
  }
  .act.print .tile {
    width: 68px;
    height: 68px;
    border-radius: 22px;
    background: rgb(255 255 255 / 20%);
    color: inherit;
  }
  .act.print strong {
    grid-row: 1 / 3;
    align-self: center;
    font-size: calc(var(--t-xl) + 3px);
  }
  .next {
    grid-area: 1 / 3 / 3 / 4;
    opacity: 0.85;
  }
  .copy {
    --hue: var(--copy);
    --tint: var(--copy-soft);
    animation-delay: 50ms;
  }
  .scan {
    --hue: var(--scan);
    --tint: var(--scan-soft);
    animation-delay: 100ms;
  }
  .act:active {
    transform: scale(0.96);
    transition-duration: 0ms;
  }
  .tile {
    display: grid;
    place-items: center;
    width: 52px;
    height: 52px;
    border-radius: 17px;
    background: var(--tint, var(--print-soft));
    color: var(--hue, var(--print));
  }
  .act .tile {
    grid-row: 1 / 3;
    transition: transform var(--slow) var(--spring);
  }
  .act:active .tile {
    transform: scale(1.12);
  }
  .act strong {
    font-size: var(--t-lg);
    line-height: 1.3;
    align-self: end;
  }
  .what {
    align-self: start;
    font-size: var(--t-sm);
    color: var(--ink-2);
    line-height: 1.4;
  }
  @media (hover: hover) {
    .act:hover {
      transform: translateY(-3px);
    }
    .act:hover .tile {
      transform: scale(1.06);
    }
  }
  .facts {
    display: grid;
    align-content: start;
    gap: var(--s4);
    padding: var(--s5) var(--s5) var(--s5) 0;
    overflow: hidden auto;
  }
  .card {
    border-radius: var(--r-lg);
    background: var(--paper);
    box-shadow: var(--shadow-card);
  }
  .rings {
    display: grid;
    gap: var(--s4);
    padding: var(--s5) var(--s5) var(--s4);
  }
  .count {
    display: flex;
    justify-content: space-between;
    margin: 0 var(--s5);
    padding: var(--s3) 0 var(--s4);
    border-top: 1px solid var(--line);
  }
  .count span {
    color: var(--ink-2);
  }
  summary {
    display: flex;
    align-items: center;
    gap: var(--s3);
    padding: var(--s4);
    list-style: none;
    cursor: pointer;
  }
  summary::-webkit-details-marker {
    display: none;
  }
  summary .tile {
    flex: none;
    width: 46px;
    height: 46px;
    border-radius: 15px;
    --tint: var(--scan-soft);
    --hue: var(--scan);
  }
  .tile.no {
    --tint: var(--amber-soft);
    --hue: var(--amber-text);
  }
  .which {
    flex: 1;
    min-width: 0;
    display: grid;
    line-height: 1.4;
  }
  .which small {
    color: var(--ink-2);
    font-size: var(--t-sm);
  }
  .which small.no {
    color: var(--amber-text);
    font-weight: 600;
  }
  .turn {
    color: var(--ink-3);
    transition: transform var(--slow) var(--ease);
  }
  [open] .turn {
    transform: rotate(180deg);
  }
  dl {
    padding: 0 var(--s4) var(--s3);
    animation: arrive var(--slow) var(--ease);
  }
  dl > div {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--s4);
    min-height: 44px;
    border-top: 1px solid var(--line);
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
  .link {
    color: var(--go-text);
    font-weight: 600;
    text-decoration: underline;
    text-underline-offset: 3px;
    min-height: 44px;
  }
  .again {
    justify-self: center;
    display: flex;
    align-items: center;
    gap: var(--s2);
    min-height: var(--tap);
    padding: 0 var(--s4);
    color: var(--ink-3);
    font-size: var(--t-sm);
  }
  .refreshing :global(svg) {
    animation: turn 900ms linear infinite;
  }
  @keyframes turn {
    to {
      transform: rotate(360deg);
    }
  }
  @keyframes ping {
    from {
      transform: scale(1);
      opacity: 0.6;
    }
    70%,
    to {
      transform: scale(2.8);
      opacity: 0;
    }
  }
  /* A small window: printing across, the others below it. */
  @container (max-width: 520px) {
    .actions {
      grid-template-columns: repeat(2, minmax(0, 1fr));
      gap: var(--s2);
    }
    .act {
      padding: var(--s3);
    }
    .act.print {
      grid-column: 1 / 3;
    }
  }
  /* Low as well: the words and the keys say it all, the picture would lie on them. */
  @media (min-width: 720px) and (max-height: 660px) {
    @container (max-width: 520px) {
      .machine {
        display: none;
      }
      .say {
        grid-row: 2;
        align-self: center;
      }
      .actions {
        grid-row: 4;
      }
    }
  }
  @media (max-width: 719.98px) {
    .home {
      display: block;
    }
    .stage {
      grid-template-rows: auto;
      padding: var(--s4) var(--gutter) var(--s4);
      gap: var(--s4);
      background-size: 170% 62%;
      background-position: 50% 12%;
    }
    .machine {
      width: min(80%, 300px);
      margin-top: var(--s2);
    }
    .say {
      min-height: 0;
    }
    .actions {
      grid-template-columns: 1fr 1fr;
    }
    .act.print {
      grid-column: 1 / 3;
    }
    .act.print {
      min-height: 116px;
      padding: var(--s4) var(--s5) var(--s4) var(--s4);
    }
    .facts {
      padding: 0 var(--gutter) var(--s5);
    }
    .rings {
      grid-template-columns: 1fr 1fr;
      gap: var(--s2);
      padding: var(--s4) var(--s4) var(--s3);
    }
    .count {
      margin: 0 var(--s4);
    }
  }
</style>
