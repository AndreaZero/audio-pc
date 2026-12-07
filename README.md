# Audio PC

Registratore per Windows 10 e 11 x64. Seleziona le sorgenti, premi **REC** e premi **STOP** per salvare.

[Scarica Audio PC](https://github.com/AndreaZero/audio-pc/releases/latest) · Eseguibile portatile e installer offline con WebView2 incluso.

- **Audio PC** registra l'uscita audio predefinita o un'altra uscita attiva di Windows.
- **Microfono** registra l'ingresso predefinito o quello scelto.
- **PC + microfono** avvia entrambe le catture con un solo REC e salva due file con la stessa durata, il nome base in comune e i suffissi `- PC` e `- MIC`.

La cartella iniziale è **Download\Audio PC**. Puoi cambiarla in **Impostazioni** e ripristinarla in qualsiasi momento. In **Cronologia** puoi cercare, ascoltare e aprire la cartella di una registrazione. Il player supporta pausa, spostamento nella traccia e volume.

Il database SQLite locale contiene la cronologia e memorizza le sorgenti, il formato e la cartella impostati. L'aggiornamento alla 1.1 conserva registrazioni e preferenze della 1.0. Ogni registrazione resta come file nella cartella in cui è stata salvata. Se rimuovi una voce dalla cronologia, il suo file resta nella cartella. Per portare la cronologia su un altro PC, copia il database e mantieni accessibili i percorsi dei file a cui punta.

- **MP3** stereo a 48 kHz, 192 kb/s.
- **WAV** stereo PCM a 48 kHz, 16 bit. Per i file oltre il limite RIFF viene usato RF64.

La cattura usa WASAPI sull'ingresso scelto e WASAPI loopback sull'uscita audio. I due file della modalità combinata usano lo stesso riferimento temporale. Alla chiusura della finestra, l'app completa il salvataggio prima di uscire.

## Compilazione

Servono Rust per Windows MSVC, Visual Studio Build Tools con gli strumenti C++ e Windows SDK, e Tauri CLI. La build è stata prodotta con Rust 1.97.1 e Tauri CLI 2.2.7. Dalla cartella del progetto:

```powershell
cargo install tauri-cli --version 2.2.7 --locked
cargo tauri build --ci -- --locked
```

Il risultato sta in `src-tauri/target/release`. Per compilare solo l'eseguibile usa `cargo tauri build --no-bundle --ci -- --locked`. L'eseguibile usa WebView2 già presente sul PC. Il setup NSIS in `bundle/nsis` contiene il runtime WebView2 Evergreen di Microsoft per l'installazione offline.

## Componenti di terze parti

Audio PC usa [Tauri](https://tauri.app/), [wasapi](https://crates.io/crates/wasapi), [SQLite](https://sqlite.org/) tramite [rusqlite](https://crates.io/crates/rusqlite) e il codificatore [LAME](https://lame.sourceforge.io/) tramite [mp3lame-sys](https://crates.io/crates/mp3lame-sys/0.2.0). Cargo compila e collega SQLite e LAME all'eseguibile.

La cartella `third-party` contiene il sorgente esatto di LAME e del binding Rust usati nella build, insieme alle relative licenze. Le attribuzioni delle librerie sono raccolte nel [file delle licenze](third-party/Audio-PC-1.1.0-licenze.txt).

Per ricompilare Audio PC con una versione modificata di LAME, estrai `third-party/mp3lame-sys-0.2.0.crate` in una cartella `vendor` alla radice del progetto. Modifica i sorgenti della libreria sotto `lame-4.0`, poi aggiungi a `src-tauri/Cargo.toml`:

```toml
[patch.crates-io]
mp3lame-sys = { path = "../vendor/mp3lame-sys-0.2.0" }
```

Esegui `cargo tauri build --no-bundle --ci` per ricompilare e ricollegare l'app. I sorgenti di Audio PC possono essere usati e modificati a questo scopo. Sono consentiti il ricollegamento e l'analisi del binario per il debug delle modifiche alla libreria, nei termini delle licenze LGPL applicabili.
