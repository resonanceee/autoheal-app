//! The saved report as an A4 PDF in the app's look (Graphite header with the "ah." mark, light body, the app's accent
//! and status colours). Every text comes from the frontend in the user's language; this file only adds the device
//! (computer name, OS) and lays it out. Inter (OFL, `assets/Inter-OFL.txt`), subset to Latin + Cyrillic with
//! `fontTools.subset --unicodes=U+0020-007E,U+00A0-017F,U+0218-021B,U+0400-04FF,U+2000-206F,U+20AC,U+2116,U+2122,
//! U+2190-2193,U+2212,U+2713,U+FFFD --layout-features=kern,liga,calt --no-hinting --desubroutinize`.

use krilla::color::rgb;
use krilla::geom::{Path, PathBuilder, Point, Transform};
use krilla::metadata::Metadata;
use krilla::num::NormalizedF32;
use krilla::page::PageSettings;
use krilla::paint::{Fill, LineCap, LineJoin, Paint, Stroke};
use krilla::surface::Surface;
use krilla::text::{Font, TextDirection};
use krilla::Document;
use serde::Deserialize;

const REGULAR: &[u8] = include_bytes!("../assets/Inter-Regular.ttf");
const SEMIBOLD: &[u8] = include_bytes!("../assets/Inter-SemiBold.ttf");

/// What the frontend sends (report.ts `doc`), already in the user's language.
#[derive(Deserialize)]
pub struct Doc {
    pub lang: String,
    pub title: String,
    pub date: String,
    /// ok | look | past
    pub tone: String,
    pub outcome: String,
    pub summary: String,
    pub facts: Vec<(String, String)>,
    /// Labels for the computer's name and its operating system; the values are filled in here.
    pub device: (String, String),
    pub id: String,
    pub sections: Vec<Section>,
}

#[derive(Deserialize)]
pub struct Section {
    pub title: String,
    pub rows: Vec<Row>,
}

/// `state` as in Rows.svelte: ok | bad | step | past (anything else draws as past).
#[derive(Deserialize)]
pub struct Row {
    pub state: String,
    pub text: String,
}

// A4 in points, margins.
const W: f32 = 595.28;
const H: f32 = 841.89;
const M: f32 = 48.0;
const BAND: f32 = 88.0;
const BOTTOM: f32 = H - 64.0;

// app.html tokens: light body, Graphite header.
const FG: u32 = 0x15171c;
const SUB: u32 = 0x596072;
const SURFACE: u32 = 0xeef1f6;
const HAIR: u32 = 0xdcdfe6;
const ACC: u32 = 0x0b6bcb;
const OK: u32 = 0x188a4a;
const LOOK: u32 = 0xe09b00;
const LOOK_EDGE: u32 = 0x8a4d00;
const GRAPHITE: u32 = 0x202020;
const INK_DARK: u32 = 0xeef1f6; // the "ah." ink on dark surfaces

/// The text faces, for drawing (krilla) and measuring (ttf-parser).
struct Fonts {
    regular: Font,
    bold: Font,
    regular_face: ttf_parser::Face<'static>,
    bold_face: ttf_parser::Face<'static>,
}

impl Fonts {
    fn load() -> Result<Self, String> {
        let font = |b: &'static [u8]| Font::new(b.into(), 0).ok_or("font");
        let face = |b: &'static [u8]| ttf_parser::Face::parse(b, 0).map_err(|e| e.to_string());
        Ok(Fonts { regular: font(REGULAR)?, bold: font(SEMIBOLD)?, regular_face: face(REGULAR)?, bold_face: face(SEMIBOLD)? })
    }

    /// Advance width without kerning: never narrower than what is drawn, so wrapping errs on the safe side.
    fn width(&self, text: &str, size: f32, bold: bool) -> f32 {
        let face = if bold { &self.bold_face } else { &self.regular_face };
        let units: u32 = text
            .chars()
            .map(|c| face.glyph_index(c).and_then(|g| face.glyph_hor_advance(g)).unwrap_or(face.units_per_em() / 2) as u32)
            .sum();
        units as f32 * size / face.units_per_em() as f32
    }

    fn font(&self, bold: bool) -> Font {
        if bold { self.bold.clone() } else { self.regular.clone() }
    }
}

