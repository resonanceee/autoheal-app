// Real engine wording for a scripted demo (en/it/de/ru), from the Autoheal engine at commit f7e429c.
// Translations were produced by the engine's own i18n::tr (crates/core/src/i18n.rs) over locales/*: none fell back to English.
// Notes:
// - macos "bluetooth": `bluetooth.off` is NOT an automatic fix on macOS (rules/macos/bluetooth.toml: status needs_user,
//   os_limit, no fixes; macOS gives a service no way to switch Bluetooth on). Replaced by `bluetooth.not_responding`
//   (fix restart_bluetooth), the real automatic Bluetooth repair on macOS.
// - internet `flag`: the watcher raises it with root_cause "internet.down" (not wlan.radio_off) and title "The internet
//   isn't working"; WiFi off is maybe_deliberate, so it is only flagged in the background, never fixed there; its summary is
//   the diagnosis summary (rule problem + " Autoheal can fix this for you.").
// - macos/linux `wlan.radio_off` rules have no `resolved` text, so the engine keeps the probe's own ok line
//   ("Wi-Fi is switched on." / "WiFi is switched on.") on the before_ok:false finding.
// - steps: a subsequence, in emission order, of the real progress lines (probe descriptions up to the failing one, the fix
//   description, then the re-check's probe descriptions); a full run emits more lines (Windows internet: about 21).
// - linux printer action: the engine's English really reads "document(s)" (count 1).
export interface DemoFix {
  /** a main row, or (with `flag`) a category only background checks flag, shown as an "Autoheal noticed" row */
  category: string;
  root_cause: string;
  flag?: { root_cause: string; title: string; summary: string; maybe_deliberate: boolean };
  /** progress lines in the order the engine emits them for this run, 3-6 of them */
  steps: string[];
  /** the result's summary (normally the rule's `fixed` text) */
  summary: string;
  /** after-state findings as the result carries them: the resolved one first ({ok:true, before_ok:false, summary: rule's `resolved`}), then 2-4 ok checks the probes report for that category */
  findings: { id: string; layer: string; ok: boolean; before_ok?: false; summary: string }[];
  /** applied fix actions: fix name + its summary text */
  actions: { fix: string; summary: string }[];
  /** a row that ends with steps only the user can do (macOS pointer: no automatic fix there); default: fixed */
  status?: "needs_user";
  steps_for_user?: string[];
  os_limit?: boolean;
}
export const demoContent: Record<"windows" | "macos" | "linux", Record<"en" | "it" | "de" | "ru", DemoFix[]>> = {
  windows: {
    en: [
      {
        category: "internet", root_cause: "wlan.radio_off",
        flag: { root_cause: "internet.down", title: "The internet isn't working", summary: "WiFi is switched off. Autoheal can fix this for you.", maybe_deliberate: true },
        steps: ["Checking the WiFi service", "Checking the WiFi radio and airplane mode", "Switch the WiFi radio on", "Checking saved and nearby WiFi networks", "Checking the router answers", "Checking the internet"],
        summary: "I switched WiFi back on.",
        findings: [
          { id: "wlan.radio_on", layer: "local", ok: true, before_ok: false, summary: "WiFi was switched off · switched back on" },
          { id: "wlan.connected", layer: "association", ok: true, summary: "Connected to WiFi." },
          { id: "ip.gateway", layer: "ip", ok: true, summary: "The router answers." },
          { id: "dns.ok", layer: "dns", ok: true, summary: "Website names can be looked up." },
          { id: "internet.ok", layer: "upstream", ok: true, summary: "The internet works over WiFi." },
        ],
        actions: [{ fix: "radio_on", summary: "Switched WiFi back on." }],
      },
      {
        category: "audio", root_cause: "audio.speaker_muted",
        steps: ["Checking the Windows sound service", "Checking the sound hardware is switched on", "Checking the speakers are not muted or turned all the way down", "Unmute the speakers", "Checking the microphone is not muted or turned all the way down", "Checking Windows lets apps use the microphone"],
        summary: "I unmuted the sound.",
        findings: [
          { id: "audio.speaker", layer: "local", ok: true, before_ok: false, summary: "The sound was muted · unmuted" },
          { id: "audio.service", layer: "local", ok: true, summary: "The Windows sound service is running." },
          { id: "audio.devices", layer: "local", ok: true, summary: "The sound hardware is switched on." },
          { id: "audio.mic", layer: "local", ok: true, summary: "The microphone is on." },
        ],
        actions: [{ fix: "unmute_speakers", summary: "Unmuted the speakers." }],
      },
      {
        category: "printer", root_cause: "printer.stuck_jobs",
        steps: ["Checking the Windows printing service", "Checking the printers are switched on and not paused", "Checking for stuck documents in the print queue", "Remove stuck documents from the print queue (restarts the printing service if needed)", "Checking which printer is used by default"],
        summary: "I removed the stuck document from the queue. Please print it again.",
        findings: [
          { id: "printer.queue", layer: "local", ok: true, before_ok: false, summary: "A document was stuck in the print queue · removed" },
          { id: "printer.spooler", layer: "local", ok: true, summary: "The printing service is running." },
          { id: "printer.ready", layer: "local", ok: true, summary: "The printers are switched on and ready." },
          { id: "printer.default", layer: "local", ok: true, summary: "The default printer is a real printer." },
        ],
        actions: [{ fix: "clear_stuck_jobs", summary: "Removed a stuck document from the print queue. Please print it again." }],
      },
    ],
    it: [
      {
        category: "internet", root_cause: "wlan.radio_off",
        flag: { root_cause: "internet.down", title: "Internet non funziona", summary: "Il Wi-Fi è disattivato. Autoheal può risolverlo per te.", maybe_deliberate: true },
        steps: ["Controllo il servizio Wi-Fi", "Controllo la radio Wi-Fi e la modalità aereo", "Attivare la radio Wi-Fi", "Controllo le reti Wi-Fi salvate e quelle vicine", "Controllo che il router risponda", "Controllo Internet"],
        summary: "Ho riattivato il Wi-Fi.",
        findings: [
          { id: "wlan.radio_on", layer: "local", ok: true, before_ok: false, summary: "Il Wi-Fi era spento · riattivato" },
          { id: "wlan.connected", layer: "association", ok: true, summary: "Connessione al Wi-Fi riuscita." },
          { id: "ip.gateway", layer: "ip", ok: true, summary: "Il router risponde." },
          { id: "dns.ok", layer: "dns", ok: true, summary: "I nomi dei siti web vengono risolti." },
          { id: "internet.ok", layer: "upstream", ok: true, summary: "Internet funziona tramite Wi-Fi." },
        ],
        actions: [{ fix: "radio_on", summary: "Ho riattivato il Wi-Fi." }],
      },
      {
        category: "audio", root_cause: "audio.speaker_muted",
        steps: ["Controllo il servizio audio di Windows", "Controllo che l'hardware audio sia attivo", "Controllo che gli altoparlanti non siano disattivati o al minimo", "Riattivare l'audio degli altoparlanti", "Controllo che il microfono non sia disattivato o al minimo", "Controllo che Windows consenta alle app di usare il microfono"],
        summary: "Ho riattivato l'audio.",
        findings: [
          { id: "audio.speaker", layer: "local", ok: true, before_ok: false, summary: "L'audio era disattivato · riattivato" },
          { id: "audio.service", layer: "local", ok: true, summary: "Il servizio audio di Windows è in esecuzione." },
          { id: "audio.devices", layer: "local", ok: true, summary: "L'hardware audio è attivo." },
          { id: "audio.mic", layer: "local", ok: true, summary: "Il microfono è attivo." },
        ],
        actions: [{ fix: "unmute_speakers", summary: "Ho riattivato l'audio degli altoparlanti." }],
      },
      {
        category: "printer", root_cause: "printer.stuck_jobs",
        steps: ["Controllo il servizio di stampa di Windows", "Controllo che le stampanti siano accese e non in pausa", "Cerco documenti bloccati nella coda di stampa", "Rimuovere i documenti bloccati dalla coda di stampa (se serve riavvia il servizio di stampa)", "Controllo quale stampante è usata come predefinita"],
        summary: "Ho tolto il documento bloccato dalla coda. Stampalo di nuovo.",
        findings: [
          { id: "printer.queue", layer: "local", ok: true, before_ok: false, summary: "Un documento era bloccato nella coda di stampa · tolto" },
          { id: "printer.spooler", layer: "local", ok: true, summary: "Il servizio di stampa è in esecuzione." },
          { id: "printer.ready", layer: "local", ok: true, summary: "Le stampanti sono accese e pronte." },
          { id: "printer.default", layer: "local", ok: true, summary: "La stampante predefinita è una stampante reale." },
        ],
        actions: [{ fix: "clear_stuck_jobs", summary: "Ho rimosso un documento bloccato dalla coda di stampa. Stampalo di nuovo." }],
      },
    ],
    de: [
      {
        category: "internet", root_cause: "wlan.radio_off",
        flag: { root_cause: "internet.down", title: "Das Internet funktioniert nicht", summary: "WLAN ist ausgeschaltet. Autoheal kann das für Sie beheben.", maybe_deliberate: true },
        steps: ["WLAN-Dienst wird geprüft", "WLAN-Funk und Flugzeugmodus werden geprüft", "WLAN-Funk wird eingeschaltet", "Gespeicherte und nahe WLAN-Netzwerke werden geprüft", "Es wird geprüft, ob der Router antwortet", "Internet wird geprüft"],
        summary: "Ich habe das WLAN wieder eingeschaltet.",
        findings: [
          { id: "wlan.radio_on", layer: "local", ok: true, before_ok: false, summary: "Das WLAN war ausgeschaltet · wieder eingeschaltet" },
          { id: "wlan.connected", layer: "association", ok: true, summary: "Mit dem WLAN verbunden." },
          { id: "ip.gateway", layer: "ip", ok: true, summary: "Der Router antwortet." },
          { id: "dns.ok", layer: "dns", ok: true, summary: "Websitenamen können aufgelöst werden." },
          { id: "internet.ok", layer: "upstream", ok: true, summary: "Das Internet funktioniert über WLAN." },
        ],
        actions: [{ fix: "radio_on", summary: "Ich habe WLAN wieder eingeschaltet." }],
      },
      {
        category: "audio", root_cause: "audio.speaker_muted",
        steps: ["Windows-Audiodienst wird geprüft", "Es wird geprüft, ob die Audiohardware eingeschaltet ist", "Es wird geprüft, ob die Lautsprecher stummgeschaltet oder ganz leise sind", "Stummschaltung der Lautsprecher wird aufgehoben", "Es wird geprüft, ob das Mikrofon stummgeschaltet oder ganz leise ist", "Es wird geprüft, ob Windows Apps das Mikrofon erlaubt"],
        summary: "Ich habe den Ton wieder eingeschaltet.",
        findings: [
          { id: "audio.speaker", layer: "local", ok: true, before_ok: false, summary: "Der Ton war stummgeschaltet · wieder eingeschaltet" },
          { id: "audio.service", layer: "local", ok: true, summary: "Der Windows-Audiodienst läuft." },
          { id: "audio.devices", layer: "local", ok: true, summary: "Die Audiohardware ist eingeschaltet." },
          { id: "audio.mic", layer: "local", ok: true, summary: "Das Mikrofon ist an." },
        ],
        actions: [{ fix: "unmute_speakers", summary: "Ich habe die Stummschaltung der Lautsprecher aufgehoben." }],
      },
      {
        category: "printer", root_cause: "printer.stuck_jobs",
        steps: ["Windows-Druckdienst wird geprüft", "Es wird geprüft, ob die Drucker eingeschaltet und nicht angehalten sind", "Suche nach hängenden Dokumenten in der Druckwarteschlange", "Hängende Dokumente werden aus der Druckwarteschlange entfernt (Druckdienst wird bei Bedarf neu gestartet)", "Es wird geprüft, welcher Drucker der Standarddrucker ist"],
        summary: "Ich habe das hängende Dokument aus der Warteschlange entfernt. Bitte drucken Sie es noch einmal.",
        findings: [
          { id: "printer.queue", layer: "local", ok: true, before_ok: false, summary: "Ein Dokument hing in der Druckwarteschlange · entfernt" },
          { id: "printer.spooler", layer: "local", ok: true, summary: "Der Druckdienst läuft." },
          { id: "printer.ready", layer: "local", ok: true, summary: "Die Drucker sind eingeschaltet und bereit." },
          { id: "printer.default", layer: "local", ok: true, summary: "Der Standarddrucker ist ein echter Drucker." },
        ],
        actions: [{ fix: "clear_stuck_jobs", summary: "Ich habe ein hängendes Dokument aus der Druckwarteschlange entfernt. Bitte drucken Sie es erneut." }],
      },
    ],
    ru: [
      {
        category: "internet", root_cause: "wlan.radio_off",
        flag: { root_cause: "internet.down", title: "Интернет не работает", summary: "Wi-Fi выключен. Autoheal может это исправить.", maybe_deliberate: true },
        steps: ["Проверка службы Wi-Fi", "Проверка радиомодуля Wi-Fi и режима «в самолёте»", "Включение радиомодуля Wi-Fi", "Проверка сохранённых и доступных поблизости сетей Wi-Fi", "Проверка, отвечает ли роутер", "Проверка интернета"],
        summary: "Wi-Fi снова включён.",
        findings: [
          { id: "wlan.radio_on", layer: "local", ok: true, before_ok: false, summary: "Wi-Fi был выключен · снова включён" },
          { id: "wlan.connected", layer: "association", ok: true, summary: "Подключено к Wi-Fi." },
          { id: "ip.gateway", layer: "ip", ok: true, summary: "Роутер отвечает." },
          { id: "dns.ok", layer: "dns", ok: true, summary: "Адреса сайтов находятся." },
          { id: "internet.ok", layer: "upstream", ok: true, summary: "Интернет работает через Wi-Fi." },
        ],
        actions: [{ fix: "radio_on", summary: "Wi-Fi снова включён." }],
      },
      {
        category: "audio", root_cause: "audio.speaker_muted",
        steps: ["Проверка службы звука Windows", "Проверка, включено ли звуковое оборудование", "Проверка, не выключен ли звук динамиков и не убавлен ли он до нуля", "Включение звука динамиков", "Проверка, не выключен ли микрофон и не убавлена ли его громкость до нуля", "Проверка, разрешает ли Windows приложениям использовать микрофон"],
        summary: "Звук включён.",
        findings: [
          { id: "audio.speaker", layer: "local", ok: true, before_ok: false, summary: "Звук был выключен · включён" },
          { id: "audio.service", layer: "local", ok: true, summary: "Служба звука Windows работает." },
          { id: "audio.devices", layer: "local", ok: true, summary: "Звуковое оборудование включено." },
          { id: "audio.mic", layer: "local", ok: true, summary: "Микрофон включён." },
        ],
        actions: [{ fix: "unmute_speakers", summary: "Звук динамиков включён." }],
      },
      {
        category: "printer", root_cause: "printer.stuck_jobs",
        steps: ["Проверка службы печати Windows", "Проверка, включены ли принтеры и не приостановлены ли они", "Поиск зависших документов в очереди печати", "Удаление зависших документов из очереди печати (при необходимости служба печати будет перезапущена)", "Проверка принтера по умолчанию"],
        summary: "Застрявший документ удалён из очереди. Отправьте его на печать ещё раз.",
        findings: [
          { id: "printer.queue", layer: "local", ok: true, before_ok: false, summary: "Документ застрял в очереди печати · удалён" },
          { id: "printer.spooler", layer: "local", ok: true, summary: "Служба печати работает." },
          { id: "printer.ready", layer: "local", ok: true, summary: "Принтеры включены и готовы." },
          { id: "printer.default", layer: "local", ok: true, summary: "По умолчанию выбран настоящий принтер." },
        ],
        actions: [{ fix: "clear_stuck_jobs", summary: "Из очереди печати удалён зависший документ. Напечатайте его ещё раз." }],
      },
    ],
  },
  macos: {
    en: [
      {
        category: "internet", root_cause: "wlan.radio_off",
        flag: { root_cause: "internet.down", title: "The internet isn't working", summary: "Wi-Fi is switched off. Autoheal can fix this for you.", maybe_deliberate: true },
        steps: ["Checking the Wi-Fi hardware and its network service", "Checking Wi-Fi is switched on", "Switch Wi-Fi on", "Checking saved and nearby Wi-Fi networks", "Checking the router answers", "Checking the internet"],
        summary: "I switched Wi-Fi back on.",
        findings: [
          { id: "wlan.radio_on", layer: "local", ok: true, before_ok: false, summary: "Wi-Fi is switched on." },
          { id: "wlan.connected", layer: "association", ok: true, summary: "Connected to Wi-Fi." },
          { id: "ip.gateway", layer: "ip", ok: true, summary: "The router answers." },
          { id: "dns.ok", layer: "dns", ok: true, summary: "Website names can be looked up." },
          { id: "internet.ok", layer: "upstream", ok: true, summary: "The internet works over Wi-Fi." },
        ],
        actions: [{ fix: "radio_on", summary: "Switched Wi-Fi on." }],
      },
      {
        category: "audio", root_cause: "audio.speaker_muted",
        steps: ["Checking the speakers are not muted or turned all the way down", "Unmute the speakers", "Checking the microphone is not muted or turned all the way down", "Checking web browsers let video-call websites use the microphone", "Checking whether apps may use the microphone"],
        summary: "I unmuted the sound.",
        findings: [
          { id: "audio.speaker", layer: "local", ok: true, before_ok: false, summary: "The sound was muted · unmuted" },
          { id: "audio.mic", layer: "local", ok: true, summary: "The microphone is on." },
          { id: "audio.browser_microphone", layer: "local", ok: true, summary: "No web browser blocks the microphone for video-call websites." },
          { id: "audio.mic_permission", layer: "local", ok: true, summary: "The Mac lets the call apps and browsers use the microphone." },
        ],
        actions: [{ fix: "unmute_speakers", summary: "Unmuted the speakers." }],
      },
      {
        category: "bluetooth", root_cause: "bluetooth.not_responding",
        steps: ["Checking the Mac's Bluetooth hardware and service", "Restart the Bluetooth service (bluetoothd)", "Checking Bluetooth is switched on", "Checking paired Bluetooth devices are connected"],
        summary: "I restarted the Bluetooth service. Your Bluetooth devices reconnect in a few seconds.",
        findings: [
          { id: "bluetooth.service", layer: "local", ok: true, before_ok: false, summary: "Bluetooth had stopped responding · restarted" },
          { id: "bluetooth.power", layer: "local", ok: true, summary: "Bluetooth is switched on." },
          { id: "bluetooth.devices", layer: "local", ok: true, summary: "The paired Bluetooth devices that are switched on are connected." },
        ],
        actions: [{ fix: "restart_bluetooth", summary: "Restarted the Bluetooth service." }],
      },
    ],
    it: [
      {
        category: "internet", root_cause: "wlan.radio_off",
        flag: { root_cause: "internet.down", title: "Internet non funziona", summary: "Il Wi-Fi è disattivato. Autoheal può risolverlo per te.", maybe_deliberate: true },
        steps: ["Controllo l'hardware Wi-Fi e il suo servizio di rete", "Controllo che il Wi-Fi sia attivo", "Attivare il Wi-Fi", "Controllo le reti Wi-Fi salvate e quelle vicine", "Controllo che il router risponda", "Controllo Internet"],
        summary: "Ho riattivato il Wi-Fi.",
        findings: [
          { id: "wlan.radio_on", layer: "local", ok: true, before_ok: false, summary: "Il Wi-Fi è attivo." },
          { id: "wlan.connected", layer: "association", ok: true, summary: "Connessione al Wi-Fi riuscita." },
          { id: "ip.gateway", layer: "ip", ok: true, summary: "Il router risponde." },
          { id: "dns.ok", layer: "dns", ok: true, summary: "I nomi dei siti web vengono risolti." },
          { id: "internet.ok", layer: "upstream", ok: true, summary: "Internet funziona tramite Wi-Fi." },
        ],
        actions: [{ fix: "radio_on", summary: "Ho attivato il Wi-Fi." }],
      },
      {
        category: "audio", root_cause: "audio.speaker_muted",
        steps: ["Controllo che gli altoparlanti non siano disattivati o al minimo", "Riattivare l'audio degli altoparlanti", "Controllo che il microfono non sia disattivato o al minimo", "Controllo che i browser consentano ai siti di videochiamata di usare il microfono", "Controllo se le app possono usare il microfono"],
        summary: "Ho riattivato l'audio.",
        findings: [
          { id: "audio.speaker", layer: "local", ok: true, before_ok: false, summary: "L'audio era disattivato · riattivato" },
          { id: "audio.mic", layer: "local", ok: true, summary: "Il microfono è attivo." },
          { id: "audio.browser_microphone", layer: "local", ok: true, summary: "Nessun browser blocca il microfono per i siti di videochiamata." },
          { id: "audio.mic_permission", layer: "local", ok: true, summary: "Il Mac permette alle app per le chiamate e ai browser di usare il microfono." },
        ],
        actions: [{ fix: "unmute_speakers", summary: "Ho riattivato l'audio degli altoparlanti." }],
      },
      {
        category: "bluetooth", root_cause: "bluetooth.not_responding",
        steps: ["Controllo dell'hardware e del servizio Bluetooth del Mac", "Riavviare il servizio Bluetooth (bluetoothd)", "Controllo che il Bluetooth sia attivo", "Controllo che i dispositivi Bluetooth abbinati siano connessi"],
        summary: "Ho riavviato il servizio Bluetooth. I tuoi dispositivi Bluetooth si riconnettono in pochi secondi.",
        findings: [
          { id: "bluetooth.service", layer: "local", ok: true, before_ok: false, summary: "Il Bluetooth non rispondeva più · riavviato" },
          { id: "bluetooth.power", layer: "local", ok: true, summary: "Il Bluetooth è attivo." },
          { id: "bluetooth.devices", layer: "local", ok: true, summary: "I dispositivi Bluetooth abbinati che sono accesi sono connessi." },
        ],
        actions: [{ fix: "restart_bluetooth", summary: "Ho riavviato il servizio Bluetooth." }],
      },
    ],
    de: [
      {
        category: "internet", root_cause: "wlan.radio_off",
        flag: { root_cause: "internet.down", title: "Das Internet funktioniert nicht", summary: "WLAN ist ausgeschaltet. Autoheal kann das für Sie beheben.", maybe_deliberate: true },
        steps: ["WLAN-Hardware und ihr Netzwerkdienst werden geprüft", "Es wird geprüft, ob WLAN eingeschaltet ist", "WLAN wird eingeschaltet", "Gespeicherte und nahe WLAN-Netzwerke werden geprüft", "Es wird geprüft, ob der Router antwortet", "Internet wird geprüft"],
        summary: "Ich habe das WLAN wieder eingeschaltet.",
        findings: [
          { id: "wlan.radio_on", layer: "local", ok: true, before_ok: false, summary: "WLAN ist eingeschaltet." },
          { id: "wlan.connected", layer: "association", ok: true, summary: "Mit dem WLAN verbunden." },
          { id: "ip.gateway", layer: "ip", ok: true, summary: "Der Router antwortet." },
          { id: "dns.ok", layer: "dns", ok: true, summary: "Websitenamen können aufgelöst werden." },
          { id: "internet.ok", layer: "upstream", ok: true, summary: "Das Internet funktioniert über WLAN." },
        ],
        actions: [{ fix: "radio_on", summary: "Ich habe WLAN eingeschaltet." }],
      },
      {
        category: "audio", root_cause: "audio.speaker_muted",
        steps: ["Es wird geprüft, ob die Lautsprecher stummgeschaltet oder ganz leise sind", "Stummschaltung der Lautsprecher wird aufgehoben", "Es wird geprüft, ob das Mikrofon stummgeschaltet oder ganz leise ist", "Es wird geprüft, ob Browser Videoanruf-Websites das Mikrofon erlauben", "Es wird geprüft, ob Apps das Mikrofon verwenden dürfen"],
        summary: "Ich habe den Ton wieder eingeschaltet.",
        findings: [
          { id: "audio.speaker", layer: "local", ok: true, before_ok: false, summary: "Der Ton war stummgeschaltet · wieder eingeschaltet" },
          { id: "audio.mic", layer: "local", ok: true, summary: "Das Mikrofon ist an." },
          { id: "audio.browser_microphone", layer: "local", ok: true, summary: "Kein Browser blockiert das Mikrofon für Videoanruf-Websites." },
          { id: "audio.mic_permission", layer: "local", ok: true, summary: "Der Mac erlaubt den Anruf-Apps und Browsern das Mikrofon." },
        ],
        actions: [{ fix: "unmute_speakers", summary: "Ich habe die Stummschaltung der Lautsprecher aufgehoben." }],
      },
      {
        category: "bluetooth", root_cause: "bluetooth.not_responding",
        steps: ["Bluetooth-Hardware und -Dienst des Mac werden geprüft", "Den Bluetooth-Dienst (bluetoothd) neu starten", "Es wird geprüft, ob Bluetooth eingeschaltet ist", "Es wird geprüft, ob gekoppelte Bluetooth-Geräte verbunden sind"],
        summary: "Ich habe den Bluetooth-Dienst neu gestartet. Ihre Bluetooth-Geräte verbinden sich in ein paar Sekunden wieder.",
        findings: [
          { id: "bluetooth.service", layer: "local", ok: true, before_ok: false, summary: "Bluetooth reagierte nicht mehr · neu gestartet" },
          { id: "bluetooth.power", layer: "local", ok: true, summary: "Bluetooth ist eingeschaltet." },
          { id: "bluetooth.devices", layer: "local", ok: true, summary: "Die eingeschalteten gekoppelten Bluetooth-Geräte sind verbunden." },
        ],
        actions: [{ fix: "restart_bluetooth", summary: "Ich habe den Bluetooth-Dienst neu gestartet." }],
      },
    ],
    ru: [
      {
        category: "internet", root_cause: "wlan.radio_off",
        flag: { root_cause: "internet.down", title: "Интернет не работает", summary: "Wi-Fi выключен. Autoheal может это исправить.", maybe_deliberate: true },
        steps: ["Проверка оборудования Wi-Fi и его сетевой службы", "Проверка, включён ли Wi-Fi", "Включение Wi-Fi", "Проверка сохранённых и доступных поблизости сетей Wi-Fi", "Проверка, отвечает ли роутер", "Проверка интернета"],
        summary: "Wi-Fi снова включён.",
        findings: [
          { id: "wlan.radio_on", layer: "local", ok: true, before_ok: false, summary: "Wi-Fi включён." },
          { id: "wlan.connected", layer: "association", ok: true, summary: "Подключено к Wi-Fi." },
          { id: "ip.gateway", layer: "ip", ok: true, summary: "Роутер отвечает." },
          { id: "dns.ok", layer: "dns", ok: true, summary: "Адреса сайтов находятся." },
          { id: "internet.ok", layer: "upstream", ok: true, summary: "Интернет работает через Wi-Fi." },
        ],
        actions: [{ fix: "radio_on", summary: "Wi-Fi включён." }],
      },
      {
        category: "audio", root_cause: "audio.speaker_muted",
        steps: ["Проверка, не выключен ли звук динамиков и не убавлен ли он до нуля", "Включение звука динамиков", "Проверка, не выключен ли микрофон и не убавлена ли его громкость до нуля", "Проверка, разрешают ли браузеры сайтам видеозвонков использовать микрофон", "Проверка, могут ли приложения использовать микрофон"],
        summary: "Звук включён.",
        findings: [
          { id: "audio.speaker", layer: "local", ok: true, before_ok: false, summary: "Звук был выключен · включён" },
          { id: "audio.mic", layer: "local", ok: true, summary: "Микрофон включён." },
          { id: "audio.browser_microphone", layer: "local", ok: true, summary: "Ни один браузер не блокирует микрофон для сайтов видеозвонков." },
          { id: "audio.mic_permission", layer: "local", ok: true, summary: "Mac разрешает приложениям для звонков и браузерам пользоваться микрофоном." },
        ],
        actions: [{ fix: "unmute_speakers", summary: "Звук динамиков включён." }],
      },
      {
        category: "bluetooth", root_cause: "bluetooth.not_responding",
        steps: ["Проверка оборудования и службы Bluetooth на Mac", "Перезапустить службу Bluetooth (bluetoothd)", "Проверка, включён ли Bluetooth", "Проверка подключения сопряжённых Bluetooth-устройств"],
        summary: "Служба Bluetooth перезапущена. Ваши Bluetooth-устройства подключатся снова через несколько секунд.",
        findings: [
          { id: "bluetooth.service", layer: "local", ok: true, before_ok: false, summary: "Bluetooth перестал отвечать · перезапущен" },
          { id: "bluetooth.power", layer: "local", ok: true, summary: "Bluetooth включён." },
          { id: "bluetooth.devices", layer: "local", ok: true, summary: "Включённые сопряжённые Bluetooth-устройства подключены." },
        ],
        actions: [{ fix: "restart_bluetooth", summary: "Служба Bluetooth перезапущена." }],
      },
    ],
  },
  linux: {
    en: [
      {
        category: "internet", root_cause: "wlan.radio_off",
        flag: { root_cause: "internet.down", title: "The internet isn't working", summary: "WiFi is switched off. Autoheal can fix this for you.", maybe_deliberate: true },
        steps: ["Checking the network hardware and driver", "Checking the WiFi radio", "Switch the WiFi radio on", "Checking saved and nearby WiFi networks", "Checking the router answers", "Checking the internet"],
        summary: "I switched WiFi back on.",
        findings: [
          { id: "wlan.radio_on", layer: "local", ok: true, before_ok: false, summary: "WiFi is switched on." },
          { id: "wlan.connected", layer: "association", ok: true, summary: "Connected to WiFi." },
          { id: "ip.gateway", layer: "ip", ok: true, summary: "The router answers." },
          { id: "dns.ok", layer: "dns", ok: true, summary: "Website names can be looked up." },
          { id: "internet.ok", layer: "upstream", ok: true, summary: "The internet works." },
        ],
        actions: [{ fix: "radio_on", summary: "Switched WiFi on." }],
      },
      {
        category: "audio", root_cause: "audio.speaker_muted",
        steps: ["Checking the computer has sound hardware", "Checking the sound service is running", "Checking the speakers are chosen, not muted or turned all the way down", "Unmute the speakers", "Checking the microphone is not muted or turned all the way down", "Checking the desktop lets apps use the microphone"],
        summary: "I unmuted the sound.",
        findings: [
          { id: "audio.speaker", layer: "local", ok: true, before_ok: false, summary: "The sound was muted · unmuted" },
          { id: "audio.sound_card", layer: "local", ok: true, summary: "The sound hardware is there." },
          { id: "audio.service", layer: "local", ok: true, summary: "The sound service is running." },
          { id: "audio.mic", layer: "local", ok: true, summary: "The microphone is on." },
        ],
        actions: [{ fix: "unmute_speakers", summary: "Unmuted the speakers." }],
      },
      {
        category: "printer", root_cause: "printer.stuck_jobs",
        steps: ["Checking the printing service (CUPS)", "Checking the printers are not paused or refusing documents", "Checking for stuck documents in the print queue", "Remove stuck documents from the print queue", "Checking which printer is used by default"],
        summary: "I removed the stuck document from the queue. Please print it again.",
        findings: [
          { id: "printer.queue", layer: "local", ok: true, before_ok: false, summary: "A document was stuck in the print queue · removed" },
          { id: "printer.spooler", layer: "local", ok: true, summary: "The printing service is running." },
          { id: "printer.ready", layer: "local", ok: true, summary: "The printers are ready." },
          { id: "printer.default", layer: "local", ok: true, summary: "The default printer is a real printer." },
        ],
        actions: [{ fix: "clear_stuck_jobs", summary: "Removed 1 stuck document(s) from the print queue. Please print again." }],
      },
    ],
    it: [
      {
        category: "internet", root_cause: "wlan.radio_off",
        flag: { root_cause: "internet.down", title: "Internet non funziona", summary: "Il Wi-Fi è disattivato. Autoheal può risolverlo per te.", maybe_deliberate: true },
        steps: ["Controllo l'hardware e il driver di rete", "Controllo la radio Wi-Fi", "Attivare la radio Wi-Fi", "Controllo le reti Wi-Fi salvate e quelle vicine", "Controllo che il router risponda", "Controllo Internet"],
        summary: "Ho riattivato il Wi-Fi.",
        findings: [
          { id: "wlan.radio_on", layer: "local", ok: true, before_ok: false, summary: "Il Wi-Fi è attivo." },
          { id: "wlan.connected", layer: "association", ok: true, summary: "Connessione al Wi-Fi riuscita." },
          { id: "ip.gateway", layer: "ip", ok: true, summary: "Il router risponde." },
          { id: "dns.ok", layer: "dns", ok: true, summary: "I nomi dei siti web vengono risolti." },
          { id: "internet.ok", layer: "upstream", ok: true, summary: "Internet funziona." },
        ],
        actions: [{ fix: "radio_on", summary: "Ho attivato il Wi-Fi." }],
      },
      {
        category: "audio", root_cause: "audio.speaker_muted",
        steps: ["Controllo che il computer abbia hardware audio", "Controllo che il servizio audio sia in esecuzione", "Controllo che siano scelti gli altoparlanti e che non siano disattivati o al minimo", "Riattivare l'audio degli altoparlanti", "Controllo che il microfono non sia disattivato o al minimo", "Controllo che il desktop consenta alle app di usare il microfono"],
        summary: "Ho riattivato l'audio.",
        findings: [
          { id: "audio.speaker", layer: "local", ok: true, before_ok: false, summary: "L'audio era disattivato · riattivato" },
          { id: "audio.sound_card", layer: "local", ok: true, summary: "L'hardware audio c'è." },
          { id: "audio.service", layer: "local", ok: true, summary: "Il servizio audio è in esecuzione." },
          { id: "audio.mic", layer: "local", ok: true, summary: "Il microfono è attivo." },
        ],
        actions: [{ fix: "unmute_speakers", summary: "Ho riattivato l'audio degli altoparlanti." }],
      },
      {
        category: "printer", root_cause: "printer.stuck_jobs",
        steps: ["Controllo il servizio di stampa (CUPS)", "Controllo che le stampanti non siano in pausa e accettino documenti", "Cerco documenti bloccati nella coda di stampa", "Rimuovere i documenti bloccati dalla coda di stampa", "Controllo quale stampante è usata come predefinita"],
        summary: "Ho tolto il documento bloccato dalla coda. Stampalo di nuovo.",
        findings: [
          { id: "printer.queue", layer: "local", ok: true, before_ok: false, summary: "Un documento era bloccato nella coda di stampa · tolto" },
          { id: "printer.spooler", layer: "local", ok: true, summary: "Il servizio di stampa è in esecuzione." },
          { id: "printer.ready", layer: "local", ok: true, summary: "Le stampanti sono pronte." },
          { id: "printer.default", layer: "local", ok: true, summary: "La stampante predefinita è una stampante reale." },
        ],
        actions: [{ fix: "clear_stuck_jobs", summary: "Ho rimosso 1 documento bloccato dalla coda di stampa. Stampalo di nuovo." }],
      },
    ],
    de: [
      {
        category: "internet", root_cause: "wlan.radio_off",
        flag: { root_cause: "internet.down", title: "Das Internet funktioniert nicht", summary: "WLAN ist ausgeschaltet. Autoheal kann das für Sie beheben.", maybe_deliberate: true },
        steps: ["Netzwerkhardware und -treiber werden geprüft", "WLAN-Funk wird geprüft", "WLAN-Funk wird eingeschaltet", "Gespeicherte und nahe WLAN-Netzwerke werden geprüft", "Es wird geprüft, ob der Router antwortet", "Internet wird geprüft"],
        summary: "Ich habe das WLAN wieder eingeschaltet.",
        findings: [
          { id: "wlan.radio_on", layer: "local", ok: true, before_ok: false, summary: "WLAN ist eingeschaltet." },
          { id: "wlan.connected", layer: "association", ok: true, summary: "Mit dem WLAN verbunden." },
          { id: "ip.gateway", layer: "ip", ok: true, summary: "Der Router antwortet." },
          { id: "dns.ok", layer: "dns", ok: true, summary: "Websitenamen können aufgelöst werden." },
          { id: "internet.ok", layer: "upstream", ok: true, summary: "Das Internet funktioniert." },
        ],
        actions: [{ fix: "radio_on", summary: "Ich habe WLAN eingeschaltet." }],
      },
      {
        category: "audio", root_cause: "audio.speaker_muted",
        steps: ["Es wird geprüft, ob der Computer Audiohardware hat", "Es wird geprüft, ob der Audiodienst läuft", "Es wird geprüft, ob die Lautsprecher ausgewählt, nicht stummgeschaltet und nicht ganz leise sind", "Stummschaltung der Lautsprecher wird aufgehoben", "Es wird geprüft, ob das Mikrofon stummgeschaltet oder ganz leise ist", "Es wird geprüft, ob der Desktop Apps das Mikrofon erlaubt"],
        summary: "Ich habe den Ton wieder eingeschaltet.",
        findings: [
          { id: "audio.speaker", layer: "local", ok: true, before_ok: false, summary: "Der Ton war stummgeschaltet · wieder eingeschaltet" },
          { id: "audio.sound_card", layer: "local", ok: true, summary: "Die Audiohardware ist vorhanden." },
          { id: "audio.service", layer: "local", ok: true, summary: "Der Audiodienst läuft." },
          { id: "audio.mic", layer: "local", ok: true, summary: "Das Mikrofon ist an." },
        ],
        actions: [{ fix: "unmute_speakers", summary: "Ich habe die Stummschaltung der Lautsprecher aufgehoben." }],
      },
      {
        category: "printer", root_cause: "printer.stuck_jobs",
        steps: ["Druckdienst (CUPS) wird geprüft", "Es wird geprüft, ob Drucker angehalten sind oder Dokumente ablehnen", "Suche nach hängenden Dokumenten in der Druckwarteschlange", "Hängende Dokumente werden aus der Druckwarteschlange entfernt", "Es wird geprüft, welcher Drucker der Standarddrucker ist"],
        summary: "Ich habe das hängende Dokument aus der Warteschlange entfernt. Bitte drucken Sie es noch einmal.",
        findings: [
          { id: "printer.queue", layer: "local", ok: true, before_ok: false, summary: "Ein Dokument hing in der Druckwarteschlange · entfernt" },
          { id: "printer.spooler", layer: "local", ok: true, summary: "Der Druckdienst läuft." },
          { id: "printer.ready", layer: "local", ok: true, summary: "Die Drucker sind bereit." },
          { id: "printer.default", layer: "local", ok: true, summary: "Der Standarddrucker ist ein echter Drucker." },
        ],
        actions: [{ fix: "clear_stuck_jobs", summary: "Ich habe 1 hängendes Dokument aus der Druckwarteschlange entfernt. Bitte drucken Sie erneut." }],
      },
    ],
    ru: [
      {
        category: "internet", root_cause: "wlan.radio_off",
        flag: { root_cause: "internet.down", title: "Интернет не работает", summary: "Wi-Fi выключен. Autoheal может это исправить.", maybe_deliberate: true },
        steps: ["Проверка сетевого оборудования и драйвера", "Проверка радиомодуля Wi-Fi", "Включение радиомодуля Wi-Fi", "Проверка сохранённых и доступных поблизости сетей Wi-Fi", "Проверка, отвечает ли роутер", "Проверка интернета"],
        summary: "Wi-Fi снова включён.",
        findings: [
          { id: "wlan.radio_on", layer: "local", ok: true, before_ok: false, summary: "Wi-Fi включён." },
          { id: "wlan.connected", layer: "association", ok: true, summary: "Подключено к Wi-Fi." },
          { id: "ip.gateway", layer: "ip", ok: true, summary: "Роутер отвечает." },
          { id: "dns.ok", layer: "dns", ok: true, summary: "Адреса сайтов находятся." },
          { id: "internet.ok", layer: "upstream", ok: true, summary: "Интернет работает." },
        ],
        actions: [{ fix: "radio_on", summary: "Wi-Fi включён." }],
      },
      {
        category: "audio", root_cause: "audio.speaker_muted",
        steps: ["Проверка, есть ли у компьютера звуковое оборудование", "Проверка, работает ли служба звука", "Проверка, выбраны ли динамики, не выключен ли звук и не убавлен ли он до нуля", "Включение звука динамиков", "Проверка, не выключен ли микрофон и не убавлена ли его громкость до нуля", "Проверка, разрешает ли среда рабочего стола приложениям использовать микрофон"],
        summary: "Звук включён.",
        findings: [
          { id: "audio.speaker", layer: "local", ok: true, before_ok: false, summary: "Звук был выключен · включён" },
          { id: "audio.sound_card", layer: "local", ok: true, summary: "Звуковое оборудование есть." },
          { id: "audio.service", layer: "local", ok: true, summary: "Служба звука работает." },
          { id: "audio.mic", layer: "local", ok: true, summary: "Микрофон включён." },
        ],
        actions: [{ fix: "unmute_speakers", summary: "Звук динамиков включён." }],
      },
      {
        category: "printer", root_cause: "printer.stuck_jobs",
        steps: ["Проверка службы печати (CUPS)", "Проверка, не приостановлены ли принтеры и принимают ли они документы", "Поиск зависших документов в очереди печати", "Удаление зависших документов из очереди печати", "Проверка принтера по умолчанию"],
        summary: "Застрявший документ удалён из очереди. Отправьте его на печать ещё раз.",
        findings: [
          { id: "printer.queue", layer: "local", ok: true, before_ok: false, summary: "Документ застрял в очереди печати · удалён" },
          { id: "printer.spooler", layer: "local", ok: true, summary: "Служба печати работает." },
          { id: "printer.ready", layer: "local", ok: true, summary: "Принтеры готовы." },
          { id: "printer.default", layer: "local", ok: true, summary: "По умолчанию выбран настоящий принтер." },
        ],
        actions: [{ fix: "clear_stuck_jobs", summary: "Удалён 1 зависший документ из очереди печати. Напечатайте ещё раз." }],
      },
    ],
  },
};

