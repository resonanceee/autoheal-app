//! Localization. Engine, agent and service make every user-facing text in English (the base language) and saved
//! reports stay English; the service renders what it sends in the asker's locale on the way out (`localize`; an
//! Ask Autoheal answer in the language it was written in, `answer_locale`). So
//! history reads in the user's current language, and probes and fixes never deal with locales.
//!
//! One folder per language, `locales/<locale>/`, embedded by build.rs (a new language is only new files):
//! - `messages.toml`: `language` (its English name, for the AI prompt), `[subjects]` (words a user names each
//!   category by, for the agent's routing guards) and `[messages]`: sentences built in code, keyed by the English
//!   template as the source writes it, `{name}` / `{0}` placeholders (`{}` numbered from 0, format specs dropped).
//!   A value is a string or a table of CLDR plural forms (`one`, `few`, `many`, `other`...), picked by the template's
//!   first numeric placeholder. `[words]`: names that sentences take as values (keyboard helpers, "camera") and
//!   `"{a} and {b}"`, how a list of names joins.
//! - `rules/<path>.toml`: the texts of `rules/<path>.toml`: `healthy`, `healthy_tips`, and by rule id `[rule."<id>"]` with `title`,
//!   `problem`, `fixed`, `resolved`, `wait`, `ask`, `steps`.
//!
//! A text is translated whole, or else sentence by sentence (summaries join several); placeholder values are
//! translated too when they are known texts. Anything unknown stays English. Tests enforce complete translations.

use intl_pluralrules::{PluralCategory, PluralRuleType, PluralRules};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::LazyLock;

mod files {
    include!(concat!(env!("OUT_DIR"), "/i18n_files.rs"));
}

/// The base language: what the code and `rules/` are written in, and the fallback.
pub const BASE: &str = "en";

/// A translation: one text, or plural forms by CLDR category name.
#[derive(Debug)]
enum Text {
    One(String),
    Plural(HashMap<String, String>),
}

#[derive(Debug, PartialEq)]
enum Part {
    Lit(String),
    Ph(String),
}

/// `"{b} blocks the microphone for {s}."` -> [Ph b, Lit " blocks the microphone for ", Ph s, Lit "."].
fn parts(template: &str) -> Vec<Part> {
    let mut out = vec![];
    let mut rest = template;
    while let Some(i) = rest.find('{') {
        let name_end = rest[i + 1..].find('}').map(|j| i + 1 + j);
        let Some(j) = name_end.filter(|j| rest[i + 1..*j].chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && *j > i + 1) else {
            // Not a placeholder: keep the brace as text.
            push_lit(&mut out, &rest[..=i]);
            rest = &rest[i + 1..];
            continue;
        };
        push_lit(&mut out, &rest[..i]);
        out.push(Part::Ph(rest[i + 1..j].to_string()));
        rest = &rest[j + 1..];
    }
    push_lit(&mut out, rest);
    out
}

fn push_lit(out: &mut Vec<Part>, s: &str) {
    if s.is_empty() {
        return;
    }
    if let Some(Part::Lit(l)) = out.last_mut() {
        l.push_str(s);
    } else {
        out.push(Part::Lit(s.to_string()));
    }
}

/// Placeholder names of a template, sorted (what a translation must keep).
pub fn placeholders(template: &str) -> Vec<String> {
    let mut v: Vec<String> = parts(template).into_iter().filter_map(|p| if let Part::Ph(n) = p { Some(n) } else { None }).collect();
    v.sort();
    v.dedup();
    v
}

/// `s` without its `{ui:NAME}` tokens (each with the one space after it): the step as plain prose. Steps mark what
/// the user clicks with them, right before the word, for the GUI to draw that icon. `parts` leaves them as text, so
/// they pass through translation and filling untouched.
pub fn plain(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("{ui:") {
        let name = &rest[i + 4..];
        let end = name.find('}').filter(|&j| j > 0 && name[..j].bytes().all(|b| b.is_ascii_lowercase() || b == b'_'));
        let Some(j) = end else {
            out.push_str(&rest[..i + 4]);
            rest = name;
            continue;
        };
        out.push_str(&rest[..i]);
        rest = &name[j + 1..];
        rest = rest.strip_prefix(' ').unwrap_or(rest);
    }
    out.push_str(rest);
    out
}

