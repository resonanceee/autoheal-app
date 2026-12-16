// The website demo's Ask Autoheal (VITE_AUTOHEAL_DEMO=1 builds): a few scripted conversations, the plain demo's
// examples (chips, or the visitor's own words by keywords) and the ones ?variant=a|b (issue #32) types and plays by
// itself. No model, no network: the mock engine (mock.ts) answers them; any other question gets "only these examples".
// The microphone and printer stories use rules/audio.toml audio.mic_muted and printer.paused (locales/*/rules), the
// router's no its router.wan_down steps.
// Wording: the progress lines, offers and results are the engine's own texts and their locales/*/messages.toml
// translations (crates/agent tool_step, media.rs, recover.rs, the Bluetooth ui offer), except the WiFi power-saving
// story, which has no rule yet and is written for the demo in the agent's style. Found: a made-up deleted folder.
import type { Found } from "./api";

export type DemoLang = "en" | "it" | "de" | "ru";
export type DemoOs = "windows" | "macos" | "linux";

export interface ChatStory {
  /** What the demo types (and what a visitor's own words are matched against with `match`). */
  ask: string;
  match: RegExp;
  category: string;
  /** Progress lines before the one-line offer. */
  steps: string[];
  offer: string;
  finds?: Found[];
  /** Progress lines after the yes. */
  fixSteps: string[];
  /** The result's line and what it changed (Undo). */
  done: string;
  change: string;
  /** Variant B: the Settings page drawn after the yes, where the switch flips. */
  ui?: "bluetooth" | "mic";
  /** A change nothing can undo (a router restart): shown without Undo. */
  noUndo?: boolean;
  /** Matches many questions (internet): tried after every other story's words. */
  broad?: boolean;
  /** After a no: what's wrong and the steps to do it by hand (the engine's own rule steps). */
  manual?: string[];
}

const steps = {
  en: {
    router: "Checking the router answers", dnsCheck: "Checking website name lookup",
    checks: "Running Autoheal's standard checks", closer: "Looking more closely at this computer's settings",
    change: "Changing a setting (it can be undone)", forYou: "Changing the setting for you", app: "Looking the app up on this computer",
    media: "Letting the app use the microphone or camera", btCheck: "Checking Bluetooth is switched on", btOn: "Switching Bluetooth on",
    find: "Looking among deleted files and earlier copies", copy: "Copying it to your Desktop",
    micCheck: "Checking the microphone is not muted or turned all the way down", micOn: "Unmute the microphone",
    winPrint: "Checking the Windows printing service", winPaused: "Checking the printer you use is switched on and not paused",
    cups: "Checking the printing service (CUPS)", paused: "Checking the printers are not paused or refusing documents", resume: "Resume a paused printer",
  },
  it: {
    router: "Controllo che il router risponda", dnsCheck: "Controllo la risoluzione dei nomi dei siti web",
    checks: "Eseguo i controlli standard di Autoheal", closer: "Guardo più da vicino le impostazioni di questo computer",
    change: "Cambio un'impostazione (si può annullare)", forYou: "Cambio l'impostazione per te", app: "Cerco l'app su questo computer",
    media: "Consento all'app di usare il microfono o la fotocamera", btCheck: "Controllo che il Bluetooth sia attivo", btOn: "Attivo il Bluetooth",
    find: "Cerco tra i file eliminati e le copie precedenti", copy: "Lo copio sul Desktop",
    micCheck: "Controllo che il microfono non sia disattivato o al minimo", micOn: "Riattivare l'audio del microfono",
    winPrint: "Controllo il servizio di stampa di Windows", winPaused: "Controllo che la stampante che usi sia accesa e non in pausa",
    cups: "Controllo il servizio di stampa (CUPS)", paused: "Controllo che le stampanti non siano in pausa e accettino documenti", resume: "Riprendere una stampante in pausa",
  },
  de: {
    router: "Es wird geprüft, ob der Router antwortet", dnsCheck: "Namensauflösung für Websites wird geprüft",
    checks: "Standardprüfungen von Autoheal laufen", closer: "Die Einstellungen dieses Computers werden genauer geprüft",
    change: "Eine Einstellung wird geändert (rückgängig machbar)", forYou: "Die Einstellung wird für Sie geändert", app: "Ich suche die App auf diesem Computer",
    media: "Die App darf Mikrofon oder Kamera verwenden", btCheck: "Es wird geprüft, ob Bluetooth eingeschaltet ist", btOn: "Bluetooth wird eingeschaltet",
    find: "Suche unter gelöschten Dateien und früheren Kopien", copy: "Kopiere es auf Ihren Desktop",
    micCheck: "Es wird geprüft, ob das Mikrofon stummgeschaltet oder ganz leise ist", micOn: "Stummschaltung des Mikrofons wird aufgehoben",
    winPrint: "Windows-Druckdienst wird geprüft", winPaused: "Prüfe, ob der Drucker, den Sie verwenden, eingeschaltet und nicht angehalten ist",
    cups: "Druckdienst (CUPS) wird geprüft", paused: "Es wird geprüft, ob Drucker angehalten sind oder Dokumente ablehnen", resume: "Angehaltener Drucker wird fortgesetzt",
  },
  ru: {
    router: "Проверка, отвечает ли роутер", dnsCheck: "Проверка поиска адресов сайтов (DNS)",
    checks: "Выполнение стандартных проверок Autoheal", closer: "Подробная проверка настроек компьютера",
    change: "Изменение параметра (его можно отменить)", forYou: "Изменение настройки за вас", app: "Ищу приложение на этом компьютере",
    media: "Разрешаю приложению микрофон или камеру", btCheck: "Проверка, включён ли Bluetooth", btOn: "Включение Bluetooth",
    find: "Ищу среди удалённых файлов и прежних копий", copy: "Копирую на рабочий стол",
    micCheck: "Проверка, не выключен ли микрофон и не убавлена ли его громкость до нуля", micOn: "Включение звука микрофона",
    winPrint: "Проверка службы печати Windows", winPaused: "Проверка, что ваш принтер включён и не приостановлен",
    cups: "Проверка службы печати (CUPS)", paused: "Проверка, не приостановлены ли принтеры и принимают ли они документы", resume: "Возобновление работы приостановленного принтера",
  },
};

