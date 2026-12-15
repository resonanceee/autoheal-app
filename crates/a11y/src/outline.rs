//! The window as the model reads it: one line per interactive or labelled element, indented by the named groups that
//! hold it, each element the model can act on with a stable ref (`b1` button, `c3` toggle, `t2` text field, `l1`
//! link...). Refs stay the same across reads of one run while the element exists (by its platform key). Password
//! fields show `[hidden]`, never their value. Depth, element and size caps keep it small.
//!
//! Every control the model sees says what it controls: an unlabelled one takes the text right before it in its group,
//! or a name its identifier gives (close, back); one nothing names is left out. A sidebar row and its cell are one
//! line. The user's own name, email and account row show as `[account]`.

use crate::Act;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

/// What an element is, as the outline names it (the platform maps its own roles to these).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Role {
    Button,
    /// A checkbox or a switch.
    Toggle,
    Radio,
    TextField,
    Link,
    ListItem,
    ComboBox,
    Slider,
    Tab,
    TreeItem,
    MenuItem,
    /// Static text: shown when it has words, never acted on.
    Text,
    Heading,
    /// The window itself.
    Window,
    /// A group, pane, list or anything that only holds others: its name (if any) heads its children.
    #[default]
    Container,
}

impl Role {
    /// The ref's letter; None: not something to act on (text, headings, containers).
    fn prefix(self) -> Option<char> {
        Some(match self {
            Role::Button => 'b',
            Role::Toggle => 'c',
            Role::Radio => 'r',
            Role::TextField => 't',
            Role::Link => 'l',
            Role::ListItem => 'i',
            Role::ComboBox => 'x',
            Role::Slider => 's',
            Role::Tab => 'a',
            Role::TreeItem => 'e',
            Role::MenuItem => 'm',
            Role::Text | Role::Heading | Role::Window | Role::Container => return None,
        })
    }

    fn word(self) -> &'static str {
        match self {
            Role::Button => "button",
            Role::Toggle => "toggle",
            Role::Radio => "radio",
            Role::TextField => "text field",
            Role::Link => "link",
            Role::ListItem => "item",
            Role::ComboBox => "list box",
            Role::Slider => "slider",
            Role::Tab => "tab",
            Role::TreeItem => "tree item",
            Role::MenuItem => "menu item",
            Role::Text => "text",
            Role::Heading => "heading",
            Role::Window => "window",
            Role::Container => "group",
        }
    }
}

/// One element of a window, as the platform read it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Node {
    /// Stable identity while the element exists (UIA runtime id; AX path of roles and names).
    pub key: String,
    pub role: Role,
    pub name: String,
    /// Text in a field, a slider's position, a list box's choice. Never read from a password field (`secret`).
    pub value: Option<String>,
    pub checked: Option<bool>,
    pub expanded: Option<bool>,
    pub selected: Option<bool>,
    pub disabled: bool,
    /// A password or secure text field (UIA IsPassword, AXSecureTextField): its value is never read or written.
    pub secret: bool,
    /// What the platform can do to it.
    pub acts: Vec<Act>,
    pub children: Vec<Node>,
    /// Its identifier or subrole (AXIdentifier, AXSubrole; UIA AutomationId): names it when it has no label and
    /// the identifier says what it does (`hint_name`). In a web page: its ARIA role or the platform's subrole for it
    /// (`log`, `AXApplicationLog`, `article`...), which tells conversation content (`web`).
    pub hint: String,
    /// A web page's address (the window's root in a browser) or a link's target.
    pub url: Option<String>,
}

/// Caps of one outline.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub depth: usize,
    pub nodes: usize,
    pub chars: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            depth: 40,
            nodes: 300,
            chars: 12_000,
        }
    }
}

/// Refs of one run: the same element keeps its ref across reads; a new one gets the next number of its letter.
#[derive(Default, Debug)]
pub struct Refs {
    by_key: HashMap<String, String>,
    by_ref: HashMap<String, String>,
    next: HashMap<char, u32>,
}

impl Refs {
    fn of(&mut self, key: &str, p: char) -> String {
        if let Some(r) = self.by_key.get(key) {
            return r.clone();
        }
        let n = self.next.entry(p).or_insert(0);
        *n += 1;
        let r = format!("{p}{n}");
        self.by_key.insert(key.into(), r.clone());
        self.by_ref.insert(r.clone(), key.into());
        r
    }

    /// The ref an outline of this run gave the element with `key`.
    pub fn of_key(&self, key: &str) -> Option<&str> {
        self.by_key.get(key).map(String::as_str)
    }

    /// The platform key of `r` (`c3`), if an outline of this run showed it.
    pub fn key(&self, r: &str) -> Option<&str> {
        self.by_ref.get(r).map(String::as_str)
    }
}

/// What `build` returns: the text, and per ref shown its role and the acts it has (checked before acting).
#[derive(Clone, Default, Debug)]
pub struct Outline {
    pub text: String,
    pub shown: HashMap<String, Shown>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    pub role: Role,
    pub secret: bool,
    pub acts: Vec<Act>,
    /// Its line, for the check after an act.
    pub line: String,
}

/// A quoted name or value: one line, at most `max` characters.
fn quoted(s: &str, max: usize) -> String {
    let one: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let cut: String = one.chars().take(max).collect();
    let more = if one.chars().count() > max { "…" } else { "" };
    format!("\"{}{more}\"", cut.replace('"', "'"))
}

