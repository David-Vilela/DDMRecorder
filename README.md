# DDMRecorder

**Record your keyboard and mouse once. Replay it with one key (F1–F12).**

DDMRecorder is a macro recorder for Windows, made for games and repetitive PC tasks. Record what you do,
edit the steps, and play it back with a hotkey: once, several times or nonstop.

![The main window](docs/img/en-dark/main-window.png)

## Features

- **Record and replay** keyboard, mouse clicks, mouse movement and the wheel, with the original timing.
- **F1–F12 hotkeys** for your macros, plus global shortcuts to record, save, discard and stop.
- **Step editor**: insert, edit, reorder, duplicate and delete steps, with undo and redo.
- **Logic blocks**: If / Else, While, When (wait for something with a time limit), Repeat N times and Go to.
- **Conditions**: a color on screen, text on screen, or a variable.
- **Variables**: set, add, or read a value from the screen (text, numbers, hearts/icons or a health bar).
- **DDOCR** (optional extension): reads text on screen with Tesseract OCR and learns the font of each game.
- **3D games**: relative mouse mode for games that move the camera with the mouse.
- **Timers**: a stopwatch (Ctrl+Alt+T) and a programmed timer (Ctrl+Alt+Y) that stops by itself when a screen
  condition happens, such as a loading screen ending.
- **Library** with folders, light and dark themes, a colorblind mode, and English and Portuguese.

## Download

1. Open [Releases](../../releases/latest) and download `DDMRecorder-<version>-windows.zip`.
2. Unzip it anywhere and open `DDMRecorder.exe`. Nothing to install.

There is also a [Rust version](../../releases/tag/v1.1-rust) with the same features: a much smaller download
that uses the same macros and settings. See [Rust version](#rust-version).

Screen reading (DDOCR) is a separate download of about 20 MB. The app offers it the first time you try to
read the screen, or in **Options > Recording > Download DDOCR**.

### "Windows protected your PC" or an antivirus warning

To record macros and catch its hotkeys, DDMRecorder watches the keyboard and the mouse, so some antivirus
programs flag it even though it is safe (a false positive). On SmartScreen, click **More info > Run anyway**.
The full steps are in the tutorial, under *If Windows or the antivirus warns*. Only run copies downloaded
from this page. Each release lists SHA-256 checksums in `SHA256SUMS.txt`.

## Documentation

The tutorial opens inside the app (**Tutorial** button) and is also in [docs/tutorial.html](docs/tutorial.html)
(English) and [docs/tutorial.pt.html](docs/tutorial.pt.html) (Portuguese).

## Run from source

Requirements: Windows, Python 3.14 and `numpy`. For screen reading from source, also install
[Tesseract-OCR for Windows (UB Mannheim)](https://github.com/UB-Mannheim/tesseract/wiki).

```
py -3.14 code\DDMRecorder.pyw
```

Build the `.exe` (needs PyInstaller):

```
py -3.14 -m pip install --user pyinstaller numpy
py -3.14 tools\build_exe.py
```

## Rust version

The [`rust/`](rust) folder has a full port of DDMRecorder to Rust, with the same features and the same files
(macros, settings and OCR profiles). To use your macros in it, copy the `macros`, `data` and `ddocr` folders
from your DDMRecorder folder into the Rust one. Open only one version at a time: both answer to the same keys.

To build it on Windows with the GNU Rust toolchain (`stable-x86_64-pc-windows-gnu`), no Visual Studio needed:

```
cd rust
powershell -ExecutionPolicy Bypass -File .\setup_tools.ps1
cargo build --release
```

The program is `rust\target\release\ddmrecorder.exe`. The differences from the Python version are in
[rust/PORTING.md](rust/PORTING.md).

## Limitations

- Many online games with anti-cheat ignore or detect simulated input, and macros may break their rules.
  Don't use DDMRecorder there.
- Macros repeat the same screen positions: a different resolution or scaling makes clicks land in the
  wrong place.

## Acknowledgments

DDOCR reads the screen with [Tesseract OCR](https://github.com/tesseract-ocr/tesseract) (Apache-2.0). Thank
you to the Tesseract project and its contributors, to Leptonica, to the Mannheim University Library
(UB Mannheim) for the Windows builds, and to NumPy. The Rust version draws its windows with
[egui](https://github.com/emilk/egui). Third-party licenses are listed in
[tools/THIRD_PARTY_NOTICES_APP.txt](tools/THIRD_PARTY_NOTICES_APP.txt),
[tools/THIRD_PARTY_NOTICES_DDOCR.txt](tools/THIRD_PARTY_NOTICES_DDOCR.txt) and
[rust/third_party/THIRD_PARTY_NOTICES.txt](rust/third_party/THIRD_PARTY_NOTICES.txt).

## License

DDMRecorder is free software: you can redistribute it and/or modify it under the terms of the
[GNU General Public License v3.0](LICENSE) (or any later version). It comes with no warranty.

The source code of each release is on this page (each release has a *Source code* download).
