<script lang="ts">
  import Icon from '../components/Icon.svelte';
  import Segments from '../components/Segments.svelte';
  import { themeCopy } from '../lib/copy';
  import { size, sizeCopy, type TextSize } from '../lib/size.svelte';
  import { app } from '../lib/store.svelte';
  import type { Theme } from '../lib/types';
  import Check from './Check.svelte';

  const theme = {
    get value() {
      return app.settings.theme;
    },
    set value(theme: Theme) {
      app.settings.theme = theme;
      void app.run(app.api.saveSettings($state.snapshot(app.settings)));
    },
  };
</script>

<div class="page scroll">
  <h1>設定</h1>

  <section class="card">
    <div class="row">
      <Icon name="print" size={26} />
      <span class="grow"><strong>{app.printer?.name ?? '還沒選擇印表機'}</strong><small class="num">{app.printer?.ip ?? ''}</small></span>
      <button class="btn btn-line" onclick={() => app.choose()}>{app.printer ? '換一台' : '選擇'}</button>
    </div>
    {#if app.printer}
      <details>
        <summary>詳細資料</summary>
        <dl>
          {#if app.printer.serial}<div><dt>序號</dt><dd class="num selectable">{app.printer.serial}</dd></div>{/if}
          {#if app.printer.mac}<div><dt>MAC 位址</dt><dd class="num selectable">{app.printer.mac}</dd></div>{/if}
          {#if app.status?.firmware}<div><dt>韌體版本</dt><dd class="num">{app.status.firmware}</dd></div>{/if}
        </dl>
      </details>
    {/if}
  </section>

  <Check />

  <section class="card">
    {#if app.android}
      <div class="row">
        <Icon name="file" size={26} />
        <span class="grow"><strong>從其他 App 列印</strong><small>{app.printService === true ? '已開啟' : '在 Word、相簿直接列印'}</small></span>
        {#if app.printService !== true}
          <button class="btn btn-go" onclick={() => app.run(app.api.openPrintServiceSettings())}>{app.printService === false ? '開啟' : '檢查'}</button>
        {/if}
      </div>
    {/if}
    <div class="theme">
      <Segments label="文字大小" options={Object.entries(sizeCopy).map(([value, title]) => ({ value: value as TextSize, title }))} bind:value={() => size.value, (v) => size.set(v)} />
    </div>
    <div class="theme">
      <Segments label="外觀" options={Object.entries(themeCopy).map(([value, title]) => ({ value: value as Theme, title }))} bind:value={theme.value} />
    </div>
  </section>

  <details class="about">
    <summary>SwiftPrint {app.info.version}</summary>
    <p class="small muted">自由軟體，GPL-3.0-or-later。列印編碼改寫自 brlaser（Peter De Wachter）。與 Brother Industries 沒有關係。</p>
  </details>
</div>

<style>
  .page {
    height: 100%;
    padding: var(--s5) max(var(--gutter), calc((100% - 640px) / 2)) var(--s6);
  }
  .page > :global(* + *) {
    margin-top: var(--s4);
  }
  h1 {
    font-size: var(--t-2xl);
  }
  .page :global(.card) {
    padding: var(--s1) var(--s4);
    border: 1px solid var(--line);
    border-radius: 16px;
    background: var(--paper);
  }
  .page :global(.card > .row) {
    display: flex;
    align-items: center;
    gap: var(--s4);
    min-height: 68px;
    padding: var(--s2) 0;
  }
  .page :global(.card > .row + .row),
  .theme {
    border-top: 1px solid var(--line);
  }
  .theme:first-child {
    border: 0;
  }
  .page :global(.card > .row > svg) {
    flex: none;
    color: var(--go-text);
  }
  .page :global(.grow) {
    flex: 1;
    min-width: 0;
    display: grid;
    line-height: 1.4;
  }
  .page :global(.card > .row > .btn) {
    flex: none;
  }
  .page :global(small) {
    color: var(--ink-2);
    font-size: var(--t-sm);
  }
  .theme {
    padding: var(--s3) 0 var(--s4);
  }
  summary {
    min-height: var(--tap);
    display: flex;
    align-items: center;
    color: var(--ink-2);
    font-size: var(--t-sm);
    cursor: pointer;
  }
  summary::after {
    content: '';
    width: 7px;
    height: 7px;
    margin: -3px 0 0 8px;
    border: solid currentColor;
    border-width: 0 1.5px 1.5px 0;
    transform: rotate(45deg);
  }
  details[open] > summary::after {
    margin-top: 4px;
    transform: rotate(225deg);
  }
  .card details {
    border-top: 1px solid var(--line);
  }
  dl {
    padding-bottom: var(--s2);
  }
  dl > div {
    display: flex;
    justify-content: space-between;
    gap: var(--s4);
    padding: var(--s1) 0;
    font-size: var(--t-sm);
  }
  dt {
    color: var(--ink-2);
  }
  .about {
    text-align: center;
  }
  .about summary {
    justify-content: center;
  }
</style>