/// A line's depth in the outline (two spaces per level).
fn depth_of(line: &str) -> usize {
    (line.len() - line.trim_start_matches(' ').len()) / 2
}

/// Words that identify the user (their full name, their email, the account row): shown as `[account]`.
static EMAIL: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"[\w.+-]+@[\w-]+(\.[\w-]+)+").expect("valid"));
static ACCOUNT: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"(?i)apple[ -](account|id)|account apple|аккаунт apple|идентификатор apple|microsoft[ -]account|account microsoft|microsoft-konto|учетная запись microsoft|учётная запись microsoft").expect("valid")
});

/// Text as compared for identity: NFC (the OS may give a name decomposed, the screen composed), lowercase, every run
/// of Unicode whitespace (System Settings writes "Name,\u{a0}Apple\u{a0}Account" with no-break spaces) one plain space,
/// invisible format characters dropped.
pub fn fold(s: &str) -> String {
    let nfc = icu_normalizer::ComposingNormalizerBorrowed::new_nfc().normalize(s);
    let visible: String = nfc.chars().filter(|c| !matches!(c, '\u{200B}'..='\u{200F}' | '\u{2060}'..='\u{2064}' | '\u{FEFF}' | '\u{00AD}')).collect();
    visible
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// `s` names the user: an email address, the account row, or one of `private` (their full name, from the OS).
pub fn personal(s: &str, private: &[String]) -> bool {
    let low = fold(s);
    let s = low.as_str();
    // As whole words, so a short account name ("ann") doesn't hide "Channel".
    let word = |p: &str| {
        low.match_indices(p).any(|(i, m)| {
            let before = low[..i]
                .chars()
                .next_back()
                .is_none_or(|c| !c.is_alphanumeric());
            let after = low[i + m.len()..]
                .chars()
                .next()
                .is_none_or(|c| !c.is_alphanumeric());
            before && after
        })
    };
    EMAIL.is_match(s)
        || ACCOUNT.is_match(s)
        || private
            .iter()
            .map(|p| fold(p))
            .any(|p| p.chars().count() >= 3 && word(&p))
}

/// Web content that is someone's conversation, mail or posts, by its ARIA role or subrole: never read.
static CONVERSATION_ROLE: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"(?i)^(ax)?(application)?(log|feed|marquee|article|documentarticle|comment)$").expect("valid")
});
/// Groups and lists named as messages, chats, mail or comments, in every language Autoheal speaks.
static CONVERSATION_NAME: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(concat!(
        r"(?i)\b(messages?|chats?|conversations?|inbox|threads?|direct messages|comments?|replies|mail|e-?mails?|posts?|feed)\b",
        r"|\b(messaggi|messaggio|conversazion\w*|posta in arrivo|commenti|risposte|posta)\b",
        r"|\b(nachrichten|nachricht|unterhaltung\w*|posteingang|kommentare|antworten|beiträge|e-?mails?)\b",
        r"|сообщени|переписк|входящие|комментари|ответы|почта|чат",
    ))
    .expect("valid")
});
/// Fields of a payment form: their values are never read, nor typed into.
static PAYMENT: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"(?i)card|cvc|cvv|security code|expir|iban|\bbic\b|swift|carta|scadenza|codice di sicurezza|karte|prüfnummer|ablauf|gültig|карт|срок действия|код безопасности").expect("valid")
});
/// Labels that a web page shows the user's own name, handle, email or phone number after.
static ACCOUNT_LABEL: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"(?i)^\W*(user ?name|display name|e-?mail|phone( number)?|nome utente|nome visualizzato|telefono|benutzername|anzeigename|telefon(nummer)?|имя пользователя|отображаемое имя|телефон|почта)\W*$").expect("valid")
});
/// A phone number or a card number in a web page's text.
static NUMBER: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"\+?\d[\d \u{a0}().-]{7,}\d").expect("valid"));

/// A date with the hour after it ("15.12.2026 14", from a router log's "15.12.2026 14:02:11"): no phone number.
static DATE: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"^\d{1,4}([./-])\d{1,2}[./-]\d{2,4}( \d{1,2})?$").expect("valid"));

/// A web page's tree as the model may read it (a browser's page, never Settings): conversation content (by its role,
/// or a group named as messages, chat, mail, comments) is left out with all it holds; every text field's value is
/// hidden and never typed into (`secret`) but the settings search box's; payment fields are hidden too; the user's
/// name, handle, email or phone shown after a label saying so, and phone or card numbers anywhere, are added to
/// `private` so they show as `[account]`.
pub fn web(n: Node, private: &mut Vec<String>) -> Node {
    web_in(n, private, &mut false)
}

/// `web` in document order: `after_label` says the last words read were a label like "Username".
fn web_in(mut n: Node, private: &mut Vec<String>, after_label: &mut bool) -> Node {
    let kids = std::mem::take(&mut n.children);
    for c in kids {
        let talk = CONVERSATION_ROLE.is_match(&c.hint)
            || (matches!(c.role, Role::Container | Role::ListItem | Role::Window | Role::TextField) && !c.name.trim().is_empty() && CONVERSATION_NAME.is_match(&c.name));
        if talk {
            continue;
        }
        let words = matches!(c.role, Role::Text | Role::Heading) && !c.name.trim().is_empty();
        if words {
            if *after_label && c.role == Role::Text {
                private.push(c.name.trim().to_string());
            }
            *after_label = ACCOUNT_LABEL.is_match(&c.name);
        } else if c.role.prefix().is_some() {
            *after_label = false;
        }
        for t in [Some(&c.name), c.value.as_ref()].into_iter().flatten() {
            private.extend(NUMBER.find_iter(t).map(|m| m.as_str()).filter(|m| !DATE.is_match(m)).map(String::from));
        }
        let mut c = web_in(c, private, after_label);
        if c.role == Role::TextField && !crate::allow::search_field(&c.name) {
            c.secret = true;
        }
        if PAYMENT.is_match(&c.name) && matches!(c.role, Role::TextField | Role::ComboBox | Role::Text) {
            c.secret = true;
            if c.role == Role::Text {
                c.name = "[hidden]".into();
            }
        }
        n.children.push(c);
    }
    n
}

