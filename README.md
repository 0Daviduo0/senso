# Senso

Gestore nativo per Windows del controller **DualSense** (PS5), via USB e Bluetooth.

> Stato: **fase 0**, solo lo scheletro del progetto. Non fa ancora nulla. Il piano completo è in [docs/PLAN.md](docs/PLAN.md).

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
| `crates/senso-core` | Motore: I/O HID, elaborazione, pad virtuale, tray |
| `crates/senso-cli` | Strumento diagnostico `senso` |
| `app/Senso` | Interfaccia WinUI 3 (.NET 10, Windows App SDK) |
| `docs/PLAN.md` | Piano e decisioni |

## Compilare

Requisiti: Rust stable (MSVC), .NET 10 SDK, Visual Studio Build Tools 2022 con il Windows SDK.

```powershell
cargo build --release
dotnet build app/Senso -c Release
```

## Riferimenti

Il formato dei report è documentato a partire da fonti pubbliche: il driver Linux `hid-playstation`, il reverse engineering di SensePost, e progetti come DSZ, DSMaster e ds5-bt-haptics. Quelle fonti sono usate come documentazione, non come codice copiato.

## Licenza

MIT.