const words = {
  en: {
    router: ["my internet is dead", "This computer and the WiFi are fine. The router says its connection to the internet provider is down. Restart the router?", "Restarted the router. The internet works again.", "Restarted the router.", "Logging into the router page", "Restarting the router", "Waiting for the router to come back", "Checking the internet works"],
    dns: ["WiFi is connected but no website loads", "The router answers, but the name lookup (DNS) servers do not answer, so websites can't be found. Use public DNS servers (1.1.1.1, 8.8.8.8)?", "Switched website name lookup (DNS) to reliable public servers."],
    wifi: ["my wifi keeps dropping", "The WiFi switches itself off to save power, so the connection drops. Stop that?", "The WiFi no longer switches itself off to save power, so it stays connected.", "Stopped the WiFi from switching off to save power."],
    signal: ["Signal can't hear me", "Signal isn't allowed to use the microphone. Allow it?", "Turn on Signal for you?", "Allowed Signal to use the microphone."],
    taxes: ["deleted my Taxes folder", "Taxes", "Found the folder “Taxes”. Restore a copy to your Desktop?"],
    airpods: ["my AirPods won't connect", "Bluetooth is switched off. Switch it on?", "Switched Bluetooth on."],
    no: "Autoheal left it as it is.",
        calls: ["nobody hears me", "The microphone is muted, so people in calls can't hear you. Unmute it?", "I unmuted the microphone, so people can hear you again.", "Unmuted the microphone."],
    printer: ["printer won't print", "The printer is paused, so documents wait and never print.", "The printer \"HP LaserJet\" is paused, so documents wait and never print.", "I resumed the printer, so waiting documents print now.", "I resumed the printer \"HP LaserJet\", so waiting documents print now.", "Resume it?"],
    routerNo: ["Autoheal left the router as it is. To get the internet back yourself:", "Check that the cable from the router to the wall socket (phone line or fiber) is plugged in firmly at both ends.", "Restart the router: unplug it, wait 30 seconds, plug it back in and wait 2 minutes.", "If the router's internet light stays off or red, call your internet provider from your phone: the line may be down."],
    pick: ["In this demo Autoheal only answers these examples. Download Autoheal to ask about your own problem.", "Try one:"],
    held: ["2025", "2024", "Tax 2025.pdf", "Receipts.xlsx"],
  },
  it: {
    router: ["internet non funziona più", "Questo computer e il Wi-Fi funzionano. Il router dice che la sua connessione al fornitore di Internet è interrotta. Riavvio il router?", "Ho riavviato il router. Internet funziona di nuovo.", "Ho riavviato il router.", "Accedo alla pagina del router", "Riavvio il router", "Aspetto che il router torni attivo", "Controllo che Internet funzioni"],
    dns: ["il wifi è connesso ma nessun sito si apre", "Il router risponde, ma i server di risoluzione dei nomi (DNS) non rispondono, quindi i siti non si trovano. Uso i server DNS pubblici (1.1.1.1, 8.8.8.8)?", "Ho impostato la risoluzione dei nomi (DNS) dei siti web su server pubblici affidabili."],
    wifi: ["il wifi continua a staccarsi", "Il Wi-Fi si spegne da solo per risparmiare energia, così la connessione cade. Lo impedisco?", "Il Wi-Fi non si spegne più da solo per risparmiare energia, così resta connesso.", "Ho impedito al Wi-Fi di spegnersi per risparmiare energia."],
    signal: ["Signal non mi sente", "Signal non ha il permesso di usare il microfono. Lo consento?", "Attivo Signal al posto tuo?", "Signal può usare il microfono."],
    taxes: ["cartella Tasse cancellata", "Tasse", "Ho trovato la cartella “Tasse”. Ne ripristino una copia sul Desktop?"],
    airpods: ["le AirPods non si connettono", "Il Bluetooth è spento. Lo accendo?", "Ho attivato il Bluetooth."],
    no: "Autoheal ha lasciato tutto com'è.",
        calls: ["non mi sentono", "Il microfono è disattivato, quindi nelle chiamate non ti sentono. Lo riattivo?", "Ho riattivato il microfono, così ora ti sentono di nuovo.", "Ho riattivato l'audio del microfono."],
    printer: ["la stampante non stampa", "La stampante è in pausa, quindi i documenti restano in attesa e non vengono mai stampati.", "La stampante \"HP LaserJet\" è in pausa, quindi i documenti restano in attesa e non vengono mai stampati.", "Ho fatto ripartire la stampante, così ora i documenti in attesa vengono stampati.", "Ho fatto ripartire la stampante \"HP LaserJet\", così ora i documenti in attesa vengono stampati.", "La faccio ripartire?"],
    routerNo: ["Autoheal ha lasciato il router com'è. Per far tornare Internet puoi fare così:", "Controlla che il cavo dal router alla presa a muro (linea telefonica o fibra) sia ben inserito da entrambe le parti.", "Riavvia il router: staccalo dalla presa, aspetta 30 secondi, ricollegalo e aspetta 2 minuti.", "Se la spia Internet del router resta spenta o rossa, chiama il tuo fornitore di Internet dal telefono: la linea potrebbe essere guasta."],
    pick: ["In questa demo Autoheal risponde solo a questi esempi. Scarica Autoheal per chiedergli del tuo problema.", "Provane uno:"],
    held: ["2025", "2024", "Tasse 2025.pdf", "Ricevute.xlsx"],
  },
  de: {
    router: ["mein Internet geht nicht", "Dieser Computer und das WLAN funktionieren. Der Router meldet, dass seine Verbindung zum Internetanbieter unterbrochen ist. Router neu starten?", "Ich habe den Router neu gestartet. Das Internet geht wieder.", "Router neu gestartet.", "Anmeldung auf der Router-Seite", "Der Router wird neu gestartet", "Warten, bis der Router wieder da ist", "Es wird geprüft, ob das Internet geht"],
    dns: ["WLAN ist verbunden, aber keine Website lädt", "Der Router antwortet, aber die Server für die Namensauflösung (DNS) antworten nicht, deshalb werden Websites nicht gefunden. Öffentliche DNS-Server verwenden (1.1.1.1, 8.8.8.8)?", "Ich habe die Namensauflösung (DNS) auf zuverlässige öffentliche Server umgestellt."],
    wifi: ["mein WLAN bricht ständig ab", "Das WLAN schaltet sich zum Energiesparen selbst aus, deshalb bricht die Verbindung ab. Verhindern?", "Das WLAN schaltet sich nicht mehr zum Energiesparen aus und bleibt verbunden.", "Ich habe verhindert, dass sich das WLAN zum Energiesparen ausschaltet."],
    signal: ["bei Signal hört man mich nicht", "Signal darf das Mikrofon nicht verwenden. Erlauben?", "Soll Autoheal Signal für Sie einschalten?", "Signal darf das Mikrofon verwenden."],
    taxes: ["Ordner Steuern gelöscht", "Steuern", "Ordner „Steuern“ gefunden. Eine Kopie auf Ihrem Desktop wiederherstellen?"],
    airpods: ["meine AirPods verbinden sich nicht", "Bluetooth ist ausgeschaltet. Einschalten?", "Ich habe Bluetooth eingeschaltet."],
    no: "Autoheal hat alles gelassen, wie es ist.",
        calls: ["niemand hört mich", "Das Mikrofon ist stummgeschaltet, daher kann man Sie in Anrufen nicht hören. Wieder einschalten?", "Ich habe das Mikrofon wieder eingeschaltet, man kann Sie jetzt wieder hören.", "Ich habe die Stummschaltung des Mikrofons aufgehoben."],
    printer: ["Drucker druckt nicht", "Der Drucker ist angehalten, daher warten Dokumente und werden nie gedruckt.", "Der Drucker „HP LaserJet“ ist angehalten, daher warten Dokumente und werden nie gedruckt.", "Ich habe den Drucker fortgesetzt, wartende Dokumente werden jetzt gedruckt.", "Ich habe den Drucker „HP LaserJet“ fortgesetzt, wartende Dokumente werden jetzt gedruckt.", "Fortsetzen?"],
    routerNo: ["Autoheal hat den Router gelassen, wie er ist. So bekommen Sie das Internet selbst zurück:", "Prüfen Sie, ob das Kabel vom Router zur Wanddose (Telefonleitung oder Glasfaser) an beiden Enden fest steckt.", "Starten Sie den Router neu: Ziehen Sie den Stecker, warten Sie 30 Sekunden, stecken Sie ihn wieder ein und warten Sie 2 Minuten.", "Wenn die Internet-Leuchte am Router aus oder rot bleibt, rufen Sie Ihren Internetanbieter vom Handy aus an: Die Leitung ist vielleicht gestört."],
    pick: ["In dieser Demo beantwortet Autoheal nur diese Beispiele. Laden Sie Autoheal herunter, um nach Ihrem eigenen Problem zu fragen.", "Probieren Sie eines aus:"],
    held: ["2025", "2024", "Steuern 2025.pdf", "Belege.xlsx"],
  },
  ru: {
    router: ["интернет пропал", "Этот компьютер и Wi-Fi в порядке. Роутер сообщает, что его подключение к интернет-провайдеру прервано. Перезагрузить роутер?", "Роутер перезагружен. Интернет снова работает.", "Роутер перезагружен.", "Вхожу на страницу роутера", "Перезагружаю роутер", "Жду, пока роутер снова заработает", "Проверяю, работает ли интернет"],
    dns: ["вайфай подключён, но сайты не открываются", "Роутер отвечает, но серверы поиска адресов (DNS) не отвечают, поэтому сайты не находятся. Включить общедоступные DNS-серверы (1.1.1.1, 8.8.8.8)?", "Поиск адресов сайтов (DNS) переключён на надёжные общедоступные серверы."],
    wifi: ["вайфай постоянно отваливается", "Wi-Fi сам отключается для экономии энергии, поэтому связь пропадает. Запретить это?", "Wi-Fi больше не отключается для экономии энергии, поэтому связь держится.", "Wi-Fi больше не отключается для экономии энергии."],
    signal: ["в Signal меня не слышно", "Приложению Signal запрещено использовать микрофон. Разрешить?", "Включить Signal за вас?", "Приложению Signal разрешено использовать микрофон."],
    taxes: ["удалил папку Налоги", "Налоги", "Нашлась папка «Налоги». Восстановить копию на рабочий стол?"],
    airpods: ["AirPods не подключаются", "Bluetooth выключен. Включить?", "Bluetooth включён."],
    no: "Autoheal оставил всё как есть.",
        calls: ["меня не слышно", "Микрофон выключен, поэтому собеседники вас не слышат. Включить его?", "Микрофон включён, собеседники снова вас слышат.", "Звук микрофона включён."],
    printer: ["принтер не печатает", "Принтер приостановлен, поэтому документы ждут и не печатаются.", "Принтер «HP LaserJet» приостановлен, поэтому документы ждут в очереди и не печатаются.", "Работа принтера возобновлена, ожидающие документы теперь печатаются.", "Работа принтера «HP LaserJet» возобновлена, ожидающие документы печатаются.", "Возобновить?"],
    routerNo: ["Autoheal не стал трогать роутер. Чтобы вернуть интернет самостоятельно:", "Проверьте, что кабель от роутера к розетке на стене (телефонная линия или оптика) плотно вставлен с обеих сторон.", "Перезагрузите роутер: выньте вилку из розетки, подождите 30 секунд, включите снова и подождите 2 минуты.", "Если индикатор интернета на роутере не горит или красный, позвоните интернет-провайдеру с телефона: возможно, линия неисправна."],
    pick: ["В этой демонстрации Autoheal отвечает только на эти примеры. Скачайте Autoheal, чтобы спросить о своей проблеме.", "Попробуйте один из них:"],
    held: ["2025", "2024", "Налоги 2025.pdf", "Чеки.xlsx"],
  },
};

