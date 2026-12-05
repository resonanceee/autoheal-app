//! Claims that Autoheal may not or cannot do something, or that only the user can, in every language Autoheal speaks.
//! One check for the assistant's answers and for the rules' own texts: such a claim is only true where the OS really
//! sets the limit (a rule's `os_limit`, the agent's known OS limits); anywhere else Autoheal offers to do it instead.

use std::sync::LazyLock;

// shortcut: phrasings seen in answers and close variants; upgrade if evals show other wordings.
static CLAIM: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(concat!(
        r"(?i)\b(",
        // English
        r"(autoheal|i|apps?|programs?) (isn'?t|is not|aren'?t|are not|am not) (allowed|permitted|able) to|(doesn'?t|does not|won'?t|will not|can'?t|cannot) (let|allow|permit) (autoheal|apps|programs|any app|me|us)",
        r"|(autoheal|i) (can'?t|cannot|can not|am not able to|isn'?t able to|is not able to) (change|do|fix|repair|reinstall|install|restart|run|switch)",
        r"|only you can|you (need|have|must) to run|you must run|(needs|requires) (a command|commands) (that )?only you",
        r"|(windows|macos|ubuntu|linux|the system) (doesn'?t|does not|won'?t) (let|allow)",
        // Italian
        r"|non (permette|consente|lascia)( ad?)? (autoheal|app|programmi|nessun)|(autoheal|io) non (pu[oò]|posso|riesce a|riesco a|[eè] autorizzat)|non [eè] (consentito|permesso) ad? autoheal|solo tu puoi|devi eseguire",
        // German
        r"|(erlaubt|l[aä]sst) (autoheal|apps|programmen|programme|es) nicht|autoheal (kann|darf) (das|dies|es)? ?nicht|ich (kann|darf) (das|dies|es)? ?nicht|nur sie k[oö]nnen|nur du kannst|(sie|du) m[uü]ss(en|t) (den befehl|diesen befehl|selbst) ausf[uü]hren",
        // Russian
        r"|не (позволяет|разрешает|даёт|дает) (autoheal|приложениям|программам)|autoheal не (может|вправе|имеет права)|я не (могу|вправе)|только вы (можете|сами)|только ты можешь|вам нужно (выполнить|запустить)",
        r")\b",
    ))
    .expect("CLAIM is valid")
});

/// Hardware: no software fixes a worn or faulty part, so saying so is true.
static HARDWARE: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)hardware|оборудовани").expect("HARDWARE is valid"));

/// The text says Autoheal (or apps) may not or can't do something, or that only the user can, in a sentence that
/// isn't about hardware.
pub fn claims_limit(text: &str) -> bool {
    text.split_inclusive(['.', '!', '?', '\n']).any(|s| CLAIM.is_match(s) && !HARDWARE.is_match(s))
}

/// Says the computer is up to date or needs no update, in every language Autoheal speaks: true only after
/// `check_updates` said so (`agent::guard_updates`).
/// "Only you can": never what Autoheal tells the user (the steps say how), in every language Autoheal speaks.
static ONLY_YOU: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"(?i)\bonly you can\b|solo tu (puoi|può)|solo lei può|nur (sie|du) (können|kannst)|только вы (можете|сможете)|только ты можешь").expect("ONLY_YOU is valid"));

/// The text says only the user can do it.
pub fn only_you(text: &str) -> bool {
    ONLY_YOU.is_match(text)
}

// shortcut: phrasings close to the ones models write; upgrade if evals show others.
static UP_TO_DATE: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(concat!(
        r"(?i)\b(computer|pc|laptop|mac|macbook|system|windows|macos|ubuntu|linux|software|everything|it)\b[^.!?]{0,30}\b(is|are|'s)\s+(fully\s+|already\s+|completely\s+)?up[ -]to[ -]date",
        r"|\b(you'?re|you are) (fully |already )?up[ -]to[ -]date|\bno (need|reason) to update|\b(don'?t|do not|doesn'?t|does not) (need|have) to (be )?update|\bno updates? (are |is )?(needed|necessary|required|available|pending|waiting)|\b(all|every) updates? (are|is|have been) installed",
        r"|\b(computer|pc|portatile|mac|sistema|windows|macos|ubuntu|linux|software|tutto)\b[^.!?]{0,30}\b(è|e')\s+(già\s+|completamente\s+)?aggiornat|non (c'è|serve|è necessario|hai bisogno di|devi) (bisogno di )?aggiornar|nessun aggiornamento (è )?(necessario|disponibile|in attesa|da installare)",
        r"|\b(computer|pc|laptop|mac|system|windows|macos|ubuntu|linux|software|alles)\b[^.!?]{0,30}\b(ist|sind)\s+(bereits\s+|schon\s+)?(auf dem neuesten stand|aktuell|up to date)|\bkeine? (updates?|aktualisierung\w*) (nötig|notwendig|erforderlich|verfügbar|ausstehend)|(müssen|muss|brauchen|braucht) (sie |du )?(nichts|nicht|keine?) (zu )?(aktualisier|updat)",
        r"|(компьютер|пк|ноутбук|систем\w*|windows|macos|ubuntu|linux|вс[её])[^.!?]{0,30}(обновл[её]н|актуальн)|(не нужно|не надо|нет необходимости) (ничего )?обновл|обновлени\w* не (нужн|требу)|нет (доступных |новых )?обновлений",
    ))
    .expect("UP_TO_DATE is valid")
});

