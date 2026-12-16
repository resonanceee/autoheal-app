//! Rules engine. Probes run in layer order; the first failing finding that has
//! a rule is the root cause. Its fixes are tried in order, re-diagnosing after
//! each one, until nothing is wrong, the user must act, or the chain runs out.

use crate::journal::{EntryStatus, Journal, Undo};
use crate::quick::Flag;
use crate::{Action, ActionStatus, Finding, NeedsUser, Report, Status};
use serde::Deserialize;
use std::time::{Duration, Instant};

/// After a repair, causes with a `wait` line are re-checked every POLL for up to SETTLE before they count.
const SETTLE: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_secs(2);
/// After a repair of a `noisy` cause, it is re-sampled every POLL for up to RESAMPLE before it counts.
const RESAMPLE: Duration = Duration::from_secs(10);
/// Progress line while a `noisy` cause without its own `wait` line is re-sampled.
pub const RECHECK: &str = "Checking whether it helped…";
/// `needs_user.kind` of "Is it faster now?": a fix of a `noisy` cause was applied, its check still flags it.
pub const WORKS: &str = "confirm_works";
/// The question asked when the check of a `noisy` cause can't confirm the fix.
pub const FASTER_Q: &str = "Is it faster now?";

/// A read-only check. `name`/`description` are stable: they become agent tool specs.
pub struct Probe<C> {
    pub name: &'static str,
    pub description: &'static str,
    pub run: fn(&mut C) -> Vec<Finding>,
}

/// A repair. Must `journal.record(...)` its undo before changing anything.
pub struct Fix<C> {
    pub name: &'static str,
    pub description: &'static str,
    pub run: fn(&mut C, &mut Journal) -> FixOutcome,
}

#[derive(Debug, PartialEq)]
pub enum FixOutcome {
    Applied(String),
    Skipped(String),
    Failed(String),
    NeedsUser(NeedsUser),
    NeedsReboot(String),
}

/// Platform side of the engine: knows how to execute an undo record.
pub trait Host {
    fn undo(&mut self, undo: &Undo) -> Result<(), String>;
    /// Clock of the wait after a repair (tests fake it).
    fn now(&self) -> Instant {
        Instant::now()
    }
    fn sleep(&mut self, d: Duration) {
        std::thread::sleep(d)
    }
    /// The user's answer to the question `kind` (`--answer` / IPC `answer`), if this run carries one.
    fn answer(&self, _kind: &str) -> Option<String> {
        None
    }
    /// The run answers a question of an earlier one (carries any answer).
    fn answering(&self) -> bool {
        false
    }
}

/// `needs_user.kind` of a rule's `ask` question.
pub const ASK: &str = "confirm_change_setting";
/// What a run says when the user answered no to a rule's `ask`.
pub const KEPT: &str = "You chose to keep your setting as it is.";
/// Pending-store entry of the rules this user said no to: "<unix secs> <rule id>...". Never sent to a client.
const KEPT_IDS: &str = "kept_setting";
/// How long a no carries over to the follow-up runs answering the chain's other questions.
const KEEP_FOR: u64 = 30 * 60;

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// The rules this user said no to in the last KEEP_FOR (kept in place for the chain's next runs).
fn kept_before() -> Vec<String> {
    let Some(q) = crate::take_question(KEPT_IDS) else { return vec![] };
    let mut w = q.split(' ');
    if !w.next().and_then(|t| t.parse::<u64>().ok()).is_some_and(|t| now_secs().saturating_sub(t) < KEEP_FOR) {
        return vec![];
    }
    let ids = w.map(String::from).collect();
    crate::ask(KEPT_IDS, &q);
    ids
}

fn remember_kept(ids: &[String]) {
    crate::ask(KEPT_IDS, &format!("{} {}", now_secs(), ids.join(" ")));
}

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Rules {
    /// One short line for a healthy result ("Bluetooth is on and working"), a heading in the GUI.
    pub healthy: String,
    /// Steps for when it still doesn't work although nothing is wrong (the report's `tips`).
    #[serde(default)]
    pub healthy_tips: Vec<String>,
    #[serde(rename = "rule")]
    pub rules: Vec<Rule>,
}

#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    /// Finding id that triggers this rule; reported as `root_cause`.
    pub id: String,
    /// Fix chain, tried in order.
    #[serde(default)]
    pub fixes: Vec<String>,
    /// Outcome when no fix resolves it.
    #[serde(default = "failed")]
    pub status: Status,
    pub problem: String,
    /// Short plain-language title for the GUI's flagged row (e.g. "Your camera is turned off").
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub fixed: String,
    /// Past-tense line that replaces the finding's text once a fix resolved it ("Bluetooth was switched off · switched back on").
    #[serde(default)]
    pub resolved: String,
    /// Progress line while waiting for this cause to clear by itself right after a repair (WiFi reconnecting, DHCP).
    /// Empty: it doesn't settle on its own, so it counts at once.
    #[serde(default)]
    pub wait: String,
    /// `ok` findings the same diagnosis must hold for `status = "not_your_fault"` to stand: positive evidence that the
    /// fault is beyond this computer. Without them the run ends `failed`.
    #[serde(default)]
    pub requires: Vec<String>,
    #[serde(default)]
    pub steps: Vec<String>,
    /// The state may be the user's own choice (WiFi or Bluetooth switched off on purpose): its flag carries
    /// `maybe_deliberate`, and the GUI words it as a possible problem.
    #[serde(default)]
    pub maybe_deliberate: bool,
    /// `maybe_deliberate` only when the matched finding's evidence has this key set to true (DNS servers the user typed
    /// in: `manual`). Applied by `filled`.
    #[serde(default)]
    pub maybe_deliberate_if: String,
    /// Set by the organisation (Group Policy, MDM, a configuration profile, a browser's managed policy): never asked,
    /// never fixed (no `fixes`), never a background flag; its texts say "Your organisation set this. Ask your IT
    /// department." The first scan lists it as the organisation's (`quick::Flag::policy`).
    #[serde(default)]
    pub policy: bool,
    /// Yes/no question asked before any fix of this rule runs while its state may be the user's choice (after
    /// `maybe_deliberate_if`), even in a run the user started: the fix would undo a setting they may want.
    #[serde(default)]
    pub ask: String,
    /// The user must do the steps because the OS lets no app do it (macOS: privacy permissions,
    /// approving system extensions): the report carries `os_limit`. None: not said (false); macOS rules that end with
    /// the user must say.
    #[serde(default)]
    pub os_limit: Option<bool>,
    /// May slow things but never stops them (a weak or crowded WiFi, two routers in a row). Never the cause while its
    /// `requires` hold (the internet works): a note under the healthy or fixed result instead (`tips`: its problem,
    /// then its steps). Without them, the cause only when the walk finds no other.
    #[serde(default)]
    pub advisory: bool,
    /// Its check reads something noisy or slow to show a fix (disk space, memory, CPU load): after an applied fix it
    /// is re-sampled, and when it still flags the cause the fix stays and the user is asked (`FASTER_Q`), never told
    /// it failed.
    #[serde(default)]
    pub noisy: bool,
}

fn failed() -> Status {
    Status::Failed
}

impl Rule {
    /// The rule with `{name}` in its texts replaced by the string `evidence[name]` of the finding it matched (e.g.
    /// "{site} can't use your microphone"); other text is left as it is.
    pub fn filled(&self, evidence: &serde_json::Value) -> Rule {
        let fill = |s: &String| {
            let mut out = s.clone();
            for (k, v) in evidence.as_object().into_iter().flatten() {
                if let Some(v) = v.as_str() {
                    out = out.replace(&format!("{{{k}}}"), v);
                }
            }
            out
        };
        Rule {
            problem: fill(&self.problem),
            title: fill(&self.title),
            fixed: fill(&self.fixed),
            resolved: fill(&self.resolved),
            steps: self.steps.iter().map(fill).collect(),
            ask: fill(&self.ask),
            maybe_deliberate: self.maybe_deliberate || (!self.maybe_deliberate_if.is_empty() && evidence[&self.maybe_deliberate_if] == true),
            ..self.clone()
        }
    }

    /// A filled rule whose fixes must ask first.
    pub fn asks(&self) -> bool {
        !self.ask.is_empty() && self.maybe_deliberate
    }

    /// The question as kept for the answer: bound to this rule, so a yes approves only it.
    fn question(&self) -> String {
        format!("{} {}", self.id, self.ask)
    }

    /// What tells one cause of the fix loop from another (a fix tried, a fix that didn't help): the rule, and for a rule
    /// that asks, its filled question, so one naming another device (`driver.disabled`) is a cause of its own.
    fn key(&self) -> String {
        if self.ask.is_empty() { self.id.clone() } else { self.question() }
    }

    /// Asks this rule's question (kept for this user's answer).
    fn ask_user(&self) -> NeedsUser {
        crate::ask(ASK, &self.question());
        NeedsUser { router: None, kind: ASK.into(), options: vec![], ssid: None, query: None, prompt: self.ask.clone() }
    }
}

/// Evidence of the failing finding `id` (what fills its rule's text).
pub fn evidence_of<'f>(findings: impl IntoIterator<Item = &'f Finding>, id: &str) -> serde_json::Value {
    findings.into_iter().find(|f| !f.ok && f.id == id).map(|f| f.evidence.clone()).unwrap_or_default()
}

impl Rules {
    pub fn parse(text: &str) -> Result<Self, String> {
        toml::from_str(text).map_err(|e| e.to_string())
    }
    pub fn find(&self, id: &str) -> Option<&Rule> {
        self.rules.iter().find(|r| r.id == id)
    }
    /// Every fix a rule names must exist in the registry.
    pub fn check<C>(&self, fixes: &[Fix<C>]) -> Result<(), String> {
        for r in &self.rules {
            for f in &r.fixes {
                if !fixes.iter().any(|x| x.name == f) {
                    return Err(format!("rule {} references unknown fix {f}", r.id));
                }
            }
            if !r.ask.is_empty() && !r.maybe_deliberate && r.maybe_deliberate_if.is_empty() {
                return Err(format!("rule {} asks but is never maybe_deliberate", r.id));
            }
            if r.policy && !r.fixes.is_empty() {
                return Err(format!("rule {} is the organisation's but has fixes", r.id));
            }
        }
        Ok(())
    }