/// A control's name from its platform identifier or subrole (`AXCloseButton`, `BackButton`) when it has no label
/// and the identifier says what it does; None otherwise.
pub fn hint_name(hint: &str) -> Option<&'static str> {
    // Words of a camelCase or snake_case identifier, lowercase.
    let cs: Vec<char> = hint.chars().collect();
    let mut words: Vec<String> = vec![String::new()];
    for (i, &ch) in cs.iter().enumerate() {
        if !ch.is_alphanumeric() {
            words.push(String::new());
            continue;
        }
        // A capital starts a word after a small letter ("closeButton") or ends an acronym ("AXClose").
        let prev = i.checked_sub(1).map(|j| cs[j]);
        let next = cs.get(i + 1).copied();
        if ch.is_uppercase()
            && (prev.is_some_and(char::is_lowercase)
                || (prev.is_some_and(char::is_uppercase) && next.is_some_and(char::is_lowercase)))
        {
            words.push(String::new());
        }
        words
            .last_mut()
            .expect("never empty")
            .extend(ch.to_lowercase());
    }
    const KNOWN: &[(&str, &str)] = &[
        ("close", "Close"),
        ("minimize", "Minimize"),
        ("minimise", "Minimize"),
        ("maximize", "Maximize"),
        ("zoom", "Zoom"),
        ("fullscreen", "Full screen"),
        ("back", "Back"),
        ("forward", "Forward"),
        ("search", "Search"),
        ("help", "Help"),
        ("add", "Add"),
        ("remove", "Remove"),
        ("delete", "Remove"),
        ("more", "More"),
        ("info", "Info"),
        ("share", "Share"),
        ("refresh", "Refresh"),
    ];
    if words.windows(2).any(|w| w[0] == "full" && w[1] == "screen") {
        return Some("Full screen");
    }
    words
        .iter()
        .find_map(|w| KNOWN.iter().find(|(k, _)| k == w).map(|(_, v)| *v))
}

/// The tree as the model should see it: a control without a label named from its identifier when that says what it
/// does, and an element repeated by its child (a sidebar row and its cell) made one, keeping the ref of the one that
/// acts.
pub fn tidy(mut n: Node) -> Node {
    if n.name.trim().is_empty()
        && n.role.prefix().is_some()
        && let Some(h) = hint_name(&n.hint)
    {
        n.name = h.into();
    }
    let mut kids: Vec<Node> = std::mem::take(&mut n.children)
        .into_iter()
        .map(tidy)
        .collect();
    // A row with no name of its own is named by its cell (Safari's Settings sidebar: the row selects, the cell names).
    if n.name.trim().is_empty()
        && n.role == Role::ListItem
        && let Some(c) = kids.iter().find(|c| c.role == Role::ListItem && !c.name.trim().is_empty())
    {
        n.name = c.name.clone();
    }
    // A row's own switch or list box with no label of its own is the row's (Safari's per-website choices).
    if n.role == Role::ListItem && !n.name.trim().is_empty() {
        kids.iter_mut().for_each(|c| name_setting(c, &n.name));
    }
    for c in kids {
        let setting = matches!(c.role, Role::ComboBox | Role::Toggle | Role::Slider) && c.role != n.role;
        let same = n.role.prefix().is_some()
            && c.role.prefix().is_some()
            && !setting
            && !n.name.trim().is_empty()
            && c.name.trim() == n.name.trim();
        if !same {
            n.children.push(c);
            continue;
        }
        if n.acts.is_empty() && !c.acts.is_empty() {
            n.key = c.key;
            n.acts = c.acts;
        }
        n.checked = n.checked.or(c.checked);
        n.expanded = n.expanded.or(c.expanded);
        n.selected = n.selected.or(c.selected);
        n.value = n.value.or(c.value);
        n.secret |= c.secret;
        n.children.extend(c.children);
    }
    n
}

/// Names the unlabelled switches and list boxes in `n` (through groups) `name`.
fn name_setting(n: &mut Node, name: &str) {
    if matches!(n.role, Role::ComboBox | Role::Toggle | Role::Slider) && n.name.trim().is_empty() {
        n.name = name.to_string();
    }
    if matches!(n.role, Role::Container) {
        n.children.iter_mut().for_each(|c| name_setting(c, name));
    }
}