/// Anchored match of `s` against a template; each placeholder takes the shortest text that lets the rest match.
fn matches<'a>(ps: &[Part], s: &'a str, caps: &mut Vec<&'a str>) -> bool {
    match ps.split_first() {
        None => s.is_empty(),
        Some((Part::Lit(l), rest)) => s.strip_prefix(l.as_str()).is_some_and(|r| matches(rest, r, caps)),
        Some((Part::Ph(_), rest)) => match rest.first() {
            None if s.is_empty() => false,
            None => {
                caps.push(s);
                true
            }
            Some(Part::Lit(l)) => {
                for (i, _) in s.match_indices(l.as_str()).filter(|(i, _)| *i > 0) {
                    caps.push(&s[..i]);
                    if matches(rest, &s[i..], caps) {
                        return true;
                    }
                    caps.pop();
                }
                false
            }
            Some(Part::Ph(_)) => false, // two placeholders in a row: ambiguous, rejected by the tests
        },
    }
}

struct Catalog {
    exact: HashMap<String, Text>,
    /// Templates with placeholders, the most literal text first (the most specific wins).
    templates: Vec<(Vec<Part>, Text)>,
    plural: Option<PluralRules>,
    language: String,
    /// `[words]`: names that appear inside sentences as values (keyboard helpers, devices), and `{a} and {b}`.
    words: HashMap<String, String>,
    /// `[options]`: a choice's buttons ("Save", "Don't save"), only ever whole: never a value inside a sentence, where
    /// "Save" is the app's own button name.
    options: HashMap<String, String>,
}

fn text_of(v: &toml::Value) -> Option<Text> {
    match v {
        toml::Value::String(s) => Some(Text::One(s.clone())),
        toml::Value::Table(t) => Some(Text::Plural(t.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect())),
        _ => None,
    }
}

impl Catalog {
    fn add(&mut self, en: &str, to: Text) {
        if en.is_empty() {
            return;
        }
        let ps = parts(en);
        if ps.iter().any(|p| matches!(p, Part::Ph(_))) {
            self.templates.push((ps, to));
        } else {
            self.exact.entry(en.to_string()).or_insert(to);
        }
    }

    fn load(locale: &str) -> Catalog {
        let mut c = Catalog {
            exact: HashMap::new(),
            templates: vec![],
            plural: locale.parse::<unic_langid::LanguageIdentifier>().ok().and_then(|l| PluralRules::create(l, PluralRuleType::CARDINAL).ok()),
            language: String::new(),
            words: HashMap::new(),
            options: HashMap::new(),
        };
        let messages = file(&format!("{locale}/messages.toml")).unwrap_or_default();
        c.language = messages.get("language").and_then(|v| v.as_str()).unwrap_or(locale).to_string();
        for (en, v) in messages.get("messages").and_then(|v| v.as_table()).into_iter().flatten() {
            if let Some(t) = text_of(v) {
                c.add(en, t);
            }
        }
        for (key, into) in [("words", &mut c.words), ("options", &mut c.options)] {
            for (en, v) in messages.get(key).and_then(|v| v.as_table()).into_iter().flatten() {
                if let Some(t) = v.as_str() {
                    into.insert(en.clone(), t.to_string());
                }
            }
        }
        for (en, to) in rule_pairs(locale) {
            c.add(&en, Text::One(to));
        }
        let literal = |ps: &[Part]| ps.iter().map(|p| if let Part::Lit(l) = p { l.len() } else { 0 }).sum::<usize>();
        c.templates.sort_by_key(|(ps, _)| std::cmp::Reverse(literal(ps)));
        c
    }

