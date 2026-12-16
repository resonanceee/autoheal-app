// 24x24 stroke icons (from the approved mockup), rendered as <svg class="ic"><path d=…/></svg>.
export const icons = {
  internet: "M2 8.5a15 15 0 0 1 20 0M5 12a10 10 0 0 1 14 0M8.5 15.5a5 5 0 0 1 7 0M12 19h.01",
  slow: "M4 18a8 8 0 1 1 16 0M12 18l4-5",
  audio: "M12 3a3 3 0 0 1 3 3v5a3 3 0 0 1-6 0V6a3 3 0 0 1 3-3zM5 11a7 7 0 0 0 14 0M12 18v3",
  printer: "M6 9V3h12v6M5 9h14a2 2 0 0 1 2 2v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4a2 2 0 0 1 2-2zM7 14h10v7H7z",
  pointer: "M6 3l13 7.5-5.5 1.5 3 6-2.5 1.2-3-6L6 17z",
  bluetooth: "M7 7l10 10-5 4V3l5 4L7 17",
  freeform: "M4 5h16v11H9l-5 4z",
  // Categories only background checks flag (temporary rows); unknown ones fall back to the wrench.
  camera: "M4 8h3l2-3h6l2 3h3a1 1 0 0 1 1 1v9a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V9a1 1 0 0 1 1-1zM12 10a3.5 3.5 0 1 1 0 7a3.5 3.5 0 0 1 0-7z",
  display: "M3 4h18v12H3zM8 20h8M12 16v4",
  keyboard: "M3 6h18v12H3zM7 10h.01M11 10h.01M15 10h.01M7 14h10",
  driver: "M7 7h10v10H7zM10 3v4M14 3v4M10 17v4M14 17v4M3 10h4M3 14h4M17 10h4M17 14h4",
  battery: "M3 7h15a1 1 0 0 1 1 1v8a1 1 0 0 1-1 1H3a1 1 0 0 1-1-1V8a1 1 0 0 1 1-1zM22 10.5v3M6 10v4",
  // Android rows: battery and data hogs (a battery with a bolt), storage (a stack of disks).
  hogs: "M3 7h15a1 1 0 0 1 1 1v8a1 1 0 0 1-1 1H3a1 1 0 0 1-1-1V8a1 1 0 0 1 1-1zM22 10.5v3M11 9l-2 3h3l-2 3",
  // iPhone row: a deeper check from a computer (a monitor).
  computer: "M3 4h18v12H3zM8 20h8M12 16v4",
  // The desktop's Phone tile.
  phone: "M8 2h8a2 2 0 0 1 2 2v16a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2zM11 18h2",
  storage: "M4 6c0-1.7 3.6-3 8-3s8 1.3 8 3-3.6 3-8 3-8-1.3-8-3zM4 6v12c0 1.7 3.6 3 8 3s8-1.3 8-3V6M4 12c0 1.7 3.6 3 8 3s8-1.3 8-3",
  check: "M5 12l5 5 9-10",
  x: "M6 6l12 12M18 6L6 18",
  stop: "M7 7h10v10H7z",
  arrow: "M5 12h14M13 6l6 6-6 6",
  wrench: "M14.7 6.3a4 4 0 0 0-5.4 5.2L3 17.8V21h3.2l6.3-6.3a4 4 0 0 0 5.2-5.4l-2.6 2.6-2.4-.4-.4-2.4z",
  chat: "M4 5h16v11H9l-5 4z",
  clock: "M12 3a9 9 0 1 1 0 18a9 9 0 0 1 0-18zM12 7v5l3 2",
  gear: "M12 9a3 3 0 1 1 0 6a3 3 0 0 1 0-6zM12 2v3M12 19v3M2 12h3M19 12h3M4.9 4.9l2.1 2.1M17 17l2.1 2.1M4.9 19.1L7 17M17 7l2.1-2.1",
  warn: "M12 7v6M12 16.5v.5",
  restart: "M17.5 9.5A6 6 0 1 0 18 13M18 6v4h-4",
  ask: "M9.3 9.2a2.8 2.8 0 1 1 3.9 2.6c-.7.3-1.2 1-1.2 1.8v.4M12 16.8v.2",
  dash: "M7.5 12h9",
  chevron: "M9 6l6 6-6 6",
  plus: "M12 5v14M5 12h14",
  // A photo (Ask Autoheal's attach button).
  photo: "M4 5h16v14H4zM4 16l5-5 4 4 3-3 4 4M15.5 8.5h.01",
  tray: "M3 19h18M9 13l3-3 3 3",
  globe: "M12 3a9 9 0 1 1 0 18a9 9 0 0 1 0-18zM3 12h18M12 3c2.5 2.5 3.5 5.5 3.5 9s-1 6.5-3.5 9c-2.5-2.5-3.5-5.5-3.5-9s1-6.5 3.5-9z",
  sun: "M12 8a4 4 0 1 1 0 8a4 4 0 0 1 0-8zM12 2v2M12 20v2M2 12h2M20 12h2M4.9 4.9l1.4 1.4M17.7 17.7l1.4 1.4M4.9 19.1l1.4-1.4M17.7 6.3l1.4-1.4",
  lock: "M6 11h12v9H6zM8.5 11V8a3.5 3.5 0 0 1 7 0v3",
  // A page with a folded corner and an arrow coming back out of it (Recover a deleted file).
  recover: "M5 11V5a2 2 0 0 1 2-2h7l5 5v11a2 2 0 0 1-2 2h-6M14 3v5h5M12 17H4M7 14l-3 3 3 3",
  file: "M7 3h7l5 5v11a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2zM14 3v5h5",
  folder: "M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z",
  // Wi-Fi speed: the Wi-Fi arcs with a gauge's needle.
  speed: "M2 8.5a15 15 0 0 1 20 0M5 12a10 10 0 0 1 14 0M12 19l4-5.5M12 19h.01",
};
export type IconName = keyof typeof icons;

