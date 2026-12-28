<script>
  let { name } = $props();
  const shapes = {
    fixed: 'M4 5h16v14H4zM4 14h16M16 16.5h1',
    removable: 'M8 9h8v12H8zM9.5 9V3h5v6M11.5 5.5v1M12.5 5.5v1',
    network: 'M4 4h16v7H4zM12 11v5M5 19h5M14 19h5M10 16.500h4v5h-4zM7 7.500h1',
    device: 'M7 3h10v18H7zM11 18h2',
    cloud: 'M7 19a4.5 4.5 0 0 1-.6-8.96A6 6 0 0 1 18 11a4 4 0 0 1 0 8z',
    broom: 'M12 3v8M8 11h8l1.5 9h-11zM10 16v4M14 16v4',
    settings: 'M4 7h9M17 7h3M4 17h3M11 17h9M15 4.5v5M9 14.5v5',
    folder: 'M3 6h6l2 2h10v11H3z',
    file: 'M6 3h8l4 4v14H6zM14 3v4h4',
    check: 'M5 12.5l4.5 4.5L19 7.5',
    alert: 'M12 4l9 16H3zM12 10v4M12 17v.5',
    chat: 'M4 5h16v11H11l-4.500 4V16H4z',
    download: 'M12 4v11M7 11l5 5 5-5M5 20h14',
    close: 'M6 6l12 12M18 6L6 18',
    plus: 'M12 5v14M5 12h14',
    right: 'M9 5l7 7-7 7',
    refresh: 'M19 12a7 7 0 1 1-2.2-5.1M19 4v4h-4',
    larger: 'M14 4h6v6M20 4l-7 7M10 20H4v-6M4 20l7-7',
    smaller: 'M20 10h-6V4M14 10l6-6M4 14h6v6M10 14l-6 6',
  };
</script>

<svg viewBox="0 0 24 24" aria-hidden="true"><path d={shapes[name]} /></svg>

<style>
  svg { width: 18px; height: 18px; flex: none; }
  path { fill: none; stroke: currentColor; stroke-width: 1.8; stroke-linecap: round; stroke-linejoin: round; }
</style>
