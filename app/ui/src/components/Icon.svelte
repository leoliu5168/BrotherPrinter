<script lang="ts" module>
  // One hand: 24 px grid, 1.75 px line, round joins.
  const paths = {
    home: 'M4 11.5 12 5l8 6.5M6.5 10v9h11v-9',
    print: 'M7 9V4.5h10V9M7 17H4.5V9.5h15V17H17M7 14h10v5.5H7z',
    copy: 'M9 9h10.5v10.5H9zM15 9V4.5H4.5V15H9',
    scan: 'M4.5 8V4.5H8M16 4.5h3.5V8M19.5 16v3.5H16M8 19.5H4.5V16M4 12h16',
    check: 'M4 12.5h3.5L10 6l4 12 2.5-5.5H20',
    setup: 'M12 4v10.5M7.5 10.5 12 15l4.5-4.5M5 19.5h14',
    settings: 'M4 7h9M17 7h3M4 17h3M11 17h9M15 4.8v4.4M9 14.8v4.4',
    plus: 'M12 5.5v13M5.5 12h13',
    minus: 'M5.5 12h13',
    close: 'm6.5 6.5 11 11M17.5 6.5l-11 11',
    file: 'M6.5 3.5h7l4 4v13h-11zM13 4v4h4.5',
    rotate: 'M18.5 12a6.5 6.5 0 1 1-2-4.7M17 3.5v4.3h-4.3',
    trash: 'M5 7h14M9.5 7V4.5h5V7M7 7l.8 12.5h8.4L17 7M10.5 10.5v5.5M13.5 10.500v5.5',
    left: 'm14 6-6 6 6 6',
    right: 'm10 6 6 6-6 6',
    down: 'm6 10 6 6 6-6',
    share: 'M12 14.500V4M8 7.5 12 3.500l4 4M6 11.500H5v8h14v-8h-1',
    save: 'M12 4v10M8 10.500l4 4 4-4M5 16.500v3h14v-3',
    wifi: 'M4 9.500a12 12 0 0 1 16 0M7 12.800a7.5 7.5 0 0 1 10 0M10 16a3 3 0 0 1 4 0M12 19h.01',
    refresh: 'M19 12a7 7 0 1 1-2.1-5M17.5 3v4.500H13',
    lock: 'M6.5 11h11v8.5h-11zM9 11V8a3 3 0 0 1 6 0v3M12 14.5v1.8',
    ok: 'm5.5 12.5 4.5 4.5 8.5-10',
    warn: 'M12 5 3.5 19.500h17zM12 10.500v4M12 17h.01',
    grid: 'M5 5h5.500v5.500H5zM13.500 5H19v5.500h-5.500zM5 13.500h5.500V19H5zM13.500 13.500H19V19h-5.500z',
    search: 'M10.5 17a6.5 6.5 0 1 0 0-13 6.5 6.5 0 0 0 0 13ZM15.5 15.5 20 20',
  } as const;
  export type IconName = keyof typeof paths;
</script>

<script lang="ts">
  let { name, size = 24 }: { name: IconName; size?: number } = $props();
</script>

<svg
  width={size}
  height={size}
  viewBox="0 0 24 24"
  fill="none"
  stroke="currentColor"
  stroke-width="1.75"
  stroke-linecap="round"
  stroke-linejoin="round"
  aria-hidden="true"><path d={paths[name]} /></svg
>
