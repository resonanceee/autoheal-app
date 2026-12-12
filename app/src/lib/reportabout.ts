// What "Report a problem" in Ask Autoheal is about (reportabout.test.mjs): every run the thread shows (answers, and the
// earlier result a "Still not working" chat starts from), the conversation, and what the user wrote, in order.

type Turn = { me: string } | { ai: string } | { run: { result: { run_id: string } | null } } | { prior: { run_id: string } };

export const chatReport = (turns: readonly Turn[], conversationId: string) => ({
  runIds: turns.flatMap((x) => ("run" in x && x.run.result ? [x.run.result.run_id] : "prior" in x ? [x.prior.run_id] : [])),
  conversationId,
  messages: turns.flatMap((x) => ("me" in x ? [x.me] : [])),
});
