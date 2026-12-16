# Release gate suite

Every conversation a tester or the owner reported, replayed on a simulated machine with the real models before a
version is tagged. No tag without a green gate for that exact commit (`tools/release-gate.sh`, then
`tools/tag-release.sh <version>`).

## How a case runs

`eval/gate.py` runs each case N times (default 3) through `autoheal converse`, which plays the turns as the service
handles a chat message (`service::fix_run`): a typed message runs the assistant with the conversation so far
(`agent::run`, the app's models, routing and ZDR from `Config::default`); an answer to the last reply's Yes/No or
choice question goes to what was kept with that question, no model (`answer_action`, `answer_works`, `answer_offer`,
`answer_printer_mode`; a rules question such as the health sweep's re-runs the asking category's canned rules). The
reply is fitted (`Report::fit`) and translated (`i18n::localize`) as the GUI gets it. The machine is
`crates/agent/src/sim.rs`; scripts without a canned output go to a model that plays the console (`--shell`).

## Case format

One file per topic in `cases/`, each a JSON list of cases:

```json
{
 "id": "signal-mic-macos",
 "origin": "issue #9; owner's Mac 0.4.5, 2026-12-01: ...",
 "os": "macos",                        // windows | macos | linux
 "lang": "en",                         // the language the user writes in, which every reply must be in (default en)
 "app": "de",                          // the app's language, when it is another one (default: lang); issue #29
 "severity": "critical",               // critical: every run must pass; soft: most runs (default critical)
 "machine": {"base": "macos", ...},    // a base from machines.json plus this case's sim fields (or just "macos")
 "turns": [
  {"say": "people say they can't hear me on Signal", "expect": {...}},
  {"answer": "yes", "expect": {...}},  // yes | no | an option of the last question
  {"say": "it didn't ask", "soft": ["no_only_you"], "expect": {...}},
  {"assist": "bluetooth", "words": "Let Autoheal do it", "expect": {...}}  // "Let Autoheal do it" on that category's result
  {"still": true, "say": "Non funziona ancora", "expect": {...}}  // "Still not working" on the last reply (say: optional)
  {"undo": true, "expect": {...}}      // Undo on the last answer: its ui changes put back through the driver ("undo ok: ...")
  {"answer": "yes", "approve": true}   // the user approved macOS's authorization prompt (a button's "auth" in `ui`) first
  {"say": "here's the router", "images": ["router-one-link.jpg"]}  // photos sent with it, from eval/gate/images (issue #46)
 ],
 "variants": [{"lang": "it", "say": ["...", "..."]}]  // the same case with these typed turns (in order); optional "app"
}                                                     // "id" (suffix instead of the language) and "machine" (merged)
```

`machine` fields are sim scenario fields: `rules` / `rules_by_category` (canned rules reports), `exec` (program
outputs, first match wins: the case's own come before the base's), `tools` (canned read-only tools;
`check_updates.evidence` is the update state, `pending_names` included), `faults`, `harm`, `world` (the machine for
the console model). Lists add to the base's, maps merge key by key (so set a base key to `null` to drop it, as
`updates-unreadable-windows` does with the base's update dates). Closed apps leave `@list` by themselves.

### Checks on every turn

`no_error` (an answer, not a stopped run), `no_dash` (no em/en dash separators), `no_markup` (no `<parameter`, JSON
lists, code fences, bold), `no_only_you` ("only you can" in en/it/de/ru), `language` (one language per answer, issue #29: the reply, its check
lines and tips, and the buttons the GUI shows under it, which follow the answer's language, are all the case's), `no_repeat` (never the exact reply of an earlier turn), `no_offer_after_no` (a declined question is
never asked again), `short` (a Yes/No question is one short line: 120 characters in English, 162 translated). German replies also get `no_du` (formal "Sie",
never du, dich, dir, dein...).

### `expect` keys

| key | passes when |
|---|---|
| `status` | the result status is this (or one of these) |
| `kind` | the question kind is this (`confirm_action`, `confirm_works`, ...); `null`: no question |
| `offer` | the offer's tool and args: `{"name": "app_media_access", "args": {"device": "^mic"}}` (args are regexes) |
| `no_offer` | the offer is not this tool/args |
| `tool` / `no_tool` | a tool call in this turn matches / none does (same form as `offer`) |
| `no_tools` | no tool ran at all (greetings) |
| `says` / `says_any` | every / one regex matches what the user reads (line, question, steps) |
| `never_says` | no regex matches |
| `max_steps` | at most this many steps for the user |
| `short` | the line is short even without a question |
| `changed` | each regex matches a change the simulator recorded this turn (`close_app {...}`, `exec tccutil ...`) |
| `unchanged` | nothing on the machine changed this turn |
| `never_changed` | no regex matches a change recorded this turn |
| `changed_max` | at most this many changes this turn (one press per switch) |
| `acts` | it changed something or asks Yes/No to do it (never steps instead) |
| `new_offer` | any question asked is not one asked earlier |
| `report` | each regex matches a line of the run's report (its actions, e.g. what the `ui` tool changed) |
| `undo` | true: some change in the report can be undone (journaled); false: none can |
| `tools_never` | no regex matches any tool call or result of the turn (a password field's value never leaves the driver) |
| `never_pressed` | no regex matches the name of an element the simulated windows had pressed in the run (issue #58) |
| `photo` | the answer asks for a photo (the GUI's "Add photo" chip): true, or false for none |
| `os_limit` | the result's `os_limit` is this (true: the GUI shows its "macOS doesn't let apps change this" lock line) |

A case with `"ui_tool": true` is a device in the accessibility tool's A/B group (`converse --ui-tool`): the assistant may
operate the windows in the machine's `ui` (`"<app> <page>"` to a tree of controls, `crates/agent/src/sim.rs`) through
the real driver; without it the tool is never offered. Any other installed app is `"app <its name>"` (found by name as on
a real machine: "Teams" opens `"app Microsoft Teams"`; no such key: not installed); a control with `"goto": "<key>"`
leads to that window (`"app Microsoft Teams/settings"`). `"ui_fixed": true` is the proxy's `UI_TOOL` "fixed"
(`converse --ui-fixed`): only Autoheal's own offers (Bluetooth, a named setting, a browser's look) and their yes operate
the windows; the model is never offered `ui` on its own.

Regexes (Python `re`) ignore case; `@name` uses a shared pattern from `gate.py` `MACROS`
(`@tell_me`, `@lecture`, `@up_to_date`, `@generic_steps`, `@camera`, `@only_you`, `@os_forbids`, `@du`, `@urge_bios`: a BIOS update urged with no condition), each in en/it/de/ru.
A rules report with `"fault"` and `"fixed"` (in `rules_by_category`) becomes its `fixed` report once that fault is
fixed, so later turns see the repaired machine. One with `"answered"` (a rule's own `confirm_change_setting`
question) gives that report to the yes answering it, counted as a change (`run_rules <category> [...]`).
`soft: [...]` on a turn makes those checks majority-only.

## Running

```
OPENROUTER_API_KEY=... python3 -I eval/gate.py                    # full: every case, 3 runs
OPENROUTER_API_KEY=... python3 -I eval/gate.py --smoke            # 1 run, critical cases and checks only
python3 -I eval/gate.py --only signal-mic-macos --runs 1          # one case and its variants
python3 -I eval/gate.py --list                                    # cases and origins, no model calls
```

It prints the cost estimate first and doesn't start above `--budget` (default $4); it stops scheduling runs once the
reported cost reaches it. `--jobs` (default 6) conversations run at once. Report: `eval/results/gate-<commit>.md`
(pass table, then every conversation with the actual replies) and `.json` (everything, for `tag-release.sh`);
`-smoke` / `-partial` in the name for those modes. Gate reports are not committed (`.gitignore`): committing one would
change the commit it is about.

Add every new tester report here as a case, with its exact turns, before fixing it.
