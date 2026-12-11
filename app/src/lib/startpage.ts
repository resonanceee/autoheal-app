// The page the window opens on (issue #33): at start, after the first-start tour, and when it comes back from the tray
// or from being minimized. All the rules are here, so changing them is one place (and startpage.test.mjs).

export type Page = "fix" | "chat" | "past" | "settings";
const pages: readonly string[] = ["fix", "chat", "past", "settings"];

/** `first`: the first start, as the tour closes. `last`: the page stored last time (null: none yet). `flagged`: a
 *  problem is flagged (dot not green). `offline`: no internet, so the assistant can't work. `chat`: Ask Autoheal is in
 *  the sidebar (signed out it shows the sign-in, which counts). */
export function startPage(o: { first: boolean; last: string | null; flagged: boolean; offline: boolean; chat: boolean }): Page {
  const chat = o.chat && !o.offline;
  if (o.first) return chat ? "chat" : "fix";
  if (o.flagged || o.offline) return "fix";
  const last = o.last && pages.includes(o.last) ? (o.last as Page) : "chat";
  return last === "chat" && !chat ? "fix" : last;
}

/** The last page stored once `page` shows: replaced only when the user picked it (sidebar, a key, a button or link in
 *  the app); where the start-page rule or a tray click to a problem put the window leaves it as it was. */
export const remember = (stored: string | null, page: Page, byUser: boolean) => (byUser ? page : stored);
