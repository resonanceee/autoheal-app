// The phones: before the first question to Ask Autoheal the user agrees to who gets it (App Store guideline 5.1.2:
// AI providers named, asked before anything is sent). Chat.svelte asks; the page sends nothing to the assistant until
// then. Remembered on this phone; the desktop apps say it in their privacy page and tour instead.
const KEY = "autoheal.aiConsent";
const phone = typeof document !== "undefined" && "phone" in document.documentElement.dataset;

function saved(): boolean {
  try {
    return localStorage.getItem(KEY) === "yes";
  } catch {
    return false; // storage blocked: asked again, never assumed
  }
}

export const consent = $state({ agreed: !phone || saved() });

export function agree() {
  consent.agreed = true;
  try {
    localStorage.setItem(KEY, "yes");
  } catch {}
}
