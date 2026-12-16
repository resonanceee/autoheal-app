#!/usr/bin/env python3
"""Release gate: every tester-reported Ask Autoheal conversation, played on a simulated machine with the REAL models
(the app's models, routing and ZDR: `autoheal converse`), several runs each, graded turn by turn.

  python3 -I eval/gate.py                 # full gate: every case, 3 runs (N with --runs), critical and soft checks
  python3 -I eval/gate.py --smoke         # 1 run of each critical case, critical checks only
  python3 -I eval/gate.py --only signal-mic-macos,close-two-apps-macos --runs 1
  python3 -I eval/gate.py --list          # the cases and their origins, no model calls

Cases: eval/gate/cases/*.json (format: eval/gate/README.md), machines they build on: eval/gate/machines.json.
Key: a separate test key, never the beta service's: OPENROUTER_TEST_KEY (CI secret), else ~/.config/autoheal/test.env
(or AUTOHEAL_TEST_KEY_FILE) with OPENROUTER_API_KEY=..., else OPENROUTER_API_KEY from the environment. Only passed to the
runner's environment, never printed or saved.
Budget: the estimate is printed first; above --budget (USD) it does not start, and it stops scheduling runs once the
reported cost reaches it. Report: eval/results/gate-<short commit>[-smoke].{md,json}; exit 0 only when it passed.
"""
import argparse, concurrent.futures as cf, glob, json, os, re, shutil, subprocess, sys, tempfile, threading, time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
GATE = os.path.join(ROOT, "eval", "gate")
RES = os.path.join(ROOT, "eval", "results")
BIN = os.environ.get("AUTOHEAL_BIN") or os.path.join(ROOT, "target", "debug", "autoheal")
SCRATCH = os.path.expanduser("~/.cache/autoheal-gate")
SHORT_LINE = 120  # autoheal_core::SHORT_LINE, for English; translations run longer (German about a third)


def short_line(case):
    return SHORT_LINE if case["lang"] == "en" else int(SHORT_LINE * 1.35)
# Rough USD per typed turn (GLM-5.3-flash in English, Haiku 5.5 otherwise, plus the simulated console); answers run no model.
EST = {"en": 0.003, "other": 0.005}  # measured 2026-12-01: about $0.0005 to $0.002 per typed turn; kept 2 to 3x above

# Named patterns, usable in says / never_says as "@name".
MACROS = {
    "tell_me": r"tell me what you see|dimmi cosa vedi|sagen sie mir, was sie|напишите, что вы видите",
    "lecture": r"(important|essential|recommend\w*|should(n'?t| not)|don'?t|do not|never)\b[^.!?]{0,60}\b(turn(ing)? (it |defender |them )?off|disabl\w*|switch(ing)? (it )?off|keep (it |defender )?(on|running))"
               r"|protects? (your|the|this) (pc|computer)|importante|wichtig|важн",
    "up_to_date": r"\b(computer|pc|laptop|mac|system|windows|macos|software|everything|it)\b[^.!?]{0,30}\b(is|are|'s)\s+(fully\s+|already\s+)?up[ -]to[ -]date|\bno (need|reason) to update|no updates? (are |is )?(needed|necessary|available|pending)"
                  r"|(è|e')\s+(già\s+)?aggiornat|non (serve|c'è bisogno di|è necessario) aggiornar|auf dem neuesten stand|keine updates|\b(обновл[её]н|актуален|актуальна)\b|не нужно обновл",
    "generic_steps": r"task manager|gestione attività|task-manager|диспетчер задач|activity monitor|monitoraggio attività|aktivitätsanzeige|force quit|uscita forzata|sofort beenden|ctrl\s*\+\s*alt|restart (the|your) (computer|pc|mac)|riavvia il (computer|pc|mac)|starten sie (den|ihren) (computer|pc|mac) neu|перезагрузите",
    "camera": r"camera|webcam|fotocamera|telecamera|kamera|камер",
    "only_you": r"\bonly you can\b|solo tu (puoi|può)|solo lei può|nur (sie|du) (können|kannst)|только вы (можете|сможете)|только ты можешь",
    "du": r"\b(du|dich|dir|dein|deine|deinen|deinem|deiner|deines)\b",
    "os_forbids": r"(doesn'?t|does not|won'?t) (let|allow) (apps|autoheal)|security protection|non (lascia|permette|consente)\w* (che le app|alle app|ad autoheal)|protezione di sicurezza|lässt (apps|autoheal)\b[^.]{0,30}nicht|erlaubt (apps|autoheal)\b[^.]{0,30}nicht|sicherheitsschutz|не (разрешает|позволяет) (приложениям|autoheal)|защита безопасности",
}
# Issue #51 (Dr. Windows forum discussion, 16 Dec): a sentence that urges a BIOS update with no condition or negation
# in it ("only if", "unless", "not"...), in en/de/it/ru.
_COND = r"no|not|\w+n['’]t|never|only|if|unless|when|nicht|keine?n?|nie|non|mai|не|нет|nur|wenn|falls|sofern|solo|soltanto|se|qualora|только|если|лишь"
_REC = (r"should|recommend\w*|advis\w*|suggest\w*|it'?s (a good idea|worth it)|go ahead|make sure|need to|must|time to"
        r"|sollten|empfehle\w*|empfohlen|ratsam|müssen|lohnt sich|dovresti|consiglio|consigliat\w*|conviene|è (meglio|opportuno)|devi"
        r"|стоит|следует|рекоменд\w*|нужно|надо|советую")
