// Forgiving page range parser. People type "1-3,5", "１～３、５", "3-", "-4", "8-5", "奇數".

export interface PageRange {
  /** 1-based, in print order; empty means "all pages". */
  pages: number[];
  /** Parts we could not read, verbatim. */
  bad: string[];
  /** True when something pointed past the last page and was cut off. */
  clipped: boolean;
}

const ALL = /^(全部|所有|all|\*)$/i;
const ODD = /^(奇數頁?|單數頁?|odd)$/i;
const EVEN = /^(偶數頁?|雙數頁?|even)$/i;

export function parsePages(input: string, total: number): PageRange {
  const text = input
    .normalize('NFKC')
    .replace(/[第頁页p.]/gi, (c) => (c === '.' ? ',' : ''))
    .replace(/\s*(?:-|~|–|—|―|−|〜|到|至|to)\s*/gi, '-')
    .trim();
  const out: PageRange = { pages: [], bad: [], clipped: false };
  if (!text || ALL.test(text)) return out;

  const push = (n: number) => {
    if (n < 1 || n > total) out.clipped = true;
    else out.pages.push(n);
  };
  for (const part of text.split(/[\s,、;，；/和及]+/)) {
    if (!part) continue;
    // "奇數頁" has already lost its 頁 above.
    if (ODD.test(part)) for (let n = 1; n <= total; n += 2) push(n);
    else if (EVEN.test(part)) for (let n = 2; n <= total; n += 2) push(n);
    else {
      const m = /^(\d{0,6})(-?)(\d{0,6})$/.exec(part);
      if (!m || (!m[1] && !m[3])) {
        out.bad.push(part);
        continue;
      }
      if (!m[2]) {
        push(Number(m[1]));
        continue;
      }
      let from = m[1] ? Number(m[1]) : 1;
      let to = m[3] ? Number(m[3]) : total;
      if (from > total && to > total) {
        out.clipped = true;
        continue;
      }
      if (from > total || to > total || from < 1 || to < 1) out.clipped = true;
      from = Math.min(Math.max(from, 1), total);
      to = Math.min(Math.max(to, 1), total);
      const step = from <= to ? 1 : -1;
      for (let n = from; n !== to + step; n += step) out.pages.push(n);
    }
  }
  return out;
}

/** Shortest text for a set of pages: [1,2,3,5] -> "1-3, 5". */
export function formatPages(pages: number[]): string {
  const parts: string[] = [];
  for (let i = 0; i < pages.length; ) {
    let j = i;
    while (j + 1 < pages.length && pages[j + 1] === pages[j]! + 1) j++;
    parts.push(j === i ? `${pages[i]}` : j === i + 1 ? `${pages[i]}, ${pages[j]}` : `${pages[i]}-${pages[j]}`);
    i = j + 1;
  }
  return parts.join(', ');
}