/// Greedy line breaking at spaces; a word wider than the line is split between characters. Newlines are kept.
fn wrap(text: &str, max: f32, width: impl Fn(&str) -> f32) -> Vec<String> {
    let mut lines = Vec::new();
    for para in text.split('\n') {
        let mut line = String::new();
        for word in para.split_whitespace() {
            let candidate = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
            if width(&candidate) <= max {
                line = candidate;
                continue;
            }
            if !line.is_empty() {
                lines.push(std::mem::take(&mut line));
            }
            for c in word.chars() {
                line.push(c);
                if width(&line) > max && line.chars().count() > 1 {
                    let last = line.pop().unwrap();
                    lines.push(std::mem::replace(&mut line, last.to_string()));
                }
            }
        }
        lines.push(line);
    }
    lines
}

fn color(hex: u32) -> rgb::Color {
    rgb::Color::new((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

fn fill(s: &mut Surface, paint: impl Into<Paint>, opacity: f32) {
    s.set_fill(Some(Fill { paint: paint.into(), opacity: NormalizedF32::new(opacity).unwrap(), rule: Default::default() }));
}

fn solid(s: &mut Surface, hex: u32) {
    fill(s, color(hex), 1.0);
}

fn rrect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Path {
    const K: f32 = 0.552_284_8; // cubic approximation of a quarter circle
    let mut p = PathBuilder::new();
    p.move_to(x + r, y);
    p.line_to(x + w - r, y);
    p.cubic_to(x + w - r + r * K, y, x + w, y + r - r * K, x + w, y + r);
    p.line_to(x + w, y + h - r);
    p.cubic_to(x + w, y + h - r + r * K, x + w - r + r * K, y + h, x + w - r, y + h);
    p.line_to(x + r, y + h);
    p.cubic_to(x + r - r * K, y + h, x, y + h - r + r * K, x, y + h - r);
    p.line_to(x, y + r);
    p.cubic_to(x, y + r - r * K, x + r - r * K, y, x + r, y);
    p.close();
    p.finish().unwrap()
}

fn circle(cx: f32, cy: f32, r: f32) -> Path {
    rrect(cx - r, cy - r, 2.0 * r, 2.0 * r, r)
}

fn line(points: &[(f32, f32)]) -> Path {
    let mut p = PathBuilder::new();
    p.move_to(points[0].0, points[0].1);
    for &(x, y) in &points[1..] {
        p.line_to(x, y);
    }
    p.finish().unwrap()
}

fn stroke(s: &mut Surface, hex: u32, width: f32) {
    s.set_stroke(Some(Stroke { paint: color(hex).into(), width, line_cap: LineCap::Round, ..Default::default() }));
}

/// The "ah." mark for dark backgrounds (branding round 5, `ah-icons.js` icon 4, regular cut), then "Autoheal" in Inter
/// SemiBold on its baseline. Mark units: the board's 80×56 viewBox from (-1, 4); the drawn mark spans x 1.2–69.4 and
/// y 9.3–52.7 (stroke edges), its letters sit on y 52.7. Drawn strokes, no font.
fn lockup(s: &mut Surface, f: &Fonts, x: f32, top: f32, height: f32) {
    let k = height / 43.4;
    s.push_transform(&Transform::from_row(k, 0.0, 0.0, k, x - 1.2 * k, top - 9.3 * k));
    s.set_fill(None);
    s.set_stroke(Some(Stroke { paint: color(INK_DARK).into(), width: 7.4, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Default::default() }));
    s.draw_path(&circle(14.5, 39.4, 9.6));
    s.draw_path(&line(&[(24.1, 29.8), (24.1, 49.0)]));
    s.draw_path(&line(&[(35.0, 13.0), (35.0, 49.0)]));
    let mut h = PathBuilder::new(); // the h's shoulder: c0-6.4 4.3-10.2 9.4-10.2 S53.8 33.4 53.8 40 V49
    h.move_to(35.0, 40.0);
    h.cubic_to(35.0, 33.6, 39.3, 29.8, 44.4, 29.8);
    h.cubic_to(49.5, 29.8, 53.8, 33.4, 53.8, 40.0);
    h.line_to(53.8, 49.0);
    s.draw_path(&h.finish().unwrap());
    s.set_stroke(None);
    solid(s, 0x60cdff);
    s.draw_path(&circle(64.5, 46.0, 4.9));
    s.pop();
    let size = height * 0.62;
    solid(s, INK_DARK);
    s.draw_text(Point::from_xy(x + 68.2 * k + height * 0.42, top + height), f.font(true), size, "Autoheal", false, TextDirection::Auto);
}

/// The status shapes from the brand: a dot with a tick (fine), the amber diamond with its edge (needs a look), a
/// grey dot with a dash (stopped, undone, skipped) and a numbered accent dot (a step). `(x, y)` is the top left.
fn marker(s: &mut Surface, f: &Fonts, kind: &str, x: f32, y: f32, d: f32, number: usize) {
    let (cx, cy, r) = (x + d / 2.0, y + d / 2.0, d / 2.0);
    s.set_stroke(None);
    match kind {
        "ok" => {
            solid(s, OK);
            s.draw_path(&circle(cx, cy, r));
            s.set_fill(None);
            stroke(s, 0xffffff, d * 0.12);
            s.draw_path(&line(&[(cx - r * 0.42, cy + r * 0.02), (cx - r * 0.1, cy + r * 0.34), (cx + r * 0.45, cy - r * 0.3)]));
        }
        "bad" | "look" => {
            solid(s, LOOK);
            stroke(s, LOOK_EDGE, d * 0.08);
            let q = r * 0.92;
            let mut p = PathBuilder::new();
            p.move_to(cx, cy - q);
            p.line_to(cx + q, cy);
            p.line_to(cx, cy + q);
            p.line_to(cx - q, cy);
            p.close();
            s.draw_path(&p.finish().unwrap());
        }
        "step" => {
            solid(s, ACC);
            s.draw_path(&circle(cx, cy, r));
            let n = number.to_string();
            let size = d * 0.6;
            solid(s, 0xffffff);
            s.draw_text(Point::from_xy(cx - f.width(&n, size, true) / 2.0, cy + size * 0.36), f.font(true), size, &n, false, TextDirection::Auto);
        }
        _ => {
            solid(s, SUB);
            s.draw_path(&circle(cx, cy, r));
            s.set_fill(None);
            stroke(s, 0xffffff, d * 0.12);
            s.draw_path(&line(&[(cx - r * 0.4, cy), (cx + r * 0.4, cy)]));
        }
    }
    s.set_stroke(None);
}

type Op = Box<dyn Fn(&mut Surface, &Fonts)>;

/// Collects drawing per page, so the footer can say "1 / 2" once the page count is known.
struct Layout<'f> {
    f: &'f Fonts,
    pages: Vec<Vec<Op>>,
    y: f32,
}

impl Layout<'_> {
    fn op(&mut self, op: impl Fn(&mut Surface, &Fonts) + 'static) {
        self.pages.last_mut().unwrap().push(Box::new(op));
    }

    /// Starts a new page when `h` more points don't fit.
    fn room(&mut self, h: f32) {
        if self.y + h > BOTTOM {
            self.pages.push(Vec::new());
            self.y = M;
        }
    }

    fn text(&mut self, x: f32, y: f32, size: f32, bold: bool, hex: u32, text: String) {
        self.op(move |s, f| {
            solid(s, hex);
            s.draw_text(Point::from_xy(x, y), f.font(bold), size, &text, false, TextDirection::Auto);
        });
    }

    fn lines(&self, text: &str, size: f32, bold: bool, max: f32) -> Vec<String> {
        wrap(text, max, |t| self.f.width(t, size, bold))
    }
}

/// Renders `doc` with `device` = (computer name, OS) when known.
pub fn pdf(doc: &Doc, device: (Option<String>, Option<String>)) -> Result<Vec<u8>, String> {
    let fonts = Fonts::load()?;
    let mut l = Layout { f: &fonts, pages: vec![Vec::new()], y: 0.0 };
    let content = W - 2.0 * M;

    // Header band with the logo.
    l.op(|s, f| {
        solid(s, GRAPHITE);
        s.draw_path(&rrect(0.0, 0.0, W, BAND, 0.0));
        lockup(s, f, M, BAND / 2.0 - 13.0, 26.0);
    });

    // Title and date.
    l.y = BAND + 44.0;
    for line in l.lines(&doc.title, 24.0, true, content) {
        l.text(M, l.y, 24.0, true, FG, line);
        l.y += 30.0;
    }
    l.y -= 10.0;
    for line in l.lines(&doc.date, 11.0, false, content) {
        l.text(M, l.y, 11.0, false, SUB, line);
        l.y += 15.0;
    }
    l.y += 14.0;

    // Status card: outcome and the summary.
    let (soft, ink) = match doc.tone.as_str() {
        "ok" => (0xdfefe6, OK),
        "look" => (0xf7ecdb, LOOK_EDGE),
        _ => (SURFACE, SUB),
    };
    let pad = 16.0;
    let text_x = M + pad + 30.0;
    let summary = l.lines(&doc.summary, 11.0, false, W - M - pad - text_x);
    let outcome = l.lines(&doc.outcome, 15.0, true, W - M - pad - text_x);
    let card = pad + outcome.len() as f32 * 20.0 + if doc.summary.trim().is_empty() { 0.0 } else { 4.0 + summary.len() as f32 * 16.0 } + pad - 2.0;
    let (top, tone) = (l.y, doc.tone.clone());
    l.op(move |s, f| {
        solid(s, soft);
        s.draw_path(&rrect(M, top, content, card, 10.0));
        marker(s, f, &tone, M + pad, top + pad + 1.0, 18.0, 0);
    });
    let mut y = top + pad + 14.0;
    for line in outcome {
        l.text(text_x, y, 15.0, true, ink, line);
        y += 20.0;
    }
    y += 2.0;
    if !doc.summary.trim().is_empty() {
        for line in summary {
            l.text(text_x, y, 11.0, false, FG, line);
            y += 16.0;
        }
    }
    l.y = top + card + 22.0;

    // Facts in columns: area, computer, OS.
    let mut facts = doc.facts.clone();
    if let Some(name) = device.0 {
        facts.push((doc.device.0.clone(), name));
    }
    if let Some(os) = device.1 {
        facts.push((doc.device.1.clone(), os));
    }
    if !facts.is_empty() {
        let col = content / facts.len() as f32;
        let cells: Vec<_> = facts
            .iter()
            .map(|(k, v)| (l.lines(&k.to_uppercase(), 8.0, true, col - 12.0), l.lines(v, 11.0, false, col - 12.0)))
            .collect();
        let rows = cells.iter().map(|(k, v)| k.len() as f32 * 11.0 + v.len() as f32 * 15.0).fold(0.0, f32::max);
        let h = rows + 26.0;
        let top = l.y;
        l.op(move |s, _| {
            solid(s, HAIR);
            s.draw_path(&rrect(M, top, content, 0.75, 0.0));
            s.draw_path(&rrect(M, top + h, content, 0.75, 0.0));
        });
        for (i, (k, v)) in cells.into_iter().enumerate() {
            let x = M + i as f32 * col;
            let mut y = top + 20.0;
            for line in k {
                l.text(x, y, 8.0, true, SUB, line);
                y += 11.0;
            }
            y += 4.0;
            for line in v {
                l.text(x, y, 11.0, false, FG, line);
                y += 15.0;
            }
        }
        l.y = top + h + 12.0;
    }

    // Sections: heading with an accent bar, then rows with their status shapes.
    let text_x = M + 22.0;
    for section in doc.sections.iter().filter(|s| !s.rows.is_empty()) {
        let rows: Vec<_> = section.rows.iter().map(|r| (r.state.clone(), l.lines(&r.text, 10.5, false, W - M - text_x))).collect();
        let head = l.lines(&section.title, 12.5, true, content - 10.0);
        let head_h = 22.0 + head.len() as f32 * 17.0;
        l.room(head_h + rows[0].1.len() as f32 * 15.0 + 6.0); // keep the heading with its first row
        l.y += 22.0;
        let top = l.y;
        l.op(move |s, _| {
            solid(s, ACC);
            s.draw_path(&rrect(M, top - 11.0, 3.0, 14.0, 1.5));
        });
        for line in head {
            l.text(M + 10.0, l.y, 12.5, true, FG, line);
            l.y += 17.0;
        }
        l.y -= 1.0;
        for (n, (state, lines)) in rows.into_iter().enumerate() {
            let h = lines.len() as f32 * 15.0 + 6.0;
            l.room(h);
            let top = l.y;
            l.op(move |s, f| marker(s, f, &state, M + 1.0, top + 0.5, 13.0, n + 1));
            let mut y = top + 10.5;
            for line in lines {
                l.text(text_x, y, 10.5, false, FG, line);
                y += 15.0;
            }
            l.y += h;
        }
    }

    let mut document = Document::new();
    document.set_metadata(Metadata::new().title(doc.title.clone()).language(doc.lang.clone()).creator("Autoheal".into()));
    let total = l.pages.len();
    for (i, ops) in l.pages.iter().enumerate() {
        let mut page = document.start_page_with(PageSettings::from_wh(W, H).ok_or("page")?);
        let mut s = page.surface();
        for op in ops {
            op(&mut s, &fonts);
        }
        // Footer: the run id (support finds the .json by it) and the page number.
        solid(&mut s, HAIR);
        s.draw_path(&rrect(M, H - 44.0, content, 0.75, 0.0));
        solid(&mut s, SUB);
        s.draw_text(Point::from_xy(M, H - 30.0), fonts.font(false), 8.0, &format!("Autoheal · {}", doc.id), false, TextDirection::Auto);
        if total > 1 {
            let n = format!("{} / {total}", i + 1);
            s.draw_text(Point::from_xy(W - M - fonts.width(&n, 8.0, false), H - 30.0), fonts.font(false), 8.0, &n, false, TextDirection::Auto);
        }
        s.finish();
        page.finish();
    }
    document.finish().map_err(|e| format!("{e:?}"))
}

/// The computer's name and operating system as the user knows them, when they can be read.
pub fn device() -> (Option<String>, Option<String>) {
    let clean = |s: String| Some(s.trim().to_string()).filter(|s| !s.is_empty());
    #[cfg(windows)]
    return (
        std::env::var("COMPUTERNAME").ok().and_then(clean),
        crate::tray_promo::reg(&["query", r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion"]).and_then(|o| windows_name(&o)),
    );
    #[cfg(target_os = "linux")]
    return (
        std::fs::read_to_string("/proc/sys/kernel/hostname").ok().and_then(clean),
        std::fs::read_to_string("/etc/os-release").ok().and_then(|t| os_release_name(&t)),
    );
    #[cfg(target_os = "macos")]
    {
        let out = |cmd: &str, args: &[&str]| {
            std::process::Command::new(cmd).args(args).output().ok().and_then(|o| clean(String::from_utf8_lossy(&o.stdout).into_owned()))
        };
        return (out("/usr/sbin/scutil", &["--get", "ComputerName"]), out("/usr/bin/sw_vers", &["-productVersion"]).map(|v| format!("macOS {v}")));
    }
    #[allow(unreachable_code)]
    (None, None)
}

/// `reg query ...\CurrentVersion` output to "Windows 11 Home 24H2". ProductName still says "Windows 10" on Windows 11;
/// build 22000 and later is 11.
#[cfg(any(windows, test))]
fn windows_name(reg_output: &str) -> Option<String> {
    let value = |name: &str| {
        reg_output.lines().find_map(|l| {
            let (n, v) = l.trim().split_once("REG_SZ")?;
            (n.trim() == name).then(|| v.trim().to_string())
        })
    };
    let mut product = value("ProductName")?;
    if value("CurrentBuild").and_then(|b| b.parse::<u32>().ok()).is_some_and(|b| b >= 22000) {
        product = product.replacen("Windows 10", "Windows 11", 1);
    }
    Some(match value("DisplayVersion") {
        Some(v) if !v.is_empty() => format!("{product} {v}"),
        _ => product,
    })
}

/// PRETTY_NAME (else NAME) from /etc/os-release, quotes removed.
#[cfg(any(target_os = "linux", test))]
fn os_release_name(text: &str) -> Option<String> {
    let get = |key: &str| {
        text.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('=')).map(|v| v.trim().trim_matches(['"', '\'']).to_string())
    };
    get("PRETTY_NAME").or_else(|| get("NAME")).filter(|v| !v.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(lang: &str) -> Doc {
        Doc {
            lang: lang.into(),
            title: "Отчёт Autoheal".into(),
            date: "пятница, 28 ноября 2026 г. в 18:04".into(),
            tone: "ok".into(),
            outcome: "Исправлено".into(),
            summary: "Bluetooth был выключен, поэтому наушники не могли подключиться. Autoheal снова включил его.".into(),
            facts: vec![("Область".into(), "Bluetooth".into())],
            device: ("Компьютер".into(), "Система".into()),
            id: "2026-11-28T18:04:05Z-ab12".into(),
            sections: vec![Section {
                title: "Что сделал Autoheal".into(),
                rows: (0..60).map(|i| Row { state: ["ok", "bad", "step", "past"][i % 4].into(), text: format!("Строка {i}: Bluetooth был выключен · снова включён") }).collect(),
            }],
        }
    }

    #[test]
    fn renders_cyrillic_over_several_pages() {
        let bytes = pdf(&sample("ru"), (Some("DESKTOP-1".into()), Some("Windows 11 Home 24H2".into()))).unwrap();
        assert!(bytes.starts_with(b"%PDF-"));
        let pages = bytes.windows(10).filter(|w| w == b"/Type /Page" || w.starts_with(b"/Type/Page")).count();
        assert!(pages >= 2, "60 rows need a second page");
    }

    #[test]
    fn wrap_breaks_at_spaces_and_splits_long_words() {
        let w = |s: &str| s.chars().count() as f32;
        assert_eq!(wrap("one two three", 7.0, w), ["one two", "three"]);
        assert_eq!(wrap("abcdefghij", 4.0, w), ["abcd", "efgh", "ij"]);
        assert_eq!(wrap("a\nb", 10.0, w), ["a", "b"]);
        assert_eq!(wrap("", 10.0, w), [""]);
    }

    #[test]
    fn every_language_has_its_glyphs() {
        let f = Fonts::load().unwrap();
        for c in "AaÀàÄäÖöÜüßÈèÉéÌìÒòÙùАаЁёЖжЩщЪъЯя·–—“”‘’…€№".chars() {
            assert!(f.regular_face.glyph_index(c).is_some() && f.bold_face.glyph_index(c).is_some(), "{c}");
        }
    }

    #[test]
    fn windows_name_says_11_from_the_build() {
        let out = "\r\nHKEY_LOCAL_MACHINE\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\r\n    CurrentBuild    REG_SZ    26200\r\n    DisplayVersion    REG_SZ    25H2\r\n    ProductName    REG_SZ    Windows 10 Home\r\n";
        assert_eq!(windows_name(out).as_deref(), Some("Windows 11 Home 25H2"));
        assert_eq!(windows_name("    ProductName    REG_SZ    Windows 10 Pro\n    CurrentBuild    REG_SZ    19045\n").as_deref(), Some("Windows 10 Pro"));
        assert_eq!(windows_name("nothing"), None);
    }

    #[test]
    fn os_release_pretty_name() {
        assert_eq!(os_release_name("NAME=\"Ubuntu\"\nPRETTY_NAME=\"Ubuntu 24.04.1 LTS\"\n").as_deref(), Some("Ubuntu 24.04.1 LTS"));
        assert_eq!(os_release_name("NAME=Fedora\n").as_deref(), Some("Fedora"));
        assert_eq!(os_release_name(""), None);
    }

    /// `REPORT_PDF_SAMPLES=<dir> cargo test samples -- --ignored`: renders every `<dir>/*.json` Doc to `<dir>/*.pdf`.
    #[test]
    #[ignore]
    fn samples() {
        let dir = std::path::PathBuf::from(std::env::var("REPORT_PDF_SAMPLES").unwrap());
        for e in std::fs::read_dir(&dir).unwrap() {
            let p = e.unwrap().path();
            if p.extension().is_some_and(|x| x == "json") {
                let doc: Doc = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
                std::fs::write(p.with_extension("pdf"), pdf(&doc, device()).unwrap()).unwrap();
            }
        }
    }
}
