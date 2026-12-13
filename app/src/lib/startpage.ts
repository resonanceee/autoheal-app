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

/** lib.rs waits this long for the user to come to the window it brought back after a run (`front`). */
export const BACK_MS = 60_000;

/** Back from the tray or minimized, the window stays on the page it shows (no start-page rule): while something runs,
 *  while Ask Autoheal shows a conversation (its latest answer, or a question waiting for Yes or No), and for a minute
 *  after a run or an Undo ended, since lib.rs brings the window back itself then (the Windows test of 0.8.5: every
 *  takeover came back on Fix a problem with a problem flagged). `sinceRun`: ms since the last run or Undo ended. */
export const stays = (o: { running: boolean; page: string; chatting: boolean; sinceRun: number }) =>
  o.running || (o.page === "chat" && o.chatting) || o.sinceRun < BACK_MS;
