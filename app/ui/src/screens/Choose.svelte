<!-- First run, and "switch printer". The search starts by itself. -->
<script lang="ts">
  import Icon from '../components/Icon.svelte';
  import Machine from '../components/Machine.svelte';
  import { errorCopy, toAppError } from '../lib/copy';
  import { app } from '../lib/store.svelte';
  import type { AppError } from '../lib/types';

  let ip = $state('');
  let probing = $state(false);
  let error = $state<AppError | null>(null);
  const empty = $derived(!app.searching && app.printers.length === 0);
  const place = $derived(app.android ? '這支手機' : '這台電腦');

  async function probe(e: SubmitEvent) {
    e.preventDefault();
    const address = ip.normalize('NFKC').trim().replace(/[。，,]/g, '.');
    if (!/^\d{1,3}(\.\d{1,3}){3}$/.test(address)) {
      error = { code: 'unreachable', detail: '' };
      return;
    }
    probing = true;
    error = null;
    try {
      await app.use(await app.api.probePrinter(address));
    } catch (e) {
      error = toAppError(e);
    }
    probing = false;
  }
</script>

<div class="choose scroll">
  <div class="art">
    <Machine activity={app.searching ? 'searching' : empty ? 'offline' : 'idle'} label="印表機插圖" />
  </div>
  <div class="body">
    <h1>
      {#if app.printers.length}選擇你的印表機{:else if app.searching}正在找印表機{:else}還沒找到印表機{/if}
    </h1>
    <div class={['track', { idle: !app.searching }]}><i style:transform="scaleX({app.searchProgress})"></i></div>

    {#if app.printers.length}
      <ul>
        {#each app.printers as p (p.id)}
          <li class="rise">
            <button onclick={() => app.use(p)}>
              <Icon name="print" size={28} />
              <span><strong>{p.name}</strong><small class="num">{p.ip}{p.canScan ? '　可列印、影印、掃描' : '　可列印'}</small></span>
              <Icon name="right" />
            </button>
          </li>
        {/each}
      </ul>
    {:else if app.searching}
      <p class="muted">會自動找出和{place}在同一個網路的 Brother 印表機，大約 4 秒。</p>
    {:else}
      <ol class="why">
        <li><strong>先確認印表機開著</strong>，面板上的 WiFi 燈要亮綠色。</li>
        <li><strong>DCP-1610W 只能連 2.4 GHz 的 Wi-Fi。</strong>{place}要連到同一台路由器，用 5 GHz 也可以。</li>
        <li><strong>不要用訪客 Wi-Fi</strong>，它會把裝置互相隔開。</li>
      </ol>
    {/if}

    <div class="again">
      <button class="btn {empty ? 'btn-go' : 'btn-line'}" disabled={app.searching} onclick={() => app.search()}><Icon name="search" size={20} />{app.searching ? '搜尋中' : '再找一次'}</button>
      {#if app.printer}<button class="btn btn-quiet" onclick={() => (app.choosing = false)}>不換了</button>
      {:else}<button class="btn btn-quiet" data-act="without-printer" onclick={() => app.go('print')}>先不連印表機，只整理 PDF</button>{/if}
    </div>

    <details open={empty}>
      <summary>知道印表機的 IP 位址？</summary>
      <form onsubmit={probe}>
        <input class="input num" inputmode="decimal" placeholder="例如 192.168.1.23" aria-label="印表機的 IP 位址" autocomplete="off" bind:value={ip} />
        <button class="btn btn-go" disabled={probing || !ip.trim()}>{probing ? '連線中' : '連線'}</button>
      </form>
      {#if error}
        <p class="small err" role="alert">{error.detail || error.code !== 'unreachable' ? errorCopy[error.code].title + '。' + errorCopy[error.code].hint : 'IP 位址是四組數字，中間用點隔開。'}</p>
      {:else}
        <p class="small muted">在印表機上按「功能 Menu」，依序選 Network → WLAN → TCP/IP → IP Address 就看得到。</p>
      {/if}
    </details>
  </div>
</div>

<style>
  .choose {
    height: 100%;
    display: grid;
    grid-template-columns: minmax(0, 1fr) minmax(360px, 460px);
  }
  .art {
    display: grid;
    place-items: center;
    padding: var(--s6);
    background: var(--ground);
  }
  .art :global(svg) {
    max-width: 440px;
  }
  .body {
    align-self: center;
    padding: var(--s6) var(--gutter);
    display: grid;
    gap: var(--s4);
  }
  h1 {
    font-size: var(--t-2xl);
  }
  .track {
    height: 4px;
    border-radius: 2px;
    background: var(--line);
    overflow: hidden;
    transition: opacity var(--slow) linear;
  }
  .track.idle {
    opacity: 0;
  }
  .track i {
    display: block;
    height: 100%;
    background: var(--go);
    transform-origin: left;
    transition: transform 240ms linear;
  }
  ul {
    display: grid;
    gap: var(--s2);
  }
  ul button {
    display: flex;
    align-items: center;
    gap: var(--s4);
    width: 100%;
    min-height: 72px;
    padding: var(--s3) var(--s4);
    border-radius: 12px;
    background: var(--paper);
    box-shadow: inset 0 0 0 1px var(--line-strong);
    transition: transform var(--mid) var(--ease);
  }
  ul button:active {
    transform: scale(0.985);
    background: var(--go-soft);
  }
  ul span {
    flex: 1;
    min-width: 0;
    display: grid;
  }
  small {
    color: var(--ink-2);
    font-size: var(--t-sm);
  }
  .why {
    display: grid;
    gap: var(--s3);
    counter-reset: n;
  }
  .why li {
    position: relative;
    padding-left: 36px;
    counter-increment: n;
  }
  .why li::before {
    content: counter(n);
    position: absolute;
    left: 0;
    top: 1px;
    width: 24px;
    height: 24px;
    border-radius: 50%;
    background: var(--go-soft);
    color: var(--go-text);
    font-size: var(--t-sm);
    font-weight: 700;
    text-align: center;
    line-height: 24px;
  }
  .again {
    display: flex;
    gap: var(--s2);
  }
  details {
    border-top: 1px solid var(--line);
    padding-top: var(--s2);
  }
  summary {
    min-height: var(--tap);
    display: flex;
    align-items: center;
    cursor: pointer;
    font-weight: 600;
    color: var(--go-text);
  }
  form {
    display: flex;
    gap: var(--s2);
    margin-bottom: var(--s2);
  }
  .err {
    color: var(--red-text);
  }
  @media (max-width: 719.98px) {
    .choose {
      display: block;
    }
    .art {
      padding: var(--s5) var(--s6) var(--s4);
    }
    .art :global(svg) {
      max-width: 280px;
    }
    .body {
      padding: var(--s5) var(--gutter) var(--s6);
    }
  }
</style>
