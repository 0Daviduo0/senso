# Senso

Gestore nativo per Windows del controller **DualSense** (PS5), via USB e Bluetooth.

> Stato: **fase 2**. Il motore gira in tray in modalità passthrough: segue i controller che si collegano e scollegano e ne mostra lo stato senza mai scrivere al controller. Protocollo e strumento diagnostico `sensoctl` sono verificati su hardware reale. Pad virtuale e zone morte arrivano nelle fasi successive. Il piano completo è in [docs/PLAN.md](docs/PLAN.md).

## Obiettivi

- Zone morte e curve di risposta per levette e trigger.
- Trigger adattivi, barra luminosa, LED e vibrazione restano gestiti dal gioco, come con il controller collegato direttamente.
- USB e Bluetooth.
- Leggero e con l'aspetto di Windows 11.
- Nessuna emulazione Xbox o DS4, per ora.

## Come funziona

I giochi con supporto nativo leggono il DualSense direttamente via HID. Per applicare una zona morta, Senso presenta ai giochi un DualSense cablato virtuale:

- un server USB/IP locale montato da [usbip-win2](https://github.com/vadimgrn/usbip-win2);
- il controller fisico nascosto con [HidHide](https://github.com/nefarius/HidHide).

Gli output report del gioco (trigger, luce, motori) vengono inoltrati al controller fisico. Se il controller è in Bluetooth, vengono prima tradotti nel formato BT, con il CRC.

Per i giochi con anti-cheat kernel c'è la modalità **passthrough**: nessun dispositivo virtuale, e il gioco usa il controller vero.

## Struttura

| Percorso | Cosa contiene |
|---|---|
| `crates/senso-proto` | Protocollo DualSense: report, CRC, effetti dei trigger. Niente I/O |
| `crates/senso-hid` | Accesso HID Win32: enumerazione, lettura, scrittura, feature report |
| `crates/senso-core` | Motore in tray: rilevamento dei controller, lettura ad alta priorità, stato. In seguito pad virtuale ed elaborazione |
| `crates/senso-cli` | Strumento diagnostico `sensoctl` |
| `app/Senso` | Interfaccia WinUI 3 (.NET 10, Windows App SDK) |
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

Il log sta in `%LOCALAPPDATA%\Senso\logs\core.log`. Dal menu della tray: "Apri Senso" ed "Esci".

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
```

## Riferimenti

Il formato dei report è documentato a partire da fonti pubbliche: il driver Linux `hid-playstation`, il reverse engineering di SensePost, e progetti come DSZ, DSMaster e ds5-bt-haptics. Quelle fonti sono usate come documentazione, non come codice copiato.

## Licenza

MIT.