/** Recover a deleted file (Windows), as the mock answers it: file names in the page's language (English is also what
 *  the dev mock shows), the search box filled in for the website demo, and the service's lines (locales/<lang>/messages.toml;
 *  the folder "Recovered by Autoheal" keeps its English name there too). */
export const demoRecover = {
  en: {
    query: "Budget",
    names: { budget: "Budget 2026.xlsx", draft: "Budget 2026 draft.xlsx", notes: "Budget notes.docx", thesis: "Thesis", tax: "Tax 2025.pdf", photos: "Photos Rome" },
    copied: (name: string) => `Copied ${name} to the folder Recovered by Autoheal on your Desktop.`,
    copiedOf: (n: number, total: number) => `Copied ${n} of ${total} files`,
  },
  it: {
    query: "Bilancio",
    names: { budget: "Bilancio 2026.xlsx", draft: "Bilancio 2026 bozza.xlsx", notes: "Note bilancio.docx", thesis: "Tesi", tax: "Tasse 2025.pdf", photos: "Foto Roma" },
    copied: (name: string) => `Ho copiato ${name} nella cartella Recovered by Autoheal sul Desktop.`,
    copiedOf: (n: number, total: number) => `Copiati ${n} file su ${total}`,
  },
  de: {
    query: "Haushalt",
    names: { budget: "Haushalt 2026.xlsx", draft: "Haushalt 2026 Entwurf.xlsx", notes: "Notizen Haushalt.docx", thesis: "Abschlussarbeit", tax: "Steuern 2025.pdf", photos: "Fotos Rom" },
    copied: (name: string) => `${name} wurde in den Ordner Recovered by Autoheal auf Ihrem Desktop kopiert.`,
    copiedOf: (n: number, total: number) => `${n} von ${total} Dateien kopiert`,
  },
  ru: {
    query: "Бюджет",
    names: { budget: "Бюджет 2026.xlsx", draft: "Бюджет 2026 черновик.xlsx", notes: "Заметки по бюджету.docx", thesis: "Диплом", tax: "Налоги 2025.pdf", photos: "Фото Рим" },
    copied: (name: string) => `Файл ${name} скопирован в папку Recovered by Autoheal на рабочем столе.`,
    copiedOf: (n: number, total: number) => `Скопировано файлов: ${n} из ${total}`,
  },
};