    /// The question a single fix run outside the rules (the agent's `apply_fix`) must end with instead of running
    /// `fix`: that of a rule naming it that asks for `findings`, or whose state wasn't found (then nothing shows the
    /// setting isn't the user's). Its yes goes to the rules run, which asks the same question. Nothing here takes an
    /// answer, so no caller can approve it.
    pub fn ask_before(&self, fix: &str, findings: &[Finding]) -> Option<NeedsUser> {
        let found = |id: &str| findings.iter().any(|f| !f.ok && f.id == id);
        let asking = self.rules.iter().filter(|r| !r.ask.is_empty() && r.fixes.iter().any(|f| f == fix));
        let rule = asking.map(|r| r.filled(&evidence_of(findings, &r.id))).find(|r| r.asks() || !found(&r.id))?;
        Some(rule.ask_user())
    }
}

pub struct Engine<'a, C> {
    pub rules: &'a Rules,
    pub probes: &'a [Probe<C>],
    pub fixes: &'a [Fix<C>],
}

/// Plain-language step, and a percentage only when there is a real one.
pub type Progress<'p> = &'p mut dyn FnMut(&str, Option<u8>);

impl<C: Host> Engine<'_, C> {
    pub fn diagnose(&self, ctx: &mut C, progress: Progress) -> (Vec<Finding>, Option<&Rule>) {
        let (found, rule) = self.walk(ctx, progress, &[]);
        (found.into_iter().map(|(_, f)| f).collect(), rule)
    }

    /// The root cause's rule, filled with its finding's evidence (its `maybe_deliberate` decided); None: healthy.
    pub fn cause(&self, ctx: &mut C) -> Option<Rule> {
        let (found, rule) = self.diagnose(ctx, &mut |_, _| {});
        rule.map(|r| r.filled(&evidence_of(&found, &r.id)))
    }

    /// Findings tagged with the index of the probe that made them. `skip`: causes already handled (the user chose to
    /// keep them), passed over for the next one. An `advisory` finding doesn't stop the walk: it is the cause only when
    /// nothing else is and its `requires` don't hold.
    fn walk(&self, ctx: &mut C, progress: Progress, skip: &[String]) -> (Vec<(usize, Finding)>, Option<&Rule>) {
        let mut out = vec![];
        let mut advisory = None;
        for (i, p) in self.probes.iter().enumerate() {
            progress(p.description, Some((i * 100 / self.probes.len()) as u8));
            let fs = (p.run)(ctx);
            let hits: Vec<&Rule> = fs.iter().filter(|f| !f.ok && !skip.contains(&f.id)).filter_map(|f| self.rules.find(&f.id)).collect();
            out.extend(fs.into_iter().map(|f| (i, f)));
            if let Some(hit) = hits.iter().find(|r| !r.advisory) {
                return (out, Some(*hit));
            }
            advisory = advisory.or(hits.first().copied());
        }
        let holds = |r: &Rule| r.requires.iter().all(|id| out.iter().any(|(_, f)| f.ok && f.id == *id));
        let cause = advisory.filter(|r| !holds(r));
        (out, cause)
    }

    /// What `advisory` rules found that isn't the cause: each one's problem, then its steps (the result's `tips`).
    fn notes<'f>(&self, findings: impl IntoIterator<Item = &'f Finding>) -> Vec<String> {
        let found = findings.into_iter().filter(|f| !f.ok).filter_map(|f| Some(self.rules.find(&f.id).filter(|r| r.advisory)?.filled(&f.evidence)));
        found.flat_map(|r| [vec![r.problem], r.steps].concat()).collect()
    }

    /// Right after a repair: while the cause is one that clears by itself (WiFi re-joining, DHCP), re-check every POLL
    /// for up to SETTLE, so a slow reconnect isn't mistaken for the next fault.
    #[allow(clippy::type_complexity)]
    /// `resample`: how long a `noisy` cause without a `wait` line is re-sampled (zero: not at all).
    fn settle<'r>(&'r self, ctx: &mut C, mut found: Vec<(usize, Finding)>, mut rule: Option<&'r Rule>, progress: Progress, skip: &[String], resample: Duration) -> (Vec<(usize, Finding)>, Option<&'r Rule>) {
        let start = ctx.now();
        let mut said = "";
        while let Some(w) = rule.filter(|x| !x.wait.is_empty() || (x.noisy && !resample.is_zero())) {
            let span = if w.wait.is_empty() { resample } else { SETTLE };
            if ctx.now() >= start + span || crate::cancelled() {
                break;
            }
            let line = if w.wait.is_empty() { RECHECK } else { w.wait.as_str() };
            if said != line {
                progress(line, None);
                said = line;
            }
            ctx.sleep(POLL);
            (found, rule) = self.walk(ctx, &mut |_, _| {}, skip);
        }
        (found, rule)
    }

    pub fn report_diagnosis(&self, ctx: &mut C, run_id: &str, progress: Progress) -> Report {
        let (findings, rule) = self.diagnose(ctx, progress);
        let mut r = base(run_id, findings);
        match rule {
            None => {
                let notes = self.notes(&r.findings);
                self.healthy(&mut r, notes);
            }
            Some(rule) => {
                let rule = &rule.filled(&evidence_of(&r.findings, &rule.id));
                r.root_cause = Some(rule.id.clone());
                // Contract has no "broken but fixable" status; failed + hint until a fix run.
                r.status = if rule.fixes.is_empty() { outcome(rule, &r.findings, false) } else { Status::Failed };
                r.summary = rule.problem.clone();
                if !rule.fixes.is_empty() {
                    // A rule that may still end with the user (hardware, a switch only they can flip) only promises a try.
                    r.summary.push_str(if rule.status == Status::Failed { " Autoheal can fix this for you." } else { " Autoheal can try to repair it first." });
                }
                r.steps_for_user = rule.steps.clone();
                r.os_limit = rule.os_limit == Some(true);
            }
        }
        r
    }

    /// Fixes until nothing is wrong. The report's `findings` are the state after the repair (the last diagnosis); a
    /// check that failed before carries `before_ok: false`, and reads as resolved once a fix that stayed cleared it.
    pub fn fix(&self, ctx: &mut C, run_id: &str, journal: &mut Journal, progress: Progress) -> Report {
        self.fix_as(ctx, run_id, journal, progress, true)
    }

    /// `fix` with nobody to ask (the background heal): a fix the re-check still flags is undone, noisy or not.
    pub fn fix_unattended(&self, ctx: &mut C, run_id: &str, journal: &mut Journal, progress: Progress) -> Report {
        self.fix_as(ctx, run_id, journal, progress, false)
    }

    fn fix_as(&self, ctx: &mut C, run_id: &str, journal: &mut Journal, progress: Progress, interactive: bool) -> Report {
        let mut r = base(run_id, vec![]);
        let (mut before, mut after, mut fixed) = (vec![], vec![], vec![]);
        self.fix_rounds(ctx, journal, progress, &mut r, &mut before, &mut after, &mut fixed, interactive);
        r.findings = if r.actions.is_empty() { after.into_iter().map(|(_, f)| f).collect() } else { self.after_state(&before, after, &fixed) };
        r
    }

    /// Each probe's findings after the repair, paired one to one with the same probe's before it (when it made as many).
    fn after_state(&self, before: &[(usize, Finding)], after: Vec<(usize, Finding)>, fixed: &[String]) -> Vec<Finding> {
        let of = |v: &[(usize, Finding)], p: usize| v.iter().filter(|(i, _)| *i == p).count();
        let mut out = vec![];
        for (k, (p, mut f)) in after.iter().cloned().enumerate() {
            let nth = of(&after[..k], p);
            let was = before.iter().filter(|(i, _)| *i == p).nth(nth).map(|(_, b)| b).filter(|_| of(before, p) == of(&after, p));
            if let Some(b) = was.filter(|b| !b.ok) {
                f.before_ok = Some(false);
                if let Some(rule) = self.rules.find(&b.id).filter(|x| f.ok && fixed.contains(&x.id) && !x.resolved.is_empty()) {
                    f.summary = rule.filled(&b.evidence).resolved;
                }
            }
            out.push(f);
        }
        out
    }

    /// `before`/`after`: the first and the last diagnosis; `fixed`: root causes whose fix was applied and kept.
    #[allow(clippy::too_many_arguments)]
    fn fix_rounds(
        &self,
        ctx: &mut C,
        journal: &mut Journal,
        progress: Progress,
        r: &mut Report,
        before: &mut Vec<(usize, Finding)>,
        after: &mut Vec<(usize, Finding)>,
        fixed: &mut Vec<String>,
        interactive: bool,
    ) {
        // A noisy cause is re-sampled once, after its last fix; RESAMPLE is the whole run's budget for it.
        let mut budget = RESAMPLE;
        let mut tried: Vec<(String, String)> = vec![];
        // Questions (`Rule::question`) the user said yes to in this run (asked once for the whole fix chain). The question,
        // not the rule: the same rule naming another device (`driver.disabled`) asks again.
        let mut agreed: Vec<String> = vec![];
        // Rules whose `ask` the user said no to: handled, the walk goes on to the other causes. A run answering another
        // question of the same chain starts from the earlier noes, so it doesn't ask again; a new run forgets them.
        let mut declined: Vec<String> = if ctx.answering() {
            kept_before()
        } else {
            let _ = crate::take_question(KEPT_IDS);
            vec![]
        };
        let mut fixed_msgs: Vec<String> = vec![];
        // (cause, its `Rule::key`, action index, journal ids, fixed msg) of the last applied fix, to back it out if it
        // didn't help.
        let mut last: Option<(String, String, usize, Vec<String>, String)> = None;

        for round in 0..12 {
            let (mut found, mut rule) = self.walk(ctx, progress, &declined);
            if let Some((cause, key, ..)) = &last {
                let chain_done = |x: &Rule| x.fixes.iter().all(|f| tried.iter().any(|(c, t)| c == key && t == f));
                let window = if interactive && self.rules.find(cause).is_some_and(|x| x.noisy && chain_done(x)) { budget } else { Duration::ZERO };
                let t0 = ctx.now();
                (found, rule) = self.settle(ctx, found, rule, progress, &declined, window);
                budget = budget.saturating_sub(if window.is_zero() { Duration::ZERO } else { ctx.now() - t0 });
            }
            if round == 0 {
                *before = found.clone();
            }
            *after = found;
            if let Some((cause, key, ai, ids, msg)) = last.take() {
                // A noisy check still flagging it is no clear sign the fix failed: it stays, the user is asked at the end.
                let same = |x: &Rule| x.id == cause && x.filled(&evidence_of(after.iter().map(|(_, f)| f), &x.id)).key() == key;
                if rule.is_some_and(|x| same(x) && !(x.noisy && interactive)) {
                    self.back_out(ctx, journal, &ids, &mut r.actions[ai]);
                    fixed_msgs.retain(|m| *m != msg);
                    fixed.retain(|c| *c != cause);
                }
            }
            let kept = self.kept(&declined, after);
            let Some(rule) = rule else {
                let notes = self.notes(after.iter().map(|(_, f)| f));
                if fixed_msgs.is_empty() && kept.is_empty() {
                    self.healthy(r, notes);
                } else {
                    // What was changed, then the settings the user kept (not a fault: their choice).
                    r.status = if fixed_msgs.is_empty() { Status::Failed } else { Status::Fixed };
                    r.summary = [fixed_msgs.clone(), kept].concat().join(" ");
                    r.tips = notes;
                }
                return;
            };
            let rule = &rule.filled(&evidence_of(after.iter().map(|(_, f)| f), &rule.id));
            r.root_cause.get_or_insert_with(|| rule.id.clone());

            let key = rule.key();
            let next = rule.fixes.iter().find(|f| !tried.iter().any(|(c, t)| *c == key && t == *f));
            let Some(fix_name) = next else {
                if interactive && rule.noisy && fixed.contains(&rule.id) {
                    // Applied, and the check can't tell: say what was done and ask instead of declaring failure.
                    r.status = Status::NeedsUser;
                    r.summary = fixed_msgs.iter().chain(&kept).chain([&FASTER_Q.to_string()]).cloned().collect::<Vec<_>>().join(" ");
                    crate::ask_with(WORKS, FASTER_Q, &serde_json::json!({"rule": rule.id, "steps": rule.steps}));
                    r.needs_user = Some(NeedsUser { router: None, kind: WORKS.into(), ssid: None, query: None, prompt: FASTER_Q.into(), options: vec![] });
                    return;
                }
                let findings: Vec<Finding> = after.iter().map(|(_, f)| f.clone()).collect();
                r.status = outcome(rule, &findings, !fixed_msgs.is_empty());
                // What was changed first, the settings the user kept, then what is still wrong.
                r.summary = fixed_msgs.iter().chain(&kept).chain([&rule.problem]).cloned().collect::<Vec<_>>().join(" ");
                if r.status == Status::Failed {
                    // A fix the user said no to explains itself ("You chose to keep ..."); a kept setting is said above.
                    let declined = r.actions.last().filter(|a| a.status == ActionStatus::Skipped && a.summary.starts_with("You chose") && a.summary != KEPT);
                    r.summary.push(' ');
                    r.summary.push_str(declined.map_or("Autoheal could not fix this automatically.", |a| a.summary.as_str()));
                }
                r.steps_for_user = rule.steps.clone();
                r.os_limit = rule.os_limit == Some(true);
                return;
            };
            tried.push((key.clone(), fix_name.clone()));
            let Some(fix) = self.fixes.iter().find(|f| f.name == fix_name) else {
                continue; // Rules::check rejects this at load; skip defensively.
            };
            // Safe point: between fixes, every change so far is journaled; the caller rolls the run back.
            if crate::cancelled() {
                r.status = Status::Failed;
                r.summary = "Stopped before finishing.".into();
                return;
            }
            let before = journal.entries.len();
            let outcome = match self.consent(ctx, rule, &mut agreed) {
                Some(o) => {
                    if matches!(o, FixOutcome::Skipped(_)) {
                        // A no covers the whole chain: none of this rule's fixes runs, the walk goes on past it.
                        declined.push(rule.id.clone());
                        remember_kept(&declined);
                    }
                    o
                }
                None => {
                    progress(fix.description, None);
                    (fix.run)(ctx, journal)
                }
            };
            let ids: Vec<String> = journal.entries[before..].iter().map(|e| e.journal_id.clone()).collect();
            let (status, summary) = match &outcome {
                FixOutcome::Applied(s) | FixOutcome::NeedsReboot(s) => (ActionStatus::Applied, s.clone()),
                FixOutcome::Skipped(s) => (ActionStatus::Skipped, s.clone()),
                FixOutcome::Failed(s) => (ActionStatus::Failed, s.clone()),
                FixOutcome::NeedsUser(n) => (ActionStatus::Skipped, n.prompt.clone()),
            };
            let new_status = if status == ActionStatus::Failed { EntryStatus::Failed } else { EntryStatus::Applied };
            for id in &ids {
                journal.mark(id, new_status);
            }
            r.actions.push(Action { fix: fix.name.into(), status, journal_id: ids.last().cloned(), summary });
            match outcome {
                FixOutcome::Applied(_) => {
                    if !fixed_msgs.contains(&rule.fixed) {
                        fixed_msgs.push(rule.fixed.clone());
                    }
                    fixed.push(rule.id.clone());
                    last = Some((rule.id.clone(), key, r.actions.len() - 1, ids, rule.fixed.clone()));
                }
                FixOutcome::NeedsUser(n) => {
                    // Whatever it changed did not fix it (e.g. a mistyped password): put it back.
                    let idx = r.actions.len() - 1;
                    self.back_out(ctx, journal, &ids, &mut r.actions[idx]);
                    r.status = Status::NeedsUser;
                    r.summary = rule.problem.clone();
                    r.needs_user = Some(n);
                    r.steps_for_user = rule.steps.clone();
                    r.os_limit = rule.os_limit == Some(true);
                    return;
                }
                FixOutcome::NeedsReboot(_) => {
                    r.status = Status::NeedsReboot;
                    r.summary = format!("{} Please restart the computer to finish the repair.", rule.fixed);
                    return;
                }
                FixOutcome::Failed(_) => {
                    // Partial changes of a failed fix are backed out right away.
                    let idx = r.actions.len() - 1;
                    self.back_out(ctx, journal, &ids, &mut r.actions[idx]);
                    r.actions[idx].status = ActionStatus::Failed;
                }
                FixOutcome::Skipped(_) => {}
            }
        }
        r.status = Status::Failed;
        r.summary = "Autoheal tried several repairs but the problem keeps coming back.".into();
    }

    /// "<problem> You chose to keep your setting as it is." for each declined cause still found.
    fn kept(&self, declined: &[String], found: &[(usize, Finding)]) -> Vec<String> {
        let still = found.iter().filter(|(_, f)| !f.ok && declined.contains(&f.id));
        still.filter_map(|(_, f)| Some(format!("{} {KEPT}", self.rules.find(&f.id)?.filled(&f.evidence).problem))).collect()
    }

    /// For a rule that `asks`: None when its fix may run (the user said yes to exactly this question, in this run),
    /// else what stands in for the fix: the question, or the user's no.
    fn consent(&self, ctx: &mut C, rule: &Rule, agreed: &mut Vec<String>) -> Option<FixOutcome> {
        if !rule.asks() || agreed.contains(&rule.question()) {
            return None;
        }
        let answer = ctx.answer(ASK);
        if answer.as_deref().is_some_and(|a| !crate::is_yes(a)) {
            // The no answers only the question this user was asked; another rule's question is still asked.
            if crate::take_question(ASK) == Some(rule.question()) {
                return Some(FixOutcome::Skipped(KEPT.into()));
            }
            return Some(FixOutcome::NeedsUser(rule.ask_user()));
        }
        if !crate::approved(answer.as_ref(), ASK, &rule.question()) {
            return Some(FixOutcome::NeedsUser(rule.ask_user()));
        }
        agreed.push(rule.question());
        None
    }

    fn back_out(&self, ctx: &mut C, journal: &mut Journal, ids: &[String], action: &mut Action) {
        let mut any = false;
        for id in ids.iter().rev() {
            let Some(e) = journal.entries.iter().find(|e| &e.journal_id == id).cloned() else { continue };
            if ctx.undo(&e.undo).is_ok() {
                journal.mark(id, EntryStatus::RolledBack);
                any = true;
            }
        }
        if any {
            action.status = ActionStatus::RolledBack;
            action.summary.push_str(" (did not help, so it was undone)");
        }
    }

    /// `notes`: what advisory rules found, before the healthy tips.
    fn healthy(&self, r: &mut Report, notes: Vec<String>) {
        r.status = Status::Healthy;
        r.summary = self.rules.healthy.clone();
        r.tips = [notes, self.rules.healthy_tips.clone()].concat();
    }
}

