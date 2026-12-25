<script lang="ts">
  import BothSides from '../components/BothSides.svelte';
  import Dialog from '../components/Dialog.svelte';
  import Dock from '../components/Dock.svelte';
  import Icon from '../components/Icon.svelte';
  import Organize from '../components/Organize.svelte';
  import Pages from '../components/Pages.svelte';
  import Papers from '../components/Papers.svelte';
  import PutBack from '../components/PutBack.svelte';
  import Segments from '../components/Segments.svelte';
  import Slider from '../components/Slider.svelte';
  import Stepper from '../components/Stepper.svelte';
  import { bothSides, type Part } from '../lib/batches';
  import { convertCopy, docKindCopy, errorCopy, fitCopy, paperCopy, paperMm, qualityCopy } from '../lib/copy';
  import { formatPages, parsePages } from '../lib/pageRange';
  import { app, isFinal, type OpenDoc } from '../lib/store.svelte';
  import type { PaperSize } from '../lib/types';

  const doc = $derived(app.doc);
  const info = $derived(doc?.info ?? null);
  const o = $derived(app.options);
  /** Where the preview is, among the pages that are left. */
  let at = $state(0);
  let organizing = $state(false);
  let range = $state('');
  let some = $state(false);
  let sending = $state(false);
  let open = $state('');

  const picked = $derived(some && info ? parsePages(range, info.pages) : { pages: [], bad: [], clipped: false });
  const kept = (d: OpenDoc) => {
    const gone = new Set(d.removed);
    return Array.from({ length: d.info?.pages ?? 0 }, (_, i) => i + 1).filter((p) => !gone.has(p));
  };
  const left = $derived(doc?.info ? kept(doc) : []);
  const chosen = $derived(some && picked.pages.length ? picked.pages.filter((p) => !doc?.removed.includes(p)) : left);
  const invalid = $derived(some && (picked.bad.length > 0 || (range.trim() !== '' && chosen.length === 0)));
  const ready = $derived(app.docs.filter((d) => d.state === 'ready'));
  const seconds = $derived(doc ? (app.now - doc.since) / 1000 : 0);

  // A new document starts at its first page with all pages selected.
  $effect(() => {
    void doc?.path;
    at = 0;
    organizing = false;
    some = false;
    range = '';
  });

  const paper = $derived.by(() => {
    const [w, h] = paperMm[o.paper as PaperSize];
    return { w, h };
  });
  const leaf = (i: number) => {
    const [path, page] = [info!.path, left[i]!];
    return { key: `${path}#${page}`, load: () => app.api.documentPreview(path, page, 1400), alt: `第 ${page} 頁預覽` };
  };
  const tone = $derived(`grayscale(1) brightness(${1 - o.darkness / 160}) contrast(${1 + o.darkness / 200})`);

  /** The numbers of the jobs, or null when one of them was refused. */
  async function send(parts: Part[]): Promise<string[] | null> {
    sending = true;
    const jobs: string[] = [];
    for (const { path, title, pages, copies, turned } of parts) {
      const options = { ...$state.snapshot(app.batch?.options ?? app.options), pages, copies, turned: !!turned };
      const id = await app.run(app.api.startPrint({ path, title, options }));
      if (!id) break;
      jobs.push(id);
    }
    sending = false;
    if (jobs.length < parts.length) return null;
    open = '';
    return jobs;
  }
  function start(wanted: Part[]) {
    if (sending) return;
    app.takeOver('print');
    app.batch = null;
    if (app.sides !== 'one' && wanted.some((w) => w.pages.length > 1)) {
      app.startBatch(bothSides(wanted, app.sides));
      void nextPortion();
    } else void send(wanted);
  }
  const print = () => info && start([{ path: info.path, title: info.title, pages: chosen, copies: o.copies }]);
  const printAll = () =>
    start(ready.flatMap((d) => (d.info ? [{ path: d.info.path, title: d.info.title, pages: kept(d), copies: o.copies }] : [])));

  const later = () => app.batch && (app.batch.ask = false);
  async function nextPortion() {
    const portion = app.batch?.left[0];
    if (!portion || sending) return;
    const jobs = await send($state.snapshot(portion.parts));
    if (jobs) app.batchSent(jobs);
  }
  /** Clearing while something still prints: that could mean either. */
  let clearing = $state(false);
  function clear(stop: boolean) {
    clearing = false;
    if (stop) app.stopPrinting();
    app.clearDocs();
  }
  let password = $state('');
  let reveal = $state(false);
  function unlock(e: SubmitEvent) {
    e.preventDefault();
    if (!doc || !password) return;
    app.unlock(doc, password);
    password = '';
  }
  const darkness = (v: number) => (v === 0 ? '標準' : v > 0 ? `加深 ${v}` : `調淡 ${-v}`);
  const many = $derived(!!info && info.pages > 1);
  // Six at most, two rows on a phone: the page itself needs the room.
  const chips = $derived([
    { id: 'copies', name: '份數', value: `${o.copies} 份` },
    ...(many
      ? [
          { id: 'pages', name: '頁面', value: some && picked.pages.length ? '部分頁面' : doc?.removed.length ? `${left.length} 頁` : '全部頁面' },
          { id: 'sides', name: '單面或雙面', value: app.sides === 'one' ? '單面' : '雙面' },
        ]
      : []),
    { id: 'paper', name: '紙張', value: paperCopy[o.paper] },
    { id: 'quality', name: '品質', value: `${qualityCopy[o.quality].title}品質` },
    ...(many
      ? [{ id: 'more', name: '縮放和濃淡', value: o.darkness || o.fit !== 'fit' ? '已調整' : '更多' }]
      : [
          { id: 'fit', name: '縮放', value: fitCopy[o.fit].title },
          { id: 'tone', name: '濃淡', value: o.darkness ? darkness(o.darkness) : '濃淡標準' },
        ]),
  ]);
  /** Another file is open now: then that one counts, and its own key. */
  const mine = $derived(app.batchOf(doc));
  const next = $derived(app.batch?.left[0]);
  /** The latest portion did not make it. Of a two-sided one, half is of no use alone. */
  const spoilt = $derived(!!app.batch?.failed);
  const busy = $derived(app.shown && !isFinal(app.shown) && app.shown.kind === 'print');
