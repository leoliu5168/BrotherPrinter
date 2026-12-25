<script lang="ts">
  import Dialog from '../components/Dialog.svelte';
  import Icon from '../components/Icon.svelte';
  import Machine from '../components/Machine.svelte';
  import Picture from '../components/Picture.svelte';
  import Segments from '../components/Segments.svelte';
  import Slider from '../components/Slider.svelte';
  import Stepper from '../components/Stepper.svelte';
  import { batches, OUTPUT_TRAY, PAPER_TRAY } from '../lib/batches';
  import { convertCopy, docKindCopy, errorCopy, fitCopy, paperCopy, paperMm, qualityCopy } from '../lib/copy';
  import { formatPages, parsePages } from '../lib/pageRange';
  import { app, isFinal } from '../lib/store.svelte';
  import type { PaperSize } from '../lib/types';

  const doc = $derived(app.doc);
  const info = $derived(doc?.info ?? null);
  const o = $derived(app.options);
  let page = $state(1);
  let range = $state('');
  let some = $state(false);
  let sending = $state(false);
  let sheet = $state(false);
  let shape = $state({ width: 210, height: 297 });

  const picked = $derived(some && info ? parsePages(range, info.pages) : { pages: [], bad: [], clipped: false });
  const chosen = $derived(some && picked.pages.length ? picked.pages : info ? Array.from({ length: info.pages }, (_, i) => i + 1) : []);
  const invalid = $derived(some && (picked.bad.length > 0 || (range.trim() !== '' && picked.pages.length === 0)));
  const ready = $derived(app.docs.filter((d) => d.state === 'ready'));
  const seconds = $derived(doc ? (app.now - doc.since) / 1000 : 0);

  // A new document starts at its first page with all pages selected.
  $effect(() => {
    void doc?.path;
    page = 1;
    some = false;
    range = '';
  });

  // The paper lies the way the page does: the printer turns wide pages by itself.
  const paper = $derived.by(() => {
    const [w, h] = paperMm[o.paper as PaperSize];
    return shape.width > shape.height ? { w: h, h: w } : { w, h };
  });
  const margin = $derived(o.fit === 'fit' ? `${(5.6 / paper.h) * 100}% ${(2.8 / paper.w) * 100}% ${(2.8 / paper.h) * 100}%` : '0');
  const tone = $derived(`grayscale(1) brightness(${1 - o.darkness / 160}) contrast(${1 + o.darkness / 200})`);

  type Wanted = Parameters<typeof batches>[0];
  /** Waits for the user's word when there is more paper than the machine holds. */
  let large = $state<{ wanted: Wanted; sheets: number } | null>(null);
  const every = (n: number) => Array.from({ length: n }, (_, i) => i + 1);

  async function send(parts: Wanted) {
    sending = true;
    let sent = true;
    for (const { path, title, pages, copies } of parts) {
      const options = { ...$state.snapshot(app.options), pages, copies };
      if (!(await app.run(app.api.startPrint({ path, title, options })))) {
        sent = false;
        break;
      }
    }
    sending = false;
    if (sent) sheet = false;
    return sent;
  }
  function start(wanted: Wanted) {
    if (sending) return;
    const sheets = wanted.reduce((n, w) => n + w.pages.length * w.copies, 0);
    if (sheets > OUTPUT_TRAY) large = { wanted, sheets };
    else void send(wanted);
  }
  const print = () => info && start([{ path: info.path, title: info.title, pages: chosen, copies: o.copies }]);
  const printAll = () =>
    start(ready.flatMap((d) => (d.info ? [{ path: d.info.path, title: d.info.title, pages: every(d.info.pages), copies: o.copies }] : [])));

  function inPortions() {
    if (!large) return;
    const left = batches($state.snapshot(large.wanted));
    app.batch = { left, total: left.length };
    large = null;
    void nextPortion();
  }
  async function nextPortion() {
    const portion = app.batch?.left[0];
    if (!app.batch || !portion || !(await send($state.snapshot(portion.parts)))) return;
    app.batch.left.shift();
    if (!app.batch.left.length) app.batch = null;
  }
  function atOnce() {
    const wanted = large?.wanted;
    large = null;
    if (wanted) void send($state.snapshot(wanted));
  }
  let password = $state('');
  let reveal = $state(false);
  function unlock(e: SubmitEvent) {
    e.preventDefault();
    if (!doc || !password) return;
    app.unlock(doc, password);
    password = '';
  }
  const next = $derived(app.batch?.left[0]);
  const nth = $derived(app.batch ? app.batch.total - app.batch.left.length : 0);
  const busy = $derived(app.shown && !isFinal(app.shown) && app.shown.kind === 'print');