/// Undo every applied change of a run, newest first; returns its report with those actions marked rolled_back.
pub fn rollback<C: Host>(ctx: &mut C, run_id: &str) -> Result<Report, String> {
    let mut j = Journal::load(crate::data_dir().join("journal"), run_id).map_err(|_| "That repair made no changes that can be undone.".to_string())?;
    let mut errors = vec![];
    for e in j.undoable() {
        match ctx.undo(&e.undo) {
            Ok(()) => j.mark(&e.journal_id, EntryStatus::RolledBack),
            Err(err) => errors.push(format!("{}: {err}", e.journal_id)),
        }
    }
    let dir = crate::reports_dir();
    // Runs kept out of history (lab tool calls) have only a journal: answer with what the journal says.
    let saved = crate::load_report(&dir, run_id).ok();
    let mut r = saved.clone().unwrap_or_else(|| {
        let mut r = crate::failed_report("internet", "Undid the changes of this run.");
        r.run_id = run_id.into();
        r.actions = j.entries.iter().map(|e| Action { fix: e.fix.clone(), status: ActionStatus::Applied, journal_id: Some(e.journal_id.clone()), summary: String::new() }).collect();
        r
    });
    for a in &mut r.actions {
        if j.entries.iter().any(|e| Some(&e.journal_id) == a.journal_id.as_ref() && e.status == EntryStatus::RolledBack) {
            a.status = ActionStatus::RolledBack;
        }
    }
    undone(&mut r, !errors.is_empty());
    if saved.is_some() {
        let _ = crate::save_report(&dir, &r);
    }
    Ok(r)
}

