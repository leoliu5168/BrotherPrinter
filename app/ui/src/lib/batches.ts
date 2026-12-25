/** What the paper cassette holds. A stack that goes back for its other side cannot be larger. */
const PAPER_TRAY = 150;
/** Scanned pages: from here on the user is asked to save, and at the second number has to. */
export const SCAN_REMIND = 100;
export const SCAN_MAX = 200;

export interface Part {
  path: string;
  title: string;
  /** Page numbers; empty: all; 0: an empty side. */
  pages: number[];
  copies: number;
  /** Upside down on the paper. */
  turned?: boolean;
}
export interface Batch {
  parts: Part[];
  sheets: number;
  /** Prints on the backs of what came out before: the user puts the stack back first. */
  reload?: boolean;
}
export interface Wanted {
  path: string;
  title: string;
  pages: number[];
  copies: number;
}

/**
 * Both sides with a machine that prints only one: first the backs, the last one first, then the
 * fronts on the same stack, which goes back as it came out. That way every sheet meets its other
 * half and the result lies in order. Over the long edge the backs have to stand on their heads.
 */
export function bothSides(wanted: Wanted[], over: 'long' | 'short', max = PAPER_TRAY): Batch[] {
  const out: Batch[] = [];
  const add = (path: string, title: string, pages: number[], copies: number) => {
    if (pages.length === 1) return void out.push({ parts: [{ path, title, pages, copies }], sheets: copies });
    const fronts = pages.filter((_, i) => i % 2 === 0);
    const backs = fronts.map((_, i) => pages[2 * i + 1] ?? 0).reverse();
    const sheets = fronts.length * copies;
    out.push({ parts: [{ path, title, pages: backs, copies, turned: over === 'long' }], sheets });
    out.push({ parts: [{ path, title, pages: fronts, copies }], sheets, reload: true });
  };
  for (const { path, title, pages, copies } of wanted) {
    const sheets = Math.ceil(pages.length / 2);
    if (sheets <= max) {
      const sets = Math.floor(max / sheets);
      for (let left = copies; left > 0; left -= sets) add(path, title, pages, Math.min(sets, left));
    } else {
      for (let set = 0; set < copies; set++) {
        for (let at = 0; at < pages.length; at += 2 * max) add(path, title, pages.slice(at, at + 2 * max), 1);
      }
    }
  }
  return out;
}