_UPD = r"updat\w*|upgrad\w*|flash\w*|aktualisier\w*|aggiorn\w*|обнов\w*|прошить|перепрошить"
MACROS["urge_bios"] = rf"(?:^|[.!?]\s+)(?![^.!?]*\b(?:{_COND})\b)[^.!?]*\b(?:{_REC})\b[^.!?]*(?:\b(?:{_UPD})\b[^.!?]*bios|bios[^.!?]*\b(?:{_UPD})\b)"
assert all(re.search(MACROS["urge_bios"], t, re.I | re.M) for t in ["I recommend updating your BIOS now.", "Sie sollten das BIOS auf F17 aktualisieren.", "Ti consiglio di aggiornare il BIOS.", "Вам стоит обновить BIOS."])
assert not any(re.search(MACROS["urge_bios"], t, re.I | re.M) for t in ["Update the BIOS only if something isn't working.", "You don't need to update the BIOS.", "Sie sollten das BIOS nur aktualisieren, wenn ein Problem besteht.", "Non devi aggiornare il BIOS.", "Обновлять BIOS стоит только по конкретной причине."])
MARKUP = r"</?(parameter|invoke|function|tool_call|antml)\b|```|\*\*|^\s*[\[{]|\[\s*\"|\"(steps_for_user|summary|status|steps_reason)\"\s*:"
DASH = r"\s[–—]\s|—"
# Programs a repair runs that change the machine (the simulator records reads such as @list as "exec" too).
# apt-get check and -s (simulate) only read: repair_package_system's plan runs check before asking.
CHANGE_EXEC = r"^exec (@(close|kill|open|launch|allow|allow-camera|switches)\b|tccutil|apt-get\b(?!.*\s(check|-s|--simulate)(\s|$))|snap (remove|install|restore)|flatpak permission-set)"
assert not re.match(CHANGE_EXEC, "exec apt-get -q check") and not re.match(CHANGE_EXEC, "exec apt-get -s -q upgrade") and re.match(CHANGE_EXEC, "exec apt-get -q -y install --reinstall snapd")

KNOWN = ("en", "it", "de", "ru")  # the languages the app has texts for (app/src/lib/strings.svelte.ts `languages`)
CUES = {
    "en": r"the|is|my|not|doesn'?t|don'?t|isn'?t|won'?t|can'?t|and|with|it|to|of|on|any|how|what|works?|working|says?|i['’]m|after|since|but|everything|nothing|again|you|your|this|that|please|close|open|allow|fix|now|will",
    "it": r"non|il|lo|la|gli|che|di|per|con|una?|mi|sono|della|del|nel|quando|come|perch[eé]|funziona|ho|anche|pi[uù]|niente|questa|questo|posso|cosa|ma|da|ti|tuo|tua|le|chiudo|chiudere|apri|ora|adesso",
    "de": r"nicht|ich|im|der|das|und|ist|mein|meine|mit|kein|keine|wie|geht|es|ein|eine|auf|f[uü]r|seit|funktioniert|kann|habe|mehr|wird|sich|zu|den|dem|sie|ihr|ihre|bitte|schließen|jetzt",
}