// The other rows and one problem Autoheal noticed by itself, per OS (same sources and conventions as above).

// More Windows demo runs (en/it/de/ru), real engine wording from the site-demo3 worktree: English from rules/*.toml and
// crates/core/src/win/{slow,pointer,bluetooth,camera}.rs; it/de/ru taken verbatim from locales/{it,de,ru}/rules/*.toml
// and locales/{it,de,ru}/messages.toml. Every string has a catalog entry: none is self-translated.
// Notes:
// - slow: `slow.cpu_hog` (fix lower_priority, no ask, not maybe_deliberate). The fix summary's {name} is the process
//   name; filled with "OneDrive" (a plausible generic app, no personal data). The cpu probe is not in the Windows quick
//   check (it samples for seconds), so this one is a clicked run only.
// - pointer: `pointer.touchpad_disabled` (Device Manager, fix enable_touchpad), not `pointer.touchpad_off` (needs_user).
// - bluetooth: `bluetooth.service_stopped` (fix start_bluetooth_service); `bluetooth.off` was skipped as maybe_deliberate.
// - extra (camera): `camera.driver_problem` (fixes restart_camera then rollback_driver; shown: restart_camera works). The
//   camera device probe is in camera::quick_parts, the rule is not maybe_deliberate and not in categories::NOT_FLAGGED,
//   so the background check really flags it. Not `camera.disabled`: a camera switched off in Device Manager may be the
//   user's choice, so it is maybe_deliberate and never flagged in the background (issue #53). The flag summary is the
//   rule's `problem` as is (engine::flags: Flag::new(category, id, title, problem)), without the " Autoheal can fix this
//   for you." that the internet flag above carries (that one is the watcher's diagnosis summary).
// - steps: a subsequence, in emission order, of the real progress lines (probe descriptions up to the failing one, the fix
//   description, then the re-check's later probe descriptions; the re-check also repeats the earlier probes).
const windowsMore: Record<"en" | "it" | "de" | "ru", DemoFix[]> = {
  en: [
    {
      category: "slow", root_cause: "slow.cpu_hog",
      steps: ["Checking free space on the main disk", "Checking free memory", "Checking for a program that keeps the processor busy", "Make a program that hogs the processor run in the background (lower priority)", "Checking the power settings don't slow the computer down"],
      summary: "I made the busy program run in the background, so the computer responds quickly again.",
      findings: [
        { id: "slow.cpu", layer: "local", ok: true, before_ok: false, summary: "One program kept the computer busy · moved to the background" },
        { id: "slow.disk", layer: "local", ok: true, summary: "There is enough free disk space." },
        { id: "slow.memory", layer: "local", ok: true, summary: "There is enough free memory." },
        { id: "slow.power", layer: "local", ok: true, summary: "The power settings let the computer run at full speed." },
      ],
      actions: [{ fix: "lower_priority", summary: "\"OneDrive\" was using all the processor; it now runs in the background so the rest of the computer is fast again. If you don't need it, close it." }],
    },
    {
      category: "pointer", root_cause: "pointer.touchpad_disabled",
      steps: ["Checking the touchpad hardware is found and switched on", "Switch the touchpad back on in Device Manager", "Checking the touchpad is turned on in Settings", "Checking the touchpad stays on when a mouse is plugged in"],
      summary: "I switched the touchpad back on.",
      findings: [
        { id: "pointer.touchpad", layer: "local", ok: true, before_ok: false, summary: "The touchpad was switched off · switched back on" },
        { id: "pointer.touchpad_on", layer: "local", ok: true, summary: "The touchpad is turned on in Windows Settings." },
        { id: "pointer.with_mouse", layer: "local", ok: true, summary: "No mouse is switching the touchpad off." },
      ],
      actions: [{ fix: "enable_touchpad", summary: "Switched the touchpad back on." }],
    },
    {
      category: "bluetooth", root_cause: "bluetooth.service_stopped",
      steps: ["Checking the Bluetooth hardware is found and switched on", "Checking the Bluetooth service", "Start the Bluetooth Support Service", "Checking Bluetooth is switched on"],
      summary: "I switched the Windows Bluetooth service back on.",
      findings: [
        { id: "bluetooth.service", layer: "local", ok: true, before_ok: false, summary: "The Bluetooth service was off · switched back on" },
        { id: "bluetooth.adapter", layer: "local", ok: true, summary: "The Bluetooth hardware is found and switched on." },
        { id: "bluetooth.on", layer: "local", ok: true, summary: "Bluetooth is switched on." },
      ],
      actions: [{ fix: "start_bluetooth_service", summary: "Started the Bluetooth service." }],
    },
    {
      category: "camera", root_cause: "camera.driver_problem",
      flag: { root_cause: "camera.driver_problem", title: "Your camera's driver isn't working", summary: "The camera's driver isn't working, so apps can't use the camera.", maybe_deliberate: false },
      steps: ["Checking the camera is found and switched on", "Restart the camera device", "Checking Windows lets apps use the camera", "Checking web browsers let video-call websites use the camera", "Checking whether another app is using the camera"],
      summary: "I got the camera's driver working again.",
      findings: [
        { id: "camera.device", layer: "local", ok: true, before_ok: false, summary: "The camera's driver wasn't working · fixed" },
        { id: "camera.allowed", layer: "local", ok: true, summary: "Apps are allowed to use the camera." },
        { id: "camera.browser_camera", layer: "local", ok: true, summary: "No web browser blocks the camera for video-call websites." },
        { id: "camera.free", layer: "local", ok: true, summary: "No app is using the camera right now." },
      ],
      actions: [{ fix: "restart_camera", summary: "Restarted the camera." }],
    },
  ],
  it: [
    {
      category: "slow", root_cause: "slow.cpu_hog",
      steps: ["Controllo lo spazio libero sul disco principale", "Controllo la memoria libera", "Cerco un programma che tiene occupato il processore", "Far funzionare in secondo piano un programma che monopolizza il processore (priorità più bassa)", "Controllo che le impostazioni di alimentazione non rallentino il computer"],
      summary: "Ho messo in secondo piano il programma impegnato, così il computer risponde di nuovo in fretta.",
      findings: [
        { id: "slow.cpu", layer: "local", ok: true, before_ok: false, summary: "Un programma teneva occupato il computer · messo in secondo piano" },
        { id: "slow.disk", layer: "local", ok: true, summary: "C'è abbastanza spazio libero su disco." },
        { id: "slow.memory", layer: "local", ok: true, summary: "C'è abbastanza memoria libera." },
        { id: "slow.power", layer: "local", ok: true, summary: "Le impostazioni di alimentazione permettono al computer di andare alla massima velocità." },
      ],
      actions: [{ fix: "lower_priority", summary: "\"OneDrive\" stava occupando tutto il processore; ora funziona in secondo piano, così il resto del computer torna veloce. Se non ti serve, chiudilo." }],
    },
    {
      category: "pointer", root_cause: "pointer.touchpad_disabled",
      steps: ["Controllo che l'hardware del touchpad sia presente e attivo", "Riattivare il touchpad in Gestione dispositivi", "Controllo che il touchpad sia attivo nelle Impostazioni", "Controllo che il touchpad resti attivo quando si collega un mouse"],
      summary: "Ho riattivato il touchpad.",
      findings: [
        { id: "pointer.touchpad", layer: "local", ok: true, before_ok: false, summary: "Il touchpad era disattivato · riattivato" },
        { id: "pointer.touchpad_on", layer: "local", ok: true, summary: "Il touchpad è attivo nelle Impostazioni di Windows." },
        { id: "pointer.with_mouse", layer: "local", ok: true, summary: "Nessun mouse sta disattivando il touchpad." },
      ],
      actions: [{ fix: "enable_touchpad", summary: "Ho riattivato il touchpad." }],
    },
    {
      category: "bluetooth", root_cause: "bluetooth.service_stopped",
      steps: ["Controllo che l'hardware Bluetooth sia presente e attivo", "Controllo il servizio Bluetooth", "Avviare il Servizio di supporto Bluetooth", "Controllo che il Bluetooth sia attivo"],
      summary: "Ho riattivato il servizio Bluetooth di Windows.",
      findings: [
        { id: "bluetooth.service", layer: "local", ok: true, before_ok: false, summary: "Il servizio Bluetooth era spento · riattivato" },
        { id: "bluetooth.adapter", layer: "local", ok: true, summary: "L'hardware Bluetooth è presente e attivo." },
        { id: "bluetooth.on", layer: "local", ok: true, summary: "Il Bluetooth è attivo." },
      ],
      actions: [{ fix: "start_bluetooth_service", summary: "Ho avviato il servizio Bluetooth." }],
    },
    {
      category: "camera", root_cause: "camera.driver_problem",
      flag: { root_cause: "camera.driver_problem", title: "Il driver della fotocamera non funziona", summary: "Il driver della fotocamera non funziona, quindi le app non possono usare la fotocamera.", maybe_deliberate: false },
      steps: ["Controllo che la fotocamera sia presente e attiva", "Riavviare la fotocamera", "Controllo che Windows consenta alle app di usare la fotocamera", "Controllo che i browser consentano ai siti di videochiamata di usare la fotocamera", "Controllo se un'altra app sta usando la fotocamera"],
      summary: "Ho rimesso in funzione il driver della fotocamera.",
      findings: [
        { id: "camera.device", layer: "local", ok: true, before_ok: false, summary: "Il driver della fotocamera non funzionava · riparato" },
        { id: "camera.allowed", layer: "local", ok: true, summary: "Le app possono usare la fotocamera." },
        { id: "camera.browser_camera", layer: "local", ok: true, summary: "Nessun browser blocca la fotocamera per i siti di videochiamata." },
        { id: "camera.free", layer: "local", ok: true, summary: "Nessuna app sta usando la fotocamera in questo momento." },
      ],
      actions: [{ fix: "restart_camera", summary: "Ho riavviato la fotocamera." }],
    },
  ],
  de: [
    {
      category: "slow", root_cause: "slow.cpu_hog",
      steps: ["Freier Speicherplatz auf dem Hauptlaufwerk wird geprüft", "Freier Arbeitsspeicher wird geprüft", "Suche nach einem Programm, das den Prozessor auslastet", "Ein Programm, das den Prozessor auslastet, wird in den Hintergrund verschoben (niedrigere Priorität)", "Es wird geprüft, ob die Energieeinstellungen den Computer bremsen"],
      summary: "Ich habe das Programm in den Hintergrund verschoben, der Computer reagiert wieder schnell.",
      findings: [
        { id: "slow.cpu", layer: "local", ok: true, before_ok: false, summary: "Ein Programm hielt den Computer beschäftigt · in den Hintergrund verschoben" },
        { id: "slow.disk", layer: "local", ok: true, summary: "Es ist genug Speicherplatz frei." },
        { id: "slow.memory", layer: "local", ok: true, summary: "Es ist genug Arbeitsspeicher frei." },
        { id: "slow.power", layer: "local", ok: true, summary: "Die Energieeinstellungen lassen den Computer mit voller Leistung laufen." },
      ],
      actions: [{ fix: "lower_priority", summary: "\"OneDrive\" hat den Prozessor voll ausgelastet und läuft jetzt im Hintergrund, damit der Computer wieder schnell ist. Wenn Sie es nicht brauchen, schließen Sie es." }],
    },
    {
      category: "pointer", root_cause: "pointer.touchpad_disabled",
      steps: ["Es wird geprüft, ob die Touchpad-Hardware vorhanden und eingeschaltet ist", "Touchpad wird im Geräte-Manager wieder aktiviert", "Es wird geprüft, ob das Touchpad in den Einstellungen eingeschaltet ist", "Es wird geprüft, ob das Touchpad bei angeschlossener Maus eingeschaltet bleibt"],
      summary: "Ich habe das Touchpad wieder eingeschaltet.",
      findings: [
        { id: "pointer.touchpad", layer: "local", ok: true, before_ok: false, summary: "Das Touchpad war ausgeschaltet · wieder eingeschaltet" },
        { id: "pointer.touchpad_on", layer: "local", ok: true, summary: "Das Touchpad ist in den Windows-Einstellungen eingeschaltet." },
        { id: "pointer.with_mouse", layer: "local", ok: true, summary: "Keine Maus schaltet das Touchpad aus." },
      ],
      actions: [{ fix: "enable_touchpad", summary: "Ich habe das Touchpad wieder eingeschaltet." }],
    },
    {
      category: "bluetooth", root_cause: "bluetooth.service_stopped",
      steps: ["Es wird geprüft, ob die Bluetooth-Hardware vorhanden und eingeschaltet ist", "Bluetooth-Dienst wird geprüft", "Bluetooth-Unterstützungsdienst wird gestartet", "Es wird geprüft, ob Bluetooth eingeschaltet ist"],
      summary: "Ich habe den Windows-Bluetooth-Dienst wieder eingeschaltet.",
      findings: [
        { id: "bluetooth.service", layer: "local", ok: true, before_ok: false, summary: "Der Bluetooth-Dienst war aus · wieder eingeschaltet" },
        { id: "bluetooth.adapter", layer: "local", ok: true, summary: "Die Bluetooth-Hardware ist vorhanden und eingeschaltet." },
        { id: "bluetooth.on", layer: "local", ok: true, summary: "Bluetooth ist eingeschaltet." },
      ],
      actions: [{ fix: "start_bluetooth_service", summary: "Ich habe den Bluetooth-Dienst gestartet." }],
    },
    {
      category: "camera", root_cause: "camera.driver_problem",
      flag: { root_cause: "camera.driver_problem", title: "Der Kameratreiber funktioniert nicht", summary: "Der Kameratreiber funktioniert nicht, daher können Apps die Kamera nicht nutzen.", maybe_deliberate: false },
      steps: ["Es wird geprüft, ob die Kamera vorhanden und eingeschaltet ist", "Kamera wird neu gestartet", "Es wird geprüft, ob Windows Apps die Kamera erlaubt", "Es wird geprüft, ob Browser Videoanruf-Websites die Kamera erlauben", "Es wird geprüft, ob eine andere App die Kamera verwendet"],
      summary: "Ich habe den Kameratreiber wieder zum Laufen gebracht.",
      findings: [
        { id: "camera.device", layer: "local", ok: true, before_ok: false, summary: "Der Kameratreiber funktionierte nicht · repariert" },
        { id: "camera.allowed", layer: "local", ok: true, summary: "Apps dürfen die Kamera verwenden." },
        { id: "camera.browser_camera", layer: "local", ok: true, summary: "Kein Browser blockiert die Kamera für Videoanruf-Websites." },
        { id: "camera.free", layer: "local", ok: true, summary: "Gerade verwendet keine App die Kamera." },
      ],
      actions: [{ fix: "restart_camera", summary: "Ich habe die Kamera neu gestartet." }],
    },
  ],
  ru: [
    {
      category: "slow", root_cause: "slow.cpu_hog",
      steps: ["Проверка свободного места на основном диске", "Проверка свободной памяти", "Поиск программы, которая постоянно загружает процессор", "Перевод программы, перегружающей процессор, в фоновый режим (более низкий приоритет)", "Проверка, не замедляют ли параметры питания компьютер"],
      summary: "Загруженная программа переведена в фоновый режим, и компьютер снова быстро отвечает.",
      findings: [
        { id: "slow.cpu", layer: "local", ok: true, before_ok: false, summary: "Одна программа перегружала компьютер · переведена в фоновый режим" },
        { id: "slow.disk", layer: "local", ok: true, summary: "Свободного места на диске достаточно." },
        { id: "slow.memory", layer: "local", ok: true, summary: "Свободной памяти достаточно." },
        { id: "slow.power", layer: "local", ok: true, summary: "Параметры питания позволяют компьютеру работать на полной скорости." },
      ],
      actions: [{ fix: "lower_priority", summary: "Программа «OneDrive» занимала весь процессор; теперь она работает в фоне, и компьютер снова работает быстро. Если она вам не нужна, закройте её." }],
    },
    {
      category: "pointer", root_cause: "pointer.touchpad_disabled",
      steps: ["Проверка, найден и включён ли тачпад", "Повторное включение тачпада в диспетчере устройств", "Проверка, включён ли тачпад в настройках", "Проверка, остаётся ли тачпад включённым при подключении мыши"],
      summary: "Тачпад снова включён.",
      findings: [
        { id: "pointer.touchpad", layer: "local", ok: true, before_ok: false, summary: "Тачпад был отключён · снова включён" },
        { id: "pointer.touchpad_on", layer: "local", ok: true, summary: "Тачпад включён в параметрах Windows." },
        { id: "pointer.with_mouse", layer: "local", ok: true, summary: "Ни одна мышь не отключает тачпад." },
      ],
      actions: [{ fix: "enable_touchpad", summary: "Тачпад снова включён." }],
    },
    {
      category: "bluetooth", root_cause: "bluetooth.service_stopped",
      steps: ["Проверка, найдено и включено ли оборудование Bluetooth", "Проверка службы Bluetooth", "Запуск службы поддержки Bluetooth", "Проверка, включён ли Bluetooth"],
      summary: "Служба Bluetooth в Windows снова включена.",
      findings: [
        { id: "bluetooth.service", layer: "local", ok: true, before_ok: false, summary: "Служба Bluetooth была выключена · снова включена" },
        { id: "bluetooth.adapter", layer: "local", ok: true, summary: "Оборудование Bluetooth найдено и включено." },
        { id: "bluetooth.on", layer: "local", ok: true, summary: "Bluetooth включён." },
      ],
      actions: [{ fix: "start_bluetooth_service", summary: "Служба Bluetooth запущена." }],
    },
    {
      category: "camera", root_cause: "camera.driver_problem",
      flag: { root_cause: "camera.driver_problem", title: "Драйвер камеры не работает", summary: "Драйвер камеры не работает, поэтому программы не могут использовать камеру.", maybe_deliberate: false },
      steps: ["Проверка, найдена и включена ли камера", "Перезапуск камеры", "Проверка, разрешает ли Windows приложениям использовать камеру", "Проверка, разрешают ли браузеры сайтам видеозвонков использовать камеру", "Проверка, не использует ли камеру другое приложение"],
      summary: "Драйвер камеры снова работает.",
      findings: [
        { id: "camera.device", layer: "local", ok: true, before_ok: false, summary: "Драйвер камеры не работал · исправлено" },
        { id: "camera.allowed", layer: "local", ok: true, summary: "Приложениям разрешено использовать камеру." },
        { id: "camera.browser_camera", layer: "local", ok: true, summary: "Ни один браузер не блокирует камеру для сайтов видеозвонков." },
        { id: "camera.free", layer: "local", ok: true, summary: "Сейчас ни одно приложение не использует камеру." },
      ],
      actions: [{ fix: "restart_camera", summary: "Камера перезапущена." }],
    },
  ],
};