/// The report after its Undo. A question it still asked ("Done. Does it work now?") no longer stands: it goes, and the
/// answer says what Undo did (it was "Done. Does it work now? Autoheal put back what it could…", Jetson lab
/// 2026-12-12). `failed`: some change could not be put back; the caller still gets which actions are back.
pub fn undone(r: &mut Report, failed: bool) {
    let asked = r.needs_user.take().is_some();
    r.summary = match (asked, failed) {
        (true, true) => "Autoheal put back what it could, but some changes could not be undone.".into(),
        (true, false) => "Undid the changes of this run.".into(),
        (false, true) => format!("{} Autoheal put back what it could, but some changes could not be undone.", r.summary),
        (false, false) => return,
    };
}

/// Quick check: the failing findings of a read-only probe subset that have a rule, one flag per root cause.
pub fn flags(category: &str, rules: &Rules, findings: &[Finding]) -> Vec<Flag> {
    let mut out: Vec<Flag> = vec![];
    for (f, r) in findings.iter().filter(|f| !f.ok).filter_map(|f| Some((f, rules.find(&f.id)?))) {
        if !out.iter().any(|x| x.root_cause == r.id) {
            let r = r.filled(&f.evidence);
            out.push(Flag { maybe_deliberate: r.maybe_deliberate, policy: r.policy, ..Flag::new(category, &r.id, &r.title, &r.problem) });
        }
    }
    out
}

/// How a run on `rule` ends when no fix (is left to) help. "Not your computer" needs the rule's positive evidence in
/// `findings`, and never follows a repair of this computer that stayed in place: right after one, a failing check more
/// likely means the computer hasn't finished coming back than that the internet is down.
fn outcome(rule: &Rule, findings: &[Finding], repaired: bool) -> Status {
    let evidence = rule.requires.iter().all(|id| findings.iter().any(|f| f.ok && f.id == *id));
    if rule.status == Status::NotYourFault && (repaired || !evidence) { Status::Failed } else { rule.status }
}

fn base(run_id: &str, findings: Vec<Finding>) -> Report {
    Report {
        run_id: run_id.into(),
        category: "internet".into(),
        status: Status::Healthy,
        summary: String::new(),
        root_cause: None,
        findings,
        actions: vec![],
        needs_user: None,
        steps_for_user: vec![],
        tips: vec![],
        os_limit: false,
        user: None,
        stopped: false,
        details: String::new(),
        steps_reason: None,
    }
}

#[cfg(test)]
mod tests {

    /// After Undo, "Done. Does it work now?" no longer stands (Jetson lab 2026-12-12).
    #[test]
    fn undo_drops_the_question_it_asked() {
        let mut r = crate::failed_report("audio", "Done. Does it work now?");
        r.needs_user = Some(NeedsUser { router: None, kind: WORKS.into(), ssid: None, query: None, prompt: "Done. Does it work now?".into(), options: vec![] });
        let (mut a, mut b) = (r.clone(), r.clone());
        undone(&mut a, true);
        undone(&mut b, false);
        assert_eq!((a.summary.as_str(), a.needs_user.is_none()), ("Autoheal put back what it could, but some changes could not be undone.", true));
        assert_eq!(b.summary, "Undid the changes of this run.");
        let mut c = crate::failed_report("audio", "I started the sound service again.");
        undone(&mut c, false);
        assert_eq!(c.summary, "I started the sound service again.", "nothing asked: the result stays");
        undone(&mut c, true);
        assert!(c.summary.starts_with("I started the sound service again. Autoheal put back what it could"));
    }
    use super::*;
    use crate::Layer;
    use serde_json::json;

    /// Fake machine: a set of broken things; probes report them, fixes clear them. Fake clock: `sleep` only advances it.
    #[derive(Default)]
    struct Fake {
        broken: Vec<&'static str>,
        undone: Vec<Undo>,
        clock: Duration,
        /// Switching WiFi on takes this long before the internet answers (re-joining, DHCP).
        rejoin: Duration,
        offline_until: Duration,
        answers: std::collections::HashMap<String, String>,
    }
    static EPOCH: std::sync::LazyLock<Instant> = std::sync::LazyLock::new(Instant::now);
    impl Host for Fake {
        fn undo(&mut self, u: &Undo) -> Result<(), String> {
            self.undone.push(u.clone());
            Ok(())
        }
        fn now(&self) -> Instant {
            *EPOCH + self.clock
        }
        fn sleep(&mut self, d: Duration) {
            self.clock += d;
        }
        fn answer(&self, kind: &str) -> Option<String> {
            self.answers.get(kind).cloned()
        }
        fn answering(&self) -> bool {
            !self.answers.is_empty()
        }
    }
    fn probe_radio(c: &mut Fake) -> Vec<Finding> {
        vec![if c.broken.contains(&"radio") {
            Finding::bad("wlan.radio_off", Layer::Local, "radio off", json!({}))
        } else {
            Finding::ok("wlan.radio", Layer::Local, "radio on", json!({}))
        }]
    }
    fn probe_dns(c: &mut Fake) -> Vec<Finding> {
        vec![Finding { ok: !c.broken.contains(&"dns"), ..Finding::ok("dns.unreachable", Layer::Dns, "dns", json!({})) }]
    }
    fn probe_gateway(c: &mut Fake) -> Vec<Finding> {
        vec![if c.broken.contains(&"gateway") {
            Finding::bad("ip.gateway_unreachable", Layer::Ip, "router silent", json!({}))
        } else {
            Finding::ok("ip.gateway", Layer::Ip, "router answers", json!({}))
        }]
    }
    fn probe_net(c: &mut Fake) -> Vec<Finding> {
        let ok = !c.broken.contains(&"upstream") && c.clock >= c.offline_until;
        vec![Finding { ok, ..Finding::ok("internet.unreachable", Layer::Upstream, "", json!({})) }]
    }
    fn fix_radio(c: &mut Fake, j: &mut Journal) -> FixOutcome {
        j.record("radio_on", Undo::Radio { iface: "g".into(), on: false }).unwrap();
        c.broken.retain(|b| *b != "radio");
        c.offline_until = c.clock + c.rejoin;
        FixOutcome::Applied("radio on".into())
    }
    fn fix_dns_noop(_: &mut Fake, j: &mut Journal) -> FixOutcome {
        j.record("reset_dns", Undo::Ps { script: "restore dns".into() }).unwrap();
        FixOutcome::Applied("reset".into())
    }
    fn fix_dns_real(c: &mut Fake, _: &mut Journal) -> FixOutcome {
        c.broken.retain(|b| *b != "dns");
        FixOutcome::Applied("public dns".into())
    }
    fn fix_pw(_: &mut Fake, j: &mut Journal) -> FixOutcome {
        j.record("radio_on", Undo::Ps { script: "restore profile".into() }).unwrap();
        FixOutcome::NeedsUser(NeedsUser { router: None, kind: "wifi_password".into(), options: vec![], ssid: Some("Home".into()), query: None, prompt: "Type it".into() })
    }

    const RULES: &str = r#"
healthy = "All good."
healthy_tips = ["Restart the router."]
[[rule]]
id = "wlan.radio_off"
fixes = ["radio_on"]
problem = "WiFi was switched off."
fixed = "I switched WiFi back on."
resolved = "WiFi was switched off · switched back on"
[[rule]]
id = "dns.unreachable"
fixes = ["reset_dns", "public_dns"]
problem = "Names don't resolve."
fixed = "I fixed name lookup."
[[rule]]
id = "internet.unreachable"
status = "not_your_fault"
wait = "Waiting for WiFi to reconnect…"
requires = ["ip.gateway"]
problem = "Your internet provider is down."
steps = ["Unplug the router for 30 seconds."]
"#;

    fn run(broken: Vec<&'static str>, fixes: &[Fix<Fake>]) -> (Report, Fake) {
        let (r, c, _) = run_on(Fake { broken, ..Default::default() }, fixes);
        (r, c)
    }

    /// Also returns the progress lines.
    fn run_on(mut ctx: Fake, fixes: &[Fix<Fake>]) -> (Report, Fake, Vec<String>) {
        let rules = Rules::parse(RULES).unwrap();
        let probes = [
            Probe { name: "radio", description: "Checking WiFi radio", run: probe_radio },
            Probe { name: "gateway", description: "Checking the router", run: probe_gateway },
            Probe { name: "dns", description: "Checking DNS", run: probe_dns },
            Probe { name: "net", description: "Checking internet", run: probe_net },
        ];
        rules.check(fixes).unwrap();
        let eng = Engine { rules: &rules, probes: &probes, fixes };
        let mut j = Journal::new("r1", None);
        let mut said = vec![];
        let rep = eng.fix(&mut ctx, "r1", &mut j, &mut |s, _| said.push(s.to_string()));
        (rep, ctx, said)
    }

    fn all_fixes() -> Vec<Fix<Fake>> {
        vec![
            Fix { name: "radio_on", description: "Turning WiFi on", run: fix_radio },
            Fix { name: "reset_dns", description: "Resetting DNS", run: fix_dns_noop },
            Fix { name: "public_dns", description: "Using public DNS", run: fix_dns_real },
        ]
    }

    #[test]
    fn os_limit_reaches_the_report_json() {
        let text = "healthy = \"ok\"\n[[rule]]\nid = \"wlan.radio_off\"\nstatus = \"needs_user\"\nos_limit = true\nproblem = \"Off.\"\nsteps = [\"Switch it on.\"]\n";
        let rules = Rules::parse(text).unwrap();
        let probes = [Probe { name: "radio", description: "", run: probe_radio }];
        let eng = Engine { rules: &rules, probes: &probes, fixes: &[] };
        let mut ctx = Fake { broken: vec!["radio"], ..Default::default() };
        let diag = eng.report_diagnosis(&mut ctx, "r1", &mut |_, _| {});
        let fixed = eng.fix(&mut ctx, "r1", &mut Journal::new("r1", None), &mut |_, _| {});
        for r in [diag, fixed] {
            assert_eq!(serde_json::to_value(&r).unwrap()["os_limit"], true);
        }
        // Unset or false: left out of the JSON.
        let (r, _) = run(vec!["upstream"], &all_fixes());
        assert!(serde_json::to_value(&r).unwrap().get("os_limit").is_none());
    }

