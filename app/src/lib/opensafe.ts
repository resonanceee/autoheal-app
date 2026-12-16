// A click on a file in Autoheal's cards opens it in its default app, except programs, installers and disk images:
// those are only shown in their folder, so a click can never run or mount one.
const RUNS = /\.(exe|msi|msix|msixbundle|appx|appxbundle|bat|cmd|com|scr|pif|cpl|ps1|psm1|vbs|vbe|js|jse|wsf|wsh|hta|lnk|reg|jar|app|pkg|mpkg|dmg|command|tool|sh|bash|zsh|run|bin|appimage|deb|rpm|apk|iso|img|vhd|vhdx)$/i;
export const runsCode = (path: string) => RUNS.test(path.trim());
/** The full path of a file shown as folder + name. */
export const joinPath = (folder: string, name: string) => {
  const sep = /^[a-z]:\\|^\\\\/i.test(folder) ? "\\" : "/";
  return folder.replace(/[\\/]+$/, "") + sep + name;
};
