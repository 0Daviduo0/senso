# Senso

Gestore nativo per Windows dei controller **DualSense** (PS5) e **DualShock 4** (PS4), via USB e Bluetooth.

> Stato: **fase 7** completata (supporto DualShock 4). Il motore gira in tray e segue i controller che si collegano e scollegano. In modalità **controller virtuale** presenta ai giochi un controller cablato dello stesso modello, DualSense o DualShock 4, nasconde quello vero con HidHide e inoltra input e output (trigger, luce, motori) anche via Bluetooth. Sul pad virtuale applica zone morte, curve e corsa dei trigger, configurabili a caldo. I profili per gioco cambiano modalità e impostazioni da soli quando parte il gioco, e l'app WinUI 3 mostra tutto con un'anteprima dal vivo. Con un DualSense Bluetooth vibrazione HD, altoparlante e microfono funzionano come su USB. Senso tiene l'uscita audio predefinita di Windows su quella scelta dall'utente. In passthrough non scrive mai al controller. Il piano completo è in [docs/PLAN.md](docs/PLAN.md).

## Obiettivi

- Zone morte e curve di risposta per levette e trigger.
- Trigger adattivi, barra luminosa, LED e vibrazione restano gestiti dal gioco, come con il controller collegato direttamente.
- USB e Bluetooth.
- Leggero e con l'aspetto di Windows 11.
- Nessuna emulazione Xbox, per ora. Un DualShock 4 resta un DualShock 4, un DualSense resta un DualSense.

## Come funziona

I giochi con supporto nativo leggono il controller direttamente via HID. Per applicare una zona morta, Senso presenta ai giochi un controller cablato virtuale:

