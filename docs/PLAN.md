# Senso — gestore DualSense nativo per Windows

Nome provvisorio. Obiettivo: un solo programma, leggero e con l'aspetto di Windows 11, che gestisce un DualSense via USB e Bluetooth:

- zone morte e curve delle levette e dei trigger;
- trigger adattivi, barra luminosa, LED giocatore e vibrazione gestiti dal gioco, come se il controller fosse collegato direttamente;
- nessuna emulazione Xbox o DS4, almeno per ora (dalla fase 7 un DualShock 4 vero è supportato come tale).

Il lavoro procede per fasi. Alla fine di ognuna si fa commit e push, poi ci si ferma per la revisione.

## 1. Il vincolo che decide l'architettura

I giochi con supporto nativo (Sony PC SDK, SDL, Unreal, Unity, motori proprietari) aprono il DualSense **direttamente via HID**. Leggono gli input report e scrivono gli output report: trigger, barra luminosa, motori. Ne segue che:

1. **Senza modifiche all'input**, trigger adattivi e barra luminosa funzionano già da soli. Non serve nessun programma. Il programma deve solo non intromettersi, per esempio non scrivendo output report in concorrenza con il gioco.
2. **Con le zone morte**, il gioco deve leggere un input *modificato*. Su Windows le strade sono solo due:

| Strada | Come | Pro | Contro |
|---|---|---|---|
| **A. DualSense virtuale** (scelta) | Il nostro processo emula un DualSense *cablato* tramite un server USB/IP locale. usbip-win2 lo monta come vero dispositivo USB 054C:0CE6. HidHide nasconde il pad fisico ai giochi | Driver già firmati Microsoft e già installati qui (usbip-win2 0.9.8.1, HidHide 1.5.230). Niente test-signing. Stessa tecnica di DSZ, DSMaster, ds5-bt-haptics e dualsense-bluetooth-as-usb | Un salto in più (latenza misurata da DSZ: sotto 1 ms). Serve tradurre gli output report USB→BT. Possibili problemi con gli anti-cheat kernel |
| B. Driver filtro HID nostro | Filtro KMDF sopra la collection HID: modifica i report in lettura | Nessun dispositivo virtuale, nessun HidHide | Va firmato: servono test-signing (Vanguard e FACEIT non partono) o la firma EV + attestation Microsoft. Un bug causa una BSOD. Manca il WDK |

**Decisione: strada A**, con due modalità per gioco:

- **Passthrough**: nessun pad virtuale, HidHide spento. Il gioco parla col controller vero. Niente zone morte, rischio anti-cheat zero. Predefinita per i giochi con anti-cheat kernel.
- **Virtuale**: pad virtuale con l'input elaborato. Il gioco vede un DualSense USB e ne gestisce trigger e luce. Noi inoltriamo gli output report al controller fisico.

## 2. Requisiti sul PC

- usbip-win2 **0.9.8.1** (oppure 0.9.7.7 o 0.9.8.0; **mai 0.9.7.8**) e HidHide 1.5.x. Sono driver firmati e non serve il test-signing.
- Nessun altro gestore DualSense attivo: DS4Windows, DSX, DSZ, DualSenseX.
- Sviluppo: Rust stable (MSVC), .NET 10 SDK, VS Build Tools 2022 con il Windows SDK 10.0.26100. Il WDK non serve.

## 3. Stack

**Motore in Rust + interfaccia WinUI 3 in C# (.NET 10).**

- **Motore `senso-core`, in Rust.** Il percorso critico (lettura HID, elaborazione, server USB/IP, inoltro output) non deve avere GC né allocazioni nel ciclo. Usa `windows-rs` per Win32: HID, SetupAPI e CfgMgr32, overlapped I/O, MMCSS. Gira come processo di sessione utente in tray, non come servizio. HidHide e usbip lavorano bene dalla sessione utente, e il motore deve vedere i processi in gioco.
- **App `Senso`, in WinUI 3 / Windows App SDK.** È l'unico modo per avere davvero l'aspetto di Windows 11: Mica, controlli Fluent, tema chiaro/scuro e colore d'accento di sistema, impostazioni in stile pannello di Windows. Le UI Rust (egui, GPUI) non sembrano native.
- **IPC.** Named pipe `\\.\pipe\senso` con messaggi binari compatti (stato, profili, eventi). L'app si apre solo per le impostazioni; il motore resta in tray.
- **Alternativa più semplice.** Tutto in .NET 10, con motore NativeAOT. Una sola toolchain, ma il ciclo a ~1 kHz va scritto con attenzione: `Span`, buffer preallocati, `GC.TryStartNoGCRegion` non serve se non si alloca.

