<script lang="ts">
  import { onMount } from 'svelte';
  import Icon, { type IconName } from './components/Icon.svelte';
  import JobStrip from './components/JobStrip.svelte';
  import Notice from './components/Notice.svelte';
  import { app, type Screen } from './lib/store.svelte';
  import { ticker, watchVisibility } from './lib/visibility.svelte';
  import Choose from './screens/Choose.svelte';
  import Copy from './screens/Copy.svelte';
  import Home from './screens/Home.svelte';
  import Print from './screens/Print.svelte';
  import Scan from './screens/Scan.svelte';
  import Settings from './screens/Settings.svelte';
  import Setup from './screens/Setup.svelte';

  const items: { id: Screen; name: string; icon: IconName }[] = $derived([
    { id: 'home', name: '首頁', icon: 'home' },
    { id: 'print', name: '列印', icon: 'print' },
    { id: 'copy', name: '影印', icon: 'copy' },
    { id: 'scan', name: '掃描', icon: 'scan' },
    ...(app.info.canSetup ? [{ id: 'setup', name: '安裝', icon: 'setup' } as const] : []),
    { id: 'settings', name: '設定', icon: 'settings' },
  ]);

  let failed = $state('');
  ticker();

  const away = $derived(app.started && (app.screen !== 'home' || (app.choosing && !!app.printer)));
  $effect(() => {
    if (away && !history.state?.away) history.pushState({ away: true }, '');
    else if (!away && history.state?.away) history.back();
  });

  $effect(() => {
    const dark = window.matchMedia('(prefers-color-scheme: dark)');
    const apply = () => {
      const theme = app.settings.theme;
      document.documentElement.dataset.theme = theme === 'system' ? (dark.matches ? 'dark' : 'light') : theme;
    };
    apply();
    dark.addEventListener('change', apply);
    return () => dark.removeEventListener('change', apply);
  });

  onMount(() => {
    watchVisibility();
    app.start().then(
      // Not after a frame: some browsers draw none until the window is shown, which this asks for.
      () => void app.api.ready().catch(() => {}),
      (e) => (failed = String(e?.message ?? e)),
    );
    // Back leads to the home screen first and leaves the app from there. One history entry stands
    // for "not at home", so that at home there is none and the system closes the app.
    const back = () => {
      if (app.choosing && app.printer) app.choosing = false;
      if (app.screen !== 'home') app.go('home');
    };
    window.addEventListener('popstate', back);
    return () => window.removeEventListener('popstate', back);
  });
</script>

<div class="frame" style:height={app.held ? `${app.held}px` : undefined}>
  {#if app.started}
    <nav aria-label="主要功能" style:--n={items.length}>
      <span class="pill" aria-hidden="true" style:transform="translateX({Math.max(0, items.findIndex((i) => i.id === app.screen)) * 100}%)"></span>
      {#each items as item (item.id)}
        <button class={{ on: app.screen === item.id && !app.choosing }} aria-current={app.screen === item.id ? 'page' : undefined} data-nav={item.id} onclick={() => app.go(item.id)}>
          <Icon name={item.icon} /><span>{item.name}</span>
        </button>
      {/each}
    </nav>
    <main>
      {#if app.choosing}
        <Choose />
      {:else if app.screen === 'home'}
        <Home />
      {:else if app.screen === 'print'}
        <Print />
      {:else if app.screen === 'copy'}
        <Copy />
      {:else if app.screen === 'scan'}
        <Scan />
      {:else if app.screen === 'setup'}
        <Setup />
      {:else}
        <Settings />
      {/if}
    </main>
    <!-- Screens with a start key have it next to that key, so that the key never moves. -->
    {#if app.choosing || !(app.screen === 'copy' || app.screen === 'scan' || (app.screen === 'print' && app.docs.length))}<JobStrip />{/if}
    <Notice />
    {#if app.dragging}
      <div class="drop fade"><div><Icon name="file" size={48} /><strong>放開就能預覽列印</strong><span>PDF、圖片、Word、PowerPoint、Excel</span></div></div>
    {/if}
  {:else if failed}
    <main class="failed"><h1>程式沒有正常啟動</h1><p>請關閉後重新開啟。若一直發生，請重新安裝。</p><p class="small muted selectable">{failed}</p></main>
  {/if}
</div>

<style>
  .frame {
    height: 100%;
    display: grid;
    grid-template: minmax(0, 1fr) auto / var(--rail) minmax(0, 1fr);
    background: var(--ground);
  }
  nav {
    grid-row: 1 / 3;
    display: flex;
    flex-direction: column;
    gap: var(--s1);
    margin: var(--s3) 0 var(--s3) var(--s3);
    padding: var(--s2);
    border-radius: 24px;
    background: var(--paper);
    box-shadow: var(--shadow-card);
    color: var(--ink-2);
  }
  nav button {
    display: grid;
    justify-items: center;
    align-content: center;
    gap: 5px;
    min-height: 64px;
    border-radius: 18px;
    font-size: var(--t-sm);
    line-height: 1.2;
  }
  nav button:active {
    transform: scale(0.96);
  }
  nav button.on {
    background: var(--go-soft);
    color: var(--go-text);
    font-weight: 700;
  }
  nav button.on :global(path) {
    fill: currentColor;
    fill-opacity: 0.16;
    stroke-width: 2.1;
  }
  nav button:last-child {
    margin-top: auto;
  }
  @media (hover: hover) {
    nav button:hover {
      color: var(--ink);
    }
  }
  nav button.on :global(svg) {
    animation: hop 320ms var(--spring);
  }
  @keyframes hop {
    from {
      transform: scale(0.78);
    }
  }
  .pill {
    display: none;
  }
  main {
    min-height: 0;
    min-width: 0;
    position: relative;
  }
  main > :global(*) {
    animation: arrive 240ms var(--ease);
  }
  .failed {
    grid-column: 1 / 3;
    display: grid;
    place-content: center;
    gap: var(--s2);
    padding: var(--s5);
    text-align: center;
  }
  .drop {
    position: fixed;
    inset: 0;
    z-index: 30;
    display: grid;
    padding: var(--s5);
    background: rgb(10 14 14 / 62%);
    color: #fff;
  }
  .drop div {
    display: grid;
    place-content: center;
    justify-items: center;
    gap: var(--s2);
    border: 2px dashed rgb(255 255 255 / 60%);
    border-radius: var(--r-lg);
  }
  .drop strong {
    font-size: var(--t-xl);
  }
  @media (max-width: 719.98px) {
    .frame {
      grid-template: minmax(0, 1fr) auto auto / minmax(0, 1fr);
      padding-top: var(--safe-t);
    }
    main {
      order: 1;
    }
    nav {
      order: 3;
      grid-row: auto;
      flex-direction: row;
      gap: 0;
      position: relative;
      margin: 10px 12px calc(10px + var(--safe-b));
      padding: 5px;
      border-radius: 27px;
      box-shadow: var(--shadow-float);
    }
    .pill {
      display: block;
      position: absolute;
      left: 5px;
      top: 5px;
      width: calc((100% - 10px) / var(--n));
      height: 56px;
      border-radius: 22px;
      background: var(--go-soft);
      transition: transform 300ms var(--ease);
    }
    nav button.on {
      background: none;
    }
    nav button {
      position: relative;
      flex: 1 1 0;
      min-height: 56px;
      min-width: 0;
      gap: 3px;
      font-size: var(--t-xs);
    }
    nav button:last-child {
      margin-top: 0;
    }
  }
</style>
