/** What the machine holds: the paper cassette, and the tray where printed sheets land. */
export const PAPER_TRAY = 150;
export const OUTPUT_TRAY = 50;
/** Scanned pages: from here on the user is asked to save, and at the second number has to. */
export const SCAN_REMIND = 100;
export const SCAN_MAX = 200;

export interface Part {
  path: string;
  title: string;
  /** Page numbers; empty: all. */
  pages: number[];
  copies: number;
}
export interface Batch {
  parts: Part[];
  sheets: number;
}
interface Wanted {
  path: string;
  title: string;
  pages: number[];
  copies: number;
}

/** Cuts the work into portions of at most `max` sheets. Copies stay complete sets, in order. */
export function batches(wanted: Wanted[], max = OUTPUT_TRAY): Batch[] {
  const parts: (Part & { sheets: number })[] = [];
  for (const { path, title, pages, copies } of wanted) {
    if (pages.length <= max) {
      const sets = Math.floor(max / pages.length);
      for (let left = copies; left > 0; left -= sets) {
        const n = Math.min(sets, left);
        parts.push({ path, title, pages, copies: n, sheets: n * pages.length });
      }
    } else {
      for (let set = 0; set < copies; set++) {
        for (let at = 0; at < pages.length; at += max) {
          const some = pages.slice(at, at + max);
          parts.push({ path, title, pages: some, copies: 1, sheets: some.length });
        }
      }
    }
  }
  const out: Batch[] = [];
  for (const { sheets, ...part } of parts) {
    const last = out[out.length - 1];
    if (last && last.sheets + sheets <= max) {
      last.parts.push(part);
      last.sheets += sheets;
    } else out.push({ parts: [part], sheets });
  }
  return out;
}
