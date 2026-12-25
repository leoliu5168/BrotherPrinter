// Walks every screen in the mock app and fails on errors, overflow and slow feedback.
// usage: node tests/walk.mjs [screenshot folder] [part]   (Playwright comes from the machine)
// Parts can run side by side: light, dark, many (phones), wide (windows). `speed` measures, so it wants the machine for
// itself. With DIST=folder an app that is already built is used.
import { spawnSync } from 'node:child_process';
import { createServer } from 'node:http';
import { mkdirSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { extname, join } from 'node:path';

const { chromium } = createRequire(import.meta.url)('playwright');
const shots = process.argv[2];
const part = process.argv[3];
if (shots) mkdirSync(shots, { recursive: true });

const dist = process.env.DIST ?? mkdtempSync(join(tmpdir(), 'swiftprint-ui-'));
const built = process.env.DIST ? {} : spawnSync('npx', ['vite', 'build', '--outDir', dist, '--emptyOutDir', '--logLevel', 'warn'], { stdio: 'inherit' });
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
const sizes = {
  pc: { width: 1080, height: 720 },
  // A smaller window, and the smallest one that can be made.
  window: { width: 760, height: 560 },
  // As narrow as it gets: laid out as on a phone.
  tiny: { width: 380, height: 560 },
  phone: { width: 390, height: 844 },
  small: { width: 360, height: 640 },
};
const mobile = (size) => size === 'phone' || size === 'small';
const narrow = (size) => sizes[size].width < 720;

async function open(size, query, letters = 'normal') {
  const context = await browser.newContext({ viewport: sizes[size], hasTouch: mobile(size) });
  await context.addInitScript((v) => localStorage.setItem('text-size', v), letters);
  // The mock is quick: what is not there by then does not come.
  context.setDefaultTimeout(10_000);
  const page = await context.newPage();
  const where = `${size} ${query}`;
  page.on('pageerror', (e) => problems.push(`${where}: ${e.message}`));
  page.on('console', (m) => m.type() === 'error' && problems.push(`${where}: ${m.text()}`));
  await page.goto(`${base}?os=${mobile(size) ? 'android' : 'windows'}&${query}`);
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
/** Everything that can be pressed is really there: nothing lies on top of it. */
async function free(a, name) {
  const covered = await a.page.evaluate(() => {
    const out = [];
    // What covers the whole screen on purpose is all there is.
    const root = document.querySelector('dialog[open]') ?? document.querySelector('.organize, [data-sheet]') ?? document;
    const label = (e) => String(e.getAttribute('aria-label') || e.textContent.trim() || e.getAttribute('class')).slice(0, 24);
    for (const el of root.querySelectorAll('button, input:not(.sr-only), select, summary')) {
      if (el.closest('.notice')) continue;
      const r = el.getBoundingClientRect();
      const [x, y] = [r.left + r.width / 2, r.top + r.height / 2];
      if (r.width < 1 || !el.checkVisibility({ checkVisibilityCSS: true, checkOpacity: true })) continue;
      // Scrolled out of its own list is not covered.
      let box = el.parentElement;
      let inside = true;
      for (; box; box = box.parentElement) {
        if (!/auto|scroll|hidden|clip/.test(getComputedStyle(box).overflow)) continue;
        const b = box.getBoundingClientRect();
        if (x < b.left || x > b.right || y < b.top || y > b.bottom) inside = false;
        // Out of reach unless it can be scrolled to.
        if (!inside && !/auto|scroll/.test(getComputedStyle(box).overflow)) out.push(`cut off: ${label(el)}`);
        if (!inside) break;
      }
      if (!inside) continue;
      const hit = document.elementFromPoint(x, y);
      if (hit && !hit.closest('.notice') && !el.contains(hit) && !hit.contains(el)) out.push(`covered: ${label(el)} by ${label(hit)} (${hit.getAttribute('class')})`);
      if (!hit) out.push(`off the screen: ${label(el)}`);
    }
    for (const el of root.querySelectorAll('label, .num, .btn, .name')) {
      const text = el.innerText?.trim();
      if (!text || !el.checkVisibility({ checkVisibilityCSS: true, checkOpacity: true })) continue;
      if (el.matches('label') && el.scrollWidth > el.clientWidth + 1) out.push(`does not fit: ${text}`);
      if (el.matches('.num') && /^\d+$/.test(text) && el.getBoundingClientRect().height > 1.9 * parseFloat(getComputedStyle(el).fontSize)) out.push(`number in two lines: ${text}`);
    }
    // The page in view lies whole between what is above and below it.
    const track = document.querySelector('.pages .track');
    if (track && root === document) {
      const t = track.getBoundingClientRect();
      const p = [...track.querySelectorAll('.paper')].map((e) => e.getBoundingClientRect()).find((r) => r.left >= t.left - 1 && r.right <= t.right + 1);
      const low = innerHeight < 700 || document.documentElement.dataset.size === 'huge';
      if (!track.checkVisibility()) {
        if (!low) out.push('no room for the page');
        const keys = document.querySelector('.pager');
        if (!document.querySelector('.strip.failed') && !keys.checkVisibility()) out.push('no way to organize');
      } else if (!p) out.push('no page in view');
      else {
        if (p.top < t.top - 1 || p.bottom > t.bottom + 1) out.push('the page is cut off');
        if (p.height < (innerHeight < 600 ? 90 : 110)) out.push(`the page is tiny: ${Math.round(p.height)} px`);
      }
    }
    return out;
  });
  covered.forEach((c) => problems.push(`${a.where} ${name}: ${c}`));
  await look(a, name);
}
/** Where the fixed parts of a screen are. */
const places = (page) =>
  page.evaluate(() =>
    ['.track', '.pager', '.dock', '.panel', 'header', '[data-nav=home]', '[data-act=organize]', '.btn-start']
      .map((s) => [s, [...document.querySelectorAll(s)].find((e) => e.checkVisibility())])
      .filter(([, e]) => e)
      .map(([s, e]) => (({ x, y, height }) => `${s} ${Math.round(x)},${Math.round(y)} ${Math.round(height)}`)(e.getBoundingClientRect())),
  );
/** The keys people press stay in place while cards come and go. */
const anchors = async (page) => (await places(page)).filter((p) => /^(\.btn-start|\[data-nav)/.test(p)).map((p) => p.replace(/ \d+,/, ' ')).join('|');
async function stays(a, name, before) {
  const after = await anchors(a.page);
  const y = (list) => list.match(/ \d+ /g).map(Number);
  // A pixel is rounding.
  if (y(after).some((v, i) => Math.abs(v - y(before)[i]) > 1)) problems.push(`${a.where} ${name}: keys moved ${before} -> ${after}`);
}
/** Leafs through and expects that only the page moves. */
async function leaf(a, name, n) {
  // Cards that come and go meanwhile are another matter.
  const card = () => a.page.evaluate(() => document.querySelector('.strip')?.className);
  const shown = await card();
  const before = await places(a.page);
  await a.page.focus('.track');
  for (let i = 0; i < n; i++) await a.page.keyboard.press('ArrowRight');
  await a.page.waitForTimeout(450);
  const after = await places(a.page);
  // The counter may grow with its digits, but not up or down.
  const still = (list) => list.filter((p) => !p.startsWith('[data-act=organize]')).join('|');
  if (shown === (await card()) && still(before) !== still(after)) problems.push(`${a.where} ${name}: moved ${before.filter((p, i) => p !== after[i])} -> ${after.filter((p, i) => p !== before[i])}`);
}

/** Long documents and whole books, in every window and with every size of letters. */
async function many(size, letters) {
  const tag = `many-${size}-${letters}`;
  const say = (query) => open(size, `speed=8&${query}`, letters);
  const start = (page, act) => page.click(`[data-act=${act}] >> visible=true`);
  const both = async (page) => {
    if (await page.isVisible('[data-chip=sides]')) await page.click('[data-chip=sides]');
    if (await page.isVisible('text=長邊翻')) problems.push(`${tag}: asks how to turn before both sides are chosen`);
    await page.click('label:has-text("雙面") >> visible=true');
    await page.waitForSelector('text=長邊翻 >> visible=true');
  };
  const shut = async (page) => {
    if (narrow(size)) await page.keyboard.press('Escape');
    await page.waitForTimeout(300);
  };

  const h = await say('scenario=ready');
  await h.page.waitForSelector('.act.print');
  await h.page.waitForTimeout(500);
  await free(h, `${tag}-home`);
  if (letters === 'normal') {
    const broken = await h.page.evaluate(() => [...document.querySelectorAll('.act .what')].filter((e) => e.getClientRects().length > 1 || e.offsetHeight > 1.9 * parseFloat(getComputedStyle(e).fontSize)).map((e) => e.textContent));
    const over = await h.page.evaluate(() => {
      const [m, t, head] = ['.machine', 'h1', 'header'].map((q) => document.querySelector(`.home ${q}`)?.getBoundingClientRect());
      return !!m?.height && (m.bottom > t.top + 1 || m.top < head.bottom - 1);
    });
    if (over) problems.push(`${tag}: the picture lies on the words`);
    if (broken.length) problems.push(`${tag}: in two lines on the home screen: ${broken}`);
  }
  {
    const wide = await h.page.evaluate(() => {
      const [keys, facts] = ['.actions', '.facts'].map((q) => document.querySelector(q).getBoundingClientRect());
      return keys.top < facts.bottom && keys.bottom > facts.top && keys.right > facts.left;
    });
    const off = await h.page.evaluate(() => {
      const [key, word] = ['.act.print', '.act.print strong'].map((q) => document.querySelector(q).getBoundingClientRect());
      return Math.abs(key.top + key.bottom - word.top - word.bottom) / 2;
    });
    if (off > 2) problems.push(`${tag}: the word for printing is ${off} px off the middle`);
    if (wide) problems.push(`${tag}: the keys lie on the cards beside them`);
  }
  await h.page.close();

  const p = await say('scenario=ready&pages=2000&pick=手冊.pdf');
  await nav(p.page, 'print');
  await p.page.click('[data-act=pick]');
  await p.page.waitForSelector('[data-act=organize]');
  await free(p, `${tag}-print`);
  await leaf(p, `${tag}-print`, 14);
  await p.page.click('[data-act=organize]');
  await p.page.waitForTimeout(300);
  await free(p, `${tag}-print-wall`);
  await p.page.click('[data-act=organize-done]');
  await p.page.close();

  const d = await say('scenario=ready&pages=5&pick=手冊.pdf');
  await nav(d.page, 'print');
  await d.page.click('[data-act=pick]');
  await d.page.waitForSelector('[data-act=organize]');
  await both(d.page);
  await free(d, `${tag}-sides`);
  await shut(d.page);
  const keys = await anchors(d.page);
  await start(d.page, 'start-print');
  await d.page.waitForSelector('.pct');
  await free(d, `${tag}-side-1`);
  await stays(d, `${tag}-side-1`, keys);
  await leaf(d, `${tag}-side-1`, 1);
  await d.page.waitForSelector('dialog [data-act=other-side]');
  await d.page.waitForTimeout(400);
  await free(d, `${tag}-put-back`);
  await d.page.click('dialog >> text=等一下');
  await d.page.waitForTimeout(300);
  await free(d, `${tag}-side-wait`);
  await stays(d, `${tag}-side-wait`, keys);
  await start(d.page, 'next-portion');
  await d.page.click('[data-act=other-side]');
  // The second side is given up half way: both sides are offered again.
  await d.page.waitForSelector('.pct');
  await d.page.click('.strip >> text=取消');
  await d.page.waitForSelector('[data-act=redo-portion] >> visible=true');
  await free(d, `${tag}-redo`);
  await stays(d, `${tag}-redo`, keys);
  await start(d.page, 'redo-portion');
  await d.page.click('dialog [data-act=other-side]');
  await d.page.waitForSelector('[data-act=start-print] >> visible=true');
  await d.page.close();

  // An identity card: two scans, one page, and never a word about putting paper back.
  const i = await say('scenario=ready');
  await nav(i.page, 'copy');
  await i.page.click('[data-act=copy-card]');
  await i.page.waitForTimeout(600);
  await free(i, `${tag}-card`);
  if (narrow(size)) await i.page.click('[data-chip=layout]');
  await i.page.waitForTimeout(300);
  await free(i, `${tag}-card-layout`);
  await shut(i.page);
  const ikeys = await anchors(i.page);
  await start(i.page, 'start-copy');
  await i.page.waitForSelector('dialog [data-act=copy-go]');
  await i.page.waitForTimeout(400);
  await free(i, `${tag}-card-turn`);
  if (!/翻到背面[^]*左右翻/.test(await i.page.innerText('dialog'))) problems.push(`${tag}: does not say how to turn the card`);
  await i.page.click('dialog [data-act=copy-go]');
  await i.page.waitForSelector('.pct');
  await free(i, `${tag}-card-2`);
  await stays(i, `${tag}-card-2`, ikeys);
  // Both sides are shown before anything is printed; one that is upside down is put right.
  await i.page.waitForSelector('dialog [data-act=turn-back]');
  await i.page.waitForFunction(() => document.querySelectorAll('dialog .card img').length === 2);
  await i.page.click('dialog [data-act=turn-back]');
  await i.page.waitForTimeout(400);
  const cut = await i.page.evaluate(() =>
    [...document.querySelectorAll('dialog .card')].some((c) => {
      const [a, b] = [c, c.querySelector('img')].map((e) => e.getBoundingClientRect());
      return b.left < a.left - 1 || b.top < a.top - 1 || b.right > a.right + 1 || b.bottom > a.bottom + 1 || b.height < 60;
    }),
  );
  if (cut) problems.push(`${tag}: a side of the card is not shown as a whole`);
  if ((await i.page.locator('dialog .card.turned').count()) !== 1) problems.push(`${tag}: the back is not turned`);
  await free(i, `${tag}-card-check`);
  await i.page.click('dialog [data-act=scan-back-again]');
  await i.page.waitForSelector('dialog >> text=左右翻面');
  await i.page.click('dialog [data-act=copy-go]');
  await i.page.waitForSelector('dialog [data-act=turn-back]');
  await i.page.click('dialog [data-act=copy-go]');
  await i.page.waitForSelector('[data-act=start-copy] >> visible=true');
  if (await i.page.isVisible('dialog')) problems.push(`${tag}: asks for paper after a card on one page`);
  // The other two ways, and back to paper.
  const pick = async (title) => {
    if (narrow(size)) await i.page.click('[data-chip=layout]');
    await i.page.click(`label:has-text("${title}") >> visible=true`);
    await shut(i.page);
  };
  await pick('只印一面');
  await start(i.page, 'start-copy');
  await i.page.waitForSelector('.pct');
  if (await i.page.isVisible('[data-act=copy-step]')) problems.push(`${tag}: one side of a card has steps`);
  await i.page.click('.strip .act');
  await pick('正反兩面');
  await start(i.page, 'start-copy');
  await i.page.click('dialog [data-act=copy-go]');
  await i.page.waitForSelector('dialog [data-act=turn-back]');
  await i.page.click('dialog [data-act=copy-go]');
  await i.page.waitForSelector('dialog >> text=不要翻面');
  await i.page.click('dialog [data-act=copy-go]');
  await i.page.waitForSelector('[data-act=start-copy] >> visible=true');
  await i.page.click('[data-act=copy-paper]');
  await i.page.waitForSelector('text=把原稿放上玻璃');
  await i.page.close();

  // What was stopped does not come out in place of the copy.
  const o = await open(size, 'speed=2&scenario=ready&pages=6&pick=舊檔.pdf', letters);
  const old = () => o.page.evaluate(() => /列印/.test(document.querySelector('.strip:not(.cancelled)')?.innerText ?? ''));
  await nav(o.page, 'print');
  await o.page.click('[data-act=pick]');
  await o.page.waitForSelector('[data-act=organize]');
  await both(o.page);
  await shut(o.page);
  await start(o.page, 'start-print');
  await o.page.waitForSelector('.pct');
  await start(o.page, 'stop-batch');
  await o.page.waitForFunction(() => !document.querySelector('.strip:not(.cancelled)'));
  await nav(o.page, 'copy');
  await start(o.page, 'start-copy');
  await o.page.waitForSelector('.strip:not(.cancelled)');
  if ((await old()) || (await o.page.isVisible('dialog'))) problems.push(`${tag}: a stopped print is still there when copying`);
  await o.page.click('.strip .act');
  await o.page.waitForTimeout(300);
  // The screen with the key that is pressed decides, back and forth, and nothing old goes on.
  const now = (word) =>
    o.page.waitForFunction((word) => {
      const card = document.querySelector('.strip:not(.cancelled, .done)');
      return card && new RegExp(`^\\s*(\\d+\\s*%\\s*)?${word}`).test(card.innerText) && !/後面還有/.test(card.innerText);
    }, word);
  const press = async (mode, word) => {
    await nav(o.page, mode);
    await start(o.page, `start-${mode}`);
    await now(word);
  };
  await o.page.evaluate(() => 0);
  await nav(o.page, 'print');
  await start(o.page, 'start-print');
  await now('列印');
  await nav(o.page, 'scan');
  await now('列印'); // looking around stops nothing
  await press('scan', '掃描');
  await press('copy', '影印');
  await o.page.waitForTimeout(300);
  await free(o, `${tag}-took-over`);
  await press('print', '列印');
  await press('copy', '影印');
  await press('scan', '掃描');
  // Another file: the unfinished other side of the first one is no longer offered.
  await o.page.click('.strip .act');
  await nav(o.page, 'print');
  await start(o.page, 'start-print');
  await o.page.waitForSelector('dialog [data-act=other-side]', { timeout: 20_000 });
  await o.page.click('dialog >> text=等一下');
  await o.page.evaluate(() => dispatchEvent(new CustomEvent('mock-open', { detail: ['新檔.pdf'] })));
  await o.page.waitForSelector('text=新檔.pdf');
  await o.page.waitForSelector('[data-act=start-print]:not([disabled]) >> visible=true');
  if (await o.page.isVisible('[data-act=next-portion]')) problems.push(`${tag}: a new file still offers the other side of the old one`);
  await o.page.close();

  // What is left from before the app was opened again is seen, and gives way.
  const l = await say('scenario=ready&left=1');
  await l.page.waitForSelector('text=上次的檔案.pdf');
  await nav(l.page, 'copy');
  await start(l.page, 'start-copy');
  await l.page.waitForFunction(() => /影印/.test(document.querySelector('.strip:not(.cancelled)')?.innerText ?? ''));
  await l.page.close();

  const f = await say('scenario=offline&pages=300&pick=手冊.pdf');
  await nav(f.page, 'print');
  await f.page.click('[data-act=pick]');
  await f.page.waitForSelector('[data-act=organize]');
  await f.page.waitForTimeout(400);
  const fkeys = await anchors(f.page);
  await start(f.page, 'start-print');
  await f.page.waitForSelector('.strip.failed');
  if (await f.page.isVisible('dialog')) problems.push(`${tag}: a long print asks before it starts`);
  await f.page.waitForTimeout(400);
  await free(f, `${tag}-print-failed`);
  await stays(f, `${tag}-print-failed`, fkeys);
  await f.page.close();

  const s = await say('scenario=ready&scans=200');
  await nav(s.page, 'scan');
  await start(s.page, 'start-scan');
  await s.page.waitForSelector('.slide img');
  await free(s, `${tag}-scan`);
  if (narrow(size)) {
    for (const chip of ['dpi', 'paper']) {
      await s.page.click(`[data-chip=${chip}]`);
      await s.page.waitForTimeout(300);
      await free(s, `${tag}-scan-${chip}`);
      await shut(s.page);
    }
  }
  await leaf(s, `${tag}-scan`, 3);
  for (let i = 0; i < 3; i++) await s.page.keyboard.press('ArrowRight');
  await s.page.waitForFunction(() => document.querySelector('[data-act=organize] .num')?.textContent.startsWith('200 '));
  await s.page.click('[aria-label="刪除第 200 頁"]');
  await s.page.waitForTimeout(300);
  await free(s, `${tag}-scan-undo`);
  await s.page.click('[data-act=organize]');
  await s.page.waitForTimeout(300);
  await s.page.click('.cell >> nth=1');
  await free(s, `${tag}-scan-wall`);
  await s.page.close();

  const c = await say('scenario=ready');
  await nav(c.page, 'copy');
  await free(c, `${tag}-copy`);
  await both(c.page);
  await free(c, `${tag}-copy-sides`);
  await shut(c.page);
  const ckeys = await anchors(c.page);
  await start(c.page, 'start-copy');
  await c.page.waitForSelector('.pct');
  await free(c, `${tag}-copy-1`);
  for (const step of [2, 3]) {
    await c.page.waitForSelector('dialog [data-act=copy-go]');
    await c.page.waitForTimeout(400);
    await free(c, `${tag}-copy-ask-${step}`);
    await c.page.click('dialog [data-act=copy-go]');
    await c.page.waitForSelector('.pct');
    await free(c, `${tag}-copy-${step}`);
    await stays(c, `${tag}-copy-${step}`, ckeys);
  }
  await c.page.waitForSelector('[data-act=start-copy] >> visible=true');
  await c.page.close();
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
    // The mock says that the service is off: only then is there anything to say about it.
    if (size === 'phone' && !(await a.page.isVisible('text=其他 App 選不到這台印表機'))) problems.push('phone: no way to the print service');
    if (size === 'pc' && (await a.page.isVisible('text=其他 App 選不到這台印表機'))) problems.push('pc: shows the Android print service');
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
    // A book: page after page, the newest always in view.
    const count = (n, of) => a.page.waitForFunction(([n, of]) => document.querySelector('[data-act=organize] .num')?.textContent === `${n} / ${of}`, [n, of]);
    await a.page.waitForSelector('.slide img');
    for (let n = 2; n <= 5; n++) {
      if (!(await a.page.isVisible(`text=掃第 ${n} 頁 >> visible=true`))) problems.push(`${size}: the key does not say page ${n}`);
      await a.page.click('[data-act=start-scan] >> visible=true');
      if (n === 3) {
        await a.page.waitForSelector('.pct');
        await look(a, `${tag}-scan-next`);
      }
      await count(n, n);
    }
    await a.page.click('[aria-label=順時針旋轉]');
    await a.page.waitForTimeout(400);
    await look(a, `${tag}-scan-pages`);
    // One page away and back.
    await a.page.click('[aria-label="刪除第 5 頁"]');
    await count(4, 4);
    await a.page.click('.undo');
    await count(5, 5).catch(() => count(4, 5));
    // Several at once.
    await a.page.click('[data-act=organize]');
    await a.page.click('.cell >> nth=1');
    await a.page.click('.cell >> nth=2');
    await a.page.waitForTimeout(300);
    await look(a, `${tag}-scan-organize`);
    const first = () => a.page.evaluate(() => document.querySelectorAll('.cell[aria-pressed=true]').length);
    await a.page.click('[aria-label=往前移]');
    if ((await first()) !== 2) problems.push(`${size}: moving loses the selection`);
    await a.page.click('[data-act=rotate-pages]');
    await a.page.waitForTimeout(300);
    await a.page.click('[data-act=remove-pages]');
    await a.page.waitForFunction(() => document.querySelectorAll('.cell').length === 3);
    await a.page.click('[data-act=restore-pages]');
    await a.page.waitForFunction(() => document.querySelectorAll('.cell').length === 5);
    await a.page.click('[data-act=organize-done]');
    await a.page.click('[data-act=clear-pages] >> visible=true');
    await a.page.waitForSelector('[data-act=save-clear]');
    await look(a, `${tag}-scan-clear`);
    await a.page.keyboard.press('Escape');
    await a.page.waitForTimeout(500);
    await a.page.click('[data-act=save-scan] >> visible=true');
    await a.page.waitForSelector('[data-act=save-now]');
    await look(a, `${tag}-scan-save`);
    await a.page.click('[data-act=save-now]');
    await a.page.waitForSelector('.notice');
    if (await a.page.isVisible('dialog')) problems.push(`${size}: the save window stays`);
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
    // However much it is, it prints at once, and nobody asks.
    if (size === 'phone') await c.page.click('[data-chip=copies]');
    const panel = size === 'phone' ? '[data-sheet]' : 'aside';
    for (let i = 0; i < 98; i++) await c.page.click(`${panel} [aria-label="增加份數"]`);
    if (size === 'phone') await c.page.click('[data-act=sheet-done]');
    await c.page.click('[data-act=start-print] >> visible=true');
    await c.page.waitForSelector('.strip:not(.done)');
    if (await c.page.isVisible('dialog')) problems.push(`${size}: a long print asks before it starts`);
    await look(c, `${tag}-print-much`);
    // It still prints: clearing asks, and stopping really stops.
    await c.page.click('[data-act=clear-docs]');
    await look(c, `${tag}-print-clear`);
    await c.page.click('[data-act=stop-clear]');
    await c.page.waitForSelector('.strip.cancelled');
    await c.page.waitForSelector('[data-act=pick]');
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

const all = (list) =>
  Promise.all(list.map((m) => many(...m).catch((e) => problems.push(`${m}: ${e.message.split('\n').slice(0, 4).join(' ')} ${e.stack.match(/walk\.mjs:\d+/g)}`))));
const parts = {
  light: () => Promise.all([tour('pc', 'light'), tour('phone', 'light')]),
  dark: () => Promise.all([tour('pc', 'dark'), tour('phone', 'dark')]),
  many: () => all([['phone', 'normal'], ['phone', 'huge'], ['small', 'normal'], ['small', 'large'], ['small', 'huge']]),
  wide: () => all([['pc', 'normal'], ['pc', 'huge'], ['window', 'normal'], ['window', 'huge'], ['tiny', 'normal']]),
  speed: () => Promise.all([measure(), backButton()]),
};
for (const [name, run] of Object.entries(parts)) if (!part || part === name) await run().catch((e) => problems.push(`${name}: ${e.message.split('\n').slice(0, 4).join(' ')} ${e.stack.match(/walk\.mjs:\d+/g)}`));
await browser.close();
server.close();
if (!process.env.DIST) rmSync(dist, { recursive: true });
if (problems.length) {
  // The same trouble in several windows is one line.
  const lines = new Map();
  for (const p of new Set(problems)) {
    const [, tag = '', what = p] = p.match(/ (many-\S+): (.*)/s) ?? [];
    lines.set(what, [...(lines.get(what) ?? []), tag.replace('many-', '')]);
  }
  for (const [what, tags] of lines) console.log(what, tags.join(' '));
  process.exit(1);
}
console.log('all screens fine');