</script>

{#snippet fit()}
  <Segments label="縮放" options={Object.entries(fitCopy).map(([value, c]) => ({ value: value as keyof typeof fitCopy, ...c }))} bind:value={app.options.fit} />
{/snippet}
{#snippet shade()}
  <Slider label="濃淡" min={-50} max={50} step={5} bind:value={app.options.darkness} text={darkness} />
{/snippet}

{#snippet setting(id: string)}
  {#if id === 'copies'}
    <Stepper label="份數" bind:value={app.options.copies} />
  {:else if id === 'pages' && info}
    <div>
      <Segments label="頁面" options={[{ value: 0, title: `全部 ${left.length} 頁` }, { value: 1, title: '自訂' }]} bind:value={() => (some ? 1 : 0), (v) => (some = v === 1)} />
      {#if some}
        <input class={['input num range', { invalid }]} placeholder="例如 1-3, 5" aria-label="要列印的頁面" autocomplete="off" bind:value={range} />
        <p class={['small', { err: invalid, muted: !invalid }]}>
          {#if invalid}看不懂「{picked.bad.join('、') || range}」，請輸入像 1-3, 5 這樣的頁碼。
          {:else if picked.pages.length}會印第 {formatPages(picked.pages)} 頁{picked.clipped ? `（這份只有 ${info.pages} 頁）` : ''}
          {:else}也可以寫「奇數」「偶數」或「3-」。{/if}
        </p>
      {/if}
      <button class="btn btn-line btn-wide wall" onclick={() => ((organizing = true), (open = ''))}><Icon name="grid" size={20} />看縮圖，拿掉不要的頁</button>
    </div>
  {:else if id === 'sides'}
    <BothSides bind:value={app.sides} pages />
  {:else if id === 'quality'}
    <Segments label="品質" options={Object.entries(qualityCopy).map(([value, c]) => ({ value: value as keyof typeof qualityCopy, ...c }))} bind:value={app.options.quality} />
  {:else if id === 'paper'}
    <div>
      <label class="cap" for="paper">紙張</label>
      <select id="paper" class="select" bind:value={app.options.paper}>
        {#each Object.entries(paperCopy) as [value, name] (value)}<option {value}>{name}</option>{/each}
      </select>
    </div>
  {:else if id === 'fit'}{@render fit()}
  {:else if id === 'tone'}{@render shade()}
  {:else if id === 'more'}<div class="more">{@render fit()}{@render shade()}</div>
  {/if}
{/snippet}

{#snippet go()}
  {#if !mine && info && (!app.printer || app.status?.state === 'offline')}
    <p class="offline small"><Icon name="warn" size={18} />印表機沒連線，仍可另存 PDF</p>
  {/if}
  {#if mine}
    {#if !busy}<div class="portion" role="status">
      {#if spoilt}
        <strong>這一疊沒有印完</strong>
        <span class="small">把印過的紙拿走，紙匣放新的紙，再重印。</span>
      {:else if next?.reload}
        <strong>第一面印好了</strong>
        <span class="small">接下來把紙放回紙匣，印另一面。</span>
      {:else}
        <strong>這一疊印好了</strong>
        <span class="small">拿走這一疊，再印下一疊 {next?.sheets} 張。</span>
      {/if}
    </div>{/if}
    <div class="pair">
      {#if next || spoilt}<button class="btn btn-line btn-big" data-act="stop-batch" onclick={() => app.stopPrinting()}>不印了</button>{/if}
    {#if spoilt && !busy}
      <button class="btn btn-go btn-big btn-wide btn-start" data-act="redo-portion" disabled={sending} onclick={() => (app.redoBatch(), nextPortion())}><Icon name="print" />重印這一疊</button>
    {:else}
      <button class="btn btn-go btn-big btn-wide btn-start" data-act="next-portion" disabled={sending || busy || !next} onclick={() => (next?.reload ? (app.batch!.ask = true) : nextPortion())}>
        <Icon name="print" />{busy || !next ? '列印中' : next.reload ? '印另一面' : '印下一疊'}
      </button>
    {/if}
    </div>
  {:else}
  {#if ready.length > 1}
    <button class="btn btn-line btn-wide" disabled={sending} onclick={printAll}>依序印出全部 {ready.length} 份文件</button>
  {/if}
  <button class="btn btn-go btn-big btn-wide btn-start" data-act="start-print" disabled={!info || invalid || sending} onclick={print}>
    <Icon name="print" />
    {#if sending}送出中{:else if !info}列印
    {:else if o.copies > 1 || (app.sides !== 'one' && chosen.length > 1)}
      <!-- Much to say: what on the first line, how much on the second. -->
      <span class="lines">{busy ? '再印一份文件' : app.sides !== 'one' && chosen.length > 1 ? '雙面列印' : '列印'}<small class="num">{chosen.length} 頁{o.copies > 1 ? ` × ${o.copies} 份` : ''}</small></span>
    {:else}{busy ? '再印' : '列印'} {chosen.length} 頁{/if}
  </button>
  {/if}
{/snippet}

{#if !doc}
  <div class="empty">
    <div class="art"><Papers /></div>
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
      <button class="btn btn-line clear" data-act="clear-docs" onclick={() => (app.printing.length ? (clearing = true) : app.clearDocs())}><Icon name="trash" size={20} />清空</button>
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
        <Pages count={left.length} {leaf} {paper} margins={o.fit === 'fit'} {tone} bind:at onorganize={() => (organizing = true)}>
          {#snippet more()}
            {#if info.kind !== 'image'}
              <button class="btn btn-line save" data-act="save-pdf" disabled={app.exporting} onclick={() => doc && app.exportDoc(doc)}>
                <Icon name="save" size={18} />{app.exporting ? '存檔中' : doc.unlocked ? '存成無密碼' : '另存 PDF'}
              </button>
            {/if}
          {/snippet}
        </Pages>
        {#if info.fidelity === 'approximate'}
          <p class="note small">
            {docKindCopy[info.kind]} 版面由內建轉檔產生，換行與字型可能略有不同。{app.android ? '想完全一致，請在原本的 App 按「列印」，再選這台印表機。' : '電腦裝有 Office 時會自動改用 Office。'}
          </p>
        {/if}
      {/if}
    </section>

    <Dock {chips} {setting} start={go} quiet={mine} bind:open />
  </div>
{/if}

{#if organizing && doc?.info}
  <Organize
    pages={left}
    note={doc.removed.length ? `已拿掉 ${doc.removed.length} 頁，原檔不變` : ''}
    thumb={(p) => ({ key: `${info!.path}#${p}/s`, load: () => app.api.documentPreview(info!.path, p, 320) })}
    onclose={() => (organizing = false)}
    onopen={(p) => {
      at = Math.max(0, left.indexOf(p));
      organizing = false;
    }}
  >
    {#snippet marks(these, others, unmark)}
      <button class="btn btn-big danger" data-act="remove-pages" disabled={!others.length} onclick={() => (doc.removed.push(...these), unmark())}><Icon name="trash" size={20} />拿掉 {these.length} 頁</button>
      <button class="btn btn-line btn-big" data-act="keep-pages" disabled={!others.length} onclick={() => (doc.removed.push(...others), unmark())}>只留這 {these.length} 頁</button>
    {/snippet}
    {#snippet rest()}
      {#if doc.removed.length}
        <button class="btn btn-line btn-big" data-act="restore-pages" disabled={app.exporting} onclick={() => (doc.removed = [])}>全部復原</button>
        <button class="btn btn-line btn-big" data-act="export-pages" disabled={app.exporting} onclick={() => app.exportDoc(doc)}>{app.exporting ? '匯出中' : '另存 PDF'}</button>
      {/if}
    {/snippet}
  </Organize>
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

{#if clearing}
  <Dialog title="還在列印，要停下來嗎？" onclose={() => (clearing = false)}>
    <p class="small muted">停止後，已經送進印表機的 1 到 3 頁還是會印出來。</p>
    <div class="acts">
      <button class="btn btn-go btn-big" data-act="stop-clear" onclick={() => clear(true)}>停止列印並清空</button>
      <button class="btn btn-line btn-big" data-act="only-clear" onclick={() => clear(false)}>繼續印，只清空畫面</button>
      <button class="btn btn-line btn-big" onclick={() => (clearing = false)}>取消</button>
    </div>
  </Dialog>
{/if}

{#if mine && app.batch?.ask && next?.reload}
  <Dialog title="把紙放回去，印另一面" onclose={later}>
    <PutBack />
    <div class="acts">
      <button class="btn btn-go btn-big btn-start" data-act="other-side" disabled={sending} onclick={nextPortion}>放好了，印另一面</button>
      <button class="btn btn-line btn-big" onclick={later}>等一下</button>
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
    background: radial-gradient(closest-side, var(--print-soft), transparent) 50% 32% / min(140%, 760px) 64% no-repeat var(--ground);
  }
  .art {
    margin-bottom: var(--s5);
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
    grid-template: auto minmax(0, 1fr) / minmax(0, 1fr) clamp(320px, 34vw, 344px);
    background: radial-gradient(closest-side, var(--print-soft), transparent) 8% 45% / 70% 80% no-repeat var(--ground);
  }
  .work > :global(.panel) {
    grid-area: 1 / 2 / 3 / 3;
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
  /* A small window: the name of the file matters more than the words on two keys. */
  @media (min-width: 720px) and (max-width: 940px) {
    .add,
    .clear {
      width: var(--tap);
      padding: 0;
      gap: 0;
      font-size: 0;
    }
  }
  :global(:root[data-size='huge']) .pair .btn-start :global(svg) {
    display: none;
  }
  /* As high as the card of the running job that it takes turns with. */
  .portion {
    align-content: center;
    min-height: calc(1.4 * var(--t-md) + 2.8 * var(--t-sm) + 13px + 2 * var(--s3));
    background: var(--amber-soft);
    display: grid;
    gap: 2px;
    padding: var(--s3) var(--s4);
    border-radius: 16px;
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
  .cap {
    display: block;
    margin-bottom: 6px;
    font-weight: 600;
    font-size: var(--t-sm);
  }
  .save {
    min-height: 40px;
    padding: 0 var(--s3);
    border-radius: 20px;
    font-size: var(--t-sm);
  }
  .offline {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 6px;
    color: var(--amber-text);
    font-weight: 600;
  }
  .lines {
    display: grid;
    line-height: 1.25;
    text-align: left;
  }
  .lines small {
    font-size: var(--t-sm);
    font-weight: 600;
    opacity: 0.9;
  }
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
  /* Too low for a page: rather none than a piece of one. What can be done with it stays. */
  @container (max-height: 205px) {
    .view > :global(.pages .track),
    .view > .note {
      display: none;
    }
  }
  @container (max-height: 60px) {
    .view > :global(.pages) {
      display: none;
    }
  }
  /* Large letters: words before pictures. */
  @media (max-width: 719.98px) {
    :global(:root[data-size='huge']) .save :global(svg) {
      display: none;
    }
  }
  .more {
    display: grid;
    gap: var(--s5);
  }
  .wall {
    margin-top: var(--s3);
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
  @media (max-width: 719.98px) {
    .work {
      grid-template: auto minmax(0, 1fr) auto / minmax(0, 1fr);
      background-position: 50% 30%;
      background-size: 170% 80%;
    }
    header {
      padding: var(--s3) var(--s3) var(--s2);
    }
    .add {
      font-size: 0;
      gap: 0;
      width: var(--tap);
      padding: 0;
    }
    .clear {
      gap: 4px;
      padding: 0 var(--s3);
    }
    .view {
      padding: 0 var(--s5) var(--s3);
    }
  }
</style>