/** The demo's own words (playback buttons, the takeover banner) and the drawn Settings windows' labels (Windows 11
 *  Settings, macOS System Settings, GNOME Settings as each language shows them): no app text exists for them. */
export const demoUi = {
  en: {
    label: "Demo playback", skip: "Skip", stop: "Pause", play: "Play an example", banner: "Autoheal is changing a setting",
    hint: "Move the mouse or press Esc to take over", hintMac: "Move the mouse to take over", locale: "en-GB",
    windows: { title: "Settings", find: "Find a setting", nav: ["System", "Bluetooth & devices", "Network & internet", "Personalization", "Apps", "Privacy & security"], bt: 1, privacy: 5, mic: "Microphone", micAccess: "Microphone access", desktop: "Let desktop apps access your microphone", on: "On", off: "Off" },
    macos: { title: "System Settings", find: "Search", nav: ["Wi-Fi", "Bluetooth", "Network", "General", "Privacy & Security"], bt: 1, privacy: 4, mic: "Microphone", micAccess: "Allow apps to access your microphone" },
    linux: { title: "Settings", find: "Search", nav: ["Wi-Fi", "Network", "Bluetooth", "Displays", "Sound", "Privacy"], bt: 2, privacy: 5, mic: "Microphone", micAccess: "Microphone access" },
  },
  it: {
    label: "Riproduzione della demo", skip: "Salta", stop: "Pausa", play: "Guarda un esempio", banner: "Autoheal sta cambiando un'impostazione",
    hint: "Muovi il mouse o premi Esc per riprendere il controllo", hintMac: "Muovi il mouse per riprendere il controllo", locale: "it-IT",
    windows: { title: "Impostazioni", find: "Trova un'impostazione", nav: ["Sistema", "Bluetooth e dispositivi", "Rete e Internet", "Personalizzazione", "App", "Privacy e sicurezza"], bt: 1, privacy: 5, mic: "Microfono", micAccess: "Accesso al microfono", desktop: "Consenti alle app desktop di accedere al microfono", on: "Attivato", off: "Disattivato" },
    macos: { title: "Impostazioni di Sistema", find: "Cerca", nav: ["Wi-Fi", "Bluetooth", "Rete", "Generali", "Privacy e sicurezza"], bt: 1, privacy: 4, mic: "Microfono", micAccess: "Consenti alle app di accedere al microfono" },
    linux: { title: "Impostazioni", find: "Cerca", nav: ["Wi-Fi", "Rete", "Bluetooth", "Schermi", "Audio", "Privacy"], bt: 2, privacy: 5, mic: "Microfono", micAccess: "Accesso al microfono" },
  },
  de: {
    label: "Demo-Wiedergabe", skip: "Überspringen", stop: "Pause", play: "Beispiel abspielen", banner: "Autoheal ändert eine Einstellung",
    hint: "Bewegen Sie die Maus oder drücken Sie Esc, um zu übernehmen", hintMac: "Bewegen Sie die Maus, um zu übernehmen", locale: "de-DE",
    windows: { title: "Einstellungen", find: "Einstellung suchen", nav: ["System", "Bluetooth und Geräte", "Netzwerk und Internet", "Personalisierung", "Apps", "Datenschutz und Sicherheit"], bt: 1, privacy: 5, mic: "Mikrofon", micAccess: "Mikrofonzugriff", desktop: "Desktop-Apps den Zugriff auf Ihr Mikrofon erlauben", on: "Ein", off: "Aus" },
    macos: { title: "Systemeinstellungen", find: "Suchen", nav: ["WLAN", "Bluetooth", "Netzwerk", "Allgemein", "Datenschutz & Sicherheit"], bt: 1, privacy: 4, mic: "Mikrofon", micAccess: "Apps den Zugriff auf Ihr Mikrofon erlauben" },
    linux: { title: "Einstellungen", find: "Suchen", nav: ["WLAN", "Netzwerk", "Bluetooth", "Bildschirme", "Audio", "Datenschutz"], bt: 2, privacy: 5, mic: "Mikrofon", micAccess: "Mikrofonzugriff" },
  },
  ru: {
    label: "Воспроизведение демо", skip: "Пропустить", stop: "Пауза", play: "Показать пример", banner: "Autoheal меняет настройку",
    hint: "Двиньте мышь или нажмите Esc, чтобы взять управление", hintMac: "Двиньте мышь, чтобы взять управление", locale: "ru-RU",
    windows: { title: "Параметры", find: "Найти параметр", nav: ["Система", "Bluetooth и устройства", "Сеть и Интернет", "Персонализация", "Приложения", "Конфиденциальность и защита"], bt: 1, privacy: 5, mic: "Микрофон", micAccess: "Доступ к микрофону", desktop: "Разрешить классическим приложениям доступ к микрофону", on: "Вкл.", off: "Откл." },
    macos: { title: "Системные настройки", find: "Поиск", nav: ["Wi-Fi", "Bluetooth", "Сеть", "Основные", "Конфиденциальность и безопасность"], bt: 1, privacy: 4, mic: "Микрофон", micAccess: "Разрешить приложениям доступ к микрофону" },
    linux: { title: "Параметры", find: "Поиск", nav: ["Wi-Fi", "Сеть", "Bluetooth", "Дисплеи", "Звук", "Конфиденциальность"], bt: 2, privacy: 5, mic: "Микрофон", micAccess: "Доступ к микрофону" },
  },
};