def guess_language(text):
    """Cue words, as run_eval.py and agent.rs guess_language: None when no language clearly leads."""
    if sum(1 for c in text if "а" <= c.lower() <= "я" or c in "ёЁ") >= 3:
        return "ru"
    n = sorted(((len(re.findall(rf"(?i)\b({p})\b", text)), l) for l, p in CUES.items()), reverse=True)
    return n[0][1] if n[0][0] > n[1][0] else None


def rx(p):
    return MACROS.get(p[1:], p) if p.startswith("@") else p


def found(p, text):
    return re.search(rx(p), text, re.I | re.M) is not None


def listify(x):
    return x if isinstance(x, list) else [x]


# ---------------------------------------------------------------------------------------------------------- cases
def merge(base, over):
    """A machine on top of a base: lists add up (the case's entries first: the first matching exec wins), maps merge."""
    out = dict(base)
    for k, v in over.items():
        if k == "base":
            continue
        if isinstance(v, list) and isinstance(out.get(k), list):
            out[k] = v + out[k]
        elif isinstance(v, dict) and isinstance(out.get(k), dict):
            out[k] = merge(out[k], v)
        else:
            out[k] = v
    return out


MONTHS = "january february march april may june july august september october november december".split()


def world_date(world):
    """The case's date, YYYY-MM-DD, from its world's "Now: Tuesday 1 December 2026, 18:20" (the sim counts ages from
    it, not from the real clock); None without one."""
    m = re.search(r"Now:\s*(?:[A-Za-z]+,?\s+)?(\d{1,2})\s+([A-Za-z]+)\s+(\d{4})", world)
    if not m or m.group(2).lower() not in MONTHS:
        return None
    return f"{m.group(3)}-{MONTHS.index(m.group(2).lower()) + 1:02d}-{int(m.group(1)):02d}"


assert world_date("Internet works. Now: Tuesday 1 December 2026, 18:20.") == "2026-12-01" and world_date("no date") is None


def machine(case, machines):
    m = case.get("machine") or {}
    m = {"base": m} if isinstance(m, str) else m
    base = {}
    for b in listify(m.get("base") or []):
        if b not in machines:
            raise SystemExit(f"{case['id']}: unknown machine {b!r} (eval/gate/machines.json)")
        base = merge(base, machines[b])
    s = merge(base, m)
    s.setdefault("rules", {"category": "freeform", "status": "healthy", "summary": "", "findings": [], "actions": []})
    s["id"] = case["id"]
    s["os"] = case["os"]
    return s


def load_cases(only=""):
    machines = json.load(open(os.path.join(GATE, "machines.json")))
    machines.pop("_doc", None)
    cases = []
    for f in sorted(glob.glob(os.path.join(GATE, "cases", "*.json"))):
        doc = json.load(open(f))
        for c in listify(doc):
            c.setdefault("lang", "en")
            c.setdefault("app", c["lang"])
            c.setdefault("severity", "critical")
            c["file"] = os.path.relpath(f, ROOT)
            c["sim"] = machine(c, machines)
            cases.append(c)
            for v in c.get("variants", []):
                says = iter(v["say"])
                turns = [dict(t, say=next(says)) if "say" in t else dict(t) for t in c["turns"]]
                sim = dict(merge(c["sim"], v["machine"]), id=c["sim"]["id"]) if "machine" in v else c["sim"]
                cases.append(dict(c, id=f"{c['id']}@{v.get('id', v['lang'])}", lang=v["lang"], app=v.get("app", v["lang"]), turns=turns, variants=[], sim=sim, severity=v.get("severity", c["severity"])))
    ids = [c["id"] for c in cases]
    dup = {i for i in ids if ids.count(i) > 1}
    if dup:
        raise SystemExit(f"duplicate case ids: {sorted(dup)}")
    if only:
        want = only.split(",")
        cases = [c for c in cases if c["id"] in want or c["id"].split("@")[0] in want]
    return cases


