export const ICO: Record<string, string> = {
  home: `<path d="M4 10.5 12 3l8 7.5V21H4z"/><path d="M9 21v-7h6v7"/>`,
  mic: `<path d="M12 3a3 3 0 0 1 3 3v6a3 3 0 0 1-6 0V6a3 3 0 0 1 3-3z"/><path d="M5 11a7 7 0 0 0 14 0"/><path d="M12 18v3"/>`,
  cpu: `<rect x="5" y="5" width="14" height="14" rx="2"/><path d="M9 2v3M15 2v3M9 19v3M15 19v3M2 9h3M2 15h3M19 9h3M19 15h3"/><rect x="9" y="9" width="6" height="6" rx="1"/>`,
  check: `<circle cx="12" cy="12" r="9"/><path d="m8 12 2.5 2.5L16 9"/>`,
  clock: `<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/>`,
  book: `<path d="M4 5a2 2 0 0 1 2-2h13v16H6a2 2 0 0 0-2 2z"/><path d="M6 3v16"/>`,
  chart: `<path d="M4 19V5M4 19h16M8 16v-5M12 16V8M16 16v-3"/>`,
  gear: `<circle cx="12" cy="12" r="3"/><path d="M12 2v2M12 20v2M2 12h2M20 12h2M4.9 4.9l1.4 1.4M17.7 17.7l1.4 1.4M19.1 4.9l-1.4 1.4M6.3 17.7l-1.4 1.4"/>`,
  search: `<circle cx="11" cy="11" r="6.5"/><path d="m16 16 4 4"/>`,
  copy: `<rect x="8" y="8" width="12" height="12" rx="2"/><path d="M4 16V6a2 2 0 0 1 2-2h10"/>`,
  trash: `<path d="M4 7h16M9 7V5h6v2M6 7l1 13h10l1-13"/>`,
  play: `<path d="m8 5 11 7-11 7V5z"/>`,
  pause: `<path d="M8 5h3v14H8zM13 5h3v14h-3z"/>`,
  file: `<path d="M7 3h8l5 5v13H7z"/><path d="M15 3v5h5"/>`,
  warn: `<path d="M12 3 22 20H2z"/><path d="M12 9v5M12 17h.01"/>`,
  download: `<path d="M12 4v12m-5-5 5 5 5-5M5 20h14"/>`,
  x: `<path d="M6 6l12 12M18 6 6 18"/>`,
};

export function ico(name: string): string {
  return `<svg class="ico-svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${ICO[name] ?? ""}</svg>`;
}