// Real engine wording, macOS, for the demo rows slow / printer / pointer plus one background-noticed extra (camera).
// Sources: rules/macos/{slow,printer,pointer,camera}.toml (title/problem/fixed/resolved/steps), crates/core/src/macos/
// {slow,printer,pointer,camera}.rs (probe descriptions = progress lines, fix descriptions, ok lines, fix summaries),
// locales/{it,de,ru}/rules/macos/*.toml and locales/{it,de,ru}/messages.toml (exact strings). No string was
// self-translated: every one exists in the catalogs.
// Notes:
// - slow: slow.cpu_hog, fix lower_priority (no ask, not maybe_deliberate, no confirm_*; disk_full/memory_low ask
//   before emptying the Trash / quitting). Placeholder {0} (the busy program) filled with the generic "Video Converter".
// - printer: printer.paused, fix resume_printer (cupsenable): "a paused printer resumed", CUPS wording.
// - pointer: macOS has NO automatic pointer fix (crates/core/src/macos/pointer.rs: FIXES is empty), so this is what a
//   real click shows: steps-only pointer.bt_disconnected (status needs_user, os_limit true; its probe runs last, so all
//   four progress lines run). summary = the rule's `problem` filled, nothing appended (engine.rs: report_diagnosis and
//   fix_rounds both use rule.problem; the "Autoheal can fix/try" suffix is only for rules with fixes, and a needs_user
//   status adds no "could not fix" line). {name}/{0} filled with "Magic Mouse"; steps_for_user keep {ui:NAME} markers.
// - extra (background-noticed): camera.usb_unrecognized, fix restart_camera_service (not maybe_deliberate, not in
//   NOT_FLAGGED, found by camera::quick). Flag summary = the rule's `problem` filled (engine::flags), with the generic
//   device name "HD Webcam".// - steps: a subsequence, in emission order (probes up to the failing one, the fix description, then probes after it in
//   the re-check), as in demo-content.ts.
const macosMore: Record<"en" | "it" | "de" | "ru", DemoFix[]> = {
  en: [
    {
      category: "slow", root_cause: "slow.cpu_hog",
      steps: ["Checking there is enough free disk space", "Checking there is enough free memory", "Checking no program hogs the processor", "Make a program that hogs the processor run in the background (lower priority)", "Checking Low Power Mode and the Mac's temperature"],
      summary: "I made the busy program run in the background, so the Mac responds quickly again.",
      findings: [
        { id: "slow.cpu", layer: "local", ok: true, before_ok: false, summary: "One program kept the computer busy · moved to the background" },
        { id: "slow.disk", layer: "local", ok: true, summary: "There is enough free disk space." },
        { id: "slow.memory", layer: "local", ok: true, summary: "There is enough free memory." },
        { id: "slow.power", layer: "local", ok: true, summary: "The Mac runs at full speed and is not overheating." },
      ],
      actions: [{ fix: "lower_priority", summary: "\"Video Converter\" was using all the processor; it now runs in the background so the rest of the Mac is fast again. If you don't need it, quit it." }],
    },
    {
      category: "printer", root_cause: "printer.paused",
      steps: ["Checking the printing service (CUPS)", "Checking the printers are not paused or refusing documents", "Resume a paused printer", "Checking for stuck documents in the print queue"],
      summary: "I resumed the printer, so waiting documents print now.",
      findings: [
        { id: "printer.ready", layer: "local", ok: true, before_ok: false, summary: "The printer was paused · resumed" },
        { id: "printer.spooler", layer: "local", ok: true, summary: "The printing service is available." },
        { id: "printer.queue", layer: "local", ok: true, summary: "Nothing is stuck in the print queue." },
      ],
      actions: [{ fix: "resume_printer", summary: "Resumed the printer, so waiting documents print now." }],
    },
    {
      category: "pointer", root_cause: "pointer.bt_disconnected", status: "needs_user", os_limit: true,
      steps: ["Checking a touchpad or mouse is found and switched on", "Checking the trackpad stays on when a mouse is connected", "Checking the pointer speed", "Checking paired Bluetooth devices are connected"],
      summary: "The Bluetooth mouse or trackpad \"Magic Mouse\" is paired with this Mac but not connected.",
      findings: [
        { id: "pointer.bt_disconnected", layer: "local", ok: false, summary: "The Bluetooth mouse or trackpad \"Magic Mouse\" is not connected." },
        { id: "pointer.devices", layer: "local", ok: true, summary: "A touchpad or mouse is found and switched on." },
        { id: "pointer.trackpad_setting", layer: "local", ok: true, summary: "The trackpad stays on when a mouse is connected." },
        { id: "pointer.speed", layer: "local", ok: true, summary: "The pointer speed is in the normal range." },
      ],
      actions: [],
      steps_for_user: ["Switch \"Magic Mouse\" off and on again (the switch is on its underside or back edge) and make sure it is charged.", "Click the {ui:control_center} Control Center icon in the menu bar, click {ui:bluetooth} Bluetooth and click \"Magic Mouse\" to connect it."],
    },
    {
      category: "camera", root_cause: "camera.usb_unrecognized",
      flag: { root_cause: "camera.usb_unrecognized", title: "Your USB camera isn't recognized", summary: "The USB camera \"HD Webcam\" is plugged in, but the Mac didn't take it as a camera.", maybe_deliberate: false },
      steps: ["Checking the Mac can find the camera", "Restart the Mac's camera services, so a camera that isn't recognized or shows nothing is found again", "Checking web browsers let video-call websites use the camera", "Checking which apps macOS lets use the camera", "Checking whether an app is using the camera right now"],
      summary: "I restarted the Mac's camera services, so it can find the camera again. Quit and reopen the app you want to use it in.",
      findings: [
        { id: "camera.device", layer: "local", ok: true, before_ok: false, summary: "The USB camera wasn't recognized · camera services restarted" },
        { id: "camera.browser_camera", layer: "local", ok: true, summary: "No web browser blocks the camera for video-call websites." },
        { id: "camera.permission", layer: "local", ok: true, summary: "The Mac lets the call apps and browsers use the camera." },
        { id: "camera.free", layer: "local", ok: true, summary: "No app is using the camera right now." },
      ],
      actions: [{ fix: "restart_camera_service", summary: "Restarted the Mac's camera services. Quit and reopen the app you want to use the camera in." }],
    },
  ],
  it: [
    {
      category: "slow", root_cause: "slow.cpu_hog",
      steps: ["Controllo che ci sia abbastanza spazio libero su disco", "Controllo che ci sia abbastanza memoria libera", "Controllo che nessun programma monopolizzi il processore", "Far funzionare in secondo piano un programma che monopolizza il processore (priorità più bassa)", "Controllo la modalità Basso consumo e la temperatura del Mac"],
      summary: "Ho messo in secondo piano il programma impegnato, così il Mac risponde di nuovo in fretta.",
      findings: [
        { id: "slow.cpu", layer: "local", ok: true, before_ok: false, summary: "Un programma teneva occupato il computer · messo in secondo piano" },
        { id: "slow.disk", layer: "local", ok: true, summary: "C'è abbastanza spazio libero su disco." },
        { id: "slow.memory", layer: "local", ok: true, summary: "C'è abbastanza memoria libera." },
        { id: "slow.power", layer: "local", ok: true, summary: "Il Mac va alla massima velocità e non si surriscalda." },
      ],
      actions: [{ fix: "lower_priority", summary: "\"Video Converter\" stava occupando tutto il processore; ora funziona in secondo piano, così il resto del Mac torna veloce. Se non ti serve, chiudilo." }],
    },
    {
      category: "printer", root_cause: "printer.paused",
      steps: ["Controllo il servizio di stampa (CUPS)", "Controllo che le stampanti non siano in pausa e accettino documenti", "Riprendere una stampante in pausa", "Cerco documenti bloccati nella coda di stampa"],
      summary: "Ho fatto ripartire la stampante, così ora i documenti in attesa vengono stampati.",
      findings: [
        { id: "printer.ready", layer: "local", ok: true, before_ok: false, summary: "La stampante era in pausa · ripartita" },
        { id: "printer.spooler", layer: "local", ok: true, summary: "Il servizio di stampa è disponibile." },
        { id: "printer.queue", layer: "local", ok: true, summary: "Non c'è nulla di bloccato nella coda di stampa." },
      ],
      actions: [{ fix: "resume_printer", summary: "Ho ripreso la stampante, così ora i documenti in attesa vengono stampati." }],
    },
    {
      category: "pointer", root_cause: "pointer.bt_disconnected", status: "needs_user", os_limit: true,
      steps: ["Controllo che un touchpad o un mouse sia presente e attivo", "Controllo che il trackpad resti attivo quando è collegato un mouse", "Controllo la velocità del puntatore", "Controllo che i dispositivi Bluetooth abbinati siano connessi"],
      summary: "Il mouse o trackpad Bluetooth \"Magic Mouse\" è abbinato a questo Mac ma non è connesso.",
      findings: [
        { id: "pointer.bt_disconnected", layer: "local", ok: false, summary: "Il mouse o trackpad Bluetooth \"Magic Mouse\" non è connesso." },
        { id: "pointer.devices", layer: "local", ok: true, summary: "Un touchpad o un mouse è presente e attivo." },
        { id: "pointer.trackpad_setting", layer: "local", ok: true, summary: "Il trackpad resta attivo quando è collegato un mouse." },
        { id: "pointer.speed", layer: "local", ok: true, summary: "La velocità del puntatore è nella norma." },
      ],
      actions: [],
      steps_for_user: ["Spegni e riaccendi \"Magic Mouse\" (l'interruttore è sotto o sul bordo posteriore) e assicurati che sia carico.", "Fai clic sull'icona di {ui:control_center} Centro di Controllo nella barra dei menu, fai clic su {ui:bluetooth} Bluetooth e fai clic su \"Magic Mouse\" per connetterlo."],
    },
    {
      category: "camera", root_cause: "camera.usb_unrecognized",
      flag: { root_cause: "camera.usb_unrecognized", title: "La fotocamera USB non viene riconosciuta", summary: "La fotocamera USB \"HD Webcam\" è collegata, ma il Mac non l'ha riconosciuta come fotocamera.", maybe_deliberate: false },
      steps: ["Controllo che il Mac trovi la fotocamera", "Riavviare i servizi della fotocamera del Mac, così una fotocamera non riconosciuta o che non mostra niente viene trovata di nuovo", "Controllo che i browser consentano ai siti di videochiamata di usare la fotocamera", "Controllo a quali app macOS permette di usare la fotocamera", "Controllo se un'app sta usando la fotocamera in questo momento"],
      summary: "Ho riavviato i servizi della fotocamera del Mac, così può trovarla di nuovo. Chiudi e riapri l'app in cui vuoi usarla.",
      findings: [
        { id: "camera.device", layer: "local", ok: true, before_ok: false, summary: "La fotocamera USB non veniva riconosciuta · servizi della fotocamera riavviati" },
        { id: "camera.browser_camera", layer: "local", ok: true, summary: "Nessun browser blocca la fotocamera per i siti di videochiamata." },
        { id: "camera.permission", layer: "local", ok: true, summary: "Il Mac permette alle app per le chiamate e ai browser di usare la fotocamera." },
        { id: "camera.free", layer: "local", ok: true, summary: "Nessuna app sta usando la fotocamera in questo momento." },
      ],
      actions: [{ fix: "restart_camera_service", summary: "Ho riavviato i servizi della fotocamera del Mac. Chiudi e riapri l'app in cui vuoi usare la fotocamera." }],
    },
  ],
  de: [
    {
      category: "slow", root_cause: "slow.cpu_hog",
      steps: ["Es wird geprüft, ob genug Speicherplatz frei ist", "Es wird geprüft, ob genug Arbeitsspeicher frei ist", "Es wird geprüft, ob ein Programm den Prozessor auslastet", "Ein Programm, das den Prozessor auslastet, wird in den Hintergrund verschoben (niedrigere Priorität)", "Stromsparmodus und Temperatur des Mac werden geprüft"],
      summary: "Ich habe das Programm in den Hintergrund verschoben, der Mac reagiert wieder schnell.",
      findings: [
        { id: "slow.cpu", layer: "local", ok: true, before_ok: false, summary: "Ein Programm hielt den Computer beschäftigt · in den Hintergrund verschoben" },
        { id: "slow.disk", layer: "local", ok: true, summary: "Es ist genug Speicherplatz frei." },
        { id: "slow.memory", layer: "local", ok: true, summary: "Es ist genug Arbeitsspeicher frei." },
        { id: "slow.power", layer: "local", ok: true, summary: "Der Mac läuft mit voller Leistung und überhitzt nicht." },
      ],
      actions: [{ fix: "lower_priority", summary: "\"Video Converter\" hat den Prozessor voll ausgelastet und läuft jetzt im Hintergrund, damit der Mac wieder schnell ist. Wenn Sie es nicht brauchen, beenden Sie es." }],
    },
    {
      category: "printer", root_cause: "printer.paused",
      steps: ["Druckdienst (CUPS) wird geprüft", "Es wird geprüft, ob Drucker angehalten sind oder Dokumente ablehnen", "Angehaltener Drucker wird fortgesetzt", "Suche nach hängenden Dokumenten in der Druckwarteschlange"],
      summary: "Ich habe den Drucker fortgesetzt, wartende Dokumente werden jetzt gedruckt.",
      findings: [
        { id: "printer.ready", layer: "local", ok: true, before_ok: false, summary: "Der Drucker war angehalten · fortgesetzt" },
        { id: "printer.spooler", layer: "local", ok: true, summary: "Der Druckdienst ist verfügbar." },
        { id: "printer.queue", layer: "local", ok: true, summary: "In der Druckwarteschlange hängt nichts." },
      ],
      actions: [{ fix: "resume_printer", summary: "Ich habe den Drucker fortgesetzt; wartende Dokumente werden jetzt gedruckt." }],
    },
    {
      category: "pointer", root_cause: "pointer.bt_disconnected", status: "needs_user", os_limit: true,
      steps: ["Es wird geprüft, ob ein Touchpad oder eine Maus vorhanden und eingeschaltet ist", "Es wird geprüft, ob das Trackpad an bleibt, wenn eine Maus verbunden ist", "Zeigergeschwindigkeit wird geprüft", "Es wird geprüft, ob gekoppelte Bluetooth-Geräte verbunden sind"],
      summary: "Die Bluetooth-Maus bzw. das Bluetooth-Trackpad „Magic Mouse“ ist mit diesem Mac gekoppelt, aber nicht verbunden.",
      findings: [
        { id: "pointer.bt_disconnected", layer: "local", ok: false, summary: "Die Bluetooth-Maus bzw. das Bluetooth-Trackpad „Magic Mouse“ ist nicht verbunden." },
        { id: "pointer.devices", layer: "local", ok: true, summary: "Ein Touchpad oder eine Maus ist vorhanden und eingeschaltet." },
        { id: "pointer.trackpad_setting", layer: "local", ok: true, summary: "Das Trackpad bleibt an, wenn eine Maus verbunden ist." },
        { id: "pointer.speed", layer: "local", ok: true, summary: "Die Zeigergeschwindigkeit liegt im normalen Bereich." },
      ],
      actions: [],
      steps_for_user: ["Schalten Sie „Magic Mouse“ aus und wieder ein (der Schalter ist auf der Unterseite oder an der hinteren Kante) und achten Sie darauf, dass das Gerät geladen ist.", "Klicken Sie in der Menüleiste auf das {ui:control_center} Kontrollzentrum, auf {ui:bluetooth} „Bluetooth“ und auf „Magic Mouse“, um das Gerät zu verbinden."],
    },
    {
      category: "camera", root_cause: "camera.usb_unrecognized",
      flag: { root_cause: "camera.usb_unrecognized", title: "Ihre USB-Kamera wird nicht erkannt", summary: "Die USB-Kamera „HD Webcam“ ist angeschlossen, aber der Mac hat sie nicht als Kamera erkannt.", maybe_deliberate: false },
      steps: ["Es wird geprüft, ob der Mac die Kamera findet", "Kameradienste des Mac werden neu gestartet, damit eine nicht erkannte Kamera oder eine Kamera ohne Bild wieder gefunden wird", "Es wird geprüft, ob Browser Videoanruf-Websites die Kamera erlauben", "Es wird geprüft, welchen Apps macOS die Kamera erlaubt", "Es wird geprüft, ob gerade eine App die Kamera nutzt"],
      summary: "Ich habe die Kameradienste des Mac neu gestartet, damit er die Kamera wieder findet. Beenden Sie die App, in der Sie sie nutzen möchten, und öffnen Sie sie erneut.",
      findings: [
        { id: "camera.device", layer: "local", ok: true, before_ok: false, summary: "Die USB-Kamera wurde nicht erkannt · Kameradienste neu gestartet" },
        { id: "camera.browser_camera", layer: "local", ok: true, summary: "Kein Browser blockiert die Kamera für Videoanruf-Websites." },
        { id: "camera.permission", layer: "local", ok: true, summary: "Der Mac erlaubt den Anruf-Apps und Browsern die Kamera." },
        { id: "camera.free", layer: "local", ok: true, summary: "Gerade verwendet keine App die Kamera." },
      ],
      actions: [{ fix: "restart_camera_service", summary: "Ich habe die Kameradienste des Mac neu gestartet. Beenden Sie die App, in der Sie die Kamera nutzen möchten, und öffnen Sie sie erneut." }],
    },
  ],
  ru: [
    {
      category: "slow", root_cause: "slow.cpu_hog",
      steps: ["Проверка, достаточно ли свободного места на диске", "Проверка, достаточно ли свободной памяти", "Проверка, не перегружает ли какая-нибудь программа процессор", "Перевод программы, перегружающей процессор, в фоновый режим (более низкий приоритет)", "Проверка режима энергосбережения и температуры Mac"],
      summary: "Загруженная программа переведена в фоновый режим, Mac снова откликается быстро.",
      findings: [
        { id: "slow.cpu", layer: "local", ok: true, before_ok: false, summary: "Одна программа перегружала компьютер · переведена в фоновый режим" },
        { id: "slow.disk", layer: "local", ok: true, summary: "Свободного места на диске достаточно." },
        { id: "slow.memory", layer: "local", ok: true, summary: "Свободной памяти достаточно." },
        { id: "slow.power", layer: "local", ok: true, summary: "Mac работает на полной скорости и не перегревается." },
      ],
      actions: [{ fix: "lower_priority", summary: "Программа «Video Converter» занимала весь процессор; теперь она работает в фоне, и Mac снова работает быстро. Если она вам не нужна, завершите её." }],
    },
    {
      category: "printer", root_cause: "printer.paused",
      steps: ["Проверка службы печати (CUPS)", "Проверка, не приостановлены ли принтеры и принимают ли они документы", "Возобновление работы приостановленного принтера", "Поиск зависших документов в очереди печати"],
      summary: "Работа принтера возобновлена, ожидающие документы теперь печатаются.",
      findings: [
        { id: "printer.ready", layer: "local", ok: true, before_ok: false, summary: "Принтер был приостановлен · работа возобновлена" },
        { id: "printer.spooler", layer: "local", ok: true, summary: "Служба печати доступна." },
        { id: "printer.queue", layer: "local", ok: true, summary: "В очереди печати ничего не зависло." },
      ],
      actions: [{ fix: "resume_printer", summary: "Работа принтера возобновлена, ожидающие документы печатаются." }],
    },
    {
      category: "pointer", root_cause: "pointer.bt_disconnected", status: "needs_user", os_limit: true,
      steps: ["Проверка, найдены и включены ли тачпад или мышь", "Проверка, что трекпад остаётся включённым при подключённой мыши", "Проверка скорости указателя", "Проверка подключения сопряжённых Bluetooth-устройств"],
      summary: "Bluetooth-мышь или трекпад «Magic Mouse» сопряжены с этим Mac, но не подключены.",
      findings: [
        { id: "pointer.bt_disconnected", layer: "local", ok: false, summary: "Bluetooth-мышь или трекпад «Magic Mouse» не подключены." },
        { id: "pointer.devices", layer: "local", ok: true, summary: "Тачпад или мышь найдены и включены." },
        { id: "pointer.trackpad_setting", layer: "local", ok: true, summary: "Трекпад остаётся включённым при подключённой мыши." },
        { id: "pointer.speed", layer: "local", ok: true, summary: "Скорость указателя в норме." },
      ],
      actions: [],
      steps_for_user: ["Выключите и снова включите устройство «Magic Mouse» (выключатель снизу или на заднем торце) и убедитесь, что оно заряжено.", "Нажмите значок {ui:control_center} Пункта управления в строке меню, нажмите {ui:bluetooth} Bluetooth и нажмите «Magic Mouse», чтобы подключить устройство."],
    },
    {
      category: "camera", root_cause: "camera.usb_unrecognized",
      flag: { root_cause: "camera.usb_unrecognized", title: "USB-камера не распознана", summary: "USB-камера «HD Webcam» подключена, но Mac не распознал её как камеру.", maybe_deliberate: false },
      steps: ["Проверка, видит ли Mac камеру", "Перезапуск служб камеры на Mac, чтобы снова найти камеру, которая не распознаётся или ничего не показывает", "Проверка, разрешают ли браузеры сайтам видеозвонков использовать камеру", "Проверка, каким приложениям macOS разрешает пользоваться камерой", "Проверка, не пользуется ли сейчас камерой какое-то приложение"],
      summary: "Службы камеры на Mac перезапущены, чтобы он снова нашёл камеру. Закройте и снова откройте приложение, в котором хотите ею пользоваться.",
      findings: [
        { id: "camera.device", layer: "local", ok: true, before_ok: false, summary: "USB-камера не распознавалась · службы камеры перезапущены" },
        { id: "camera.browser_camera", layer: "local", ok: true, summary: "Ни один браузер не блокирует камеру для сайтов видеозвонков." },
        { id: "camera.permission", layer: "local", ok: true, summary: "Mac разрешает приложениям для звонков и браузерам пользоваться камерой." },
        { id: "camera.free", layer: "local", ok: true, summary: "Сейчас ни одно приложение не использует камеру." },
      ],
      actions: [{ fix: "restart_camera_service", summary: "Службы камеры на Mac перезапущены. Закройте и снова откройте приложение, в котором хотите пользоваться камерой." }],
    },
  ],
};