/// The outline of `root` (its window), assigning refs in `refs`. `private`: the signed-in user's names (full name,
/// account name) from the OS; they, email addresses and the account row show as `[account]`.
pub fn build(root: &Node, refs: &mut Refs, lim: Limits, private: &[String]) -> Outline {
    let root = tidy(root.clone());
    let mut b = Builder {
        refs,
        lim,
        private,
        out: Outline::default(),
        lines: vec![],
        headers: vec![],
        label: None,
        chars: 0,
        count: 0,
        cut: 0,
    };
    let title = if root.name.trim().is_empty() {
        String::new()
    } else {
        format!(" {}", b.words(&root.name, 80))
    };
    b.lines.push(format!("window{title}"));
    let mut last = root.name.clone();
    for c in &root.children {
        b.node(c, 0, 0, &mut last);
    }
    // A group header with nothing shown under it goes (innermost first, so a header holding only empty ones goes too).
    for &(i, at) in b.headers.iter().rev() {
        if b.lines[i + 1..]
            .iter()
            .find(|l| !l.is_empty())
            .is_none_or(|l| depth_of(l) <= at)
        {
            b.lines[i].clear();
        }
    }
    if b.cut > 0 {
        b.lines.push(format!(
            "… {} more elements not shown: scroll, or open the page they are on.",
            b.cut
        ));
    }
    b.out.text = b
        .lines
        .iter()
        .filter(|l| !l.is_empty())
        .map(|l| format!("{l}\n"))
        .collect();
    b.out
}

struct Builder<'a> {
    refs: &'a mut Refs,
    lim: Limits,
    private: &'a [String],
    out: Outline,
    lines: Vec<String>,
    /// Group header lines (index, indent): dropped at the end when nothing is shown under them.
    headers: Vec<(usize, usize)>,
    /// The last text line (its index, indent and words): the label of an unlabelled control right after it.
    label: Option<(usize, usize, String)>,
    chars: usize,
    count: usize,
    cut: usize,
}

impl Builder<'_> {
    fn full(&self) -> bool {
        self.count >= self.lim.nodes || self.chars >= self.lim.chars
    }

    /// The lines shown so far in the group a line at `indent` goes in (back to its header).
    fn in_group(&self, indent: usize) -> impl Iterator<Item = &String> {
        self.lines
            .iter()
            .rev()
            .filter(|l| !l.is_empty())
            .take_while(move |l| depth_of(l) >= indent)
            .filter(move |l| depth_of(l) == indent)
    }

    /// A name or value as shown: quoted, or `[account]` when it identifies the user.
    fn words(&self, s: &str, max: usize) -> String {
        if personal(s, self.private) {
            "[account]".into()
        } else {
            quoted(s, max)
        }
    }

    /// `last`: the name shown just before, so a label repeated by the text next to it is shown once.
    fn node(&mut self, n: &Node, depth: usize, indent: usize, last: &mut String) {
        if depth > self.lim.depth {
            return;
        }
        let mut name = n.name.trim().to_string();
        let pad = "  ".repeat(indent);
        // The text just before a control in the same group labels it: an unlabelled control takes it, a control
        // that already says the same makes it redundant; either way that text line goes.
        let label = if n.role.prefix().is_some() {
            self.label.take().filter(|(_, at, _)| *at == indent)
        } else {
            None
        };
        if let Some((i, _, words)) = label.filter(|(_, _, w)| name.is_empty() || *w == name) {
            name = words;
            self.lines[i].clear();
            self.count -= 1;
        }
        let name = name.as_str();
        let line = match n.role.prefix() {
            // A control nothing names can't be acted on meaningfully: left out, what it holds stays.
            Some(p) if !name.is_empty() => {
                let r = self.refs.of(&n.key, p);
                let mut l = format!("[{r}] {} {}", n.role.word(), self.words(name, 80));
                match n.checked {
                    Some(true) => l.push_str(" on"),
                    Some(false) => l.push_str(" off"),
                    None => {}
                }
                match n.expanded {
                    Some(true) => l.push_str(" expanded"),
                    Some(false) => l.push_str(" collapsed"),
                    None => {}
                }
                if n.selected == Some(true) {
                    l.push_str(" selected");
                }
                if n.secret {
                    l.push_str(" = [hidden]");
                } else if let Some(v) = n
                    .value
                    .as_deref()
                    .map(str::trim)
                    .filter(|v| !v.is_empty() && *v != name)
                {
                    l.push_str(&format!(" = {}", self.words(v, 80)));
                }
                if n.disabled {
                    l.push_str(" (disabled)");
                }
                self.out.shown.insert(
                    r,
                    Shown {
                        role: n.role,
                        secret: n.secret,
                        acts: n.acts.clone(),
                        line: l.clone(),
                    },
                );
                Some(l)
            }
            Some(_) => None,
            None if name.is_empty() || name == last.as_str() => None,
            None => match n.role {
                Role::Text => Some(format!("text {}", self.words(name, 160))),
                Role::Heading => Some(format!("heading {}", self.words(name, 80))),
                _ => Some(format!("{} {}:", n.role.word(), self.words(name, 80))),
            },
        };
        let inner = match line {
            Some(l) => {
                if self.full() {
                    self.cut += 1;
                    return self.skip(&n.children);
                }
                let line = format!("{pad}{l}");
                // The same text again in the same group says nothing new.
                if n.role == Role::Text && self.in_group(indent).any(|x| *x == line) {
                    return;
                }
                self.count += 1;
                self.chars += line.len() + 1;
                if n.role == Role::Text {
                    self.label = Some((self.lines.len(), indent, name.to_string()));
                } else if n.role.prefix().is_none() {
                    self.label = None; // a heading or a group starts something else
                    if n.role != Role::Heading {
                        self.headers.push((self.lines.len(), indent));
                    }
                }
                self.lines.push(line);
                *last = name.to_string();
                indent + 1
            }
            None => indent,
        };
        for c in &n.children {
            self.node(c, depth + 1, inner, last);
        }
    }

    /// Counts what is left out under a node that did not fit.
    fn skip(&mut self, kids: &[Node]) {
        for c in kids {
            if c.role.prefix().is_some() || !c.name.trim().is_empty() {
                self.cut += 1;
            }
            self.skip(&c.children);
        }
    }
}

