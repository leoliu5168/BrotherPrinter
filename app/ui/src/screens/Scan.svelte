<script lang="ts">
  import Dialog from '../components/Dialog.svelte';
  import Icon from '../components/Icon.svelte';
  import Machine from '../components/Machine.svelte';
  import Picture from '../components/Picture.svelte';
  import Segments from '../components/Segments.svelte';
  import { SCAN_MAX, SCAN_REMIND } from '../lib/batches';
  import { dpiCopy, exportCopy, fileSize, MAX_PNG_DPI, MAX_TEXT_DPI, paperCopy, phaseCopy, scanColorCopy, statusCopy, waitCopy } from '../lib/copy';
  import { activityOf, describe } from '../lib/machine';
  import { app, defaultOptions, isFinal } from '../lib/store.svelte';
  import type { SaveFormat, PaperSize, ScanColor, ScannedPage } from '../lib/types';

  let color = $state<ScanColor>('color');
  let dpi = $state(300);
  let paper = $state<PaperSize>('a4');
  let format = $state<SaveFormat>('pdf');
  let working = $state('');

  const job = $derived(app.shown?.kind === 'scan' ? app.shown : null);
  const running = $derived(!!job && !isFinal(job));
  const seconds = $derived(job ? (app.now - job.since) / 1000 : 0);
  const pages = $derived(app.pages);
  const ids = $derived(pages.map((p) => p.id));
  const dpis = $derived(dpiCopy.filter((d) => color !== 'blackWhite' || d.dpi <= MAX_TEXT_DPI));
  const formats = $derived(
    Object.entries(exportCopy).filter(([value]) => value !== 'png' || pages.every((p) => p.dpi <= MAX_PNG_DPI)),
  );
  $effect(() => {
    if (!dpis.some((d) => d.dpi === dpi)) dpi = MAX_TEXT_DPI;
  });
  $effect(() => {
    if (!formats.some(([value]) => value === format)) format = 'pdf';
  });

  /** clear: pages would be lost. full: time to save. */
  let ask = $state<'clear' | 'full' | null>(null);
  let reminded = $state(0);
  function scan() {
    // Asked once per hundred pages; at the limit there is no way around it.
    if (pages.length >= SCAN_MAX || (pages.length >= SCAN_REMIND && reminded < SCAN_REMIND)) {
      reminded = SCAN_REMIND;
      ask = 'full';
    } else void begin();
  }
  function clear() {
    if (app.unsaved) ask = 'clear';
    else void wipe();
  }
  async function wipe() {
    ask = null;
    reminded = 0;
    await app.clearPages();
  }
  async function saveAndClear() {
    await save();
    if (!app.unsaved) await wipe();
  }
  const begin = () => ((app.askedDpi = dpi), app.run(app.api.startScan({ dpi, color, paper, brightness: 50, contrast: 50, route: 'auto' })));
  const size = $derived(pages.reduce((n, p) => n + p.bytes, 0));
  /** Messengers and mail take about this much. */
  const SENDABLE = 20e6;
  const tooLarge = $derived(format === 'pdf' && size > SENDABLE);
  const name = () => {
    const d = new Date();
    const two = (n: number) => String(n).padStart(2, '0');
    return `掃描_${d.getFullYear()}${two(d.getMonth() + 1)}${two(d.getDate())}_${two(d.getHours())}${two(d.getMinutes())}`;
  };
  async function busy(what: string, work: () => Promise<unknown>) {
    working = what;
    await work();
    working = '';
  }
  const save = () =>
    busy('save', async () => {
      const place = await app.run(app.api.saveScan(ids, format, name()));
      if (!place) return;
      ids.forEach((id) => app.kept.add(id));
      app.tell(`已存到 ${place}`, null, true);
    });
  /** What is saved stays as it was scanned; what is sent has to get through. */
  const share = () => busy('share', () => app.run(app.api.shareScan(ids, tooLarge ? 'pdfSmall' : format, name())));
  const print = () => app.run(app.api.printScanned(ids, defaultOptions()));

  async function rotate(p: ScannedPage) {
    const turned = await app.run(app.api.rotatePage(p.id));
    if (!turned) return;
    const at = app.pages.findIndex((x) => x.id === p.id);
    if (at >= 0) app.pages[at] = turned;
    app.kept.delete(p.id);
    app.revision.set(p.id, (app.revision.get(p.id) ?? 0) + 1);
  }
  function move(at: number, by: number) {
    const [p] = app.pages.splice(at, 1);
    if (p) app.pages.splice(at + by, 0, p);
  }
  async function remove(p: ScannedPage) {
    app.pages.splice(app.pages.findIndex((x) => x.id === p.id), 1);
    await app.run(app.api.deletePage(p.id));
  }