    fn render(&self, to: &Text, ps: &[Part], caps: &[String]) -> String {
        let names = ps.iter().filter_map(|p| if let Part::Ph(n) = p { Some(n.as_str()) } else { None });
        let vals: Vec<(&str, &String)> = names.zip(caps).collect();
        let pick = match to {
            Text::One(s) => s.as_str(),
            Text::Plural(forms) => {
                let n = vals.iter().find(|(_, v)| v.trim().parse::<f64>().is_ok()).map(|(_, v)| v.trim());
                let cat = n.zip(self.plural.as_ref()).and_then(|(n, pr)| pr.select(n).ok());
                let key = cat.map(category_name).unwrap_or("other");
                forms.get(key).or_else(|| forms.get("other")).map(String::as_str).unwrap_or("")
            }
        };
        let mut out = String::new();
        for p in parts(pick) {
            match p {
                Part::Lit(l) => out.push_str(&l),
                Part::Ph(n) => match vals.iter().find(|(k, _)| *k == n) {
                    Some((_, v)) => out.push_str(v),
                    None => out.push_str(&format!("{{{n}}}")),
                },
            }
        }
        out
    }

    /// The translation of `s` as one whole text, if known, and whether a placeholder took more than one sentence ("Autoheal never closes {app}." over
    /// "Autoheal never closes Finder. Pages is not open.").
    fn whole_split(&self, s: &str) -> Option<(String, bool)> {
        if let Some(t) = self.exact.get(s) {
            return Some((self.render(t, &[], &[]), false));
        }
        for (ps, to) in &self.templates {
            let mut caps = vec![];
            if matches(ps, s, &mut caps) {
                let split = caps.iter().any(|c| sentences(c).len() > 1);
                let caps: Vec<String> = caps.iter().map(|c| self.value(c)).collect();
                return Some((self.render(to, ps, &caps), split));
            }
        }
        None
    }

    /// A placeholder's value: a known name or text, or a list of names ("Sticky Keys, Narrator and Magnifier") with
    /// each name and the "and" translated. Anything else (a WiFi name, an error) stays as it is.
    fn value(&self, v: &str) -> String {
        if let Some(w) = self.words.get(v) {
            return w.clone();
        }
        let t = self.text(v);
        let and = self.words.get("{a} and {b}");
        match (v.rsplit_once(" and "), and) {
            (Some((a, b)), Some(and)) if t == v && !v.ends_with(['.', '!', '?']) => {
                let name = |x: &str| self.words.get(x).cloned().unwrap_or_else(|| x.to_string());
                let a: Vec<String> = a.split(", ").map(name).collect();
                and.replace("{a}", &a.join(", ")).replace("{b}", &name(b))
            }
            _ => t,
        }
    }

    /// A choice's button (`[options]`); anything else stays as it is.
    fn label(&self, s: &str) -> String {
        self.options.get(s).cloned().unwrap_or_else(|| s.to_string())
    }

    /// Whole, or else the longest known runs of sentences; unknown sentences stay as they are.
    fn text(&self, s: &str) -> String {
        let t = s.trim();
        if t.len() != s.len() {
            let lead = s.len() - s.trim_start().len();
            return format!("{}{}{}", &s[..lead], self.text(t), &s[lead + t.len()..]);
        }
        // A whole match whose placeholder took several sentences loses to sentences that are all known one by one.
        let whole = self.whole_split(s);
        if let Some((t, false)) = whole {
            return t;
        }
        let spans = sentences(s);
        if spans.len() < 2 {
            return whole.map_or_else(|| s.to_string(), |w| w.0);
        }
        let (mut out, mut all) = (String::new(), true);
        let mut i = 0;
        while i < spans.len() {
            if i > 0 {
                out.push_str(&s[spans[i - 1].1..spans[i].0]);
            }
            // A run is known only without a placeholder spanning sentences: a loose template ("{app}: {size}.") would
            // swallow neighbours it can't translate.
            let hit = (i + 1..=spans.len()).rev().filter(|j| j - i < spans.len()).find_map(|j| match self.whole_split(&s[spans[i].0..spans[j - 1].1])? {
                (t, false) => Some((j, t)),
                _ => None,
            });
            match hit {
                Some((j, t)) => {
                    out.push_str(&t);
                    i = j;
                }
                None => {
                    out.push_str(&s[spans[i].0..spans[i].1]);
                    all = false;
                    i += 1;
                }
            }
        }
        match whole {
            Some((t, _)) if !all => t,
            _ => out,
        }
    }
}