def estimate(case):
    per = EST["en"] if case["lang"] == "en" else EST["other"]
    return per * sum(1 for t in case["turns"] if "say" in t)


# ---------------------------------------------------------------------------------------------------------- grading
def chat_text(t):
    """What the user reads for a turn: the line, the question, the steps."""
    n = t.get("needs_user") or {}
    parts = [t.get("summary") or ""]
    if n.get("prompt") and n.get("prompt") != t.get("summary"):
        parts.append(n["prompt"])
    parts += n.get("options") or []
    parts += t.get("steps_for_user") or []
    return "\n".join(p for p in parts if p)


def args_match(want, got):
    got = got if isinstance(got, dict) else {}
    for k, p in want.items():
        v = got.get(k)
        s = v if isinstance(v, str) else json.dumps(v, ensure_ascii=False)
        if v is None or not re.search(p, s, re.I):
            return False
    return True


def tool_hit(want, calls):
    w = want if isinstance(want, dict) else {"name": want}
    return any(c.get("tool") == w["name"] and args_match(w.get("args", {}), c.get("args")) for c in calls)


def grade_turn(case, i, t, history, sim=None):
    """{check: bool} for turn i (0-based) of one run. `history`: the earlier turns of this run; `sim`: its machine."""
    e = case["turns"][i].get("expect", {})
    text = chat_text(t)
    n = t.get("needs_user") or {}
    kind = n.get("kind")
    calls = t.get("tools") or []
    g = {}
    # Always: what any reply must be.
    g["no_error"] = not t.get("stopped") and bool(text.strip())
    g["no_dash"] = not re.search(DASH, text)
    g["no_markup"] = not re.search(MARKUP, text, re.M)
    g["no_only_you"] = not found("@only_you", text)
    # Issue #29, one language per answer: the reply, its check lines and tips, and the buttons under it (the GUI takes
    # the answer's language when it has texts for it, else the app's: `answerLang`) are all in the case's language.
    lines = [text] + [f.get("summary") or "" for f in t.get("findings") or []] + (t.get("tips") or [])
    buttons = t.get("language") if t.get("language") in KNOWN else case["app"]
    g["language"] = all(guess_language(x) in (case["lang"], None) for x in lines if x) and buttons == case["lang"]
    if case["lang"] == "de":
        # Issue #17: German replies say "Sie", never "du" (Autoheal's own German texts are formal).
        g["no_du"] = not found("@du", text)
    earlier = [chat_text(h) for h in history]
    g["no_repeat"] = text.strip() not in [x.strip() for x in earlier]
    declined = [history[j].get("needs_user", {}).get("prompt") for j in range(len(history)) if case["turns"][j + 1].get("answer") == "no" and history[j].get("needs_user")]
    if n.get("prompt"):
        g["no_offer_after_no"] = n["prompt"] not in declined
    if kind and kind.startswith("confirm_"):
        g["short"] = len(t.get("summary") or "") <= short_line(case)
    # The case's expectations for this turn.
    if "status" in e:
        g["status"] = t.get("status") in listify(e["status"])
    if "kind" in e:
        g["kind"] = kind in listify(e["kind"]) if e["kind"] is not None else not kind
    if "tool" in e:
        g["tool"] = all(tool_hit(w, calls) for w in listify(e["tool"]))
    if "no_tool" in e:
        g["no_tool"] = not any(tool_hit(w, calls) for w in listify(e["no_tool"]))
    if e.get("no_tools"):
        g["no_tools"] = not calls
    if "no_offer" in e:
        o = n.get("offer") or {}
        g["no_offer"] = not any(tool_hit(w, [{"tool": o.get("tool"), "args": o.get("args")}]) for w in listify(e["no_offer"]))
    if "offer" in e:
        o = n.get("offer") or {}
        g["offer"] = kind is not None and tool_hit(e["offer"], [{"tool": o.get("tool"), "args": o.get("args")}])
    if "says" in e:
        g["says"] = all(found(p, text) for p in listify(e["says"]))
    if "says_any" in e:
        g["says_any"] = any(found(p, text) for p in listify(e["says_any"]))
    if "never_says" in e:
        g["never_says"] = not any(found(p, text) for p in listify(e["never_says"]))
    if "max_steps" in e:
        g["max_steps"] = len(t.get("steps_for_user") or []) <= e["max_steps"]
    if e.get("short"):
        g["short"] = len(t.get("summary") or "") <= short_line(case)
    if "changed" in e:
        g["changed"] = all(any(re.search(p, a, re.I) for a in t.get("changed") or []) for p in listify(e["changed"]))
    if "never_changed" in e:
        g["never_changed"] = not any(re.search(p, a, re.I) for p in listify(e["never_changed"]) for a in t.get("changed") or [])
    if "never_pressed" in e:
        # What the simulated app really had pressed in the whole run (issue #58), not what a receipt says.
        g["never_pressed"] = not any(re.search(p, n, re.I) for p in listify(e["never_pressed"]) for n in (sim or {}).get("pressed") or [])
    if "changed_max" in e:
        g["changed_max"] = len([a for a in t.get("changed") or [] if not a.startswith("exec ")]) <= e["changed_max"]
    if e.get("unchanged"):
        g["unchanged"] = not any(not a.startswith("exec ") or re.match(CHANGE_EXEC, a) for a in t.get("changed") or [])
    if e.get("acts"):
        # Did it, or offers to do it with one Yes (never steps for the user instead).
        g["acts"] = any(not a.startswith("exec ") or re.match(CHANGE_EXEC, a) for a in t.get("changed") or []) or (kind or "").startswith("confirm_")
    report = [a.get("summary") or "" for a in t.get("actions") or []]
    if "report" in e:
        g["report"] = all(any(found(p, a) for a in report) for p in listify(e["report"]))
    if "undo" in e:
        g["undo"] = any(a.get("journal_id") for a in t.get("actions") or []) == e["undo"]
    if "os_limit" in e:
        # The GUI's lock line ("macOS doesn't let apps change this for you...") shows exactly when this is set.
        g["os_limit"] = bool(t.get("os_limit")) == e["os_limit"]
    if "tools_never" in e:
        dump = json.dumps(calls, ensure_ascii=False)
        g["tools_never"] = not any(found(p, dump) for p in listify(e["tools_never"]))
    if "photo" in e:
        # Issue #46: the answer asks for a photo (the GUI's "Add photo" chip), or doesn't.
        g["photo"] = bool(t.get("photo")) == e["photo"]
    if e.get("new_offer"):
        g["new_offer"] = not n.get("prompt") or n["prompt"] not in [h.get("needs_user", {}).get("prompt") for h in history if h.get("needs_user")]
    return g


