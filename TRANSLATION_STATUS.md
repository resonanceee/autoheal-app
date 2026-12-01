# Translation status

English is the source and the fallback. Every other language below was **machine-translated** (by an AI model,
following one style guide and glossary) and has **not been reviewed by a native speaker**. Each file's first line says
so too. Until reviewed, expect correct meaning but occasional stiff wording, and settings names that may not match
the exact labels of the user's Windows, GNOME or macOS version.

| Locale | Rules (`locales/<l>/rules/`) | Code texts (`locales/<l>/messages.toml`) | Installer (`app/src-tauri/windows/<Language>.nsh`) | App (`app/src/lib/i18n/<l>.ts`) | Status |
|---|---|---|---|---|---|
| en | source (`rules/`) | source (crates/) | Tauri's + ours | source | reference |
| it | complete | complete | Tauri's + 2 machine-translated | complete | **needs native review** |
| de | complete | complete | Tauri's + 2 machine-translated | complete | **needs native review** |
| ru | complete | complete | Tauri's + 2 machine-translated | complete | **needs native review** |

"Complete" = the tests in `crates/core/src/i18n/tests.rs` find a translation for every English text, with the same
placeholders, steps and plural forms.

## What a reviewer should check first

- Settings and button names quoted in steps (Windows 11, GNOME/Ubuntu, macOS), written from memory. Noted as unsure
  by the translators:
  - it: Windows "Ripristina driver", "Usa stampante offline", "Lascia il touchpad attivo quando è connesso un mouse",
    "Segnali acustici tasti" (Toggle Keys); macOS "Generali, Archiviazione", "Connetti automaticamente"; GNOME
    "Oscuramento schermo", "Tasti rimbalzo", "Assistenza digitazione", "Duplica".
  - ru: GNOME "Настройки" vs "Параметры", "Электропитание", "Дисплеи", "Помощь при наборе", "Чтение с экрана";
    macOS "Основные → Хранилище", "Принтеры и сканеры"; Windows «Не отключать сенсорную панель при подключении мыши»,
    «Работать автономно», «Повторяющийся», «Откатить».
- The keyboard helper names and the `[words]` table in each `messages.toml` (they are put into sentences).
- Russian plural forms (`{ one, few, many, other }` tables in `ru/messages.toml`).
- The routing words in `[subjects]` (the AI assistant's guards): words people really use for each kind of problem.
- German length: titles and buttons in a 760 px wide window (checked in the app at 760x560, light and dark; the
  service's texts were English there, the browser preview uses a mock service).
- The app's own words (`app/src/lib/i18n/*.ts`) were written with the same glossary as the engine's texts.

## Adding a language

Copy `locales/it/` to `locales/<new>/` and translate it (the tests list anything missing:
`AUTOHEAL_I18N_DUMP=<file> cargo test -p autoheal-core i18n`), add `app/src-tauri/windows/<Language>.nsh` and the
language to `tauri.installer.conf.json`, add `app/src/lib/i18n/<new>.ts` (typed by `en.ts`: `pnpm check` lists what is
missing) and its line in `languages` (`app/src/lib/strings.svelte.ts`), and a row here.