</script>

{#snippet specs()}
  <Stepper label="份數" bind:value={app.options.copies} />
  {#if info && info.pages > 1}
    <div>
      <Segments label="頁面" options={[{ value: 0, title: `全部 ${info.pages} 頁` }, { value: 1, title: '自訂' }]} bind:value={() => (some ? 1 : 0), (v) => (some = v === 1)} />
      {#if some}
        <input class={['input num range', { invalid }]} placeholder="例如 1-3, 5" aria-label="要列印的頁面" autocomplete="off" bind:value={range} />
        <p class={['small', { err: invalid, muted: !invalid }]}>
          {#if invalid}看不懂「{picked.bad.join('、') || range}」，請輸入像 1-3, 5 這樣的頁碼。
          {:else if picked.pages.length}會印第 {formatPages(picked.pages)} 頁{picked.clipped ? `（這份只有 ${info.pages} 頁）` : ''}
          {:else}也可以寫「奇數」「偶數」或「3-」。{/if}
        </p>
      {/if}
    </div>
  {/if}
  <Segments label="品質" options={Object.entries(qualityCopy).map(([value, c]) => ({ value: value as keyof typeof qualityCopy, ...c }))} bind:value={app.options.quality} />
  <div>
    <label class="cap" for="paper">紙張</label>
    <select id="paper" class="select" bind:value={app.options.paper}>
      {#each Object.entries(paperCopy) as [value, name] (value)}<option {value}>{name}</option>{/each}
    </select>
  </div>
  <details>
    <summary>進階</summary>
    <div class="more">
      <Segments label="縮放" options={Object.entries(fitCopy).map(([value, c]) => ({ value: value as keyof typeof fitCopy, ...c }))} bind:value={app.options.fit} />
      <Slider label="濃淡" min={-50} max={50} step={5} bind:value={app.options.darkness} text={(v) => (v === 0 ? '標準' : v > 0 ? `深 ${v}` : `淡 ${-v}`)} />
    </div>
  </details>
{/snippet}

{#snippet go()}
  {#if app.batch}
    <div class="portion" role="status">
      <strong>分批列印：已送出 {nth} / {app.batch.total} 批</strong>
      <span class="small">{busy ? '印完後拿走紙張，再印下一批。' : `拿走印好的紙張，紙匣補滿後繼續。下一批 ${next?.sheets} 張。`}</span>
    </div>
    <button class="btn btn-go btn-big btn-wide" data-act="next-portion" disabled={sending || busy} onclick={nextPortion}>
      <Icon name="print" />{busy ? '列印中' : `印第 ${nth + 1} 批`}
    </button>
    <button class="btn btn-line btn-wide" onclick={() => (app.batch = null)}>不印剩下的</button>
  {:else}
  {#if ready.length > 1}
    <button class="btn btn-line btn-wide" disabled={sending} onclick={printAll}>依序印出全部 {ready.length} 份文件</button>
  {/if}
  <button class="btn btn-go btn-big btn-wide" data-act="start-print" disabled={!info || invalid || sending} onclick={print}>
    <Icon name="print" />
    {sending ? '送出中' : !info ? '列印' : `列印${busy ? '下一份　' : ' '}${chosen.length} 頁${o.copies > 1 ? ` × ${o.copies} 份` : ''}`}
  </button>
  {/if}
{/snippet}

{#if !doc}
  <div class="empty">
    <div class="art"><Machine label="印表機插圖" text="Ready" /></div>
    <h1>要印什麼？</h1>
    <p class="muted">PDF、Word、PowerPoint、Excel、照片或文字檔。{app.android ? '也可以從其他 App 按「分享」到這裡。' : '把檔案拖進視窗也可以。'}</p>
    <button class="btn btn-go btn-big" data-act="pick" onclick={() => app.pick()}><Icon name="file" />選擇檔案</button>
  </div>
{:else}
  <div class="work">
    <header>
      <button class="btn btn-line add" onclick={() => app.pick()}><Icon name="plus" size={20} />加入檔案</button>
      <ul class="tabs">
        {#each app.docs as d, i (d)}
          <li class={{ on: i === app.current }}>
            <button class="name" onclick={() => (app.current = i)}><span class="ellipsis">{d.name}</span></button>
            <button class="shut" aria-label="關閉 {d.name}" onclick={() => app.close(d)}><Icon name="close" size={18} /></button>
          </li>
        {/each}
      </ul>
      <button class="btn btn-line clear" data-act="clear-docs" onclick={() => app.clearDocs()}><Icon name="trash" size={20} />清空</button>
    </header>

    <section class="view">
      {#if doc.asking}
        <div class="desk"><div class="paper blank"><Icon name="lock" size={56} /></div></div>
      {:else if doc.state === 'opening'}
        <div class="wait" role="status">
          <div class="mill" aria-hidden="true"><i></i><i></i><i></i></div>
          <h2>正在開啟文件</h2>
          <p class="muted">{convertCopy(seconds)}</p>
          <button class="btn btn-line" onclick={() => app.close(doc)}>取消</button>
        </div>
      {:else if doc.state === 'failed' && doc.error}
        <div class="wait" role="alert">
          <Icon name="warn" size={44} />
          <h2>{errorCopy[doc.error.code].title}</h2>
          <p class="muted">{errorCopy[doc.error.code].hint}</p>
          <button class="btn btn-go" onclick={() => (app.close(doc), app.pick())}>換一個檔案</button>
        </div>
      {:else if info}
        <div class="desk">
          <div class="paper" style:aspect-ratio="{paper.w} / {paper.h}" style:--ratio={paper.w / paper.h} style:padding={margin} style:filter={tone}>
            <Picture
              key="{info.path}#{page}"
              load={() => app.api.documentPreview(info.path, page, 1400)}
              alt="第 {page} 頁預覽"
              onshape={(width, height) => (shape = { width, height })}
            />
          </div>
        </div>
        {#if info.pages > 1}
          <div class="pager">
            <button class="icon-btn" aria-label="上一頁" disabled={page <= 1} onclick={() => page--}><Icon name="left" /></button>
            <span class="num">{page} / {info.pages}</span>
            <button class="icon-btn" aria-label="下一頁" disabled={page >= info.pages} onclick={() => page++}><Icon name="right" /></button>
          </div>
        {/if}
        {#if info.fidelity === 'approximate'}
          <p class="note small">
            {docKindCopy[info.kind]} 版面由內建轉檔產生，換行與字型可能略有不同。{app.android ? '想完全一致，請在原本的 App 按「列印」，再選這台印表機。' : '電腦裝有 Office 時會自動改用 Office。'}
          </p>
        {/if}
      {/if}
    </section>

    <aside class="scroll desk-only">{@render specs()}<div class="foot">{@render go()}</div></aside>
    <div class="dock phone-only">
      <button class="summary" aria-expanded={sheet} onclick={() => (sheet = true)}>
        <span><strong>{o.copies} 份　{paperCopy[o.paper]}</strong><small>{qualityCopy[o.quality].title}　{some && picked.pages.length ? `第 ${formatPages(picked.pages)} 頁` : '全部頁面'}</small></span>
        <b>修改</b>
      </button>
      {@render go()}
    </div>
  </div>
  {#if sheet}
    <button class="veil fade phone-only" aria-label="關閉設定" onclick={() => (sheet = false)}></button>
    <div class="sheet phone-only" role="dialog" aria-label="列印設定">
      <div class="grip"><h2>列印設定</h2><button class="icon-btn" aria-label="關閉" onclick={() => (sheet = false)}><Icon name="close" /></button></div>
      <div class="scroll specs">{@render specs()}</div>
      <div class="foot">{@render go()}</div>
    </div>
  {/if}
{/if}

{#if doc?.asking}
  <Dialog title="這份 PDF 有密碼" onclose={() => app.close(doc)}>
    <form class="unlock" onsubmit={unlock}>
      <p class="ellipsis name-of">{doc.name}</p>
      <div class="secret">
        <!-- svelte-ignore a11y_autofocus -->
        <input class="input" type={reveal ? 'text' : 'password'} aria-label="PDF 密碼" placeholder="密碼" autocomplete="off" autocapitalize="off" spellcheck="false" autofocus readonly={doc.state === 'opening'} bind:value={password} />
        <button class="btn btn-line" type="button" aria-pressed={reveal} onclick={() => (reveal = !reveal)}>{reveal ? '隱藏' : '顯示'}</button>
      </div>
      <p class={['small say', { muted: !doc.wrongPassword, err: doc.wrongPassword }]} role={doc.wrongPassword ? 'alert' : undefined}>
        {doc.wrongPassword && doc.state === 'locked' ? '密碼不對，請再試一次。注意大小寫。' : '密碼只用來打開這份文件，不會儲存。'}
      </p>
      <div class="acts two">
        <button class="btn btn-line btn-big" type="button" onclick={() => app.close(doc)}>取消</button>
        <button class="btn btn-go btn-big" data-act="unlock" disabled={!password || doc.state === 'opening'}>{doc.state === 'opening' ? '開啟中' : '開啟'}</button>
      </div>
    </form>
  </Dialog>
{/if}

{#if large}
  <Dialog title="這次要印 {large.sheets} 張" onclose={() => (large = null)}>
    <p>
      出紙匣一次只放得下約 {OUTPUT_TRAY} 張，再多會掉落或卡住。{large.sheets > PAPER_TRAY ? `紙匣也只裝得下 ${PAPER_TRAY} 張，中途需要補紙。` : ''}
    </p>
    <div class="acts">
      <button class="btn btn-go btn-big" data-act="portions" onclick={inPortions}>分 {batches(large.wanted).length} 批印（建議）</button>
      <button class="btn btn-line btn-big" data-act="at-once" onclick={atOnce}>一次印完，我會在旁邊拿紙</button>
      <button class="btn btn-line btn-big" onclick={() => (large = null)}>先不要印</button>
    </div>
  </Dialog>
{/if}

<style>
  .empty {
    height: 100%;
    display: grid;
    place-content: center;
    justify-items: center;
    gap: var(--s3);
    padding: var(--s6) var(--gutter);
    text-align: center;
    background: var(--ground);
  }
  .art {
    width: min(320px, 70vw, 44vh);
    margin-bottom: var(--s3);
  }
  .empty p {
    max-width: 30em;
    margin-bottom: var(--s3);
  }
  h1 {
    font-size: var(--t-2xl);
  }
  .work {
    height: 100%;
    display: grid;
    grid-template: auto minmax(0, 1fr) / minmax(0, 1fr) 328px;
    background: var(--ground);
  }
  header {
    display: flex;
    align-items: center;
    gap: var(--s3);
    padding: var(--s3) var(--s4);
    min-width: 0;
  }
  .add {
    flex: none;
    padding: 0 var(--s3);
  }
  .tabs {
    display: flex;
    gap: var(--s1);
    min-width: 0;
    overflow-x: auto;
    scrollbar-width: none;
  }
  .tabs li {
    display: flex;
    align-items: center;
    flex: 0 1 auto;
    min-width: 128px;
    max-width: 280px;
    border-radius: var(--r-md);
    color: var(--ink-2);
  }
  .tabs li.on {
    background: var(--body);
    color: var(--ink);
    font-weight: 600;
  }
  .name {
    display: flex;
    flex: 1;
    min-width: 0;
    min-height: var(--tap);
    align-items: center;
    padding-left: var(--s3);
  }
  .shut {
    flex: none;
    width: 40px;
    height: var(--tap);
    display: grid;
    place-items: center;
    color: var(--ink-3);
  }
  .view {
    grid-column: 1;
    position: relative;
    display: grid;
    grid-template-rows: minmax(0, 1fr) auto auto;
    justify-items: center;
    gap: var(--s2);
    padding: 0 var(--s5) var(--s4);
    min-height: 0;
    container-type: size;
  }
  .desk {
    align-self: stretch;
    width: 100%;
    display: grid;
    place-items: center;
    min-height: 0;
    container-type: size;
  }
  .paper {
    width: min(100cqw, 100cqh * var(--ratio));
    background: #fff;
    border-radius: 2px;
    box-shadow: var(--shadow-page);
  }
  .pager {
    display: flex;
    align-items: center;
    gap: var(--s2);
    font-weight: 600;
  }
  .note {
    max-width: 44em;
    color: var(--ink-2);
    text-align: center;
  }
  .wait {
    grid-row: 1 / 4;
    align-self: center;
    display: grid;
    justify-items: center;
    gap: var(--s2);
    max-width: 30em;
    text-align: center;
  }
  .wait :global(> svg) {
    color: var(--amber);
  }
  .wait h2 {
    font-size: var(--t-xl);
  }
  .wait .btn {
    margin-top: var(--s3);
  }
  .blank {
    aspect-ratio: 210 / 297;
    --ratio: 0.707;
    display: grid;
    place-items: center;
    color: #9aa3a0;
  }
  .unlock {
    display: grid;
    gap: var(--s2);
  }
  .name-of {
    color: var(--ink-2);
  }
  .secret {
    display: flex;
    gap: var(--s2);
  }
  .secret .input {
    flex: 1;
    min-width: 0;
  }
  /* Two lines, so that the window keeps its size whatever it says. */
  .say {
    min-height: 2.9em;
  }
  .two {
    grid-template-columns: 1fr 1fr;
  }
  .clear {
    flex: none;
    margin-left: auto;
    padding: 0 var(--s3);
  }
  .portion {
    display: grid;
    gap: 2px;
    padding: var(--s3) var(--s4);
    border-radius: 12px;
    background: var(--amber-soft);
  }
  /* loose sheets settle into one stack: a document being laid out page by page */
  .mill {
    position: relative;
    width: 120px;
    height: 150px;
    margin-bottom: var(--s3);
  }
  .mill i {
    position: absolute;
    inset: 0;
    margin: auto;
    width: 96px;
    height: 134px;
    border-radius: 2px;
    background:
      repeating-linear-gradient(#0000 0 9px, var(--m-paper-ink) 9px 11px) 14px 18px / 68px 96px no-repeat,
      var(--m-paper);
    box-shadow: var(--shadow-page);
    animation: settle 2.4s var(--ease) infinite;
  }
  .mill i:nth-child(2) {
    animation-delay: 0.8s;
  }
  .mill i:nth-child(3) {
    animation-delay: 1.6s;
  }
  @keyframes settle {
    0% {
      opacity: 0;
      transform: translate(46px, -34px) rotate(9deg);
    }
    28%,
    78% {
      opacity: 1;
      transform: none;
    }
    100% {
      opacity: 0;
      transform: translateY(6px) scale(0.97);
    }
  }
  aside {
    grid-area: 1 / 2 / 3 / 3;
    display: flex;
    flex-direction: column;
    gap: var(--s5);
    padding: var(--s5) var(--s5) 0;
    background: var(--body);
  }
  .foot {
    position: sticky;
    bottom: 0;
    margin-top: auto;
    display: grid;
    gap: var(--s2);
    padding: var(--s4) 0 var(--s5);
    background: var(--body);
  }
  .cap {
    display: block;
    margin-bottom: 6px;
    font-weight: 600;
    font-size: var(--t-sm);
  }
  .range {
    margin: var(--s2) 0 6px;
  }
  .invalid {
    box-shadow: inset 0 0 0 2px var(--red);
  }
  .err {
    color: var(--red-text);
  }
  summary {
    min-height: var(--tap);
    display: flex;
    align-items: center;
    font-weight: 600;
    color: var(--go-text);
    cursor: pointer;
  }
  .more {
    display: grid;
    gap: var(--s4);
    padding-top: var(--s1);
  }
  .phone-only {
    display: none;
  }
  @media (max-width: 719.98px) {
    .desk-only {
      display: none;
    }
    .work {
      grid-template: auto minmax(0, 1fr) auto / minmax(0, 1fr);
    }
    header {
      padding: var(--s2) var(--s3);
    }
    .add {
      font-size: 0;
      gap: 0;
      width: var(--tap);
      padding: 0;
    }
    .clear {
      gap: 4px;
      padding: 0 var(--s2);
    }
    .view {
      padding: 0 var(--s4) var(--s3);
    }
    .dock {
      display: grid;
      gap: var(--s2);
      padding: var(--s2) var(--s4) var(--s4);
      background: var(--body);
    }
    .summary {
      display: flex;
      align-items: center;
      justify-content: space-between;
      min-height: 52px;
    }
    .summary span {
      display: grid;
      line-height: 1.4;
    }
    small {
      color: var(--ink-2);
      font-size: var(--t-sm);
    }
    .summary b {
      color: var(--go-text);
      padding: var(--s2) 0 var(--s2) var(--s4);
    }
    .veil {
      display: block;
      position: fixed;
      inset: 0;
      z-index: 10;
      background: rgb(10 14 14 / 50%);
    }
    .sheet {
      display: grid;
      grid-template-rows: auto minmax(0, 1fr) auto;
      position: fixed;
      inset: auto 0 0;
      z-index: 11;
      max-height: 88%;
      border-radius: 18px 18px 0 0;
      background: var(--body);
      box-shadow: var(--shadow-float);
      animation: up var(--slow) var(--ease);
    }
    .grip {
      display: flex;
      align-items: center;
      justify-content: space-between;
      padding: var(--s3) var(--s2) 0 var(--s5);
    }
    .grip h2 {
      font-size: var(--t-lg);
    }
    .specs {
      display: grid;
      grid-template-columns: minmax(0, 1fr);
      gap: var(--s4);
      padding: var(--s3) var(--s5);
    }
    .sheet .foot {
      position: static;
      padding: var(--s3) var(--s5) calc(var(--s4) + var(--safe-b));
      border-top: 1px solid var(--line);
    }
  }
  @keyframes up {
    from {
      transform: translateY(100%);
    }
  }
</style>