fn category_name(c: PluralCategory) -> &'static str {
    match c {
        PluralCategory::ZERO => "zero",
        PluralCategory::ONE => "one",
        PluralCategory::TWO => "two",
        PluralCategory::FEW => "few",
        PluralCategory::MANY => "many",
        PluralCategory::OTHER => "other",
    }
}

/// Byte spans of the sentences of `s`: a sentence ends at . ! ? or … followed by whitespace.
fn sentences(s: &str) -> Vec<(usize, usize)> {
    let mut out = vec![];
    let mut start = 0;
    let mut chars = s.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let end = i + c.len_utf8();
        if matches!(c, '.' | '!' | '?' | '…') && chars.peek().is_some_and(|(_, n)| n.is_whitespace()) {
            out.push((start, end));
            while chars.peek().is_some_and(|(_, n)| n.is_whitespace()) {
                chars.next();
            }
            start = chars.peek().map_or(s.len(), |(j, _)| *j);
        }
    }
    if start < s.len() {
        out.push((start, s.len()));
    }
    out
}

fn file(path: &str) -> Option<toml::Table> {
    let text = files::LOCALE_FILES.iter().find(|(p, _)| *p == path)?.1;
    // A broken file is a test failure (`tests::every_locale_file_parses`); at run time it just means English.
    text.parse::<toml::Table>().ok()
}

/// (English text, translation) for every rule text the locale translates, from every rules file.
fn rule_pairs(locale: &str) -> Vec<(String, String)> {
    let mut out = vec![];
    for (path, en) in files::RULE_FILES {
        let (Ok(en), Some(tr)) = (en.parse::<toml::Table>(), file(&format!("{locale}/rules/{path}"))) else { continue };
        let s = |t: &toml::Table, k: &str| t.get(k).and_then(|v| v.as_str()).map(String::from);
        let list = |t: &toml::Table, k: &str| -> Vec<String> { t.get(k).and_then(|v| v.as_array()).into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect() };
        let (a, b) = (list(&en, "healthy_tips"), list(&tr, "healthy_tips"));
        if a.len() == b.len() {
            out.extend(a.into_iter().zip(b));
        }
        if let (Some(a), Some(b)) = (s(&en, "healthy"), s(&tr, "healthy")) {
            out.push((a, b));
        }
        let tr_rules = tr.get("rule").and_then(|v| v.as_table());
        for r in en.get("rule").and_then(|v| v.as_array()).into_iter().flatten().filter_map(|r| r.as_table()) {
            let Some(t) = r.get("id").and_then(|v| v.as_str()).and_then(|id| tr_rules?.get(id)?.as_table()) else { continue };
            for k in ["title", "problem", "fixed", "resolved", "wait", "ask"] {
                if let (Some(a), Some(b)) = (s(r, k), s(t, k)) {
                    out.push((a, b));
                }
            }
            let (a, b) = (list(r, "steps"), list(t, "steps"));
            if a.len() == b.len() {
                out.extend(a.into_iter().zip(b));
            }
        }
    }
    out
}

static CATALOGS: LazyLock<HashMap<&'static str, Catalog>> = LazyLock::new(|| locales().into_iter().filter(|l| *l != BASE).map(|l| (l, Catalog::load(l))).collect());

