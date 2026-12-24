// Which scene the drawn machine shows, from what the engine reports.
import type { Activity } from '../components/Machine.svelte';
import { statusCopy } from './copy';
import { isFinal, type JobView } from './store.svelte';
import type { PrinterStatus } from './types';

export function activityOf(status: PrinterStatus | null, job: JobView | null): Activity {
  const alert = status?.alerts.find((a) => a.severity === 'error')?.code;
  if (alert === 'noPaper') return 'noPaper';
  if (alert === 'coverOpen') return 'coverOpen';
  if (alert === 'paperJam') return 'jam';
  if (job && !isFinal(job)) {
    if (job.phase === 'waking') return 'waking';
    if (job.phase === 'scanning') return 'scanning';
    if (job.phase === 'sending') return 'printing';
    if (job.phase !== 'queued') return 'working';
  }
  if (!status) return 'searching';
  if (status.state === 'offline') return 'offline';
  if (status.state === 'sleeping') return 'sleeping';
  if (status.state === 'warmingUp') return 'waking';
  if (status.state === 'printing') return 'printing';
  return 'idle';
}

export const describe = (status: PrinterStatus | null) => `印表機：${statusCopy(status).title}`;