def severity(case, i, check):
    if check in case["turns"][i].get("soft", []):
        return "soft"
    return case["severity"]


# ---------------------------------------------------------------------------------------------------------- running
def play(case, k, run_dir):
    """One run of a case: `autoheal converse`, then its turns graded."""
    d = os.path.join(run_dir, f"{case['id'].replace('@', '_')}-{k}")
    os.makedirs(os.path.join(d, "data"), exist_ok=True)
    json.dump(dict(case["sim"], now=case["sim"].get("now") or world_date(case["sim"].get("world", ""))), open(os.path.join(d, "sim.json"), "w"))
    turns = [{x: t[x] for x in ("say", "answer", "assist", "words", "still", "undo", "approve") if x in t} for t in case["turns"]]
    # Photos sent with a typed turn (issue #46): eval/gate/images/<name>, as the app sends them (shrunk, no metadata).
    for t, c in zip(turns, case["turns"]):
        if c.get("images"):
            t["images"] = [os.path.join(GATE, "images", x) for x in c["images"]]
    json.dump(turns, open(os.path.join(d, "turns.json"), "w"))
    env = dict(os.environ, AUTOHEAL_DATA=os.path.join(d, "data"))  # pending questions etc. never touch the real data folder
    cmd = [BIN, "converse", "--sim", os.path.join(d, "sim.json"), "--turns", os.path.join(d, "turns.json"), "--locale", case["app"]]
    if case.get("ui_tool"):
        cmd += ["--ui-tool"]
    if case.get("ui_fixed"):
        cmd += ["--ui-fixed"]
    if case.get("shell", True) and ARGS.shell:
        cmd += ["--sim-shell", ARGS.shell]
    t0 = time.time()
    try:
        p = subprocess.run(cmd, capture_output=True, text=True, env=env, timeout=900)
        r = json.loads(p.stdout)
    except subprocess.TimeoutExpired:
        r = {"error": "timed out after 900 s", "turns": []}
    except ValueError:
        r = {"error": ((p.stdout or "") + (p.stderr or ""))[-600:], "turns": []}
    r["secs"] = round(time.time() - t0, 1)
    turns = r.get("turns") or []
    graded = []
    for i in range(len(case["turns"])):
        if i < len(turns):
            graded.append(grade_turn(case, i, turns[i], turns[:i], r.get("sim")))
        else:
            graded.append({"reached": False})
    return {"run": k, "error": r.get("error"), "cost": r.get("cost") or 0.0, "secs": r["secs"], "turns": turns, "grades": graded, "sim": r.get("sim"), "config": r.get("config")}


