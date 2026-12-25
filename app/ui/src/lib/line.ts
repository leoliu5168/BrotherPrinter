/**
 * Pictures wait in line: a few at a time, the latest wish first, and nobody draws one that has
 * scrolled away meanwhile. So flinging through a thousand pages costs no more than looking at ten.
 */
const AT_ONCE = 3;
const waiting: { wanted: () => boolean; run: () => Promise<void> }[] = [];
let running = 0;

function next() {
  while (running < AT_ONCE) {
    const job = waiting.pop();
    if (!job) return;
    if (!job.wanted()) continue;
    running++;
    void job.run().finally(() => {
      running--;
      next();
    });
  }
}

export function line(wanted: () => boolean, run: () => Promise<void>) {
  waiting.push({ wanted, run });
  // Those that nobody waits for any more must not pile up.
  if (waiting.length > 60) waiting.splice(0, waiting.length, ...waiting.filter((job) => job.wanted()));
  next();
}