    #[test]
    fn diagnosis_promises_a_fix_only_when_the_fixes_end_it() {
        let rules = Rules::parse(&RULES.replace("problem = \"WiFi was switched off.\"", "status = \"needs_user\"\nproblem = \"WiFi was switched off.\"")).unwrap();
        let probes = [Probe { name: "radio", description: "Checking WiFi radio", run: probe_radio }, Probe { name: "dns", description: "Checking DNS", run: probe_dns }];
        let fixes = all_fixes();
        let eng = Engine { rules: &rules, probes: &probes, fixes: &fixes };
        let diag = |broken| eng.report_diagnosis(&mut Fake { broken, ..Default::default() }, "r1", &mut |_, _| {}).summary;
        assert_eq!(diag(vec!["radio"]), "WiFi was switched off. Autoheal can try to repair it first.");
        assert_eq!(diag(vec!["dns"]), "Names don't resolve. Autoheal can fix this for you.");
    }

    #[test]
    fn healthy_when_nothing_broken() {
        let (r, _) = run(vec![], &all_fixes());
        assert_eq!(r.status, Status::Healthy);
        assert_eq!(r.summary, "All good.");
        assert_eq!(r.tips, ["Restart the router."], "the healthy tips, apart from the short summary");
        assert!(r.actions.is_empty());
    }

    #[test]
    fn stacked_faults_fixed_in_layer_order_and_useless_fix_rolled_back() {
        let (r, ctx) = run(vec!["dns", "radio"], &all_fixes());
        assert_eq!(r.status, Status::Fixed);
        assert_eq!(r.root_cause.as_deref(), Some("wlan.radio_off"));
        let a: Vec<_> = r.actions.iter().map(|a| (a.fix.as_str(), a.status)).collect();
        assert_eq!(
            a,
            [("radio_on", ActionStatus::Applied), ("reset_dns", ActionStatus::RolledBack), ("public_dns", ActionStatus::Applied)]
        );
        assert_eq!(ctx.undone, [Undo::Ps { script: "restore dns".into() }]);
        assert_eq!(r.summary, "I switched WiFi back on. I fixed name lookup.");
        assert!(r.findings.iter().all(|f| f.ok), "findings are the state after the repair");
        assert_eq!(r.findings.len(), 4, "the last check walked every probe");
    }

    #[test]
    fn findings_are_the_state_after_the_fix() {
        let (r, _) = run(vec!["radio"], &all_fixes());
        assert_eq!(r.status, Status::Fixed);
        let radio = &r.findings[0];
        assert_eq!((radio.ok, radio.before_ok, radio.summary.as_str()), (true, Some(false), "WiFi was switched off · switched back on"));
        assert!(r.findings[1..].iter().all(|f| f.ok && f.before_ok.is_none()), "checks that were fine say nothing about before");
        let v = serde_json::to_value(&r.findings[1]).unwrap();
        assert!(v.get("before_ok").is_none(), "before_ok only where a check failed before");
        // A check that fails after a fix that didn't help stays a problem, in its own (present tense) words.
        let fixes = [Fix { name: "radio_on", description: "", run: fix_radio }, Fix { name: "reset_dns", description: "", run: fix_dns_noop }, Fix { name: "public_dns", description: "", run: fix_dns_noop }];
        let (r, _) = run(vec!["dns"], &fixes);
        let dns = r.findings.iter().find(|f| f.id == "dns.unreachable").unwrap();
        assert_eq!((dns.ok, dns.before_ok, dns.summary.as_str()), (false, Some(false), "dns"));
        // Diagnose-only and nothing-to-fix runs are unchanged.
        let (r, _) = run(vec![], &all_fixes());
        assert!(r.findings.iter().all(|f| f.before_ok.is_none()));
    }

    #[test]
    fn slow_reconnect_after_a_fix_is_waited_for() {
        let ctx = Fake { broken: vec!["radio"], rejoin: Duration::from_secs(11), ..Default::default() };
        let (r, ctx, said) = run_on(ctx, &all_fixes());
        assert_eq!((r.status, r.summary.as_str()), (Status::Fixed, "I switched WiFi back on."));
        assert!(ctx.clock >= Duration::from_secs(11) && ctx.clock < Duration::from_secs(16), "stops polling once healthy: {:?}", ctx.clock);
        assert_eq!(said.iter().filter(|s| s.starts_with("Waiting for WiFi")).count(), 1, "one plain progress line: {said:?}");
        assert!(r.findings.iter().all(|f| f.ok));
    }

    #[test]
    fn still_down_after_a_local_fix_is_never_not_your_fault() {
        let ctx = Fake { broken: vec!["radio"], rejoin: Duration::from_secs(3600), ..Default::default() };
        let (r, ctx, _) = run_on(ctx, &all_fixes());
        assert_eq!(r.status, Status::Failed);
        assert!(ctx.clock >= SETTLE && ctx.clock < SETTLE + POLL * 2, "bounded wait: {:?}", ctx.clock);
        assert_eq!(r.summary, "I switched WiFi back on. Your internet provider is down. Autoheal could not fix this automatically.");
        assert_eq!(r.steps_for_user, ["Unplug the router for 30 seconds."]);
        assert_eq!(r.actions[0].status, ActionStatus::Applied, "the radio fix stays: it was right");
        assert_eq!(r.findings[0].summary, "WiFi was switched off · switched back on");
        assert!(!r.findings.last().unwrap().ok, "the internet check still fails");
    }

    #[test]
    fn not_your_fault_needs_upstream_evidence() {
        // The router answers, the internet behind it doesn't: not this computer.
        let (r, ctx) = run(vec!["upstream"], &all_fixes());
        assert_eq!(r.status, Status::NotYourFault);
        assert_eq!(ctx.clock, Duration::ZERO, "no repair, no wait");
        // The router doesn't answer either: no evidence the fault is beyond this computer.
        let (r, _) = run(vec!["upstream", "gateway"], &all_fixes());
        assert_eq!(r.status, Status::Failed);
        let rules = Rules::parse(RULES).unwrap();
        let probes = [Probe { name: "gateway", description: "", run: probe_gateway }, Probe { name: "net", description: "", run: probe_net }];
        let eng = Engine { rules: &rules, probes: &probes, fixes: &all_fixes() };
        let diag = |broken| eng.report_diagnosis(&mut Fake { broken, ..Default::default() }, "r1", &mut |_, _| {}).status;
        assert_eq!((diag(vec!["upstream"]), diag(vec!["upstream", "gateway"])), (Status::NotYourFault, Status::Failed));
    }

    #[test]
    fn upstream_is_not_your_fault() {
        let (r, _) = run(vec!["upstream"], &all_fixes());
        assert_eq!(r.status, Status::NotYourFault);
        assert_eq!(r.steps_for_user, ["Unplug the router for 30 seconds."]);
    }

    #[test]
    fn needs_user_stops_and_carries_prompt() {
        let fixes = [Fix { name: "radio_on", description: "", run: fix_pw }, Fix { name: "reset_dns", description: "", run: fix_dns_noop }, Fix { name: "public_dns", description: "", run: fix_dns_real }];
        let (r, ctx) = run(vec!["radio"], &fixes);
        assert_eq!(r.status, Status::NeedsUser);
        assert_eq!(r.needs_user.unwrap().ssid.as_deref(), Some("Home"));
        assert_eq!(ctx.undone, [Undo::Ps { script: "restore profile".into() }], "changes of a fix that needs the user are undone");
        assert_eq!(r.actions[0].status, ActionStatus::RolledBack);
    }

    #[test]
    fn exhausted_chain_fails_with_steps() {
        let fixes = [Fix { name: "radio_on", description: "", run: fix_radio }, Fix { name: "reset_dns", description: "", run: fix_dns_noop }, Fix { name: "public_dns", description: "", run: fix_dns_noop }];
        let (r, _) = run(vec!["dns"], &fixes);
        assert_eq!(r.status, Status::Failed);
        assert!(r.actions.iter().all(|a| a.status == ActionStatus::RolledBack));
    }

    /// Issue #1: a noisy check (slow.*) still flags the cause after its fixes ran: re-sampled for a short while, the
    /// fixes stay, and the user is asked "Is it faster now?" instead of being told it failed.
    #[test]
    fn noisy_check_still_flagging_asks_instead_of_failing() {
        let rules = Rules::parse(&RULES.replace("problem = \"Names don't resolve.\"", "noisy = true\nproblem = \"Names don't resolve.\"")).unwrap();
        let probes = [Probe { name: "dns", description: "", run: probe_dns }];
        let fixes = [Fix { name: "radio_on", description: "", run: fix_radio }, Fix { name: "reset_dns", description: "", run: fix_dns_noop }, Fix { name: "public_dns", description: "", run: fix_dns_noop }];
        let eng = Engine { rules: &rules, probes: &probes, fixes: &fixes };
        let mut ctx = Fake { broken: vec!["dns"], ..Default::default() };
        let mut said = vec![];
        let r = eng.fix(&mut ctx, "r1", &mut Journal::new("r1", None), &mut |s, _| said.push(s.to_string()));
        assert_eq!(r.status, Status::NeedsUser, "{r:?}");
        let n = r.needs_user.unwrap();
        assert_eq!((n.kind.as_str(), n.prompt.as_str()), (WORKS, FASTER_Q));
        assert_eq!(r.summary, format!("I fixed name lookup. {FASTER_Q}"));
        assert!(r.actions.iter().all(|a| a.status == ActionStatus::Applied), "nothing undone on an unclear signal");
        assert!(ctx.undone.is_empty());
        assert!(said.iter().any(|s| s == RECHECK) && ctx.clock >= RESAMPLE, "re-sampled before it counted");
        assert!(ctx.clock < RESAMPLE + POLL * 2, "one window after the last fix, not one per fix: {:?}", ctx.clock);
        // The background heal has nobody to ask: the old way, undone and failed, no waiting.
        let mut bg = Fake { broken: vec!["dns"], ..Default::default() };
        let r = eng.fix_unattended(&mut bg, "r2", &mut Journal::new("r2", None), &mut |_, _| {});
        assert_eq!((r.status, r.needs_user.is_none(), bg.clock), (Status::Failed, true, Duration::ZERO));
        assert!(r.actions.iter().all(|a| a.status == ActionStatus::RolledBack));
    }