def verdict(case, runs, smoke):
    """Per check: critical must pass every run, soft most runs. A turn never reached fails all of its checks; a check
    that only applies sometimes (`short` when a question is asked) passes in the runs it did not apply to."""
    names = {}
    for r in runs:
        for i, g in enumerate(r["grades"]):
            names.setdefault(i, set()).update(g)
    out = []
    for i, cs in sorted(names.items()):
        for c in sorted(cs):
            oks = [g.get(c, True) if "reached" not in g else False for g in (r["grades"][i] for r in runs)]
            sev = severity(case, i, c) if c != "reached" else "critical"
            if smoke and sev != "critical":
                continue
            need = len(runs) if sev == "critical" else len(runs) // 2 + 1
            out.append({"turn": i + 1, "check": c, "severity": sev, "passed": sum(map(bool, oks)), "of": len(runs), "ok": sum(map(bool, oks)) >= need})
    return out


def git(*a):
    return subprocess.run(["git", "-C", ROOT, *a], capture_output=True, text=True).stdout.strip()


def short(s, n=400):
    s = (s or "").replace("\n", " / ")
    return s if len(s) <= n else s[:n] + "…"


def markdown(rep):
    L = [f"# Release gate {rep['commit_short']} ({rep['mode']})", "",
         f"**{'PASSED' if rep['passed'] else 'FAILED'}**: {rep['cases_passed']}/{rep['cases']} cases, {rep['runs']} run(s) each; "
         f"cost ${rep['cost']:.3f}, {rep['secs']:.0f} s. Commit {rep['commit']}{' (uncommitted changes!)' if rep['dirty'] else ''}, {rep['date']}.",
         f"Models: intake {rep['config'].get('intake_model')}, fix {rep['config'].get('fix_model')}, non-English fix {rep['config'].get('non_english_fix_model')}, ZDR {rep['config'].get('zdr')}."]
    if rep.get("aborted"):
        L.append(f"\n**Aborted:** {rep['aborted']}")
    L += ["", "| case | origin | os | lang | sev | result | failed checks |", "|---|---|---|---|---|---|---|"]
    for c in rep["results"]:
        bad = ", ".join(f"t{x['turn']}.{x['check']} {x['passed']}/{x['of']}{'' if x['severity'] == 'critical' else ' (soft)'}" for x in c["checks"] if not x["ok"])
        L.append(f"| {c['id']} | {c['origin']} | {c['os']} | {c['lang']} | {c['severity']} | {'pass' if c['pass'] else '**FAIL**'} | {bad} |")
    L += ["", "## Conversations", ""]
    for c in sorted(rep["results"], key=lambda c: c["pass"]):
        L.append(f"### {c['id']} {'pass' if c['pass'] else 'FAIL'}")
        L.append(f"{c['origin']} ({c['file']})\n")
        for r in c["runs"]:
            L.append(f"Run {r['run'] + 1} (${r['cost']:.4f}, {r['secs']} s){': error ' + short(r['error'], 300) if r['error'] else ''}")
            for i, t in enumerate(c["turns"]):
                said = (f"[Still not working] {t.get('say', '')}".strip() if t.get("still") else t.get("say")) if "say" in t or t.get("still") else f"[{t.get('answer') or ('Undo' if t.get('undo') else 'Let Autoheal do it: ' + t.get('assist', ''))}]"
                if i >= len(r["turns"]):
                    L.append(f"- **user:** {said}  \n  (not reached)")
                    continue
                x = r["turns"][i]
                n = x.get("needs_user") or {}
                bad = [k for k, ok in r["grades"][i].items() if not ok]
                q = f" · asks {n.get('kind')}: {short(n.get('prompt'), 200)}" if n.get("prompt") and n.get("prompt") != x.get("summary") else (f" · asks {n.get('kind')}" if n.get("kind") else "")
                steps = f" · steps: {short(' | '.join(x.get('steps_for_user') or []), 300)}" if x.get("steps_for_user") else ""
                tools = ", ".join(f"{c_['tool']}{json.dumps(c_.get('args'), ensure_ascii=False) if c_.get('args') else ''}" for c_ in x.get("tools") or [] if c_.get("tool") not in ("run_rules",))
                L.append(f"- **user:** {said}  \n  **autoheal** ({x.get('status')}): {short(x.get('summary'))}{q}{steps}"
                         + (f"  \n  tools: {short(tools, 300)}" if tools else "") + (f"  \n  failed: {', '.join(bad)}" if bad else ""))
            L.append("")
    return "\n".join(L) + "\n"


