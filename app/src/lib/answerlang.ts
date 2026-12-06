// One language per answer (issue #29): the lines and buttons of an Ask Autoheal answer are in the language the service
// says it was written in (`Result.language`, the user's words), when the app has texts for it; else in the app's.
// Menus, Settings and everything else stay in the app's language.
export const answerLang = <L extends string>(language: string | undefined, app: L, known: readonly L[]): L =>
  (known as readonly string[]).includes(language ?? "") ? (language as L) : app;