- un server USB/IP locale montato da [usbip-win2](https://github.com/vadimgrn/usbip-win2);
- il controller fisico nascosto con [HidHide](https://github.com/nefarius/HidHide).

Gli output report del gioco (trigger, luce, motori; sul DualShock 4 luce e motori) vengono inoltrati al controller fisico. Se il controller è in Bluetooth, vengono prima tradotti nel formato BT, con il CRC.

Per i giochi con anti-cheat kernel c'è la modalità **passthrough**: nessun dispositivo virtuale, e il gioco usa il controller vero.

## Struttura

| Percorso | Cosa contiene |
|---|---|
| `crates/senso-proto` | Protocollo DualSense e DualShock 4: report, CRC, effetti dei trigger. Niente I/O |
| `crates/senso-hid` | Accesso HID Win32: enumerazione, lettura, scrittura, feature report |
| `crates/senso-shape` | Zone morte, curve, inversione assi e corsa dei trigger, con la loro configurazione |
| `crates/senso-core` | Motore in tray: rilevamento dei controller, lettura ad alta priorità, pad virtuale USB/IP, HidHide, inoltro degli output, profili, overlay, pipe per l'app |
| `crates/senso-cli` | Strumento diagnostico `sensoctl` |
| `app/Senso` | App WinUI 3 (.NET 10, Windows App SDK): dispositivo, levette, trigger, luce, profili, impostazioni |
| `docs/PLAN.md` | Piano e decisioni |

## Compilare

Requisiti: Rust stable (MSVC), .NET 10 SDK, Visual Studio Build Tools 2022 con il Windows SDK.

```powershell
cargo build --release
dotnet build app/Senso -c Release
```

## Motore

```powershell
cargo run --release -p senso-core              # in tray
cargo run --release -p senso-core -- --console # con log nel terminale
```

Il log sta in `%LOCALAPPDATA%\Senso\logs\core.log`. Dal menu della tray: profilo attivo, "DualSense virtuale" (modalità predefinita), "Apri Senso" ed "Esci".

I messaggi del motore (cambio profilo, anti-cheat, controller collegato, scollegato o spento, batteria scarica, carica completata, segnale Bluetooth debole, controller virtuale non riuscito) compaiono in un overlay proprio in basso a destra, perché le notifiche di Windows possono essere disattivate. Tenendo premuto il tasto PS di un controller Bluetooth, dopo 5 secondi l'overlay mostra il conto alla rovescia dello spegnimento.

### DualSense virtuale

Richiede [usbip-win2](https://github.com/vadimgrn/usbip-win2) 0.9.8.1, 0.9.8.0 o 0.9.7.7 (mai 0.9.7.8) e [HidHide](https://github.com/nefarius/HidHide) 1.5. Se mancano, la voce del menu è disattivata e dice perché.

- La scelta resta tra un avvio e l'altro (`%LOCALAPPDATA%\Senso\core.ini`).
- Ogni modifica a HidHide viene prima annotata in `%LOCALAPPDATA%\Senso\hidhide.journal`. Spegnendo la modalità, uscendo o riavviando il motore dopo un crash, il motore annulla esattamente quelle modifiche e il controller torna visibile.
- Per i giochi su Steam, Steam Input va disattivato, altrimenti Steam prende il controller.
- Il pad virtuale è il DualSense cablato completo: altoparlante a 4 canali, microfono e HID. I giochi mandano la vibrazione HD come audio sui canali 3-4; con un controller Bluetooth il motore la converte nei report `0x32`. L'audio dei canali 1-2 va all'altoparlante del controller, codificato in Opus nei report `0x36`, con il volume e il mute di Windows. Il microfono del controller arriva sul microfono del pad; il tasto mute lo muta e ne accende il LED, che segue anche il mute di Windows.
- Al primo collegamento Windows può scegliere "Speakers (Wireless Controller)" come uscita audio predefinita, come per un DualSense collegato via cavo. In quel caso va rimessa a mano quella di prima.
- Con `audio = 0` in `core.ini` il pad virtuale torna solo HID, senza dispositivo audio e senza vibrazione HD. Vale dal successivo collegamento del pad.

### Profili per gioco

Il profilo Predefinito è `core.ini`. Ogni gioco può avere un file in `%LOCALAPPDATA%\Senso\profiles\NOME.ini`; le chiavi che non imposta vengono dal Predefinito.

```ini
exe = eldenring.exe; start_protected_game.exe
mode = virtual              # virtual | passthrough; senza: come il Predefinito
anticheat = ignore          # resta nella modalità scelta anche con un anti-cheat kernel
light = #FF0078             # barra luminosa; none per lasciarla al gioco
player = 1                  # LED giocatore 1-5, off, none
left.inner = 12%            # qualsiasi chiave di zone morte e curve
```

Ogni secondo il motore guarda i processi aperti: vince il gioco avviato per ultimo, e senza giochi vale il Predefinito. Con un anti-cheat kernel noto (Easy Anti-Cheat, BattlEye, Vanguard, EA Javelin, nProtect, FACEIT) il motore passa in passthrough finché il gioco resta aperto, salvo `anticheat = ignore`.

L'app crea e modifica i profili; i file restano di testo e si possono anche scrivere a mano.

### Zone morte e curve

Valgono per il pad virtuale e stanno in `%LOCALAPPDATA%\Senso\core.ini`. Il motore rilegge il file ogni secondo, quindi le modifiche valgono subito, anche a gioco aperto. Una levetta o un trigger senza chiavi passa invariato, byte per byte.

```ini
left.deadzone = scaled      # off | radial | axial | scaled
left.inner = 8%             # raggio della zona morta interna, 0-90%
left.outer = 3%             # bordo che vale già come leva a fondo, 0-50%
left.anti = 0%              # anti-deadzone, 0-90%
left.curve = exp 1.5        # linear | exp E (0.2-5) | points x:y x:y ...
left.invert = none          # none | x | y | xy
r2.start = 5%               # corsa ignorata all'inizio
r2.end = 90%                # corsa che vale già come premuto a fondo
r2.curve = linear
```

Le chiavi delle levette sono `left.*` e `right.*`, quelle dei trigger `l2.*` e `r2.*`. Si possono scrivere a mano o con `sensoctl shape set`. Un valore non valido viene ignorato e segnalato nel log.

- Le curve agiscono sulla distanza dal centro, non sui singoli assi: le diagonali restano diagonali.
- I bit digitali L2/R2 seguono la corsa elaborata.
- L'effetto adattivo dei trigger resta del gioco.

## App

```powershell
dotnet build app/Senso -c Release
```

Si apre dal menu della tray ("Apri Senso") o con un clic sull'icona. Legge stato e valori dal vivo dal motore sulla pipe `\\.\pipe\senso` e scrive le impostazioni nei file in `%LOCALAPPDATA%\Senso`, che il motore rilegge entro un secondo. Dalle impostazioni si attiva l'avvio del motore con Windows (attività dell'Utilità di pianificazione) e si sceglie il tema.

## Strumento diagnostico

```powershell
cargo build --release -p senso-cli   # crea target\release\sensoctl.exe
sensoctl list      # controller trovati
sensoctl info      # firmware, MAC, batteria
sensoctl dump      # input in tempo reale
sensoctl light "#FF0078" --player 1
sensoctl trigger right feedback 0 8
sensoctl trigger left weapon 2 6 8
sensoctl reset
sensoctl haptics --hz 150               # vibrazione HD di prova via Bluetooth (0x32)
sensoctl shape                          # zone morte e curve attive
sensoctl shape set left.inner 10%       # cambia una chiave in core.ini
sensoctl shape unset all                # torna all'input grezzo
sensoctl preview                        # valori grezzi ed elaborati dal vivo
```

`preview` mostra i valori grezzi accanto a quelli elaborati solo con il pad virtuale spento. Con il pad virtuale acceso, `sensoctl` vede solo il pad virtuale, quindi mostra i valori già elaborati.

## Riferimenti

Il formato dei report è documentato a partire da fonti pubbliche: il driver Linux `hid-playstation`, il reverse engineering di SensePost, e progetti come DSZ, DSMaster e ds5-bt-haptics. Quelle fonti sono usate come documentazione, non come codice copiato.

## Licenza

MIT.
