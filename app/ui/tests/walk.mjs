// Walks every screen in the mock app and fails on errors, overflow and slow feedback.
// usage: node tests/walk.mjs [screenshot folder]   (Playwright comes from the machine)
import { spawnSync } from 'node:child_process';
import { createServer } from 'node:http';
import { mkdirSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { extname, join } from 'node:path';

const { chromium } = createRequire(import.meta.url)('playwright');
const shots = process.argv[2];
if (shots) mkdirSync(shots, { recursive: true });

const dist = mkdtempSync(join(tmpdir(), 'swiftprint-ui-'));
const built = spawnSync('npx', ['vite', 'build', '--outDir', dist, '--emptyOutDir', '--logLevel', 'warn'], { stdio: 'inherit' });
if (built.status) process.exit(1);
const types = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.svg': 'image/svg+xml' };
const server = createServer((req, res) => {
  const path = new URL(req.url, 'http://x').pathname;
  try {
    const body = readFileSync(join(dist, path === '/' ? 'index.html' : path));
    res.setHeader('content-type', types[extname(path)] ?? 'text/html');
    // The same policy as in the app.
    res.setHeader('content-security-policy', "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' blob: data:; base-uri 'none'");
    res.end(body);
  } catch {
    res.statusCode = 404;
    res.end();
  }
}).listen(0);
const base = `http://127.0.0.1:${server.address().port}/`;

const problems = [];
const browser = await chromium.launch();
const sizes = { pc: { width: 1080, height: 720 }, phone: { width: 390, height: 844 } };

async function open(size, query) {
  const context = await browser.newContext({ viewport: sizes[size], hasTouch: size === 'phone' });
  const page = await context.newPage();
  const where = `${size} ${query}`;
  page.on('pageerror', (e) => problems.push(`${where}: ${e.message}`));
  page.on('console', (m) => m.type() === 'error' && problems.push(`${where}: ${m.text()}`));
  await page.goto(`${base}?os=${size === 'phone' ? 'android' : 'windows'}&${query}`);
  await page.waitForSelector('main');
  return { page, where, close: () => context.close() };
}

async function look({ page, where }, name) {
  await page.waitForTimeout(260);
  const wide = await page.evaluate(() => {
    const out = [];
    if (document.documentElement.scrollWidth > innerWidth) out.push('page scrolls sideways');
    for (const el of document.querySelectorAll('button, h1, h2, strong, label, dd')) {
      const r = el.getBoundingClientRect();
      if (!r.width || el.closest('.sr-only, .tabs')) continue;
      if (r.right > innerWidth + 1 || r.left < -1) out.push(`outside: ${el.textContent.trim().slice(0, 30)}`);
      if (el.tagName === 'BUTTON' && el.scrollWidth > el.clientWidth + 1) out.push(`clipped: ${el.textContent.trim().slice(0, 30)}`);
    }
    if (/undefined|null|NaN|\[object/.test(document.body.innerText)) out.push('raw value in text');
    return out;
  });
  wide.forEach((w) => problems.push(`${where} ${name}: ${w}`));
  if (shots) await page.screenshot({ path: join(shots, `${name}.png`) });
}
const nav = (page, id) => page.click(`[data-nav=${id}]`);

async function tour(size, theme) {
  const tag = `${size}-${theme}`;
  const say = (query) => open(size, `theme=${theme}&speed=4&${query}`);
  const jobs = [];
  jobs.push((async () => {
    const a = await say('scenario=ready');
    await look(a, `${tag}-home`);
    await nav(a.page, 'print');
    await look(a, `${tag}-print-empty`);
    await a.page.click('[data-act=pick]');
    await look(a, `${tag}-print-opening`);
    await a.page.waitForSelector('.paper img');
    // Swipe to the next page.
    const track = await a.page.locator('.track').boundingBox();
    const y = track.y + track.height / 2;
    await a.page.mouse.move(track.x + track.width * 0.8, y);
    await a.page.mouse.down();
    for (const part of [0.7, 0.5, 0.3]) await a.page.mouse.move(track.x + track.width * part, y);
    await a.page.mouse.up();
    await a.page.waitForFunction(() => document.querySelector('[data-act=organize] .num').textContent.startsWith('2 /'));
    await a.page.waitForFunction(() => document.querySelectorAll('.slide .paper img').length >= 2);
    if ((await a.page.locator('.slide').count()) > 5) problems.push(`${size}: too many pages exist at once`);
    // Take pages out of this print, and bring them back.
    await a.page.click('[data-act=organize]');
    await a.page.click('[aria-label="第 2 頁"]');
    await a.page.click('[aria-label="第 5 頁"]', { modifiers: ['Shift'] });
    await a.page.waitForTimeout(500);
    await look(a, `${tag}-organize`);
    await a.page.click('[data-act=remove-pages]');
    await a.page.click('[data-act=organize-done]');
    await a.page.waitForFunction(() => document.querySelector('[data-act=organize] .num').textContent.endsWith('/ 8'));
    const says = (await a.page.textContent('[data-act=start-print] >> visible=true')).trim();
    if (!says.startsWith('列印 8 頁')) problems.push(`${size}: removed pages would be printed: ${says}`);
    await a.page.click('[data-act=organize]');
    await a.page.click('[data-act=export-pages]');
    await a.page.waitForSelector('text=/_PrinterModify\\.pdf/');
    await look(a, `${tag}-organize-exported`);
    await a.page.click('[data-act=restore-pages]');
    await a.page.click('[data-act=organize-done]');
    await a.page.waitForFunction(() => document.querySelector('[data-act=organize] .num').textContent.endsWith('/ 12'));
    await look(a, `${tag}-print-ready`);
    if (size === 'phone') {
      await a.page.click('[data-chip=pages]');
      await look(a, `${tag}-print-sheet`);
      await a.page.click('[data-act=sheet-done]');
      if (await a.page.isVisible('[data-sheet]')) problems.push('phone: the sheet stays');
    }
    await a.page.click('[data-act=start-print]:visible');
    await a.page.waitForSelector('.pct');
    await nav(a.page, 'home');
    await look(a, `${tag}-home-printing`);
    await nav(a.page, 'settings');
    await look(a, `${tag}-settings`);
    // The largest letters must fit everywhere.
    await a.page.click('text=特大');
    for (const id of ['settings', 'home', 'print', 'copy', 'scan', 'settings']) {
      await nav(a.page, id);
      await a.page.waitForTimeout(350);
      await look(a, `${tag}-huge-${id}`);
    }
    await a.page.click('text=標準 >> nth=0');
    await a.page.click('[data-act=export-report]');
    await a.page.waitForTimeout(500);
    await look(a, `${tag}-settings-exporting`);
    await a.page.waitForSelector('[data-act=open-report]');
    await look(a, `${tag}-settings-exported`);
    if (size === 'phone' && !(await a.page.isVisible('text=從其他 App 列印'))) problems.push('phone: no way to the print service');
    if (size === 'pc' && (await a.page.isVisible('text=從其他 App 列印'))) problems.push('pc: shows the Android print service');
    await a.page.click('[data-act=start-check]');
    await a.page.waitForFunction(() => document.querySelector('#checks strong').textContent.includes('一切正常'));
    await look(a, `${tag}-check-ok`);
    await a.close();
  })());
  jobs.push((async () => {
    const a = await say('scenario=ready');
    await nav(a.page, 'scan');
    await look(a, `${tag}-scan-empty`);
    await a.page.click('[data-act=start-scan] >> visible=true');
    await a.page.waitForSelector('.pct');
    await look(a, `${tag}-scan-running`);
    await a.page.waitForSelector('.page img');
    await a.page.click('[data-act=start-scan] >> visible=true');
    await a.page.waitForFunction(() => document.querySelectorAll('.page img').length === 2);
    await a.page.click('[aria-label=順時針旋轉]');
    await a.page.waitForTimeout(300);
    await look(a, `${tag}-scan-pages`);
    await a.page.click('[data-act=clear-pages] >> visible=true');
    await a.page.waitForSelector('[data-act=save-clear]');
    await look(a, `${tag}-scan-clear`);
    await a.page.keyboard.press('Escape');
    await a.page.waitForTimeout(500);
    await a.page.click('[data-act=save-scan] >> visible=true');
    await a.page.waitForSelector('.notice');
    await look(a, `${tag}-scan-saved`);
    await a.close();
  })());
  jobs.push((async () => {
    const a = await say('scenario=deepSleep');
    await look(a, `${tag}-home-sleep`);
    await nav(a.page, 'copy');
    await look(a, `${tag}-copy`);
    await a.page.click('[data-act=start-copy] >> visible=true');
    await a.page.waitForTimeout(700);
    await look(a, `${tag}-copy-waking`);
    await a.close();
  })());
  jobs.push((async () => {
    const a = await say('scenario=offline');
    await a.page.waitForTimeout(200);
    await look(a, `${tag}-home-offline`);
    await a.page.click('text=找出原因');
    await a.page.waitForFunction(() => document.querySelector('#checks strong')?.textContent.includes('個問題'));
    await look(a, `${tag}-check-bad`);
    await nav(a.page, 'copy');
    await a.page.click('[data-act=start-copy] >> visible=true');
    await a.page.waitForSelector('.mark.no');
    await look(a, `${tag}-job-failed`);
    await a.close();
  })());
  jobs.push((async () => {
    const a = await say('scenario=firstRun');
    await look(a, `${tag}-choose-searching`);
    await a.page.waitForSelector('ul button >> nth=1');
    await look(a, `${tag}-choose-found`);
    await a.page.click('ul button');
    await a.page.waitForSelector('[data-act=print]');
    await a.close();
    const b = await say('scenario=noPrinter');
    await b.page.waitForSelector('.why');
    await look(b, `${tag}-choose-none`);
    await b.close();
  })());
  jobs.push((async () => {
    for (const s of ['noPaper', 'jam', 'coverOpen', 'lowToner']) {
      const a = await say(`scenario=${s}`);
      await a.page.waitForTimeout(200);
      await look(a, `${tag}-home-${s}`);
      await a.close();
    }
    const a = await say('scenario=ready&pick=年報（密碼保護）.docx');
    await nav(a.page, 'print');
    await a.page.click('[data-act=pick]');
    await a.page.waitForSelector('[role=alert]');
    await look(a, `${tag}-print-failed`);
    await a.close();
    // Without any printer the documents still work.
    for (const scenario of ['offline', 'noPrinter']) {
      const d = await say(`scenario=${scenario}`);
      if (await d.page.isVisible('[data-act=without-printer]')) await d.page.click('[data-act=without-printer]');
      else await nav(d.page, 'print');
      await d.page.click('[data-act=pick]');
      await d.page.waitForSelector('.paper img');
      await d.page.click('[data-act=save-pdf]');
      await d.page.waitForSelector('text=/_PrinterModify\\.pdf/');
      await look(d, `${tag}-print-without-${scenario}`);
      await d.close();
    }
    const c = await say('scenario=ready&pick=合約（密碼）.pdf');
    await nav(c.page, 'print');
    await c.page.click('[data-act=pick]');
    await c.page.fill('[aria-label="PDF 密碼"]', 'wrong');
    await look(c, `${tag}-print-locked`);
    await c.page.click('[data-act=unlock] >> visible=true');
    await c.page.waitForSelector('dialog [role=alert]');
    await look(c, `${tag}-print-wrong`);
    await c.page.fill('[aria-label="PDF 密碼"]', '1234');
    await c.page.press('[aria-label="PDF 密碼"]', 'Enter');
    await c.page.waitForSelector('.paper img');
    if (!(await c.page.isVisible('text=存成無密碼'))) problems.push(`${size}: no way to save without the password`);
    await c.page.click('[data-act=save-pdf]');
    await c.page.waitForSelector('text=/_PrinterModify\\.pdf/');
    if (await c.page.isVisible('dialog')) problems.push(`${size}: the password window stays`);
    // More paper than the tray holds: portions.
    if (size === 'phone') await c.page.click('[data-chip=copies]');
    const panel = size === 'phone' ? '[data-sheet]' : 'aside';
    for (let i = 0; i < 9; i++) await c.page.click(`${panel} [aria-label="增加份數"]`);
    if (size === 'phone') await c.page.click('[data-act=sheet-done]');
    await c.page.click('[data-act=start-print] >> visible=true');
    await c.page.waitForSelector('[data-act=portions]');
    await look(c, `${tag}-print-large`);
    await c.page.click('[data-act=portions]');
    await c.page.waitForSelector('[data-act=next-portion] >> visible=true');
    await look(c, `${tag}-print-portion`);
    await c.page.click('[data-act=clear-docs]');
    await c.page.waitForSelector('[data-act=pick]');
    if (await c.page.isVisible('[data-act=next-portion]')) problems.push(`${size}: portions left after clearing`);
    await nav(c.page, 'scan');
    if (size === 'phone') await c.page.click('[data-chip=dpi]');
    await c.page.click(`${panel} .pick label:has(input[value="600"])`);
    await look(c, `${tag}-scan-600`);
    if (!(await c.page.isChecked(`${panel} .pick input[value="600"]`))) problems.push(`${size}: the resolution was not taken`);
    if (size === 'phone') {
      await c.page.click('[data-act=sheet-done]');
      if (!(await c.page.isVisible('text=600 dpi'))) problems.push('phone: the chip does not say the resolution');
    }
    await c.close();
    if (size === 'pc') {
      const b = await say('scenario=driverMissing');
      await nav(b.page, 'setup');
      await look(b, `${tag}-setup`);
      await b.page.click('[data-act=start-setup]');
      await b.page.waitForSelector('.need');
      await look(b, `${tag}-setup-driver`);
      await b.page.click('text=我已經有檔案');
      await b.page.waitForFunction(() => document.querySelector('h1').textContent.includes('裝好了'));
      await look(b, `${tag}-setup-done`);
      await b.close();
    }
  })());
  await Promise.all(jobs);
}

/** Android's back: home first, then out of the app. */
async function backButton() {
  const a = await open('phone', 'scenario=ready&speed=20');
  const { page } = a;
  const screen = () => page.evaluate(() => document.querySelector('[aria-current=page]').dataset.nav);
  const depth = () => page.evaluate(() => (history.state?.away ? 1 : 0));
  await page.waitForSelector('[data-act=print]');
  if (await depth()) problems.push('back: an entry exists at home');
  for (const path of [['print'], ['scan', 'copy', 'settings']]) {
    for (const id of path) await nav(page, id);
    if ((await depth()) !== 1) problems.push(`back: no entry on ${path}`);
    await page.evaluate(() => history.back());
    await page.waitForTimeout(120);
    if ((await screen()) !== 'home' || (await depth())) problems.push(`back: from ${path} to ${await screen()}`);
  }
  await nav(page, 'scan');
  await nav(page, 'home');
  await page.waitForTimeout(120);
  if (await depth()) problems.push('back: entry left behind after going home by hand');
  await a.close();
}

/** Click to first visible change, long tasks, and memory after a lot of use. */
async function measure() {
  const a = await open('pc', 'scenario=ready&speed=20&pick=計畫.pdf');
  const { page } = a;
  const cdp = await page.context().newCDPSession(page);
  await page.waitForSelector('[data-act=print]');
  await page.evaluate(() => {
    window.long = 0;
    new PerformanceObserver((l) => l.getEntries().forEach((e) => (window.long = Math.max(window.long, e.duration)))).observe({ entryTypes: ['longtask'] });
  });
  const feedback = [];
  for (const id of ['print', 'copy', 'scan', 'setup', 'settings', 'home']) {
    feedback.push(
      await page.evaluate(
        (id) =>
          new Promise((done) => {
            const t = performance.now();
            document.querySelector(`[data-nav=${id}]`).click();
            requestAnimationFrame(() => setTimeout(() => done(performance.now() - t)));
          }),
        id,
      ),
    );
  }
  const heap = async () => {
    await cdp.send('HeapProfiler.collectGarbage');
    return (await cdp.send('Runtime.getHeapUsage')).usedSize / 1e6;
  };
  const cycle = async (n) => {
    for (let i = 0; i < n; i++) {
      for (const id of ['print', 'scan', 'copy', 'settings', 'home']) await page.evaluate((id) => document.querySelector(`[data-nav=${id}]`).click(), id);
      await page.evaluate(() => new Promise((r) => requestAnimationFrame(r)));
    }
  };
  await nav(page, 'print');
  await page.click('[data-act=pick]');
  await page.waitForSelector('.paper img');
  await cycle(20);
  const before = await heap();
  await cycle(200);
  const after = await heap();
  const long = await page.evaluate(() => window.long);
  const worst = Math.max(...feedback);
  console.log(`feedback worst ${worst.toFixed(0)} ms, longest task ${long.toFixed(0)} ms, heap ${before.toFixed(1)} -> ${after.toFixed(1)} MB after 1000 screen changes`);
  if (worst > 100) problems.push(`feedback took ${worst} ms`);
  if (after - before > 1.5) problems.push(`heap grew by ${(after - before).toFixed(1)} MB`);
  await a.close();
}

await Promise.all([tour('pc', 'light'), tour('phone', 'light')]);
await Promise.all([tour('pc', 'dark'), tour('phone', 'dark')]);
await Promise.all([measure(), backButton()]);
await browser.close();
server.close();
rmSync(dist, { recursive: true });
if (problems.length) {
  console.log([...new Set(problems)].join('\n'));
  process.exit(1);
}
console.log('all screens fine');