/** Inline glyphs for `{ui:NAME}` in step texts (the names crates/core's i18n test allows). Our own simple drawings,
 *  same 24x24 stroke style, shaped like what the OS shows today; not Apple's or Microsoft's artwork. */
export const uiIcons: Record<string, string> = {
  // A plain apple with a leaf (no bite): the Apple menu sits at the top-left of the menu bar.
  apple_menu: "M12 8.5C10.5 7.3 8.6 7 7 7.8 4.6 9 3.8 12 4.6 15.2 5.4 18.4 7.6 21 9.6 21c1 0 1.5-.5 2.4-.5s1.4.5 2.4.5c2 0 4.2-2.6 5-5.8.8-3.2 0-6.2-2.4-7.4-1.6-.8-3.5-.5-5 .7zM12 8.5c0-1.6.4-3 1.3-4.2M13.5 5.5c.6-1.6 2.2-2.6 4-2.5-.4 1.7-2.2 2.8-4 2.5z",
  // Two stacked toggles, knob left on top and right below; each knob is a ring plus a centre dot so it reads filled.
  control_center: "M6.25 3h11.5a3.25 3.25 0 0 1 0 6.5H6.25a3.25 3.25 0 0 1 0-6.5zM6.25 14.5h11.5a3.25 3.25 0 0 1 0 6.5H6.25a3.25 3.25 0 0 1 0-6.5zM6.25 5a1.25 1.25 0 1 1 0 2.5a1.25 1.25 0 0 1 0-2.5zM6.25 6.25h.01M17.75 16.5a1.25 1.25 0 1 1 0 2.5a1.25 1.25 0 0 1 0-2.5zM17.75 17.75h.01",
  // Windows 11 Quick Settings: the network + speaker group at the right of the taskbar.
  quick_settings: "M1.5 12.8a6.5 6.5 0 0 1 10 0M4 15.1a3.2 3.2 0 0 1 5 0M6.5 17h.01M14 10.5h2l3-2.5v9l-3-2.5h-2zM21.5 10a3 3 0 0 1 0 5",
  // A screen with a solid strip along its top.
  menu_bar: "M3 5h18v14H3zM3 7h18M3 9h18",
  privacy: "M8 13V6a1.5 1.5 0 0 1 3 0v5M11 11V4.5a1.5 1.5 0 0 1 3 0V11M14 11V6a1.5 1.5 0 0 1 3 0v8a6 6 0 0 1-6 6h-.5a6 6 0 0 1-4.8-2.4L3.5 14a1.5 1.5 0 0 1 2.3-1.9L8 14",
  // A toothed cog: icons.gear's spokes read as the brightness sun.
  settings: "M10.07 5.69L10.55 2.81L13.45 2.81L13.93 5.69L15.1 6.17L17.47 4.48L19.52 6.53L17.83 8.9L18.31 10.07L21.19 10.55L21.19 13.45L18.31 13.93L17.83 15.1L19.52 17.47L17.47 19.52L15.1 17.83L13.93 18.31L13.45 21.19L10.55 21.19L10.07 18.31L8.9 17.83L6.53 19.52L4.48 17.47L6.17 15.1L5.69 13.93L2.81 13.45L2.81 10.55L5.69 10.07L6.17 8.9L4.48 6.53L6.53 4.48L8.9 6.17zM12 9a3 3 0 1 1 0 6a3 3 0 0 1 0-6z",
  start: "M4 4h6v6H4zM14 4h6v6h-6zM4 14h6v6H4zM14 14h6v6h-6z",
  tray_chevron: "M6 15l6-6 6 6",
  device_manager: icons.driver,
  wifi: icons.internet,
  bluetooth: icons.bluetooth,
  sound: "M4 9h4l5-4v14l-5-4H4zM16.5 8.5a5 5 0 0 1 0 7M19 6a8.5 8.5 0 0 1 0 12",
  site_lock: icons.lock,
  // A shopping bag (Microsoft Store), a bin (a recycle bin), a turning-back arrow (Restore).
  store: "M5 8h14l-1 12H6zM9 8V6a3 3 0 0 1 6 0v2",
  recycle_bin: "M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13M10 11v5M14 11v5",
  restore: "M4 12a8 8 0 1 0 2.3-5.7M4 4v4h4",
  // The + under a System Settings list (Full Disk Access).
  plus: icons.plus,
};
// Accessibility guide: a switch with its knob on the right, a ticked box, the list's + button, the old prefs' lock.
uiIcons.switch = "M7 7h10a5 5 0 0 1 0 10H7a5 5 0 0 1 0-10zM17 9.5a2.5 2.5 0 1 1 0 5a2.5 2.5 0 0 1 0-5z";
uiIcons.checkbox = "M5 5h14v14H5zM8.5 12l2.5 2.5 4.5-5";
uiIcons.add = "M4 4h16v16H4zM12 8v8M8 12h8";
uiIcons.lock = icons.lock;
// GNOME's top-right system menu is the same network + volume (+ battery) group.
uiIcons.system_menu = uiIcons.quick_settings;
export const iconFor = (category: string): IconName => (Object.hasOwn(icons, category) ? (category as IconName) : "wrench");