/// Every locale there are files for, plus the base: `["de", "en", "it", "ru"]`.
pub fn locales() -> Vec<&'static str> {
    let mut v: Vec<&'static str> = files::LOCALE_FILES.iter().filter_map(|(p, _)| p.split_once('/').map(|(l, _)| l)).collect();
    v.push(BASE);
    v.sort_unstable();
    v.dedup();
    v
}

/// The supported locale for a BCP 47 tag or POSIX name ("it-IT", "de_CH.UTF-8", "RU"); the base for anything else.
pub fn locale(tag: &str) -> &'static str {
    let primary = tag.split(['-', '_', '.', '@']).next().unwrap_or("").to_ascii_lowercase();
    locales().into_iter().find(|l| *l == primary).unwrap_or(BASE)
}

/// The locale an answer goes out in (issue #29): the language it was written in (`language`, the agent's
/// `Outcome::language`: en, it... or `other`) when Autoheal has texts for it, else the app's (`app`). One language per answer:
/// its checks, rule texts and buttons follow the model's reply, never the app's language next to it.
pub fn answer_locale(language: &str, app: &'static str) -> &'static str {
    locales().into_iter().find(|l| *l == language).unwrap_or(app)
}

/// The language's English name ("Italian"), for telling the AI which language to write in.
pub fn language(locale: &str) -> &str {
    CATALOGS.get(locale).map_or("English", |c| c.language.as_str())
}

/// `s` in `locale` (whole, or sentence by sentence); English and unknown texts come back unchanged.
pub fn tr(s: &str, locale: &str) -> String {
    match CATALOGS.get(locale) {
        Some(c) => c.text(s),
        None => s.to_string(),
    }
}

/// A choice's button label (`[options]`) in `locale`, as `localize` renders `options`; others come back unchanged.
pub fn label(s: &str, locale: &str) -> String {
    CATALOGS.get(locale).map_or_else(|| s.to_string(), |c| c.label(s))
}

/// Renders a service message in `locale`, in place: every user-facing text of a result, a list of results, a status,
/// a flag, an event or a progress line (`summary`, `title`, `prompt`, `step`, `error`, `steps_for_user`, `tips`). Evidence
/// is machine data and stays as it is.
pub fn localize(v: &mut Value, locale: &str) {
    let Some(c) = CATALOGS.get(locale) else { return };
    walk(v, c);
}

fn walk(v: &mut Value, c: &Catalog) {
    match v {
        Value::Array(a) => a.iter_mut().for_each(|x| walk(x, c)),
        Value::Object(o) => {
            for (k, x) in o.iter_mut() {
                match (k.as_str(), x) {
                    ("evidence", _) => {}
                    ("summary" | "details" | "title" | "prompt" | "step" | "error", Value::String(s)) => *s = c.text(s),
                    ("steps_for_user" | "tips", Value::Array(a)) => {
                        for s in a.iter_mut() {
                            if let Value::String(t) = s {
                                *t = c.text(t);
                            }
                        }
                    }
                    // A choice's buttons ("Save", "Don't save", "Cancel"): only `[options]`, so a printer's or a file's
                    // name stays as it is.
                    ("options", Value::Array(a)) => {
                        for s in a.iter_mut() {
                            if let Value::String(t) = s {
                                *t = c.label(t);
                            }
                        }
                    }
                    (_, x) => walk(x, c),
                }
            }
        }
        _ => {}
    }
}

/// Words users name each category by, per locale (`[subjects]` of every messages file), as regex alternatives:
/// [(category, pattern)]. The agent adds them to its English ones, whatever language the user writes in.
pub fn subjects() -> Vec<(String, String)> {
    let mut out = vec![];
    for l in locales().into_iter().filter(|l| *l != BASE) {
        let m = file(&format!("{l}/messages.toml")).unwrap_or_default();
        for (cat, p) in m.get("subjects").and_then(|v| v.as_table()).into_iter().flatten() {
            if let Some(p) = p.as_str().filter(|p| !p.is_empty()) {
                out.push((cat.clone(), p.to_string()));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests;
