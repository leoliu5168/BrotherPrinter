<script lang="ts">
  import Icon from '../components/Icon.svelte';
  import Segments from '../components/Segments.svelte';
  import { themeCopy } from '../lib/copy';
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

  <section>
    <h2>印表機</h2>
    <div class="printer">
      <Icon name="print" size={28} />
      <span><strong>{app.printer?.name ?? '還沒選擇'}</strong><small class="num">{app.printer?.ip ?? ''}</small></span>
      <button class="btn btn-line" onclick={() => app.choose()}>換一台</button>
    </div>
    <dl>
      {#if app.printer?.serial}<div><dt>序號</dt><dd class="num selectable">{app.printer.serial}</dd></div>{/if}
      {#if app.printer?.mac}<div><dt>MAC 位址</dt><dd class="num selectable">{app.printer.mac}</dd></div>{/if}
      {#if app.status?.firmware}<div><dt>韌體版本</dt><dd class="num">{app.status.firmware}</dd></div>{/if}
    </dl>
  </section>

  {#if app.android}
    <section>
      <h2>從其他 App 列印</h2>
      {#if app.printService === true}
        <p>已開啟。在 Word、PowerPoint、相簿或瀏覽器按「列印」，選擇「{app.printer?.name ?? '你的印表機'}」就能印。</p>
      {:else}
        <p>開啟後，在 Word、PowerPoint、相簿或瀏覽器按「列印」就能選到這台印表機，版面和原本的 App 完全一樣。</p>
        <button class="btn btn-go service" onclick={() => app.run(app.api.openPrintServiceSettings())}>{app.printService === false ? '到系統設定開啟 SwiftPrint' : '檢查系統的列印設定'}</button>
      {/if}
    </section>
  {/if}

  <Check />

  <section>
    <h2>外觀</h2>
    <Segments label="顏色" options={Object.entries(themeCopy).map(([value, title]) => ({ value: value as Theme, title }))} bind:value={theme.value} />
  </section>

  <section>
    <h2>關於</h2>
    <p>SwiftPrint 印表助手 <span class="num">{app.info.version}</span></p>
    <p class="small muted">
      自由軟體，以 GPL-3.0-or-later 授權。列印編碼改寫自 brlaser（Peter De Wachter）。與 Brother Industries 沒有關係，Brother 是該公司的商標。
    </p>
  </section>
</div>

<style>
  .page {
    height: 100%;
    padding: var(--s6) max(var(--gutter), calc((100% - 720px) / 2));
  }
  h1 {
    font-size: var(--t-2xl);
  }
  section {
    padding: var(--s5) 0;
    border-bottom: 1px solid var(--line);
  }
  section:last-child {
    border: 0;
  }
  h2 {
    font-size: var(--t-lg);
    margin-bottom: var(--s3);
  }
  .printer {
    display: flex;
    align-items: center;
    gap: var(--s4);
    margin-bottom: var(--s2);
  }
  .printer span {
    flex: 1;
    min-width: 0;
    display: grid;
  }
  .service {
    margin-top: var(--s3);
  }
  small {
    color: var(--ink-2);
  }
  dl > div {
    display: flex;
    justify-content: space-between;
    gap: var(--s4);
    padding: var(--s2) 0;
  }
  dt {
    color: var(--ink-2);
  }
</style>