    #[test]
    fn declined_fix_is_skipped_and_explained() {
        fn declined(_: &mut Fake, _: &mut Journal) -> FixOutcome {
            FixOutcome::Skipped("You chose to keep it.".into())
        }
        let fixes = [Fix { name: "radio_on", description: "", run: fix_radio }, Fix { name: "reset_dns", description: "", run: declined }, Fix { name: "public_dns", description: "", run: declined }];
        let (r, _) = run(vec!["dns"], &fixes);
        assert_eq!((r.status, r.summary.as_str()), (Status::Failed, "Names don't resolve. You chose to keep it."));
        assert!(r.actions.iter().all(|a| a.status == ActionStatus::Skipped));
    }

    /// Quoted ids after `marker` in Rust source, e.g. `Finding::bad("x"` -> x.
    fn ids_after(src: &str, marker: &str) -> Vec<String> {
        src.split(marker).skip(1).filter(|s| s.starts_with('"')).filter_map(|s| Some(s.split('"').nth(1)?.to_string())).collect()
    }

    /// The real rules file against the Windows probe/fix sources (which only compile on Windows).
    #[test]
    fn internet_rules_match_probes_fixes_and_lab_faults() {
        let rules = Rules::parse(include_str!("../../../rules/internet.toml")).unwrap();
        let probes = include_str!("win/probes.rs");
        let fixes = ids_after(include_str!("win/fixes.rs"), "Fix { name: ");
        let mut bad = ids_after(probes, "Finding::bad(");
        bad.extend(crate::router::CAUSES.iter().chain(&["dns.unreachable"]).map(|s| s.to_string()));
        for id in &bad {
            assert!(rules.find(id).is_some(), "probe emits {id} but no rule handles it");
        }
        let oks = ids_after(probes, "Finding::ok(");
        for r in &rules.rules {
            assert!(bad.contains(&r.id), "rule {} matches no probe finding", r.id);
            assert!(!r.problem.is_empty());
            assert!(r.fixes.is_empty() || !r.fixed.is_empty(), "rule {} needs a `fixed` message", r.id);
            assert!(r.fixes.is_empty() || !r.resolved.is_empty(), "rule {} needs a `resolved` line", r.id);
            assert!(r.requires.iter().all(|id| oks.contains(id)), "rule {} requires a finding no probe reports", r.id);
            assert!(r.status == Status::Failed || !r.steps.is_empty(), "rule {} ends with the user but gives no steps", r.id);
            for f in &r.fixes {
                assert!(fixes.contains(f), "rule {} references unknown fix {f}", r.id);
            }
        }
        // DESIGN.md lab fault -> root cause the engine reports, its fix chain, and the end status if fixes run out.
        let table: &[(&str, &str, &str, Status)] = &[
            ("location_off", "wlan.location_off", "enable_location", Status::NeedsUser),
            ("radio_off", "wlan.radio_off", "radio_on", Status::Failed),
            ("airplane_mode", "wlan.radio_off", "airplane_off", Status::Failed),
            ("airplane_mode", "wlan.airplane_mode", "airplane_off", Status::Failed),
            ("airplane_mode", "wlan.airplane_mode", "radio_on", Status::Failed),
            ("adapter_disabled", "adapter.disabled", "enable_adapter", Status::Failed),
            // Disable-NetAdapter disables the device node too (CM_PROB_DISABLED), which the device probe sees first.
            ("adapter_disabled", "device.disabled", "enable_device", Status::Failed),
            ("device_disabled", "device.disabled", "enable_device", Status::Failed),
            ("driver_missing", "device.missing", "reinstall_driver", Status::Failed),
            ("driver_missing", "device.no_driver", "reinstall_driver", Status::Failed),
            ("driver_broken", "device.driver_error", "enable_driver_service", Status::Failed),
            ("wlansvc_stopped", "wlan.service_stopped", "start_wlan_service", Status::Failed),
            ("profile_missing", "wlan.no_profile", "connect_wifi", Status::NotYourFault),
            ("wrong_password", "wlan.auth_failed", "connect_wifi", Status::NeedsUser),
            ("wrong_password", "wlan.not_connected", "connect_wifi", Status::Failed),
            ("autoconnect_off", "wlan.autoconnect_off", "set_autoconnect", Status::Failed),
            ("ssid_absent", "wlan.ssid_absent", "connect_wifi", Status::NotYourFault),
            // A network used before is in range without a profile: ask for its password.
            ("ssid_absent", "wlan.no_profile", "connect_wifi", Status::NotYourFault),
            ("static_ip_bad", "ip.static_bad", "use_dhcp", Status::Failed),
            ("dns_bad", "dns.unreachable", "reset_dns", Status::Failed),
            ("proxy_bad", "proxy.dead", "disable_proxy", Status::Failed),
            ("hosts_hijack", "dns.hosts_hijack", "clean_hosts", Status::Failed),
            ("ipv4_unbound", "ip.ipv4_unbound", "enable_ipv4", Status::Failed),
            ("route_hijack", "ip.route_hijack", "remove_bad_routes", Status::Failed),
            ("firewall_block", "fw.outbound_block", "disable_block_rules", Status::Failed),
        ];
        for (fault, id, fix, status) in table {
            let r = rules.find(id).unwrap_or_else(|| panic!("{fault}: no rule {id}"));
            assert!(r.fixes.iter().any(|f| f == fix), "{fault}: {id} does not try {fix}");
            assert_eq!(r.status, *status, "{fault}: {id}");
        }
        let up = rules.find("internet.unreachable").unwrap();
        assert!(up.fixes.is_empty() && up.status == Status::NotYourFault, "upstream_no_internet");
        // Location is a privacy setting the user may keep off: never switched on without a yes.
        let loc = rules.find("wlan.location_off").unwrap();
        assert!(loc.filled(&json!({})).asks(), "wlan.location_off asks first");
    }

    #[test]
    fn unknown_fix_rejected() {
        let rules = Rules::parse(RULES).unwrap();
        assert!(rules.check::<Fake>(&all_fixes()[..1]).is_err());
    }

    #[test]
    fn json_contract_shape() {
        let (r, _) = run(vec!["radio"], &all_fixes());
        let v = serde_json::to_value(&r).unwrap();
        for k in ["run_id", "category", "status", "summary", "root_cause", "findings", "actions", "needs_user", "steps_for_user"] {
            assert!(v.get(k).is_some(), "missing {k}");
        }
        assert_eq!(v["status"], "fixed");
        assert_eq!(v["needs_user"], serde_json::Value::Null);
        assert_eq!(v["findings"][0]["layer"], "local");
        assert_eq!(v["actions"][0]["status"], "applied");
        assert_eq!(v["actions"][0]["journal_id"], "r1#1");
        let nu = serde_json::to_value(NeedsUser { router: None, kind: "wifi_password".into(), options: vec![], ssid: Some("Home".into()), query: None, prompt: "p".into() }).unwrap();
        assert_eq!(nu, json!({"kind": "wifi_password", "ssid": "Home", "prompt": "p"}));
    }

    #[test]
    fn rule_text_is_filled_from_the_finding() {
        let rules = Rules::parse(
            r#"healthy = "ok"
[[rule]]
id = "audio.site_mic_blocked"
title = "{site} can't use your microphone"
problem = "{browser} blocks {site}; {other} stays."
steps = ["Open {site} in {browser}."]
"#,
        )
        .unwrap();
        let f = Finding::bad("audio.site_mic_blocked", Layer::Local, "x", json!({"browser": "Microsoft Edge", "site": "Google Meet", "blocked": []}));
        let flags = flags("audio", &rules, &[f.clone()]);
        assert_eq!((flags[0].title.as_str(), flags[0].summary.as_str()), ("Google Meet can't use your microphone", "Microsoft Edge blocks Google Meet; {other} stays."));
        let r = rules.find("audio.site_mic_blocked").unwrap().filled(&f.evidence);
        assert_eq!(r.steps, ["Open Google Meet in Microsoft Edge."]);
        assert_eq!(evidence_of([&f], "audio.site_mic_blocked")["site"], "Google Meet");
    }

    /// WiFi and Bluetooth switched off (and the opt-in low brightness) may be on purpose: every OS's rule says so, and
    /// its flag carries it; a real fault doesn't.
    #[test]
    fn possibly_deliberate_states_are_marked_and_flagged_so() {
        let files = [
            (include_str!("../../../rules/internet.toml"), &["wlan.radio_off", "wlan.radio_hw_off", "wlan.airplane_mode"][..]),
            (include_str!("../../../rules/linux/internet.toml"), &["wlan.radio_off", "wlan.radio_hw_off"]),
            (include_str!("../../../rules/macos/internet.toml"), &["wlan.radio_off"]),
            (include_str!("../../../rules/bluetooth.toml"), &["bluetooth.off", "bluetooth.radio_hw_off", "bluetooth.airplane_mode"]),
            (include_str!("../../../rules/linux/bluetooth.toml"), &["bluetooth.off", "bluetooth.radio_hw_off", "bluetooth.airplane_mode"]),
            (include_str!("../../../rules/display.toml"), &["display.too_dark"]),
            (include_str!("../../../rules/linux/display.toml"), &["display.too_dark"]),
        ];
        for (text, ids) in files {
            let rules = Rules::parse(text).unwrap();
            for id in ids {
                // Switching the radio back on or brightening the screen is what the click asked for: no question.
                assert!(rules.find(id).unwrap().maybe_deliberate && rules.find(id).unwrap().ask.is_empty(), "{id}");
            }
        }
        let bt = Rules::parse(include_str!("../../../rules/bluetooth.toml")).unwrap();
        assert!(!bt.find("bluetooth.service_stopped").unwrap().maybe_deliberate);
        let f = |id: &str| flags("bluetooth", &bt, &[Finding::bad(id, Layer::Local, "x", json!({}))]).remove(0);
        assert!(f("bluetooth.off").maybe_deliberate);
        assert!(!f("bluetooth.service_stopped").maybe_deliberate);
    }