/// The text says the computer is up to date, or that it needs no update.
pub fn claims_up_to_date(text: &str) -> bool {
    UP_TO_DATE.is_match(text)
}

#[cfg(test)]
mod tests {
    use super::{claims_limit, claims_up_to_date};

    #[test]
    fn up_to_date_claims_in_every_language() {
        for t in ["Your computer is up to date.", "Windows is already up to date, no need to update.", "You don't need to update.", "No updates are needed.", "Il tuo computer è aggiornato.", "Non serve aggiornare.", "Ihr Computer ist auf dem neuesten Stand.", "Keine Updates nötig.", "Ваш компьютер обновлён.", "Обновления не нужны."] {
            assert!(claims_up_to_date(t), "{t}");
        }
        for t in ["Updates are paused.", "Updates are waiting to be installed.", "The update status of this computer can't be read.", "Gli aggiornamenti sono in pausa.", "Updates warten auf die Installation.", "Обновления ждут установки.", "The driver was updated."] {
            assert!(!claims_up_to_date(t), "{t}");
        }
    }

    #[test]
    fn only_you_in_every_language() {
        for t in ["a screen color setting only you can change", "Solo tu puoi farlo.", "Nur Sie können das ändern.", "Только вы можете это изменить."] {
            assert!(super::only_you(t), "{t}");
        }
        assert!(!super::only_you("Autoheal can't change this setting yet. Open System Settings, Displays."));
    }

    #[test]
    fn claims_in_every_language_and_plain_text_passes() {
        for t in [
            "Autoheal isn't allowed to reinstall programs.",
            "This repair needs a one-time reinstall command that only you can run.",
            "Windows doesn't let Autoheal change this.",
            "Windows non permette ad Autoheal di cambiare la stampante predefinita.",
            "Autoheal non può reinstallare i programmi.",
            "Solo tu puoi farlo.",
            "Windows erlaubt Autoheal nicht, das zu ändern.",
            "Nur Sie können das tun.",
            "Windows не позволяет Autoheal это изменить.",
            "Только вы можете это сделать.",
            "I can't reinstall Firefox.",
            "You need to run this command once.",
        ] {
            assert!(claims_limit(t), "{t}");
        }
        for t in ["Firefox is damaged. Reinstall it?", "Windows sceglie già da solo la stampante predefinita.", "Press the WiFi key, then run Autoheal again.", "Plug the charger in.", "Il WiFi è spento.", "Bluetooth ist aus.", "Ноутбук не заряжается.", "Autoheal can't fix hardware.", "Your account is not allowed to use the camera.", "Поэтому приложения не могут показать изображение."] {
            assert!(!claims_limit(t), "{t}");
        }
    }

    /// The same check holds for the rules' texts, English and translated: only a rule whose limit the OS really sets
    /// (`os_limit = true`) may say Autoheal can't do it.
    #[test]
    fn rule_texts_claim_no_false_limit() {
        fn tomls(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    tomls(&p, out);
                } else if p.extension().is_some_and(|x| x == "toml") {
                    out.push(p);
                }
            }
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let (mut base, mut bad) = (vec![], vec![]);
        tomls(&root.join("rules"), &mut base);
        for f in base {
            let rel = f.strip_prefix(root.join("rules")).unwrap().to_path_buf();
            let rules = autoheal_core::engine::Rules::parse(&std::fs::read_to_string(&f).unwrap()).unwrap();
            let mut texts: Vec<(String, String)> = vec![];
            for r in rules.rules.iter().filter(|r| r.os_limit != Some(true)) {
                texts.extend([&r.problem, &r.fixed, &r.ask].into_iter().chain(&r.steps).map(|t| (r.id.clone(), t.clone())));
                for l in ["it", "de", "ru"] {
                    let Ok(t) = std::fs::read_to_string(root.join("locales").join(l).join("rules").join(&rel)) else { continue };
                    let v: toml::Table = toml::from_str(&t).unwrap();
                    let tr = v.get("rule").and_then(|x| x.get(&r.id)).cloned().unwrap_or(toml::Value::Table(Default::default()));
                    for k in ["problem", "fixed", "ask"] {
                        texts.extend(tr.get(k).and_then(|x| x.as_str()).map(|s| (format!("{l} {}", r.id), s.to_string())));
                    }
                    texts.extend(tr.get("steps").and_then(|x| x.as_array()).into_iter().flatten().filter_map(|s| s.as_str()).map(|s| (format!("{l} {}", r.id), s.to_string())));
                }
            }
            bad.extend(texts.into_iter().filter(|(_, t)| claims_limit(t)).map(|(id, t)| format!("{}: {id}: {t}", rel.display())));
        }
        assert!(bad.is_empty(), "a rule says Autoheal can't do something without os_limit:\n{}", bad.join("\n"));
    }
}