const home = { windows: "C:\\Users\\Anna\\Documents", macos: "/Users/anna/Documents", linux: "/home/anna/Documents" };

/** The deleted folder's first items (Preview). */
export const heldItems = (lang: DemoLang) => words[lang].held.map((name, i) => ({ name, folder: i < 2 }));
export const TAXES_ID = "chat-taxes";
export const declined = (lang: DemoLang) => words[lang].no;
export const pickOne = (lang: DemoLang) => words[lang].pick;

/** The conversations in the order the demo plays them. `ui`: variant B, which draws the setting being switched. On
 *  macOS the real agent does flip these two in System Settings ("Changing the setting for you"); on Windows and Linux it
 *  changes them directly, so their progress lines stay the direct ones and B's drawing there only illustrates. */
export function chatStories(os: DemoOs, lang: DemoLang, mode: "" | "a" | "b", copied: (name: string) => string): ChatStory[] {
  const s = steps[lang];
  const w = words[lang];
  const mac = os === "macos";
  const ui = mode === "b";
  const wifi: ChatStory = {
    ask: w.wifi[0], match: /drop|stacc|bricht|отвал|disconn/i, category: "internet",
    steps: [s.checks, s.closer], offer: w.wifi[1], fixSteps: [s.change, s.checks], done: w.wifi[2], change: w.wifi[3],
  };
  const signal: ChatStory = {
    ask: w.signal[0], match: /signal|micro|mikro|микро|hear|sent|hört|слыш/i, category: "audio",
    steps: [s.checks, s.app], offer: mac ? w.signal[2] : w.signal[1], fixSteps: [mac ? s.forYou : s.media, s.checks],
    done: w.signal[3], change: w.signal[3], ...(ui && { ui: "mic" as const }),
  };
  const name = w.taxes[1];
  const taxes: ChatStory = {
    ask: w.taxes[0], match: /delet|cancell|elimin|lösch|удал|folder|cartella|ordner|папк|tax|tass|steuer|налог|file|datei|файл|trash|recycle|cestino|papierkorb|корзин/i, category: "recover",
    steps: [s.find], offer: w.taxes[2], fixSteps: [s.copy], done: copied(name), change: copied(name),
    finds: [{ id: TAXES_ID, name, from: home[os], source: os === "windows" ? "recycle_bin" : "trash", when: new Date(Date.now() - 26 * 36e5).toISOString().slice(0, 19) + "Z", kind: "folder", files: 14, size: 5_342_118 }],
  };
  const airpods: ChatStory = {
    ask: w.airpods[0], match: /airpods|bluetooth|headphone|cuffi|kopfhörer|наушник/i, category: "bluetooth",
    steps: [s.checks, s.btCheck], offer: w.airpods[1], fixSteps: [mac ? s.forYou : s.btOn, s.btCheck], done: w.airpods[2], change: w.airpods[2],
    ...(ui && { ui: "bluetooth" as const }),
  };
  const router: ChatStory = {
    ask: w.router[0], match: /internet|интернет|wi-?fi|wlan|вай-?фай|online|offline|router|роутер|модем|modem|\bnet\b|\brete\b|connessione|verbindung|сеть|подключ|dead|morto|\btot\b/i,
    category: "internet", broad: true, manual: w.routerNo,
    steps: [s.checks, s.router], offer: w.router[1], fixSteps: w.router.slice(4), done: w.router[2], change: w.router[3], noUndo: true,
  };
  const calls: ChatStory = {
    ask: w.calls[0], match: /mic|mikro|микро|hear|call|zoom|teams|skype|\bsent[eo]|chiamat|hör|anruf|telefon|слыш|звон|созвон/i, category: "audio",
    steps: [s.checks, s.micCheck], offer: w.calls[1], fixSteps: [s.micOn, s.micCheck], done: w.calls[2], change: w.calls[3],
  };
  const win = os === "windows";
  const p = w.printer;
  const printer: ChatStory = {
    ask: p[0], match: /print|stamp|druck|печат|принтер/i, category: "printer",
    steps: [s.checks, win ? s.winPrint : s.cups, win ? s.winPaused : s.paused], offer: `${win ? p[2] : p[1]} ${p[5]}`,
    fixSteps: [s.resume, win ? s.winPaused : s.paused], done: win ? p[4] : p[3], change: win ? p[4] : p[3],
  };
  const dns: ChatStory = {
    ask: w.dns[0], match: /website|siti|sito|lädt|сайт/i, category: "internet",
    steps: [s.checks, s.router, s.dnsCheck], offer: w.dns[1], fixSteps: [s.change, s.dnsCheck], done: w.dns[2], change: w.dns[2],
  };
  // The plain demo (no variant): the examples under the empty box, the internet first.
  if (!mode) return [router, calls, taxes, printer];
  // No WiFi power saving to switch off on a Mac. B starts with the stories that show Settings being operated.
  const all = ui ? [router, dns, airpods, calls, taxes, wifi, printer] : [router, dns, wifi, calls, taxes, airpods, printer];
  return mac ? all.filter((x) => x !== wifi) : all;
}

/** The story a question asks for: a chip's exact words, else the first story whose words it uses (the broad internet one
 *  last, so "the WiFi printer" is the printer's); none: the demo says it only answers its examples. */
export function pickStory(all: ChatStory[], text: string) {
  const q = text.trim();
  return all.find((s) => s.ask === q) ?? all.find((s) => !s.broad && s.match.test(q)) ?? all.find((s) => s.broad && s.match.test(q));
}