    /// Travel: a proxy someone set, and DNS servers typed in by hand, are only flagged by the watcher on every OS;
    /// the router's (DHCP) DNS servers are still repaired in the background.
    #[test]
    fn settings_the_user_chose_are_possibly_deliberate() {
        for text in [include_str!("../../../rules/internet.toml"), include_str!("../../../rules/linux/internet.toml"), include_str!("../../../rules/macos/internet.toml")] {
            let rules = Rules::parse(text).unwrap();
            assert!(rules.find("proxy.dead").unwrap().asks());
            let dns = rules.find("dns.unreachable").unwrap();
            assert!(!dns.maybe_deliberate && dns.maybe_deliberate_if == "manual");
            assert!(dns.filled(&json!({"manual": true})).asks() && !dns.filled(&json!({"manual": false})).asks());
            let flag = |manual: bool| flags("internet", &rules, &[Finding::bad("dns.unreachable", Layer::Dns, "x", json!({"manual": manual}))]).remove(0);
            assert!(flag(true).maybe_deliberate && !flag(false).maybe_deliberate);
            assert!(!dns.filled(&json!({})).maybe_deliberate, "no evidence: the router's");
        }
        // Power saver / Low Power Mode may be the user's choice too (also left out of every OS's quick check).
        for text in [include_str!("../../../rules/slow.toml"), include_str!("../../../rules/linux/slow.toml"), include_str!("../../../rules/macos/slow.toml")] {
            let r = Rules::parse(text).unwrap();
            let p = r.find("slow.power_saver").unwrap();
            assert!(p.asks() && !p.fixes.is_empty(), "a click on Slow asks before changing it");
        }
    }

    /// The internet check: answers unless "offline" (then it can't tell: no finding).
    fn probe_online(c: &mut Fake) -> Vec<Finding> {
        if c.broken.contains(&"offline") { vec![] } else { vec![Finding::ok("internet.ok", Layer::Upstream, "", json!({}))] }
    }
    /// The router probe's advisories.
    fn probe_quality(c: &mut Fake) -> Vec<Finding> {
        let ids = [("weak", "wlan.weak_signal"), ("crowded", "wlan.crowded_channel"), ("nat", "router.double_nat")];
        ids.iter().filter(|(b, _)| c.broken.contains(b)).map(|(_, id)| Finding::bad(id, Layer::Association, "", json!({}))).collect()
    }

    /// A weak or crowded WiFi and two routers in a row slow the internet but never stop it: while it works they are
    /// a note under the healthy or fixed result (its tips), never the cause, so the watcher doesn't flag them either.
    #[test]
    fn advisories_never_override_a_working_internet_on_every_os() {
        let files = [include_str!("../../../rules/internet.toml"), include_str!("../../../rules/linux/internet.toml"), include_str!("../../../rules/macos/internet.toml")];
        for text in files {
            let rules = Rules::parse(text).unwrap();
            for id in ["wlan.weak_signal", "wlan.crowded_channel", "router.double_nat"] {
                assert!(rules.find(id).unwrap().advisory, "{id}");
            }
            assert!(!rules.rules.iter().any(|r| r.advisory && !r.fixes.is_empty()), "an advisory has nothing to repair");
            let note = |id: &str| {
                let r = rules.find(id).unwrap();
                [vec![r.problem.clone()], r.steps.clone()].concat()
            };
            let probes = [
                Probe { name: "radio", description: "", run: probe_radio },
                Probe { name: "dns", description: "", run: probe_dns },
                Probe { name: "net", description: "", run: probe_online },
                Probe { name: "router", description: "", run: probe_quality },
            ];
            let fixes = [Fix { name: "radio_on", description: "", run: fix_radio }, Fix { name: "reset_dns", description: "", run: fix_dns_real }];
            let eng = Engine { rules: &rules, probes: &probes, fixes: &fixes };
            let fix = |broken: Vec<&'static str>| eng.fix(&mut Fake { broken, ..Default::default() }, "r1", &mut Journal::new("r1", None), &mut |_, _| {});
            let diag = |broken: Vec<&'static str>| eng.report_diagnosis(&mut Fake { broken, ..Default::default() }, "r1", &mut |_, _| {});
            let cause = |broken: Vec<&'static str>| eng.cause(&mut Fake { broken, ..Default::default() }).map(|r| r.id);

            // Fixed, and still a weak signal: fixed, the advisory a note under it.
            let r = fix(vec!["radio", "weak"]);
            assert_eq!((r.status, r.root_cause.as_deref()), (Status::Fixed, Some("wlan.radio_off")));
            assert_eq!(r.summary, rules.find("wlan.radio_off").unwrap().fixed);
            assert_eq!((r.tips.clone(), r.needs_user.clone(), r.steps_for_user.len()), (note("wlan.weak_signal"), None, 0));
            assert!(r.findings.iter().any(|f| f.id == "wlan.weak_signal" && !f.ok), "still among the checks");

            // Healthy and a crowded channel (and two routers): healthy, the advisories first among its tips.
            for r in [fix(vec!["crowded", "nat"]), diag(vec!["crowded", "nat"])] {
                assert_eq!((r.status, r.summary.as_str(), r.root_cause), (Status::Healthy, rules.healthy.as_str(), None));
                assert_eq!(r.tips, [note("wlan.crowded_channel"), note("router.double_nat"), rules.healthy_tips.clone()].concat());
            }
            // The watcher's background heal finds nothing to do (`auto_heal` None: its flag clears).
            assert_eq!(cause(vec!["weak", "crowded", "nat"]), None);

            // Offline: the advisory is the cause only when nothing else is.
            let r = fix(vec!["offline", "weak"]);
            assert_eq!((r.status, r.root_cause.as_deref(), r.tips.len()), (Status::NeedsUser, Some("wlan.weak_signal"), 0));
            assert_eq!((r.summary.clone(), r.steps_for_user.clone()), (note("wlan.weak_signal")[0].clone(), note("wlan.weak_signal")[1..].to_vec()));
            assert_eq!(diag(vec!["offline", "weak"]).status, Status::NeedsUser);
            assert_eq!(cause(vec!["offline", "weak"]).as_deref(), Some("wlan.weak_signal"));
            assert_eq!(cause(vec!["offline", "weak", "dns"]).as_deref(), Some("dns.unreachable"), "a real cause first");
            let probes = [Probe { name: "router", description: "", run: probe_quality }, Probe { name: "dns", description: "", run: probe_dns }];
            let eng = Engine { rules: &rules, probes: &probes, fixes: &fixes };
            let first = eng.cause(&mut Fake { broken: vec!["weak", "dns"], ..Default::default() }).map(|r| r.id);
            assert_eq!(first.as_deref(), Some("dns.unreachable"), "even when an advisory comes first");
        }
    }

    fn probe_pointer(c: &mut Fake) -> Vec<Finding> {
        let mut out = vec![Finding::ok("pointer.devices", Layer::Local, "found", json!({}))];
        if c.broken.contains(&"fast") {
            out.push(Finding::bad("pointer.speed_extreme", Layer::Local, "fastest", json!({"mouse": 3.0})));
        }
        if c.broken.contains(&"mouse") {
            out.push(Finding::bad("pointer.mouse_not_working", Layer::Local, "mouse", json!({})));
        }
        out
    }

    /// Issue #53: the pointer speed at either end (macOS 27.3, set on purpose) is a neutral tip under a click on Pointer,
    /// never its cause, and never a background flag; a real fault in the same run is still the cause.
    #[test]
    fn an_extreme_pointer_speed_is_only_a_tip() {
        for text in [include_str!("../../../rules/macos/pointer.toml"), include_str!("../../../rules/linux/pointer.toml")] {
            let rules = Rules::parse(text).unwrap();
            let rule = rules.find("pointer.speed_extreme").unwrap();
            assert!(rule.advisory && rule.maybe_deliberate && rule.fixes.is_empty());
            assert!(rule.problem.starts_with("Your pointer speed is set to the fastest or slowest setting."), "{}", rule.problem);
            let probes = [Probe { name: "pointer", description: "", run: probe_pointer }];
            let eng = Engine { rules: &rules, probes: &probes, fixes: &[] };
            let tip = [vec![rule.problem.clone()], rule.steps.clone()].concat();
            let fix = eng.fix(&mut Fake { broken: vec!["fast"], ..Default::default() }, "p1", &mut Journal::new("p1", None), &mut |_, _| {});
            let diag = eng.report_diagnosis(&mut Fake { broken: vec!["fast"], ..Default::default() }, "p2", &mut |_, _| {});
            for r in [fix, diag] {
                assert_eq!((r.status, r.root_cause.clone()), (Status::Healthy, None));
                assert_eq!(r.tips[..tip.len()], tip[..], "the tip first, then the healthy tips");
                assert!(r.findings.iter().any(|f| f.id == "pointer.speed_extreme" && !f.ok), "the finding stays for Ask Autoheal");
            }
            if rules.find("pointer.mouse_not_working").is_some() {
                let cause = eng.cause(&mut Fake { broken: vec!["fast", "mouse"], ..Default::default() }).map(|r| r.id);
                assert_eq!(cause.as_deref(), Some("pointer.mouse_not_working"), "a real fault is still the cause");
            }
            let found = flags("pointer", &rules, &[Finding::bad("pointer.speed_extreme", Layer::Local, "x", json!({}))]);
            assert!(found.iter().all(|f| !crate::quick::deviates(&f.category, &f.root_cause, f.maybe_deliberate, f.policy, None)), "never raised before the user's baseline");
        }
    }