/// One element's line of an outline, read back: `[c1] toggle "Label" on`.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub r: String,
    /// The role word ("toggle", "list box").
    pub word: String,
    /// The label as shown (unquoted; `[account]` when masked).
    pub label: String,
    pub on: Option<bool>,
    pub selected: bool,
    /// The value as shown (None also for `[hidden]` and `[account]`).
    pub value: Option<String>,
}

static LINE: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r#"^\s*\[([a-z]\d+)\] (button|toggle|radio|text field|link|item|list box|slider|tab|tree item|menu item) (\[account\]|"([^"]*)")((?: on| off)?)((?: expanded| collapsed)?)((?: selected)?)(?: = (?:"([^"]*)"|\[\w+\]))?"#).expect("valid")
});

/// Reads an element's line back (None for text, groups and the window).
pub fn parse(line: &str) -> Option<Line> {
    let c = LINE.captures(line)?;
    Some(Line {
        r: c[1].to_string(),
        word: c[2].to_string(),
        label: c.get(4).map_or("[account]", |m| m.as_str()).to_string(),
        on: match &c[5] {
            " on" => Some(true),
            " off" => Some(false),
            _ => None,
        },
        selected: !c[7].is_empty(),
        value: c.get(8).map(|m| m.as_str().to_string()),
    })
}