</script>

<div class={['split', { has: pages.length > 0 }]}>
  <section class="stage scroll">
    {#if pages.length === 0}
      <div class="intro">
        <div class="art"><Machine activity={activityOf(app.status, app.shown)} text={app.status?.panelText} label={describe(app.status)} /></div>
        <div class="say" aria-live="polite">
          {#if running && job}
            <h1>{phaseCopy[job.phase]}{#if job.progress != null && job.phase === 'scanning'}<span class="num">&nbsp;{Math.round(job.progress * 100)}%</span>{/if}</h1>
            <p class="muted">{waitCopy(job.phase, seconds) ?? '第一頁很快就會出現在這裡。'}</p>
          {:else if app.status?.state === 'offline'}
            <h1 class="bad">{statusCopy(app.status).title}</h1>
            <p class="muted">{statusCopy(app.status).hint}</p>
          {:else}
            <h1>把原稿放上玻璃</h1>
            <p class="muted">要掃描的那一面朝下，對齊左上角。多頁文件可以一頁一頁加進來。</p>
          {/if}
        </div>
      </div>
    {:else}
      <ol class="tray">
        {#each pages as p, i (p.id)}
          <li class="rise">
            <div class="page" style:aspect-ratio="{p.width} / {p.height}">
              <Picture key="{p.id}/{app.revision.get(p.id) ?? 0}" load={() => app.api.pageImage(p.id, 700)} alt="掃描第 {i + 1} 頁" />
            </div>
            <div class="tools">
              <button class="icon-btn" aria-label="往前移" disabled={i === 0} onclick={() => move(i, -1)}><Icon name="left" size={20} /></button>
              <b class="num">{i + 1}</b>
              <button class="icon-btn" aria-label="往後移" disabled={i === pages.length - 1} onclick={() => move(i, 1)}><Icon name="right" size={20} /></button>
              <button class="icon-btn" aria-label="順時針旋轉" onclick={() => rotate(p)}><Icon name="rotate" size={20} /></button>
              <button class="icon-btn" aria-label="刪除第 {i + 1} 頁" onclick={() => remove(p)}><Icon name="trash" size={20} /></button>
            </div>
          </li>
        {/each}
        {#if running && job}
          <li>
            <div class="page next" style:aspect-ratio="210 / 297">
              <i style:transform="translateY({((job.progress ?? 0) - 1) * 100}%)"></i>
              <span>{phaseCopy[job.phase]}</span>
            </div>
          </li>
        {/if}
      </ol>
    {/if}
  </section>

  <aside class="scroll">
    <Segments label="內容" options={Object.entries(scanColorCopy).map(([value, c]) => ({ value: value as ScanColor, ...c }))} bind:value={color} />
    <div>
      <label class="cap" for="dpi">解析度</label>
      <select id="dpi" class="select num" bind:value={dpi}>
        {#each dpis as d (d.dpi)}<option value={d.dpi}>{d.dpi} dpi　{d.title}</option>{/each}
      </select>
      <p class="small muted">{dpis.find((d) => d.dpi === dpi)?.hint}</p>
    </div>
    <div class="size">
      <label for="scan-paper">原稿大小</label>
      <select id="scan-paper" class="select" bind:value={paper}>
        {#each Object.entries(paperCopy).filter(([v]) => v !== 'legal') as [value, text] (value)}<option {value}>{text}</option>{/each}
      </select>
    </div>

    <div class="foot">
      <button class="btn {pages.length ? 'btn-line' : 'btn-go'} btn-big btn-wide" data-act="start-scan" disabled={running} onclick={scan}>
        <Icon name="scan" />{running ? '掃描中' : pages.length ? '再掃一頁' : '開始掃描'}
      </button>
      {#if pages.length}
        <Segments label="存成" options={formats.map(([value, title]) => ({ value: value as SaveFormat, title }))} bind:value={format} />
        <p class="small muted">
          {#if format === 'png'}不失真，檔案很大{:else}約 {fileSize(size)}{app.android && tooLarge ? '，分享時會自動縮小' : ''}{/if}
        </p>
        <div class="pair">
          <button class="btn btn-go btn-big" data-act="save-scan" disabled={!!working} onclick={save}><Icon name="save" />{working === 'save' ? '存檔中' : `儲存 ${pages.length} 頁`}</button>
          {#if app.android}<button class="btn btn-line btn-big" aria-label="分享" disabled={!!working} onclick={share}><Icon name="share" /></button>{/if}
          <button class="btn btn-line btn-big" aria-label="直接列印" onclick={print}><Icon name="print" /></button>
        </div>
        <button class="btn btn-line btn-wide" data-act="clear-pages" disabled={!!working} onclick={clear}><Icon name="trash" size={20} />清空 {pages.length} 頁</button>
      {/if}
    </div>
  </aside>
</div>

{#if ask}
  <Dialog title={ask === 'clear' ? `還有 ${app.unsaved} 頁沒儲存` : `已經掃描 ${pages.length} 頁`} onclose={() => (ask = null)}>
    <p>
      {#if ask === 'clear'}清空後就找不回來了，要先存檔嗎？
      {:else if pages.length >= SCAN_MAX}一份最多 {SCAN_MAX} 頁。請先存檔並清空，再繼續掃描下一份。
      {:else}建議先存檔並清空，避免手機或電腦空間不足。一份最多 {SCAN_MAX} 頁。{/if}
    </p>
    <div class="acts">
      <button class="btn btn-go btn-big" data-act="save-clear" disabled={!!working} onclick={saveAndClear}>{working ? '存檔中' : `存成 ${exportCopy[format]} 並清空`}</button>
      {#if ask === 'clear'}
        <button class="btn btn-line btn-big danger" data-act="wipe" onclick={wipe}>不存，直接清空</button>
      {:else if pages.length < SCAN_MAX}
        <button class="btn btn-line btn-big" data-act="go-on" onclick={() => ((ask = null), begin())}>繼續掃描</button>
      {/if}
      <button class="btn btn-line btn-big" onclick={() => (ask = null)}>取消</button>
    </div>
  </Dialog>
{/if}

<style>
  .danger {
    color: var(--red-text);
  }
  .split {
    height: 100%;
    display: grid;
    grid-template-columns: minmax(0, 1fr) 328px;
  }
  .stage {
    background: var(--ground);
    min-height: 0;
  }
  .intro {
    min-height: 100%;
    display: grid;
    align-content: center;
    justify-items: center;
    gap: var(--s5);
    padding: var(--s6) var(--gutter);
    text-align: center;
  }
  .art {
    width: min(100%, 460px, 66vh);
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
  .tray {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(208px, 1fr));
    gap: var(--s5);
    align-items: end;
    padding: var(--s5);
  }
  .page {
    background: #fff;
    box-shadow: var(--shadow-page);
    border-radius: 2px;
    overflow: hidden;
  }
  .next {
    position: relative;
    display: grid;
    place-items: center;
    color: #465052;
    font-weight: 600;
    background: #dfe4e3;
  }
  .next i {
    position: absolute;
    inset: 0;
    background: #fff;
    border-bottom: 3px solid #7fe0a8;
    transition: transform 400ms linear;
  }
  .next span {
    position: relative;
  }
  .tools {
    display: flex;
    align-items: center;
    justify-content: center;
  }
  .tools .icon-btn {
    width: 40px;
  }
  .tools b {
    min-width: 20px;
    text-align: center;
  }
  aside {
    display: flex;
    flex-direction: column;
    gap: var(--s5);
    padding: var(--s5) var(--s5) 0;
  }
  .cap {
    display: block;
    margin-bottom: 6px;
    font-weight: 600;
    font-size: var(--t-sm);
  }
  .cap ~ p {
    margin-top: 6px;
  }
  .size {
    display: flex;
    align-items: center;
    gap: var(--s4);
  }
  .size label {
    flex: none;
    font-weight: 600;
    font-size: var(--t-sm);
  }
  .foot {
    position: sticky;
    bottom: 0;
    margin-top: auto;
    display: grid;
    gap: var(--s3);
    padding: var(--s4) 0 var(--s5);
    background: var(--body);
  }
  .pair {
    display: flex;
    gap: var(--s2);
  }
  .pair .btn-go {
    flex: 1;
  }
  .pair .btn-line {
    width: 56px;
    padding: 0;
  }
  @media (max-width: 719.98px) {
    .split {
      grid-template: minmax(0, 1fr) auto / minmax(0, 1fr);
    }
    .intro {
      padding: var(--s4) var(--gutter);
      gap: var(--s3);
    }
    .art {
      width: min(66%, 24vh * 1.4);
    }
    .tray {
      grid-template-columns: repeat(2, minmax(0, 1fr));
      gap: var(--s4) var(--s3);
      padding: var(--s4);
    }
    .tools .icon-btn {
      width: 34px;
    }
    aside {
      max-height: 60vh;
      padding: var(--s4) var(--gutter) 0;
      gap: var(--s3);
      box-shadow: 0 -1px 0 var(--line);
    }
    .has aside > :global(:not(.foot)) {
      display: none;
    }
    .foot {
      padding: var(--s3) 0 var(--s4);
      gap: var(--s2);
    }
  }
</style>