    /// This thread's own data folder for the questions asked (`crate::TEST_DATA`).
    fn scratch(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("autoheal-{name}-{}", std::process::id()));
        crate::TEST_DATA.set(Some(d.clone()));
        d
    }

    fn probe_power(c: &mut Fake) -> Vec<Finding> {
        vec![Finding { ok: !c.broken.contains(&"power"), ..Finding::ok("slow.power_saver", Layer::Local, "power", json!({})) }]
    }
    fn fix_power(c: &mut Fake, j: &mut Journal) -> FixOutcome {
        j.record("power", Undo::Ps { script: "power saver back on".into() }).unwrap();
        c.broken.retain(|b| *b != "power");
        FixOutcome::Applied("Balanced.".into())
    }

    /// Power saver (Windows), power-profiles-daemon (Linux), Low Power Mode (macOS): the user may have chosen it, so
    /// even a click on Slow asks first. Only a yes to that very question changes it; a no keeps it and says so.
    #[test]
    fn power_saver_asks_before_it_is_changed_on_every_os() {
        let dir = scratch("ask-power");
        let files = [(include_str!("../../../rules/slow.toml"), "balanced_power_plan"), (include_str!("../../../rules/linux/slow.toml"), "balanced_power"), (include_str!("../../../rules/macos/slow.toml"), "low_power_off")];
        for (text, fix) in files {
            let rules = Rules::parse(text).unwrap();
            let rule = rules.find("slow.power_saver").unwrap();
            let probes = [Probe { name: "power", description: "Checking power", run: probe_power }];
            let fixes = [Fix { name: fix, description: "Switching the power mode", run: fix_power }];
            let eng = Engine { rules: &rules, probes: &probes, fixes: &fixes };
            let run = |answer: Option<&str>| {
                let answers = answer.map(|a| [(ASK.to_string(), a.to_string())].into()).unwrap_or_default();
                let mut c = Fake { broken: vec!["power"], answers, ..Default::default() };
                let r = eng.fix(&mut c, "r1", &mut Journal::new("r1", None), &mut |_, _| {});
                (r, c.broken.contains(&"power"))
            };
            // No answer: the question, nothing changed.
            let (r, on) = run(None);
            let n = r.needs_user.clone().unwrap();
            assert_eq!((r.status, n.kind.as_str(), n.prompt.as_str(), on), (Status::NeedsUser, ASK, rule.ask.as_str(), true), "{fix}");
            assert_eq!(r.summary, rule.problem);
            // A yes to it: changed.
            let (r, on) = run(Some("yes"));
            assert_eq!((r.status, on, r.summary.as_str()), (Status::Fixed, false, rule.fixed.as_str()), "{fix}");
            // A yes with no question pending (that one is used up) only asks again: no change without a yes to it.
            let (r, on) = run(Some("yes"));
            assert_eq!((r.status, on), (Status::NeedsUser, true), "{fix}");
            // No: kept and said so; no question left behind.
            let (r, on) = run(Some("no"));
            assert_eq!((r.status, r.summary.clone(), on, r.needs_user), (Status::Failed, format!("{} {KEPT}", rule.problem), true, None), "{fix}");
            assert_eq!((r.actions.len(), r.actions[0].status, r.actions[0].summary.as_str()), (1, ActionStatus::Skipped, KEPT));
            assert_eq!(crate::take_question(ASK), None, "the no used the question up");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    fn probe_switched_off(c: &mut Fake) -> Vec<Finding> {
        let name = |b: &str| if b == "gpu" { "NVIDIA GeForce RTX 3070 Laptop GPU" } else { "Integrated Webcam" };
        match c.broken.first() {
            Some(b) => vec![Finding::bad("driver.disabled", Layer::Local, "off", json!({"name": name(b), "disabled": [{"id": b, "kind": "display"}]}))],
            None => vec![Finding::ok("driver.devices", Layer::Local, "", json!({}))],
        }
    }
    fn fix_switch_on(c: &mut Fake, j: &mut Journal) -> FixOutcome {
        j.record("enable_device", Undo::Ps { script: "Disable-PnpDevice".into() }).unwrap();
        c.broken.remove(0);
        FixOutcome::Applied("on".into())
    }

    /// A device switched off in Device Manager (the lab laptop's RTX 3070, off on purpose): named, asked about, never
    /// switched on without a yes to the question that named it. A yes to the graphics card doesn't switch on the
    /// camera that is off too: that one is asked about next.
    #[test]
    fn a_switched_off_device_is_asked_about_by_name() {
        let dir = scratch("ask-device");
        let rules = Rules::parse(include_str!("../../../rules/driver.toml")).unwrap();
        let rule = rules.find("driver.disabled").unwrap();
        assert!(rule.maybe_deliberate && rule.fixes == ["enable_device"]);
        let probes = [Probe { name: "driver_problems", description: "", run: probe_switched_off }];
        let fixes = [Fix { name: "enable_device", description: "", run: fix_switch_on }];
        let eng = Engine { rules: &rules, probes: &probes, fixes: &fixes };
        let run = |broken: Vec<&'static str>, answer: Option<&str>| {
            let answers = answer.map(|a| [(ASK.to_string(), a.to_string())].into()).unwrap_or_default();
            let mut c = Fake { broken, answers, ..Default::default() };
            let r = eng.fix(&mut c, "r1", &mut Journal::new("r1", None), &mut |_, _| {});
            (r, c.broken)
        };
        let (r, broken) = run(vec!["gpu", "cam"], None);
        assert_eq!(r.needs_user.unwrap().prompt, "The NVIDIA GeForce RTX 3070 Laptop GPU is switched off in Device Manager. Switch it on?");
        assert_eq!((r.status, r.summary.as_str(), broken.len(), r.actions[0].status), (Status::NeedsUser, "The NVIDIA GeForce RTX 3070 Laptop GPU is switched off in Device Manager.", 2, ActionStatus::Skipped));
        let (r, broken) = run(vec!["gpu", "cam"], Some("yes"));
        assert_eq!((r.status, broken), (Status::NeedsUser, vec!["cam"]), "only the graphics card: {r:?}");
        assert_eq!(r.needs_user.unwrap().prompt, "The Integrated Webcam is switched off in Device Manager. Switch it on?");
        assert_eq!(r.actions.iter().filter(|a| a.status == ActionStatus::Applied).count(), 1);
        let (r, broken) = run(vec!["cam"], Some("no"));
        assert_eq!((r.status, broken.len(), r.summary), (Status::Failed, 1, format!("The Integrated Webcam is switched off in Device Manager. {KEPT}")));
        let _ = std::fs::remove_dir_all(dir);
    }

    fn probe_disk(c: &mut Fake) -> Vec<Finding> {
        vec![Finding { ok: !c.broken.contains(&"disk"), ..Finding::ok("slow.disk_full", Layer::Local, "disk", json!({})) }]
    }
    /// Frees room only after its own yes (like emptying the Trash).
    fn fix_disk(c: &mut Fake, _: &mut Journal) -> FixOutcome {
        if c.answers.get("confirm_empty_trash").map(String::as_str) != Some("yes") {
            return FixOutcome::NeedsUser(NeedsUser { router: None, kind: "confirm_empty_trash".into(), options: vec![], ssid: None, query: None, prompt: "Empty the Trash?".into() });
        }
        c.broken.retain(|b| *b != "disk");
        FixOutcome::Applied("Freed room.".into())
    }

    /// A no to power saver doesn't end the run: the other slow causes are still checked and fixed, and the follow-up
    /// run answering their own question doesn't ask about power saver again. The summary says both.
    #[test]
    fn a_kept_setting_lets_the_run_go_on_to_the_other_causes() {
        let dir = scratch("ask-goes-on");
        let files = [(include_str!("../../../rules/slow.toml"), "balanced_power_plan"), (include_str!("../../../rules/linux/slow.toml"), "balanced_power"), (include_str!("../../../rules/macos/slow.toml"), "low_power_off")];
        for (text, fix) in files {
            let rules = Rules::parse(text).unwrap();
            let (power, disk) = (rules.find("slow.power_saver").unwrap(), rules.find("slow.disk_full").unwrap());
            let probes = [Probe { name: "power", description: "", run: probe_power }, Probe { name: "disk", description: "", run: probe_disk }];
            let fixes = [Fix { name: fix, description: "", run: fix_power }, Fix { name: "clean_temp_files", description: "", run: fix_disk }];
            let eng = Engine { rules: &rules, probes: &probes, fixes: &fixes };
            let run = |answer: &[(&str, &str)]| {
                let answers = answer.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
                let mut c = Fake { broken: vec!["power", "disk"], answers, ..Default::default() };
                let r = eng.fix(&mut c, "r1", &mut Journal::new("r1", None), &mut |_, _| {});
                (r, c.broken)
            };
            assert_eq!(run(&[]).0.needs_user.unwrap().kind, ASK, "{fix}");
            // No: power saver stays, and the run goes on to the full disk (which asks its own question).
            let (r, broken) = run(&[(ASK, "no")]);
            assert_eq!((r.status, r.needs_user.unwrap().kind.as_str(), broken.contains(&"power")), (Status::NeedsUser, "confirm_empty_trash", true), "{fix}");
            assert_eq!((r.actions[0].status, r.actions[0].summary.as_str()), (ActionStatus::Skipped, KEPT));
            // The yes to that one: the disk is fixed, power saver isn't asked about again, and both are said.
            let (r, broken) = run(&[("confirm_empty_trash", "yes")]);
            assert_eq!((r.status, broken), (Status::Fixed, vec!["power"]), "{fix}: {r:?}");
            assert_eq!(r.summary, format!("{} {} {KEPT}", disk.fixed, power.problem));
            // A new click asks again.
            assert_eq!(run(&[]).0.needs_user.unwrap().kind, ASK, "{fix}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// DNS servers typed in by hand ask first; the router's are repaired at once. Wi-Fi switched off doesn't ask when
    /// the user clicked Internet: switching it on is what they asked for.
    #[test]
    fn only_a_setting_the_user_may_have_chosen_asks() {
        let dir = scratch("ask-dns");
        fn probe_dns_set(c: &mut Fake) -> Vec<Finding> {
            vec![Finding { ok: !c.broken.contains(&"dns"), ..Finding::ok("dns.unreachable", Layer::Dns, "dns", json!({"manual": c.broken.contains(&"manual")})) }]
        }
        let files = [include_str!("../../../rules/internet.toml"), include_str!("../../../rules/linux/internet.toml"), include_str!("../../../rules/macos/internet.toml")];
        for text in files {
            let rules = Rules::parse(text).unwrap();
            let probes = [Probe { name: "radio", description: "", run: probe_radio }, Probe { name: "dns", description: "", run: probe_dns_set }];
            let fixes = [Fix { name: "radio_on", description: "", run: fix_radio }, Fix { name: "reset_dns", description: "", run: fix_dns_real }];
            let eng = Engine { rules: &rules, probes: &probes, fixes: &fixes };
            let run = |broken| eng.fix(&mut Fake { broken, ..Default::default() }, "r1", &mut Journal::new("r1", None), &mut |_, _| {});
            let r = run(vec!["dns", "manual"]);
            assert_eq!((r.status, r.needs_user.map(|n| n.kind)), (Status::NeedsUser, Some(ASK.to_string())));
            assert_eq!(run(vec!["dns"]).status, Status::Fixed, "the router's DNS servers");
            assert_eq!(run(vec!["radio"]).status, Status::Fixed, "Wi-Fi off: the click is the request");
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