## 4. Protocollo (riferimenti: Linux `hid-playstation.c`, SensePost, gist Nielk1)

- **Input USB** `0x01`, 64 byte. **Input BT** `0x31`, 78 byte, con 1 byte di header in più e CRC32 finale. All'accoppiamento il BT manda prima un `0x01` ridotto. Si passa al `0x31` completo leggendo il feature report `0x05` (calibrazione).
- **Output USB** `0x02`, 48 byte. **Output BT** `0x31`, 78 byte: `[0x31][seq<<4][0x10 tag][47 byte comuni][...][CRC32 LE]`. CRC32 standard (init 0xFFFFFFFF, xor finale) calcolato su `0xA2` + report. Seed per tipo di report: input `0xA1`, output `0xA2`, feature `0xA3`.
- **Parte comune dell'output**:
  - flag di validità (motori, trigger destro 0x04, trigger sinistro 0x08, luce, LED);
  - motori;
  - effetto trigger destro (modo + 10 parametri);
  - effetto trigger sinistro;
  - LED microfono;
  - LED giocatore;
  - RGB della barra luminosa.
  Traduzione USB→BT: copiare il blocco comune, mettere l'header BT, ricalcolare il CRC.
- **Feature report da emulare sul pad virtuale**: `0x05` (calibrazione, presa dal fisico), `0x09` (MAC; usare un MAC "locally administered", altrimenti Steam dà errore 1167), `0x20` (firmware).
- **HD haptics**: sul pad USB sono audio, endpoint isocrono a 4 canali / 48 kHz, canali 3-4. Su BT diventano report `0x32` con PCM a 3 kHz, oppure `0x36`/`0x39` con l'altoparlante in Opus. È la fase più costosa, quindi è opzionale (fase 6).

## 5. Fasi

Ogni fase finisce con qualcosa di usabile e verificato sul DualSense reale.

### Fase 0 — Ambiente ✅
- Toolchain: Rust stable (MSVC) e .NET 10 SDK. Windows App SDK 2.7 via NuGet, senza workload.
- Workspace: `senso-proto` (lib, puro), `senso-core` (bin), `senso-cli` (diagnostica), `app/Senso` (WinUI 3, unpackaged, Mica).
- CI GitHub Actions: fmt, clippy e test in Rust, più la build dell'app.

### Fase 1 — `senso-proto` + diagnostica ✅
- `senso-proto` (`no_std`): input USB/BT (ridotto e completo) con verifica CRC, output con flag, effetti trigger (off, feedback, weapon, vibration, raw), traduzione USB `0x02` → BT `0x31`, feature `0x05`/`0x09`/`0x20`.
- `senso-hid`: enumerazione via CfgMgr32, apertura condivisa, overlapped I/O con timeout, feature report.
- CLI `sensoctl`: `list`, `info`, `dump`, `light`, `trigger`, `rumble`, `reset`. Si chiamava `senso`, ma su Windows `senso.exe` e `Senso.exe` sono lo stesso file.
- Verificato su un DualSense reale via Bluetooth:
  - circa 720 report/s, zero errori CRC;
  - barra luminosa, LED giocatore, trigger (feedback e weapon) e vibrazione rispondono;
  - offset dei trigger confermati: byte USB 11 (destro) e 22 (sinistro).
