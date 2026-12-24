// Nothing moves or ticks while nobody can see it.
import { app } from './store.svelte';

export function watchVisibility() {
  const apply = () => document.documentElement.toggleAttribute('data-hidden', document.hidden);
  document.addEventListener('visibilitychange', apply);
  apply();
}

/** A one-second clock that only runs while something is being waited for. */
export function ticker() {
  $effect(() => {
    if (!app.waiting) return;
    app.now = Date.now();
    const id = setInterval(() => {
      if (!document.hidden) app.now = Date.now();
    }, 1000);
    return () => clearInterval(id);
  });
}