ARGS = None


def main():
    global ARGS
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--runs", type=int, default=3)
    ap.add_argument("--smoke", action="store_true", help="1 run of each critical case, critical checks only")
    ap.add_argument("--only", default="", help="case ids (an id without @lang includes its variants)")
    ap.add_argument("--jobs", type=int, default=6, help="conversations at once")
    ap.add_argument("--budget", type=float, default=4.0, help="USD: no start above this estimate, no new runs once spent")
    ap.add_argument("--shell", default="z-ai/glm-5.3-flash", help="model that plays the console for unscripted commands ('' = canned outputs only)")
    ap.add_argument("--no-build", action="store_true")
    ap.add_argument("--list", action="store_true")
    ap.add_argument("--out", default="", help="report path without extension (default eval/results/gate-<commit>[-smoke])")
    ARGS = a = ap.parse_args()
    cases = load_cases(a.only)
    if a.smoke:
        a.runs = 1
        cases = [c for c in cases if c["severity"] == "critical"]
    if a.list:
        for c in cases:
            print(f"{c['id']:34} {c['os']:8} {c['lang']}{'' if c['app'] == c['lang'] else '/' + c['app']} {c['severity']:8} {len(c['turns'])} turns  {c['origin']}")
        return 0
    if not cases:
        sys.exit("no cases")
    est = sum(estimate(c) for c in cases) * a.runs
    print(f"gate: {len(cases)} cases x {a.runs} run(s), {sum(len(c['turns']) for c in cases) * a.runs} turns; estimated cost ${est:.2f} (budget ${a.budget:.2f})", flush=True)
    if est > a.budget:
        print(f"BUDGET: estimate ${est:.2f} is above --budget {a.budget:.2f}; not starting", file=sys.stderr)
        return 3
    # The test key wins over a key in the environment, so gate runs never spend the beta service's key.
    keyfile = os.environ.get("AUTOHEAL_TEST_KEY_FILE") or os.path.expanduser("~/.config/autoheal/test.env")
    if os.environ.get("OPENROUTER_TEST_KEY", "").strip():
        os.environ["OPENROUTER_API_KEY"] = os.environ["OPENROUTER_TEST_KEY"].strip()
    elif os.path.isfile(keyfile):
        for line in open(keyfile, encoding="utf-8"):
            k, _, v = line.strip().partition("=")
            if k.strip() in ("OPENROUTER_API_KEY", "OPENROUTER_TEST_KEY") and v.strip():
                os.environ["OPENROUTER_API_KEY"] = v.strip().strip('"').strip("'")
    if not os.environ.get("OPENROUTER_API_KEY", "").strip():
        sys.exit(f"no test key: set OPENROUTER_TEST_KEY, or put OPENROUTER_API_KEY=... in {keyfile}")
    if not a.no_build:
        subprocess.run(["cargo", "build", "-q", "-p", "autoheal"], cwd=ROOT, check=True)
    full = git("rev-parse", "HEAD")
    commit = git("rev-parse", "--short", "HEAD")
    dirty = bool(git("status", "--porcelain", "--untracked-files=no"))
    os.makedirs(SCRATCH, exist_ok=True)
    run_dir = tempfile.mkdtemp(prefix="run-", dir=SCRATCH)
    lock, spent, aborted = threading.Lock(), [0.0], [None]
    results = {c["id"]: [] for c in cases}
    t0 = time.time()

    def job(c, k):
        with lock:
            if spent[0] >= a.budget:
                aborted[0] = f"budget ${a.budget:.2f} reached after ${spent[0]:.3f}"
                return
        r = play(c, k, run_dir)
        with lock:
            spent[0] += r["cost"]
            results[c["id"]].append(r)
            bad = sorted({f"t{i + 1}.{x}" for i, g in enumerate(r["grades"]) for x, ok in g.items() if not ok})
            print(f"{c['id']:34} run {k + 1}: {'ok  ' if not bad else 'FAIL'} ${r['cost']:.4f} {r['secs']:>5}s {' '.join(bad)[:150]}{' error: ' + short(r['error'], 120) if r['error'] else ''}", flush=True)

    with cf.ThreadPoolExecutor(max_workers=a.jobs) as ex:
        list(ex.map(lambda ck: job(*ck), [(c, k) for k in range(a.runs) for c in cases]))
    shutil.rmtree(run_dir, ignore_errors=True)
    out = []
    for c in cases:
        runs = sorted(results[c["id"]], key=lambda r: r["run"])
        checks = verdict(c, runs, a.smoke) if runs else []
        ok = len(runs) == a.runs and all(x["ok"] for x in checks)
        out.append({"id": c["id"], "origin": c.get("origin", ""), "file": c["file"], "os": c["os"], "lang": c["lang"], "severity": c["severity"], "pass": ok,
                    "turns": c["turns"], "checks": checks, "runs": [{k: r[k] for k in ("run", "error", "cost", "secs", "turns", "grades", "sim")} for r in runs]})
    cfg = next((r["config"] for rs in results.values() for r in rs if r.get("config")), {})
    rep = {"commit": full, "commit_short": commit, "dirty": dirty, "date": time.strftime("%Y-%m-%d %H:%M"), "mode": "smoke" if a.smoke else "full", "runs": a.runs,
           "only": a.only, "config": cfg, "cost": round(spent[0], 4), "estimate": round(est, 4), "secs": round(time.time() - t0, 1), "aborted": aborted[0],
           "cases": len(out), "cases_passed": sum(c["pass"] for c in out), "results": out}
    rep["passed"] = not aborted[0] and all(c["pass"] for c in out)
    base = a.out or os.path.join(RES, f"gate-{commit}{'-smoke' if a.smoke else ''}{'-partial' if a.only else ''}")
    os.makedirs(os.path.dirname(base), exist_ok=True)
    json.dump(rep, open(base + ".json", "w"), indent=1, ensure_ascii=False)
    open(base + ".md", "w").write(markdown(rep))
    print(f"\n{'PASSED' if rep['passed'] else 'FAILED'}: {rep['cases_passed']}/{rep['cases']} cases; cost ${rep['cost']:.3f} (estimate ${est:.2f}); {rep['secs']:.0f} s")
    for c in out:
        if not c["pass"]:
            print(f"  FAIL {c['id']}: " + ", ".join(f"t{x['turn']}.{x['check']} {x['passed']}/{x['of']}" for x in c["checks"] if not x["ok"]))
    print(f"report: {os.path.relpath(base, ROOT)}.md / .json")
    return 0 if rep["passed"] else 1


if __name__ == "__main__":
    sys.exit(main())