- Da verificare via USB quando servirà (lunghezza dell'output report USB).
- Nota: se HidHide ha residui di altri programmi, il controller risulta "Accesso negato" e `sensoctl list` non lo trova. Va controllato con `HidHideCLI --dev-list`.

### Fase 2 — Motore in passthrough ✅
- Rilevamento con `CM_Register_Notification` sulla classe HID. Le raffiche di notifiche sono raggruppate in un unico rescan dopo 300 ms. Un lettore che fallisce subito riparte dopo 2 s.
- Un thread di lettura per controller, con priorità MMCSS "Games", overlapped I/O e niente allocazioni nel ciclo. Su Bluetooth, se arrivano report ridotti o c'è silenzio, chiede di nuovo i report completi.
- **Il motore non scrive mai al controller in questa modalità.**
- Tray:
  - icona disegnata con il glifo "Game" di Segoe Fluent Icons, bianca o nera secondo il tema della taskbar, attenuata se non c'è nessun controller;
  - tooltip e menu con modello, collegamento e batteria; menu scuro nativo; voci "Apri Senso" ed "Esci";
  - l'icona torna da sola se Explorer si riavvia.
- Una sola istanza per sessione, log in `%LOCALAPPDATA%\Senso\logs\core.log`, `--console` per la diagnostica.
- Verificato:
  - Bluetooth: 600-750 report/s;
  - riconnessione dopo un riavvio del dispositivo HID in circa 0,45 s;
  - build release: 0,36% di un core, 2,7 MB di memoria privata, eseguibile da 208 KB.

### Fase 3 — Pad virtuale (nucleo del progetto) ✅
- Server USB/IP 1.1.1 in-process su `127.0.0.1`, porta scelta dal sistema: `OP_REQ_DEVLIST`, `OP_REQ_IMPORT`, `CMD_SUBMIT`/`RET_SUBMIT`, `CMD_UNLINK`. Prima versione **solo HID**, senza interfacce audio: il pad è un dispositivo USB a interfaccia singola.
- Descrittori:
  - report descriptor HID del DualSense cablato (273 byte), verificato byte per byte contro il dump pubblico di dogtopus;
  - device e HID descriptor dal `lsusb -v` di un controller reale;
  - differenze volute: endpoint interrupt a 1 ms invece di 4 ms (il BT arriva a ~700 report/s) e una stringa seriale `SENSOVn`, che permette al motore di riconoscere i propri pad virtuali.
- Attach con l'IOCTL `PLUGIN_HARDWARE_ONCE` di usbip-win2, ricezione "low latency". Il layout della richiesta dipende dalla release (0.9.8.1: 1124 byte, verificato sugli header ufficiali) e si sceglie dalla versione di `usbip.exe`, perché il driver non ha risorsa versione. Fallback: `usbip.exe attach --once`. La 0.9.7.8 viene rifiutata.
- Client HidHide via `\\.\HidHide` + `DeviceIoControl`:
  1. il nostro exe va in whitelist;
  2. la collection HID fisica e il suo nodo padre (BTHENUM o USB) vanno in blacklist;
  3. HidHide viene attivato, se non lo era già.
  Ogni modifica è scritta prima nel **journal** (`%LOCALAPPDATA%\Senso\hidhide.journal`, con `fsync`). Si annota solo ciò che non c'era già, quindi il ripristino rimette HidHide esattamente com'era.
- Il ripristino avviene spegnendo la modalità, uscendo e a ogni avvio del motore. Verificato con un crash simulato (`taskkill /F`): il controller resta nascosto e il pad virtuale sparisce, poi al riavvio il journal annulla le 3 modifiche.
- Pipeline input: report fisico → report USB `0x01` virtuale. Su BT si copia il corpo comune di 63 byte, con contatore e timestamp del controller. Un report in arrivo completa subito un URB interrupt-IN in attesa. L'elaborazione arriverà nella fase 4.
- Feature report sul pad virtuale, presi dal fisico:
  - `0x05` calibrazione;
  - `0x09` MAC con il bit "locally administered";
  - `0x20` firmware, con la versione di update portata ad almeno 2.24, altrimenti SDL dimezza la vibrazione.
  Su BT il CRC finale viene azzerato.
- Pipeline output: il gioco scrive `0x02` (interrupt OUT o SET_REPORT) → coda → thread di scrittura con un secondo handle, così una scrittura BT lenta non ferma l'input. Su BT diventa `0x31` + CRC, imbottito a 547 byte (la lunghezza di output della collection BT). I report identici consecutivi vengono scartati e la coda ha un limite di 32.
- Tray: voce "DualSense virtuale" con spunta, ricordata in `%LOCALAPPDATA%\Senso\core.ini`. Se usbip-win2 o HidHide mancano, la voce è grigia e dice il perché. Il tooltip mostra "· virtuale" quando il pad è collegato.
- Verificato su DualSense via Bluetooth:
  - le app non in whitelist vedono solo `USB\VID_054C&PID_0CE6\SENSOV1`;
  - input sul pad virtuale a 670-720 report/s;
  - feature corrette (calibrazione, MAC locale, firmware 6.48);
  - barra luminosa, LED giocatore e trigger "weapon" scritti sul virtuale arrivano al controller via BT;
  - attivazione e disattivazione a caldo: pad pronto in circa 20 ms, rimozione immediata.
  - un gioco con supporto DualSense nativo vede il controller; comandi, trigger adattivi e luce funzionano via BT (verificato dall'utente).

### Fase 4 — Zone morte e curve ✅
- Crate `senso-shape`, separato dal protocollo perché usa la matematica in virgola mobile di `std`. Lo usano il motore e `sensoctl`.
- Levette, in quest'ordine:
  1. valori 0-255 portati a -1..1, con l'inversione degli assi scelti;
  2. zona morta interna ed esterna. La interna può essere `radial` (zero nel cerchio, poi distanza grezza), `axial` (asse per asse, riscalata) o `scaled` (radiale riscalata, senza salto al bordo). La esterna fa valere come leva a fondo l'ultimo tratto;
  3. curva di risposta sulla distanza dal centro: lineare, esponenziale (`x^e`, e in 0.2-5) o fino a 16 punti con interpolazione lineare. La direzione non cambia, quindi le diagonali restano diagonali;
  4. anti-deadzone: la distanza minima in uscita appena la levetta esce dalla zona morta.
  Oltre la leva a fondo (gli angoli della guida) la distanza resta quella grezza, così gli angoli arrivano ancora agli angoli.
- Trigger: inizio e fine corsa più curva, precalcolati in una tabella da 256 valori. I bit digitali L2/R2 seguono la corsa elaborata. L'effetto adattivo resta del gioco.
- Una levetta o un trigger lasciato ai valori di default passa invariato, byte per byte.
- Impostazioni in `core.ini`, accanto a `virtual`:
  - chiavi `left.*`, `right.*`, `l2.*`, `r2.*`; frazioni scritte come `0.1` o `10%`;
  - un valore non valido resta al default e finisce nel log;
  - salvare `virtual` dalla tray riscrive solo quella riga.
- Ricarica a caldo: la tray controlla la data di modifica del file ogni secondo e pubblica un nuovo `Shaper`. I thread di lettura confrontano un contatore atomico a ogni report e prendono il lock solo quando cambia.
- `sensoctl shape` mostra, cambia (`set`) e toglie (`unset`) le chiavi, e rifiuta i valori che il motore ignorerebbe. `sensoctl preview` mostra i valori grezzi ed elaborati dal vivo, con le impostazioni rilette ogni secondo.
- L'anteprima grafica con il cerchio della levetta passa alla fase 5. Serve l'app WinUI 3 e un canale con il motore, perché con il pad virtuale attivo solo il motore vede i valori grezzi.
- Verificato via Bluetooth: con `left.deadzone=scaled` e `left.inner=45%` il drift a riposo della levetta sinistra (150,130) arriva al gioco come 128,128 entro un secondo dalla modifica, senza riavviare il motore.

### Fase 5 — Profili per gioco e app WinUI 3 ✅
- **Profili.** Il Predefinito è `core.ini` (`virtual`, zone morte, `light`, `player`). Un profilo di gioco è `profiles\NOME.ini` con `exe`, `mode`, `anticheat` e qualsiasi chiave del Predefinito; quelle mancanti vengono ereditate. Il testo effettivo è il Predefinito seguito dal profilo, e l'ultima riga vince.
- **Watcher dei processi.** Polling ogni secondo con `CreateToolhelp32Snapshot` invece di ETW: il provider `Microsoft-Windows-Kernel-Process` in tempo reale richiede l'elevazione, e il motore gira senza. L'ora di avvio (`GetProcessTimes`) si legge solo per i processi che compaiono in un profilo. Se più giochi sono aperti, vince quello avviato per ultimo.
- **Anti-cheat.** Una lista di processi che esistono solo mentre gira un gioco protetto: i servizi di Easy Anti-Cheat, BattlEye, EA Javelin, nProtect e FACEIT, e per Vanguard il gioco stesso, perché `vgc` resta sempre attivo. Con uno di questi aperto il motore passa in passthrough, salvo `anticheat = ignore` nel profilo.
- **Applicazione.** Quando il profilo effettivo cambia, il motore cambia modalità (HidHide e pad virtuale), pubblica il nuovo `Shaper` ai thread di lettura e manda la luce al pad virtuale. La luce parte una volta per pad e per valore, così non copre di continuo quella del gioco.
- **Overlay.** Una finestra Win32 nostra, `WS_EX_NOACTIVATE`, in basso a destra sopra la barra delle applicazioni, con angoli arrotondati DWM e i colori dei flyout di Windows 11. Mostra cambio profilo, anti-cheat, controller collegato e batteria sotto il 15%, per 4 secondi. Non dipende dalle notifiche di Windows.
- **IPC.** Named pipe `\\.\pipe\senso`, solo dal motore all'app, a righe JSON: `status` (controller, profilo, modalità, anti-cheat) ad ogni cambio e almeno ogni secondo, `live` (levette e trigger grezzi ed elaborati) fino a 60 volte al secondo quando cambiano. Le impostazioni vanno nell'altro verso tramite i file, che il motore rilegge entro un secondo: una sola fonte di verità, modificabile anche a mano.
- **App WinUI 3**, pagine:
  - Dispositivo: profilo attivo, modalità predefinita, avviso anti-cheat, controller con batteria e frequenza;
  - Levette: per ogni levetta zona morta, curva e inversione, con il cerchio dal vivo (posizione grezza e quella che arriva al gioco, anelli delle zone morte);
  - Trigger: corsa e curva, con barre dal vivo;
  - Luce: colore della barra e LED giocatore;
  - Profili: crea, rinomina, elimina; eseguibili scelti da un processo aperto o da file; modalità; eccezione anti-cheat;
  - Impostazioni: avvio con Windows tramite un'attività `ONLOGON` dell'Utilità di pianificazione (non richiede l'elevazione), tema, cartella dei file.
  Le pagine di modifica scelgono il profilo da modificare. In un profilo di gioco un valore "nessuna modifica" viene scritto esplicito, altrimenti erediterebbe quello del Predefinito.
- Verificato via Bluetooth:
  - un profilo di prova su `ping.exe` si attiva entro 2 secondi dall'avvio del processo (passthrough e zona morta 30%) e torna al Predefinito alla chiusura, con l'overlay;
  - dall'app, zona morta "radiale scalata" al 20% sulla levetta sinistra: il file cambia, il motore la applica entro un secondo e l'anteprima mostra 148,129 grezzo → 128,128 al gioco;
  - tutte le pagine si aprono senza errori.

### Fase 6 (opzionale) — Haptics, altoparlante e microfono via BT ✅
- **Pad virtuale composito.** La configurazione USB è quella del DualSense cablato, byte per byte (227 byte, dal dump `config.bin` di dualsense-bluetooth-as-usb): interfaccia 0 controllo audio UAC 1.0, 1 altoparlante (iso OUT `0x01`, 4 canali, 16 bit, 48 kHz, 392 byte), 2 microfono (iso IN `0x82`, 2 canali), 3 HID. Unica differenza: `bInterval` HID 4 invece di 6, come nella fase 3. Seriale `SENSOVAn`, diversa da quella del layout solo HID (`SENSOVn`, con `audio = 0`), così Windows non confonde i driver già installati.
- **USB/IP isocrono.** Si leggono i descrittori dei pacchetti che seguono il payload OUT. `RET_SUBMIT` riporta `start_frame`, il numero di pacchetti e un descrittore per pacchetto; per l'IN il payload è compatto, senza buchi. Un host controller muove un pacchetto per millisecondo, e il driver audio di Windows tiene il tempo su quello: un thread completa ogni URB isocrono solo quando i suoi pacchetti sarebbero partiti. I campioni invece vanno avanti subito. Il microfono risponde con silenzio.
- **Richieste UAC.** `SET_INTERFACE` sulle alternate 0/1 (apre e chiude lo stream), mute e volume delle unità 2 e 5 (letti e restituiti, ma senza effetto: la vibrazione non deve seguire il volume), frequenza dell'endpoint fissa a 48 kHz.
- **Haptics BT.** Canali 3-4 → media su 16 campioni (filtro a scatola, primo zero a 3 kHz) → int8 a 3 kHz → report `0x32` da 142 byte, un frame di 32 campioni stereo ogni 10,7 ms, da un thread con un handle suo e MMCSS. Il contatore di sequenza è condiviso con i `0x31`. Buffer anti-jitter: parte con 2 frame, oltre 6 scarta i più vecchi.
- **Due comportamenti del controller, verificati con `sensoctl haptics`:**
  - dopo qualche secondo senza `0x32` il controller chiude il percorso haptics, e serve di nuovo il blocco di controllo audio (`0x11`) prima dei frame;
  - se il flusso si ferma e riparte, il controller resta fermo anche col blocco di controllo. Quindi il silenzio che Windows manda a speaker aperto viene inoltrato come ogni altro frame, e i report si fermano solo quando si ferma l'audio.
- `thread::sleep` di Rust su Windows usa già un timer ad alta risoluzione, quindi non serve un timer proprio.
- Al primo collegamento Windows può scegliere il pad come uscita audio predefinita, come per un DualSense cablato vero.
- Verificato via Bluetooth: un tono di prova sui canali 3-4 del pad virtuale (150 Hz a sinistra e poi a destra, 60 Hz e 300 Hz su entrambi) arriva al controller con i lati giusti.
- **Altoparlante BT.** Canali 1-2 a blocchi di 512 frame (la durata di un frame haptics, 10,7 ms) → resample lineare a 480 → Opus 10 ms, solo CELT (`RestrictedLowDelay`), CBR 160 kbit/s = 200 byte, complessità 0. Encoder `opus-pure`: Rust puro, senza C né dipendenze. Ogni frame haptics parte con un frame Opus nel report `0x36` da 398 byte (blocco `0x13` altoparlante, `0x16` cuffie); senza Opus pronto parte il solito `0x32`. Coda di 4 frame al massimo; dopo che si svuota riparte con 2.
- **Volume e mute.** All'avvio `0x31` con controllo audio e noise cancelling (`0x08`), altrimenti il controller attenua l'altoparlante. Volume e mute dell'unità 2 arrivano dal pad virtuale e vanno al controller in `0x31` come 100 + dB, tra 0 e 100. Senza suono da mezzo secondo altoparlante e cuffie vengono mutati, perché l'amplificatore aperto fruscia. Nel silenzio non si codifica nulla.
- Verificato via Bluetooth: un La a 440 Hz e una scala sui canali 1-2 del pad virtuale si sentono dall'altoparlante del controller.
- **Microfono BT.** Quando Windows apre l'interfaccia del microfono, il blocco di controllo `0x11` riparte con il bit 0 acceso, e lo tiene in ogni `0x32`/`0x36`. Il controller allora manda report d'ingresso `0x31` con il bit 1 del byte dopo l'ID acceso e un frame Opus mono da 71 byte dall'offset 3, al posto dello stato. Il lettore li separa, `opus-pure` li decodifica a 48 kHz e una coda mono (parte a 50 ms, oltre ~128 ms torna a 50) riempie l'endpoint `0x82` in stereo, con volume e mute dell'unità 5 applicati in digitale.
- **Tasto mute.** Una pressione muta o riattiva il microfono, come su console. Il LED si accende se il microfono è mutato dal tasto o da Windows.
- Verificato via Bluetooth: voce registrata dal microfono del pad virtuale e riascoltata chiara; LED del mute che si accende e si spegne col tasto.
- **Non fatto:** l'uscita cuffie, che oggi va sempre al blocco altoparlante (nessuna cuffia per provarla); il report doppio `0x39` non serve.

### Fase 7 — DualShock 4 ✅
- **Stessa architettura.** Un DualShock 4 (CUH-ZCT1 `05C4`, CUH-ZCT2 `09CC`, adattatore USB `0BA0`) riceve un DualShock 4 cablato virtuale, solo HID: `054C:05C4`, descrittore HID da 467 byte (quello pubblicato in ViGEmBus), endpoint come il DualSense, seriale `SENSOVDn`. Zone morte, curve, corsa dei trigger, profili e luce del profilo valgono come per il DualSense.
- **Input.** USB `0x01` passa com'è. Bluetooth parte col report ridotto `0x01` e passa a `0x11` (78 byte, CRC seme `0xA1`) dopo la lettura della feature `0x05`; il corpo è quello USB spostato di due byte. Lo shaping riceve gli offset del modello (`Model::axes`): sul DS4 i trigger sono ai byte 8-9 e i tasti L2/R2 al byte 6.
- **Output.** Il gioco scrive `0x05` (32 byte); via Bluetooth diventa `0x11` con controllo `0xC0`, gli stessi campi due byte più avanti e CRC seme `0xA2`.
- **Feature.** Calibrazione `0x02` (via BT si legge `0x05`, con i range del giroscopio in ordine diverso: tre "più" e poi tre "meno" invece delle coppie), pairing `0x12` (via BT `0x09`, stessi campi; l'indirizzo riceve il bit "locale") e firmware `0xA3`.
- **Batteria.** Nibble basso del byte 30: 0-10, e 11 = carica completa col cavo.
- Verificato via Bluetooth con un CUH-ZCT2: pad virtuale riconosciuto da Windows come controller di gioco, feature e input corretti, vibrazione e barra luminosa dal pad virtuale al controller, giochi funzionanti, livello batteria corretto.
- **Non fatto:** l'audio del DualShock 4 (jack cuffie; via Bluetooth richiede SBC), da fare più avanti. `sensoctl` resta solo per il DualSense.

## 6. Rischi noti

- **Anti-cheat**: con usbip-win2 + HidHide, per FACEIT, Vanguard e Ricochet DSMaster consiglia il passthrough. Gestito con la modalità per profilo.
- **usbip-win2 0.9.7.8** corrompe la memoria (segnalato dall'autore, citato da DSZ). Accettare solo 0.9.7.7, 0.9.8.0 o 0.9.8.1 e controllare la versione.
- **Steam Input** va spento per i giochi che usano il pad virtuale, altrimenti Steam prende il controller.
- **Crash con HidHide attivo**: il controller sparisce per tutti. Il journal di ripristino è obbligatorio fin dalla fase 3.
- **Game Bar e aggiornamenti Windows di ottobre 2026**: secondo DSZ, la Game Bar non legge più i DualSense silenziosi. DSZ ovvia richiedendo un input report ogni circa 4 ms dopo 40 ms di silenzio. Da verificare.
- Alcuni giochi abilitano gli effetti DualSense **solo via USB**. Il pad virtuale, che è "USB", può sbloccarli anche via BT, con trigger e luce ma senza HD haptics finché non c'è la fase 6.

## 7. Fonti

- Linux `hid-playstation.c`: https://raw.githubusercontent.com/torvalds/linux/master/drivers/hid/hid-playstation.c
- SensePost, DualSense reverse engineering: https://sensepost.com/blog/2020/dualsense-reverse-engineering/
- Trigger effect gist (Nielk1): https://gist.github.com/Nielk1/6d54cc2c00d2201ccb8c2720ad7538db
- DSZ (Rust, usbip-win2 + HidHide, zone morte): https://github.com/MaximumFreak/dsz
- DSMaster (Rust, passthrough per anti-cheat): https://github.com/tassak-dozu/DSMaster
- ds5-bt-haptics (C#, haptics BT 0x32): https://github.com/yyusvf/ds5-bt-haptics
- dualsense-bluetooth-as-usb (Python, descrittori USB): https://github.com/arpan2711/dualsense-bluetooth-as-usb
- usbip-win2: https://github.com/vadimgrn/usbip-win2
- HidHide API: https://docs.nefarius.at/projects/HidHide/API-Documentation/
- Microsoft VHF (alternativa scartata): https://learn.microsoft.com/en-us/windows-hardware/drivers/hid/virtual-hid-framework--vhf-
