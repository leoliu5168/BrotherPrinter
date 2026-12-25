// Builds the web page for the real engine (no browser stand-in). Runs the same on every system.
import { execSync } from 'node:child_process';
import { existsSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const cwd = fileURLToPath(new URL('../app/ui/', import.meta.url));
const run = (command) => execSync(command, { cwd, stdio: 'inherit', env: { ...process.env, VITE_MOCK: '0' } });

if (!existsSync(`${cwd}node_modules`)) run('npm ci --no-audit --no-fund');
run('npm run build');