/// What changed from `prev` to `next` (two outlines): lines gone (`- `) and new (`+ `), or `no change`. When most of
/// it changed (another page) the whole new outline, said so.
pub fn diff(prev: &str, next: &str) -> String {
    if prev == next {
        return "no change".into();
    }
    let p: HashSet<&str> = prev.lines().map(str::trim).collect();
    let n: HashSet<&str> = next.lines().map(str::trim).collect();
    let gone: Vec<&str> = prev
        .lines()
        .map(str::trim)
        .filter(|l| !n.contains(l))
        .collect();
    let new: Vec<&str> = next
        .lines()
        .map(str::trim)
        .filter(|l| !p.contains(l))
        .collect();
    if gone.is_empty() && new.is_empty() {
        return "no change".into();
    }
    let lines = next.lines().count().max(1);
    if gone.len() + new.len() > 8 && (gone.len() + new.len()) * 10 > lines * 6 {
        return format!("the window changed:\n{next}");
    }
    gone.iter()
        .map(|l| format!("- {l}"))
        .chain(new.iter().map(|l| format!("+ {l}")))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(key: &str, role: Role, name: &str) -> Node {
        let acts = match role {
            Role::Button | Role::Link => vec![Act::Invoke],
            Role::Toggle => vec![Act::Toggle],
            Role::TextField => vec![Act::SetValue, Act::Focus],
            Role::ListItem => vec![Act::Select],
            _ => vec![],
        };
        Node {
            key: key.into(),
            role,
            name: name.into(),
            acts,
            ..Node::default()
        }
    }

    /// Settings > Personalization > Colors, as a platform would read it.
    fn colors(transparency: bool) -> Node {
        let mut t = n("rt.7", Role::Toggle, "Transparency effects");
        t.checked = Some(transparency);
        let mut pw = n("rt.9", Role::TextField, "Wi-Fi password");
        pw.secret = true;
        pw.value = Some("hunter2".into());
        let mut search = n("rt.2", Role::TextField, "Find a setting");
        search.value = Some("colors".into());
        let mut nav = n("rt.3", Role::Container, "Navigation");
        nav.children = vec![n("rt.4", Role::ListItem, "Home"), {
            let mut p = n("rt.5", Role::ListItem, "Personalization");
            p.selected = Some(true);
            p
        }];
        let mut group = n("rt.6", Role::Container, "Colors");
        group.children = vec![
            n("rt.10", Role::Text, "Transparency effects"),
            t,
            n(
                "rt.11",
                Role::Text,
                "Windows and surfaces appear translucent",
            ),
            Node {
                key: "rt.12".into(),
                role: Role::Container,
                children: vec![pw],
                ..Node::default()
            },
            Node {
                key: "rt.13".into(),
                role: Role::Button,
                name: "".into(),
                ..Node::default()
            },
        ];
        Node {
            key: "rt.1".into(),
            role: Role::Window,
            name: "Settings".into(),
            children: vec![search, nav, group],
            ..Node::default()
        }
    }

    #[test]
    fn outline_from_a_mock_tree() {
        let mut refs = Refs::default();
        let o = build(&colors(true), &mut refs, Limits::default(), &[]);
        assert_eq!(
            o.text,
            "window \"Settings\"\n[t1] text field \"Find a setting\" = \"colors\"\ngroup \"Navigation\":\n  [i1] item \"Home\"\n  [i2] item \"Personalization\" selected\ngroup \"Colors\":\n  [c1] toggle \"Transparency effects\" on\n  text \"Windows and surfaces appear translucent\"\n  [t2] text field \"Wi-Fi password\" = [hidden]\n"
        );
        assert_eq!(refs.key("c1"), Some("rt.7"));
        assert_eq!(o.shown["c1"].acts, [Act::Toggle]);
        assert!(o.shown["t2"].secret);
    }

    #[test]
    fn password_values_never_show() {
        let mut refs = Refs::default();
        let mut tree = colors(true);
        tree.children[0].secret = true; // even a field whose value is set
        let o = build(&tree, &mut refs, Limits::default(), &[]);
        assert!(
            !o.text.contains("hunter2") && !o.text.contains("\"colors\""),
            "{}",
            o.text
        );
        assert_eq!(o.text.matches("[hidden]").count(), 2);
    }

    #[test]
    fn refs_stay_the_same_across_reads() {
        let mut refs = Refs::default();
        let a = build(&colors(true), &mut refs, Limits::default(), &[]);
        // A new element before the toggle doesn't renumber it; the new one gets the next number.
        let mut tree = colors(false);
        tree.children[2]
            .children
            .insert(0, n("rt.20", Role::Toggle, "Show accent color"));
        let b = build(&tree, &mut refs, Limits::default(), &[]);
        assert!(a.text.contains("[c1] toggle \"Transparency effects\" on"));
        assert!(
            b.text.contains("[c1] toggle \"Transparency effects\" off")
                && b.text.contains("[c2] toggle \"Show accent color\""),
            "{}",
            b.text
        );
        assert_eq!(refs.key("c1"), Some("rt.7"));
        assert_eq!(refs.key("c2"), Some("rt.20"));
        assert_eq!(refs.key("c9"), None);
    }

    #[test]
    fn caps_cut_and_say_so() {
        let mut root = Node {
            key: "w".into(),
            role: Role::Window,
            name: "Device Manager".into(),
            ..Node::default()
        };
        root.children = (0..50)
            .map(|i| n(&format!("k{i}"), Role::Button, &format!("Button {i}")))
            .collect();
        let o = build(
            &root,
            &mut Refs::default(),
            Limits {
                nodes: 10,
                ..Limits::default()
            },
            &[],
        );
        assert_eq!(o.text.lines().filter(|l| l.starts_with("[b")).count(), 10);
        assert!(
            o.text
                .ends_with("… 40 more elements not shown: scroll, or open the page they are on.\n"),
            "{}",
            o.text
        );
        let deep = (0..60).fold(n("leaf", Role::Button, "Deep"), |c, i| Node {
            key: format!("d{i}"),
            children: vec![c],
            ..Node::default()
        });
        let o = build(
            &Node {
                children: vec![deep],
                ..Node::default()
            },
            &mut Refs::default(),
            Limits::default(),
            &[],
        );
        assert!(!o.text.contains("Deep"), "beyond the depth cap");
        let long = n("x", Role::Text, &"word ".repeat(100));
        let o = build(
            &Node {
                children: vec![long],
                ..Node::default()
            },
            &mut Refs::default(),
            Limits::default(),
            &[],
        );
        assert!(o.text.lines().all(|l| l.chars().count() < 200));
    }

    /// A sidebar row with its cell (both named alike; the row selects).
    fn row(key: &str, name: &str, selected: bool) -> Node {
        let cell = Node {
            key: format!("{key}/cell"),
            role: Role::ListItem,
            name: name.into(),
            selected: selected.then_some(true),
            ..Node::default()
        };
        let mut r = n(key, Role::ListItem, name);
        r.selected = selected.then_some(true);
        r.children = vec![cell];
        r
    }

    fn group(kids: Vec<Node>) -> Node {
        Node {
            role: Role::Container,
            children: kids,
            ..Node::default()
        }
    }

    /// The shapes macOS 15 System Settings > Appearance (German) gave in the first live run.
    fn erscheinungsbild() -> Node {
        let bare = |k: &str| Node {
            key: k.into(),
            role: Role::Button,
            acts: vec![Act::Invoke],
            ..Node::default()
        };
        let mut close = bare("b-close");
        close.hint = "AXCloseButton".into();
        let mut toggle = n("t", Role::Toggle, "");
        toggle.checked = Some(true);
        let combo = |k: &str, v: &str| Node {
            key: k.into(),
            role: Role::ComboBox,
            value: Some(v.into()),
            acts: vec![Act::SetValue],
            ..Node::default()
        };
        let mut sep = n("sep", Role::ListItem, "");
        sep.acts = vec![Act::Select];
        let sidebar = group(vec![
            sep.clone(),
            row("r-acct", "Max Mustermann, Apple Account", false),
            row("r-wlan", "WLAN", false),
            sep,
            row("r-app", "Erscheinungsbild", true),
        ]);
        let mut fake_id = bare("b-id");
        fake_id.hint = "_NS:42".into();
        Node {
            key: "w".into(),
            role: Role::Window,
            name: "Erscheinungsbild".into(),
            children: vec![
                close,
                bare("b2"),
                bare("b3"),
                fake_id,
                sidebar,
                group(vec![
                    n(
                        "x1",
                        Role::Text,
                        "Fensterhintergrund mit Hintergrundbildfarbe einfärben",
                    ),
                    toggle,
                ]),
                group(vec![
                    n("x2", Role::Text, "Auswahlfarbe für Text"),
                    combo("cb1", "Automatisch"),
                ]),
                // The label in a group of its own, the control in the next one: the same group as the model sees it.
                group(vec![
                    group(vec![n("x3", Role::Text, "Größe der Seitenleistensymbole")]),
                    group(vec![combo("cb2", "Mittel")]),
                ]),
                n("x4", Role::Text, "Angemeldet als max.mustermann@icloud.com"),
            ],
            ..Node::default()
        }
    }

    #[test]
    fn rows_once_controls_labelled_nameless_ones_left_out() {
        let mut refs = Refs::default();
        let before = 20; // lines the first builder gave for this tree
        let o = build(&erscheinungsbild(), &mut refs, Limits::default(), &[]);
        assert_eq!(
            o.text,
            "window \"Erscheinungsbild\"\n[b1] button \"Close\"\n[i1] item [account]\n[i2] item \"WLAN\"\n[i3] item \"Erscheinungsbild\" selected\n[c1] toggle \"Fensterhintergrund mit Hintergrundbildfarbe einfärben\" on\n[x1] list box \"Auswahlfarbe für Text\" = \"Automatisch\"\n[x2] list box \"Größe der Seitenleistensymbole\" = \"Mittel\"\ntext [account]\n"
        );
        assert!(o.text.lines().count() < before / 2);
        // The row keeps the ref and acts (select); the cell under it is gone.
        assert_eq!(refs.key("i2"), Some("r-wlan"));
        assert_eq!(o.shown["i2"].acts, [Act::Select]);
        // A row whose child is the one that acts: the child's key and acts.
        let mut r = row("r", "Bluetooth", false);
        r.acts.clear();
        r.children[0].acts = vec![Act::Select];
        let t = tidy(r);
        assert_eq!(
            (t.key.as_str(), t.acts.as_slice(), t.children.len()),
            ("r/cell", &[Act::Select][..], 0)
        );
        assert_eq!(hint_name("AXMinimizeButton"), Some("Minimize"));
        assert_eq!(hint_name("BackButton"), Some("Back"));
        assert_eq!(hint_name("go_full_screen"), Some("Full screen"));
        assert_eq!(hint_name("_NS:42"), None);
        assert_eq!(hint_name("AXAddress"), None);
    }

    /// The user's name, email and account row never reach the model; the masking is checked on made-up names only.
    #[test]
    fn personal_identity_is_masked() {
        let me = ["Ann Example".to_string(), "ann".to_string()];
        let mut root = Node {
            key: "w".into(),
            role: Role::Window,
            name: "Settings".into(),
            ..Node::default()
        };
        root.children = vec![
            n("1", Role::ListItem, "Ann Example"),
            n("2", Role::Text, "ann.example@outlook.com"),
            n("3", Role::Text, "Microsoft account"),
            n("4", Role::Text, "Channel"),
            n("5", Role::Text, "Signed in as ANN"),
            Node {
                key: "6".into(),
                role: Role::TextField,
                name: "Email".into(),
                value: Some("a.b@c.de".into()),
                acts: vec![Act::SetValue],
                ..Node::default()
            },
            n("7", Role::ListItem, "Apple-ID"),
        ];
        let o = build(&root, &mut Refs::default(), Limits::default(), &me);
        assert_eq!(
            o.text,
            // Masked texts read alike, so the repeats go.
            "window \"Settings\"\n[i1] item [account]\ntext [account]\ntext \"Channel\"\n[t1] text field \"Email\" = [account]\n[i2] item [account]\n"
        );
        for secret in ["Ann", "ann.example", "a.b@c.de", "Example"] {
            assert!(!o.text.contains(secret), "{secret} leaked");
        }
    }

    /// The live German sidebar: "<First Last>, Apple Account" with no-break spaces, and the OS giving the full name
    /// decomposed (NFD) while the screen shows it composed. Made-up name only.
    #[test]
    fn account_row_is_masked_whatever_the_spaces_and_accents() {
        let screen = "Jürgen Müller,\u{a0}Apple\u{a0}Account";
        let os_name = "Ju\u{308}rgen Mu\u{308}ller".to_string();
        for (shown, private) in [
            (screen, vec![]),
            ("Jürgen\u{a0}Müller", vec![os_name.clone()]),
            ("Jürgen\u{202f}Müller", vec![os_name.clone()]),
            ("Jürgen Mül\u{ad}ler", vec![os_name.clone()]),
        ] {
            let sidebar = group(vec![
                row("r-acct", shown, false),
                row("r-wlan", "WLAN", false),
            ]);
            let root = Node {
                key: "w".into(),
                role: Role::Window,
                name: "Erscheinungsbild".into(),
                children: vec![sidebar],
                ..Node::default()
            };
            let o = build(&root, &mut Refs::default(), Limits::default(), &private);
            assert_eq!(
                o.text,
                "window \"Erscheinungsbild\"\n[i1] item [account]\n[i2] item \"WLAN\"\n",
                "case of {} bytes",
                shown.len()
            );
            assert!(
                o.text.lines().all(|l| !personal(l, &private)),
                "nothing personal left"
            );
        }
        assert_eq!(fold("Apple\u{a0}Account"), "apple account");
        assert!(!personal("Erscheinungsbild", &[os_name]));
    }

    /// A web app's page: the chat, a message box's draft, payment fields and the user's own names never reach the
    /// model; the settings and the settings search box do. Made-up names only.
    #[test]
    fn web_pages_keep_only_settings() {
        let field = |k: &str, name: &str, v: &str| Node { key: k.into(), role: Role::TextField, name: name.into(), value: Some(v.into()), acts: vec![Act::SetValue], ..Node::default() };
        let mut chat = group(vec![n("m1", Role::Text, "Ann: see you at 5, the door code is 4711")]);
        chat.name = "Messages in #general".into();
        let mut log = group(vec![n("m2", Role::Text, "Bob: secret plans")]);
        log.hint = "AXApplicationLog".into();
        let mut art = group(vec![n("m3", Role::Text, "Carl: the photos")]);
        art.hint = "article".into();
        let mut cam = n("cam", Role::ComboBox, "Camera");
        cam.value = Some("OBS Virtual Camera".into());
        let root = Node {
            key: "w".into(),
            role: Role::Window,
            name: "Discord".into(),
            url: Some("https://discord.com/channels/@me".into()),
            children: vec![
                chat,
                log,
                art,
                field("draft", "Message #general", "hello there"),
                field("search", "Search", "camera"),
                field("card", "Card number", "4111 1111 1111 1111"),
                n("h1", Role::Heading, "Username"),
                n("u1", Role::Text, "annex_77"),
                group(vec![n("h2", Role::Text, "Phone Number")]),
                group(vec![n("p1", Role::Text, "+39 333 123 4567")]),
                n("t9", Role::Text, "Your number +49 170 1234567 is verified"),
                n("tab", Role::Tab, "Voice & Video"),
                cam,
            ],
            ..Node::default()
        };
        let mut private = vec![];
        let tree = web(root, &mut private);
        let o = build(&tree, &mut Refs::default(), Limits::default(), &private);
        for gone in ["4711", "secret plans", "photos", "hello there", "4111", "annex_77", "333 123", "170 1234567", "#general"] {
            assert!(!o.text.contains(gone), "{gone} leaked:\n{}", o.text);
        }
        assert!(o.text.contains("[t1] text field \"Search\" = \"camera\""), "{}", o.text);
        assert!(o.text.contains("[x1] list box \"Camera\" = \"OBS Virtual Camera\""), "{}", o.text);
        assert!(o.text.contains("[a1] tab \"Voice & Video\""), "{}", o.text);
        assert!(o.shown["t2"].secret, "a card field is never typed into");
        assert_eq!(tree.url.as_deref(), Some("https://discord.com/channels/@me"));
    }

    /// Safari's Settings sidebar: the row selects, its cell names it; a website's row holds its own list box.
    #[test]
    fn rows_named_by_cells_and_their_settings() {
        let mut r = n("row", Role::ListItem, "");
        r.children = vec![Node { key: "cell".into(), role: Role::ListItem, name: "Camera".into(), ..Node::default() }];
        let mut site = n("row2", Role::ListItem, "example.com");
        let mut pop = n("pop", Role::ComboBox, "");
        (pop.value, pop.acts) = (Some("Ask".into()), vec![Act::Invoke]);
        site.children = vec![group(vec![pop])];
        let o = build(&Node { key: "w".into(), role: Role::Window, name: "Websites".into(), children: vec![r, site], ..Node::default() }, &mut Refs::default(), Limits::default(), &[]);
        assert_eq!(o.text, "window \"Websites\"\n[i1] item \"Camera\"\n[i2] item \"example.com\"\n  [x1] list box \"example.com\" = \"Ask\"\n");
        assert_eq!(o.shown["i1"].acts, [Act::Select], "the row's key and acts");
    }

    /// The same text twice in a group, and a group header nothing is shown under, go.
    #[test]
    fn repeated_text_and_empty_headers_go() {
        let header = |name: &str, kids: Vec<Node>| Node {
            role: Role::Container,
            name: name.into(),
            children: kids,
            ..Node::default()
        };
        let mut big = n("t1", Role::Toggle, "Große Symbole");
        big.checked = Some(false);
        let root = Node {
            key: "w".into(),
            role: Role::Window,
            name: "Erscheinungsbild".into(),
            children: vec![
                n("a", Role::Text, "Farbe"),
                n("b", Role::Text, "Farbe"),
                header("Symbol- & Widget-Stil", vec![n("sep", Role::Button, "")]),
                header("Seitenleiste", vec![header("Leer", vec![]), big]),
            ],
            ..Node::default()
        };
        let o = build(&root, &mut Refs::default(), Limits::default(), &[]);
        assert_eq!(
            o.text,
            "window \"Erscheinungsbild\"\ntext \"Farbe\"\ngroup \"Seitenleiste\":\n  [c1] toggle \"Große Symbole\" off\n"
        );
    }

    #[test]
    fn diff_sends_only_changes() {
        let mut refs = Refs::default();
        let on = build(&colors(true), &mut refs, Limits::default(), &[]).text;
        let off = build(&colors(false), &mut refs, Limits::default(), &[]).text;
        assert_eq!(diff(&on, &on), "no change");
        assert_eq!(
            diff(&on, &off),
            "- [c1] toggle \"Transparency effects\" on\n+ [c1] toggle \"Transparency effects\" off"
        );
        let other = "window \"Settings\"\n".to_string()
            + &(0..20)
                .map(|i| format!("[b{i}] button \"B{i}\"\n"))
                .collect::<String>();
        assert!(diff(&on, &other).starts_with("the window changed:\nwindow \"Settings\"\n[b0]"));
    }
}

#[cfg(test)]
mod date_tests {
    use super::*;

    /// A router log's time stamps stay readable; a phone number is still masked.
    #[test]
    fn dates_are_no_phone_numbers() {
        let t = |name: &str| Node { role: Role::Text, name: name.into(), ..Node::default() };
        let page = Node { role: Role::Window, children: vec![t("15.12.2026 14:01:58 Critical (3) No Ranging Response received - T3 time-out"), t("2026-12-15 14:02:05 GPON: LOS"), t("Call +39 06 1234 5678")], ..Node::default() };
        let mut private = vec![];
        web(page, &mut private);
        assert_eq!(private, ["+39 06 1234 5678"], "{private:?}");
    }
}