// More Linux demo runs (en/it/de/ru): real engine wording from crates/core/src/linux/*.rs and rules/linux/*.toml;
// it/de/ru taken verbatim from locales/<l>/messages.toml and locales/<l>/rules/linux/<category>.toml (none self-translated).
// Notes:
// - slow: `slow.cpu_hog` (fix lower_priority, no ask, not maybe_deliberate). The fix summary's {0} is the busy program's
//   process name; filled with the generic "Firefox" (the real process name would be lower case, e.g. "firefox").
// - pointer: `pointer.touchpad_off` (fix turn_on_touchpad). The rule's `status = "needs_user"` only applies when the fix
//   can't run; it asks nothing.
// - bluetooth: `bluetooth.service_stopped` (fix start_bluetooth_service), not maybe_deliberate (bluetooth.off is).
// - camera (extra, background-noticed): `camera.driver_problem` (a USB camera no driver took; fix load_camera_driver,
//   modprobe uvcvideo). camera::quick runs the device probe, and the rule is not maybe_deliberate and not in
//   categories::NOT_FLAGGED, so the quick check flags it; engine::flags sets the flag's summary to the rule's `problem`
//   (no " Autoheal can fix this for you." suffix). Not `display.rotated`: a rotated monitor (e.g. a portrait one) may be
//   the user's choice, so it is maybe_deliberate and never flagged in the background (issue #53). The fix summary is
//   "Loaded the {what} driver." with {what} = "camera", which it/de/ru fill from their [words] table.
// - steps: probe descriptions up to the failing one, the fix description, then the re-check's later probes (the re-check
//   walks every probe again; earlier ones are left out, as in demo-content.ts).
// - findings ids/layers: after-state ok ids from the probes (slow.cpu, pointer.touchpad_setting, bluetooth.service,
//   camera.device carry the rule's `resolved` text); all Layer::Local.
const linuxMore: Record<"en" | "it" | "de" | "ru", DemoFix[]> = {
  en: [
    {
      category: "slow", root_cause: "slow.cpu_hog",
      steps: ["Checking there is enough free disk space", "Checking there is enough free memory", "Checking no program hogs the processor", "Make a program that hogs the processor run in the background (lower priority)", "Checking the power settings"],
      summary: "I made the busy program run in the background, so the computer responds quickly again.",
      findings: [
        { id: "slow.cpu", layer: "local", ok: true, before_ok: false, summary: "One program kept the computer busy · moved to the background" },
        { id: "slow.disk", layer: "local", ok: true, summary: "There is enough free disk space." },
        { id: "slow.memory", layer: "local", ok: true, summary: "There is enough free memory." },
        { id: "slow.power", layer: "local", ok: true, summary: "The power settings allow full speed." },
      ],
      actions: [{ fix: "lower_priority", summary: "\"Firefox\" was using all the processor; it now runs in the background so the rest of the computer is fast again. If you don't need it, close it." }],
    },
    {
      category: "pointer", root_cause: "pointer.touchpad_off",
      steps: ["Checking the touchpad is turned on in Settings", "Turn the touchpad on in Settings (as the signed-in user)", "Checking a touchpad or mouse is found and switched on", "Checking the pointer speed"],
      summary: "I turned the touchpad back on.",
      findings: [
        { id: "pointer.touchpad_setting", layer: "local", ok: true, before_ok: false, summary: "The touchpad was off in Settings · turned back on" },
        { id: "pointer.devices", layer: "local", ok: true, summary: "A touchpad or mouse is found and switched on." },
        { id: "pointer.speed", layer: "local", ok: true, summary: "The pointer speed is in the normal range." },
      ],
      actions: [{ fix: "turn_on_touchpad", summary: "Turned the touchpad on in Settings." }],
    },
    {
      category: "bluetooth", root_cause: "bluetooth.service_stopped",
      steps: ["Checking the computer has working Bluetooth hardware", "Checking the Bluetooth service is running", "Start the Bluetooth service (and switch it back on at startup if it was off)", "Checking Bluetooth is switched on", "Checking the Bluetooth adapter is powered on"],
      summary: "I switched the Bluetooth service back on.",
      findings: [
        { id: "bluetooth.service", layer: "local", ok: true, before_ok: false, summary: "The Bluetooth service was off · switched back on" },
        { id: "bluetooth.adapter", layer: "local", ok: true, summary: "The Bluetooth hardware is there." },
        { id: "bluetooth.radio", layer: "local", ok: true, summary: "Bluetooth is switched on." },
        { id: "bluetooth.powered", layer: "local", ok: true, summary: "The Bluetooth adapter is powered on." },
      ],
      actions: [{ fix: "start_bluetooth_service", summary: "Started the Bluetooth service." }],
    },
    {
      category: "camera", root_cause: "camera.driver_problem",
      flag: { root_cause: "camera.driver_problem", title: "Your camera's driver isn't loaded", summary: "The camera is plugged in, but its driver isn't loaded, so apps can't use it.", maybe_deliberate: false },
      steps: ["Checking the desktop lets apps use the camera", "Checking the computer can find the camera", "Load the USB camera driver (uvcvideo) for a camera that has none", "Checking your account may use the camera", "Checking no other program holds the camera", "Checking web browsers let video-call websites use the camera"],
      summary: "I loaded the camera's driver.",
      findings: [
        { id: "camera.device", layer: "local", ok: true, before_ok: false, summary: "The camera's driver wasn't loaded · loaded" },
        { id: "camera.allowed", layer: "local", ok: true, summary: "Apps are allowed to use the camera." },
        { id: "camera.access", layer: "local", ok: true, summary: "Your account may use the camera." },
        { id: "camera.free", layer: "local", ok: true, summary: "No other program is using the camera." },
        { id: "camera.browser_camera", layer: "local", ok: true, summary: "No web browser blocks the camera for video-call websites." },
      ],
      actions: [{ fix: "load_camera_driver", summary: "Loaded the camera driver." }],
    },
  ],
  it: [
    {
      category: "slow", root_cause: "slow.cpu_hog",
      steps: ["Controllo che ci sia abbastanza spazio libero su disco", "Controllo che ci sia abbastanza memoria libera", "Controllo che nessun programma monopolizzi il processore", "Far funzionare in secondo piano un programma che monopolizza il processore (priorità più bassa)", "Controllo le impostazioni di alimentazione"],
      summary: "Ho spostato in secondo piano il programma impegnato, ora il computer risponde di nuovo in fretta.",
      findings: [
        { id: "slow.cpu", layer: "local", ok: true, before_ok: false, summary: "Un programma teneva occupato il computer · spostato in secondo piano" },
        { id: "slow.disk", layer: "local", ok: true, summary: "C'è abbastanza spazio libero su disco." },
        { id: "slow.memory", layer: "local", ok: true, summary: "C'è abbastanza memoria libera." },
        { id: "slow.power", layer: "local", ok: true, summary: "Le impostazioni di alimentazione permettono la massima velocità." },
      ],
      actions: [{ fix: "lower_priority", summary: "\"Firefox\" stava occupando tutto il processore; ora funziona in secondo piano, così il resto del computer torna veloce. Se non ti serve, chiudilo." }],
    },
    {
      category: "pointer", root_cause: "pointer.touchpad_off",
      steps: ["Controllo che il touchpad sia attivo nelle Impostazioni", "Attivare il touchpad nelle Impostazioni (come utente connesso)", "Controllo che un touchpad o un mouse sia presente e attivo", "Controllo la velocità del puntatore"],
      summary: "Ho riattivato il touchpad.",
      findings: [
        { id: "pointer.touchpad_setting", layer: "local", ok: true, before_ok: false, summary: "Il touchpad era disattivato nelle Impostazioni · riattivato" },
        { id: "pointer.devices", layer: "local", ok: true, summary: "Un touchpad o un mouse è presente e attivo." },
        { id: "pointer.speed", layer: "local", ok: true, summary: "La velocità del puntatore è nella norma." },
      ],
      actions: [{ fix: "turn_on_touchpad", summary: "Ho attivato il touchpad nelle Impostazioni." }],
    },
    {
      category: "bluetooth", root_cause: "bluetooth.service_stopped",
      steps: ["Controllo che il computer abbia hardware Bluetooth funzionante", "Controllo che il servizio Bluetooth sia in esecuzione", "Avviare il servizio Bluetooth (e riattivarlo all'avvio se era disattivato)", "Controllo che il Bluetooth sia attivo", "Controllo che l'adattatore Bluetooth sia acceso"],
      summary: "Ho riattivato il servizio Bluetooth.",
      findings: [
        { id: "bluetooth.service", layer: "local", ok: true, before_ok: false, summary: "Il servizio Bluetooth era spento · riattivato" },
        { id: "bluetooth.adapter", layer: "local", ok: true, summary: "L'hardware Bluetooth c'è." },
        { id: "bluetooth.radio", layer: "local", ok: true, summary: "Il Bluetooth è attivo." },
        { id: "bluetooth.powered", layer: "local", ok: true, summary: "L'adattatore Bluetooth è acceso." },
      ],
      actions: [{ fix: "start_bluetooth_service", summary: "Ho avviato il servizio Bluetooth." }],
    },
    {
      category: "camera", root_cause: "camera.driver_problem",
      flag: { root_cause: "camera.driver_problem", title: "Il driver della fotocamera non è caricato", summary: "La fotocamera è collegata, ma il suo driver non è caricato, quindi le app non possono usarla.", maybe_deliberate: false },
      steps: ["Controllo che il desktop consenta alle app di usare la fotocamera", "Controllo che il computer trovi la fotocamera", "Caricare il driver per fotocamere USB (uvcvideo) per una fotocamera che non ne ha uno", "Controllo che il tuo account possa usare la fotocamera", "Controllo che nessun altro programma stia occupando la fotocamera", "Controllo che i browser consentano ai siti di videochiamata di usare la fotocamera"],
      summary: "Ho caricato il driver della fotocamera.",
      findings: [
        { id: "camera.device", layer: "local", ok: true, before_ok: false, summary: "Il driver della fotocamera non era caricato · caricato" },
        { id: "camera.allowed", layer: "local", ok: true, summary: "Le app possono usare la fotocamera." },
        { id: "camera.access", layer: "local", ok: true, summary: "Il tuo account può usare la fotocamera." },
        { id: "camera.free", layer: "local", ok: true, summary: "Nessun altro programma sta usando la fotocamera." },
        { id: "camera.browser_camera", layer: "local", ok: true, summary: "Nessun browser blocca la fotocamera per i siti di videochiamata." },
      ],
      actions: [{ fix: "load_camera_driver", summary: "Ho caricato il driver fotocamera." }],
    },
  ],
  de: [
    {
      category: "slow", root_cause: "slow.cpu_hog",
      steps: ["Es wird geprüft, ob genug Speicherplatz frei ist", "Es wird geprüft, ob genug Arbeitsspeicher frei ist", "Es wird geprüft, ob ein Programm den Prozessor auslastet", "Ein Programm, das den Prozessor auslastet, wird in den Hintergrund verschoben (niedrigere Priorität)", "Energieeinstellungen werden geprüft"],
      summary: "Ich habe das Programm in den Hintergrund verschoben, der Computer reagiert wieder schnell.",
      findings: [
        { id: "slow.cpu", layer: "local", ok: true, before_ok: false, summary: "Ein Programm hielt den Computer beschäftigt · in den Hintergrund verschoben" },
        { id: "slow.disk", layer: "local", ok: true, summary: "Es ist genug Speicherplatz frei." },
        { id: "slow.memory", layer: "local", ok: true, summary: "Es ist genug Arbeitsspeicher frei." },
        { id: "slow.power", layer: "local", ok: true, summary: "Die Energieeinstellungen erlauben volle Leistung." },
      ],
      actions: [{ fix: "lower_priority", summary: "\"Firefox\" hat den Prozessor voll ausgelastet und läuft jetzt im Hintergrund, damit der Computer wieder schnell ist. Wenn Sie es nicht brauchen, schließen Sie es." }],
    },
    {
      category: "pointer", root_cause: "pointer.touchpad_off",
      steps: ["Es wird geprüft, ob das Touchpad in den Einstellungen eingeschaltet ist", "Touchpad wird in den Einstellungen eingeschaltet", "Es wird geprüft, ob ein Touchpad oder eine Maus vorhanden und eingeschaltet ist", "Zeigergeschwindigkeit wird geprüft"],
      summary: "Ich habe das Touchpad wieder eingeschaltet.",
      findings: [
        { id: "pointer.touchpad_setting", layer: "local", ok: true, before_ok: false, summary: "Das Touchpad war in den Einstellungen aus · wieder eingeschaltet" },
        { id: "pointer.devices", layer: "local", ok: true, summary: "Ein Touchpad oder eine Maus ist vorhanden und eingeschaltet." },
        { id: "pointer.speed", layer: "local", ok: true, summary: "Die Zeigergeschwindigkeit liegt im normalen Bereich." },
      ],
      actions: [{ fix: "turn_on_touchpad", summary: "Ich habe das Touchpad in den Einstellungen eingeschaltet." }],
    },
    {
      category: "bluetooth", root_cause: "bluetooth.service_stopped",
      steps: ["Es wird geprüft, ob der Computer funktionierende Bluetooth-Hardware hat", "Es wird geprüft, ob der Bluetooth-Dienst läuft", "Bluetooth-Dienst wird gestartet (und wieder beim Systemstart aktiviert, falls er aus war)", "Es wird geprüft, ob Bluetooth eingeschaltet ist", "Es wird geprüft, ob der Bluetooth-Adapter eingeschaltet ist"],
      summary: "Ich habe den Bluetooth-Dienst wieder eingeschaltet.",
      findings: [
        { id: "bluetooth.service", layer: "local", ok: true, before_ok: false, summary: "Der Bluetooth-Dienst war aus · wieder eingeschaltet" },
        { id: "bluetooth.adapter", layer: "local", ok: true, summary: "Die Bluetooth-Hardware ist vorhanden." },
        { id: "bluetooth.radio", layer: "local", ok: true, summary: "Bluetooth ist eingeschaltet." },
        { id: "bluetooth.powered", layer: "local", ok: true, summary: "Der Bluetooth-Adapter ist eingeschaltet." },
      ],
      actions: [{ fix: "start_bluetooth_service", summary: "Ich habe den Bluetooth-Dienst gestartet." }],
    },
    {
      category: "camera", root_cause: "camera.driver_problem",
      flag: { root_cause: "camera.driver_problem", title: "Der Kameratreiber ist nicht geladen", summary: "Die Kamera ist angeschlossen, aber ihr Treiber ist nicht geladen, daher können Apps sie nicht nutzen.", maybe_deliberate: false },
      steps: ["Es wird geprüft, ob der Desktop Apps die Kamera erlaubt", "Es wird geprüft, ob der Computer die Kamera findet", "USB-Kameratreiber (uvcvideo) wird für eine Kamera ohne Treiber geladen", "Es wird geprüft, ob Ihr Konto die Kamera verwenden darf", "Es wird geprüft, ob ein anderes Programm die Kamera belegt", "Es wird geprüft, ob Browser Videoanruf-Websites die Kamera erlauben"],
      summary: "Ich habe den Kameratreiber geladen.",
      findings: [
        { id: "camera.device", layer: "local", ok: true, before_ok: false, summary: "Der Kameratreiber war nicht geladen · geladen" },
        { id: "camera.allowed", layer: "local", ok: true, summary: "Apps dürfen die Kamera verwenden." },
        { id: "camera.access", layer: "local", ok: true, summary: "Ihr Konto darf die Kamera verwenden." },
        { id: "camera.free", layer: "local", ok: true, summary: "Kein anderes Programm verwendet die Kamera." },
        { id: "camera.browser_camera", layer: "local", ok: true, summary: "Kein Browser blockiert die Kamera für Videoanruf-Websites." },
      ],
      actions: [{ fix: "load_camera_driver", summary: "Ich habe den Treiber für Kamera geladen." }],
    },
  ],
  ru: [
    {
      category: "slow", root_cause: "slow.cpu_hog",
      steps: ["Проверка, достаточно ли свободного места на диске", "Проверка, достаточно ли свободной памяти", "Проверка, не перегружает ли какая-нибудь программа процессор", "Перевод программы, перегружающей процессор, в фоновый режим (более низкий приоритет)", "Проверка параметров питания"],
      summary: "Загруженная программа переведена в фоновый режим, компьютер снова быстро откликается.",
      findings: [
        { id: "slow.cpu", layer: "local", ok: true, before_ok: false, summary: "Одна программа загружала компьютер · переведена в фоновый режим" },
        { id: "slow.disk", layer: "local", ok: true, summary: "Свободного места на диске достаточно." },
        { id: "slow.memory", layer: "local", ok: true, summary: "Свободной памяти достаточно." },
        { id: "slow.power", layer: "local", ok: true, summary: "Параметры питания позволяют работать на полной скорости." },
      ],
      actions: [{ fix: "lower_priority", summary: "Программа «Firefox» занимала весь процессор; теперь она работает в фоне, и компьютер снова работает быстро. Если она вам не нужна, закройте её." }],
    },
    {
      category: "pointer", root_cause: "pointer.touchpad_off",
      steps: ["Проверка, включён ли тачпад в настройках", "Включение тачпада в настройках (от имени вошедшего пользователя)", "Проверка, найдены и включены ли тачпад или мышь", "Проверка скорости указателя"],
      summary: "Тачпад снова включён.",
      findings: [
        { id: "pointer.touchpad_setting", layer: "local", ok: true, before_ok: false, summary: "Тачпад был выключен в настройках · снова включён" },
        { id: "pointer.devices", layer: "local", ok: true, summary: "Тачпад или мышь найдены и включены." },
        { id: "pointer.speed", layer: "local", ok: true, summary: "Скорость указателя в норме." },
      ],
      actions: [{ fix: "turn_on_touchpad", summary: "Тачпад включён в настройках." }],
    },
    {
      category: "bluetooth", root_cause: "bluetooth.service_stopped",
      steps: ["Проверка, есть ли у компьютера рабочее оборудование Bluetooth", "Проверка, работает ли служба Bluetooth", "Запуск службы Bluetooth (и возврат её автозапуска, если он был выключен)", "Проверка, включён ли Bluetooth", "Проверка, включён ли адаптер Bluetooth"],
      summary: "Служба Bluetooth снова включена.",
      findings: [
        { id: "bluetooth.service", layer: "local", ok: true, before_ok: false, summary: "Служба Bluetooth была выключена · снова включена" },
        { id: "bluetooth.adapter", layer: "local", ok: true, summary: "Оборудование Bluetooth есть." },
        { id: "bluetooth.radio", layer: "local", ok: true, summary: "Bluetooth включён." },
        { id: "bluetooth.powered", layer: "local", ok: true, summary: "Адаптер Bluetooth включён." },
      ],
      actions: [{ fix: "start_bluetooth_service", summary: "Служба Bluetooth запущена." }],
    },
    {
      category: "camera", root_cause: "camera.driver_problem",
      flag: { root_cause: "camera.driver_problem", title: "Драйвер камеры не загружен", summary: "Камера подключена, но её драйвер не загружен, поэтому приложения не могут ею пользоваться.", maybe_deliberate: false },
      steps: ["Проверка, разрешает ли среда рабочего стола приложениям использовать камеру", "Проверка, видит ли компьютер камеру", "Загрузка драйвера USB-камеры (uvcvideo) для камеры без драйвера", "Проверка, может ли ваша учётная запись использовать камеру", "Проверка, не занята ли камера другой программой", "Проверка, разрешают ли браузеры сайтам видеозвонков использовать камеру"],
      summary: "Драйвер камеры загружен.",
      findings: [
        { id: "camera.device", layer: "local", ok: true, before_ok: false, summary: "Драйвер камеры не был загружен · загружен" },
        { id: "camera.allowed", layer: "local", ok: true, summary: "Приложениям разрешено использовать камеру." },
        { id: "camera.access", layer: "local", ok: true, summary: "Ваша учётная запись может использовать камеру." },
        { id: "camera.free", layer: "local", ok: true, summary: "Никакая другая программа не использует камеру." },
        { id: "camera.browser_camera", layer: "local", ok: true, summary: "Ни один браузер не блокирует камеру для сайтов видеозвонков." },
      ],
      actions: [{ fix: "load_camera_driver", summary: "Загружен драйвер: камера." }],
    },
  ],
};

/** Per OS and language, in this order: slow, the OS's fourth and fifth row (Windows and Linux: pointer, bluetooth;
 *  macOS: printer, pointer), then the problem the service noticed by itself (it carries `flag`). */
export const demoMore = { windows: windowsMore, macos: macosMore, linux: linuxMore };
