// Plays the machine with real stacks of paper: it takes the top sheet of the cassette, prints on the
// side that lies up, and puts it face down on the output. The stack goes back as it came out.
// usage: node tests/sides.mjs
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { readFileSync } from 'node:fs';
import ts from 'typescript';

const dir = mkdtempSync(join(tmpdir(), 'sides-'));
const file = join(dir, 'batches.mjs');
writeFileSync(file, ts.transpile(readFileSync(new URL('../src/lib/batches.ts', import.meta.url), 'utf8'), { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2022 }));
const { bothSides } = await import(file);
rmSync(dir, { recursive: true });

let tried = 0;
for (const over of ['long', 'short'])
  for (let n = 1; n <= 24; n++)
    for (let copies = 1; copies <= 7; copies++)
      for (const max of [150, 10, 3]) {
        const pages = Array.from({ length: n }, (_, i) => i + 1);
        const read = [];
        let out = []; // bottom to top; each sheet has the side that lies down and the one that lies up
        const take = () => (read.push(...out.flatMap((s) => [s.down, s.up])), (out = []));
        for (const batch of bothSides([{ path: 'a', title: 'a', pages, copies }], over, max)) {
          if (batch.sheets > max) throw new Error(`${batch.sheets} sheets do not fit`);
          let cassette = [];
          if (batch.reload) [cassette, out] = [out, []];
          else take();
          for (const part of batch.parts)
            for (let c = 0; c < part.copies; c++)
              for (const page of part.pages) {
                const sheet = cassette.pop() ?? { down: 0, up: 0 };
                if (batch.reload && !sheet.down && !sheet.was) throw new Error('took a sheet that was never printed');
                if (sheet.up) throw new Error('printed over a page');
                // Up is printed on, then the sheet turns over on its way out.
                out.push({ down: page, up: sheet.down, was: true });
              }
          if (batch.reload && cassette.length) throw new Error('sheets left in the cassette');
        }
        take();
        // Turned over as a whole, the stack is read from its first sheet on.
        const set = n % 2 ? [...pages, 0] : pages;
        const want = Array.from({ length: copies }, () => set).flat();
        if (read.join() !== want.join()) throw new Error(`${n} pages x ${copies}, ${max} a stack: ${read}`);
        tried++;
      }
console.log(`${tried} ways of printing on both sides come out in order`);
