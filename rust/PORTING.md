# DDMRecorder: Python → Rust port

The Rust version is a full port of `code/DDMRecorder.pyw` (version 1.1, about 10,800 lines of
Python, Tk and ctypes). The UI uses egui/eframe instead of Tk. It reads and writes the same files
(`macros\*.json`, `data\config.json`, `ddocr\profiles`, `lang\en.json`, `docs\tutorial*.html`), so
both versions can open the same data folder, though not at the same time.

Size: about 14,200 lines of Rust code (no tests, comments or blank lines). That is about 1.3 times
the Python file including its comments: types, enums and explicit errors.

## Build

Toolchain: Rust stable `x86_64-pc-windows-gnu`, edition 2024. This PC has no MinGW and no Visual
Studio, so:

```powershell
powershell -ExecutionPolicy Bypass -File .\setup_tools.ps1   # once per PC (or after moving the folder)
cargo build --release                                         # target\release\ddmrecorder.exe
```

- `setup_tools.ps1` installs the rustup `llvm-tools` component, copies its `llvm-ar.exe` to
  `.tools\llvm-dlltool.exe` (LLVM's ar works as dlltool under that name), and writes that path
  into `.cargo\config.toml`.
- The linker is `rust-lld`. The bundled GNU ld built a broken import table when it mixed LLVM
  import libraries with MinGW ones, and the program crashed in `chrono::Local::now`.
- On a PC with Visual Studio Build Tools you can delete `.cargo\config.toml` and use the
  `x86_64-pc-windows-msvc` toolchain instead.

The program folder (`lang\`, `docs\`, `icon\`, `sounds\`, `ddocr\`, and by default `macros\` and
`data\`) is the first of the exe's folder and up to 4 folders above it that has `lang\en.json`.
So `target\release\ddmrecorder.exe` run from here uses the real DDMRecorder folder and its
macros. Use `--data <folder>` to test with other data. The published zip has its own folder with the exe
and these folders; it is built with `--remap-path-prefix`, so no local path ends up in the exe. (Python: the exe's folder when frozen, else the folder above `code\`.)

## API mapping

| Python (`DDMRecorder.pyw`) | Rust |
|---|---|
| `set_data_dir`, `migrate_old_names`, `log_exception`, `write_atomic` | `paths.rs`: `DataPaths`, `set_data_paths`, `migrate_old_names`, `log_error`, `write_atomic` |
| `tr`, `set_language`, `lang\en.json` | `i18n.rs`: `tr`, `trf` (fills `{name}` and `{name!r}`), `set_language`, `Lang` |
| ctypes structs, `app_window_in_front`, `cursor_hidden`, `get_cursor_pos`, `screen_*`, `grab_region`, `screen_info`, `set_dpi_awareness`, `WinOutput`, `key_name`, `beep` | `win.rs` (windows-sys): same names, `Bgra` image, `Output` trait + `WinOutput`, `Sound` enum |
| `normalize_hotkey`, `hotkey_name`, `hotkey_matches`, `validate_hotkeys`, `key_choice_list` | `hotkeys.rs`: `Hotkey`, `Mods`, `Action` enum, `Hotkeys` |
| `fold_text`, `levenshtein`, `text_similarity`, `text_found`, `find_fuzzy`, roman numbers, `pick_*`, `correct_words`, `to_number`, `format_number`, difflib opcodes | `text.rs` |
| `rgb_array` … `font_read`, `count_icons`, `measure_bar`, `read_image_value`, `png_read/write` | `imaging.rs` (masks, Otsu, glyphs, fonts, icons, bars); PNG in `ddocr.rs` |
| `DDOcr`, `ddocr_*`, `find_tesseract_dll`, profiles (`new/load/save/list_profiles`, samples, `train_profile`), download | `ddocr.rs`: `Ocr`, `Profile`, `Profiles`, `train`, `download` (WinINet) |
| `normalize_step`, `normalize_macro`, `normalize_cond`, `eval_cond`, `cond_summary`, `region_summary`, `block_pairs`, `else_map`, `open_block_at`, `repair_blocks`, `strip_orphans`, `new_macro`, `dump_macro`, `fmt_s`, `fmt_dur` | `macros.rs`: `Step { wait, kind: Kind }` (one enum variant per step type), `Cond` enum, `Macro`, same function names |
| `Library`, `safe_filename`, `is_folder`, `trash_items`, `to_recycle_bin` | `library.rs`: `Library`, `Entry`, same functions |
| `load_config`, `save_config` | `config.rs`: `Config` (typed fields; unknown keys are kept) |
| `Recording` | `recording.rs`: `Recording` |
| `InputHooks` | `hooks.rs`: `InputHooks` (low-level hooks + Raw Input on their own thread), `Msg`, `Outbox`, `Mode` |
| `Player` | `player.rs`: `Player` (runs on a thread; `Screen` trait so tests use a fake screen) |
| `apply_theme`, `group_tint`, `step_group_ctx`, `band_panel`, `key_block_image`, `Modal`, `simple_text_ask` | `ui/mod.rs`: `Pal`, `apply_theme`, `band`, `band_panel`, `modal`; `ui/ask.rs`: `Confirm`, `AskText`; `ui/app.rs`: `group_ctx`, `key_block` |
| `StepDialog` | `ui/step.rs` |
| `ImageCondDialog`, `VarCondDialog`, `open_cond_dialog`, `check_cond_ready` | `ui/cond.rs` |
| `ScreenshotViewer`, `PrintShotMixin` | `ui/viewer.rs` |
| `OcrRegionDialog`, `TeachDialog`, `PickDialog`, `DdocrDownloadDialog`, `ProfilesDialog`, `LookDialog` | `ui/ocr.rs` |
| `TimerWindow`, `VarsWindow` | `ui/timer.rs` |
| `OptionsDialog` | `ui/options.rs` |
| `tutorial_path`, `parse_tutorial`, `_TutRenderer`, `TutorialWindow` | `ui/tutorial.rs` (small HTML reader + egui renderer) |
| `App`, `FolderDeleteDialog`, `AdjustDialog`, `TrashDialog`, `HELP_TEXT` | `ui/app.rs` |
| `main`, `ddocr_check`, `bring_existing_window`, single-instance mutex | `main.rs`; `ui/mod.rs`: `single_instance`, `bring_existing_window`, `window_icon_and_titlebar` |

## Test mapping

The Python file has one test: `--selftest`, which runs the editor logic in the real window
(`App._selftest_logic`). It is ported as `ui::app::tests::editor_logic_like_python_selftest`, with
the same checks in the same order:

| Python selftest check | Rust assertion (same test) |
|---|---|
| wait edited in the table and saved to the file | `start_inline` / `finish_inline`, then the file on disk |
| Tab confirms and opens the next wait | `finish_inline(true, true)` opens row `i + 1` |
| undo restores the original value | `swap_history(true)` twice |
| ↑ swaps the order | `move_steps(-1)` |
| delete step / undo delete | `delete_steps`, `swap_history` |
| duplicate step | `duplicate_steps` |
| "Executar" field saved; invalid value goes back | `commit_fields` with "7" then "abc" |
| change hotkey to F2 | `on_slot_combo(Some(2))`, `slots_assigned` has 0x71, not 0x70 |
| hide mouse moves | `tree_rows(.., show_moves = false, ..)` |

The Python had no unit tests for the rest. These Rust tests were written from its behaviour
(characterization tests): 47 more, one or more per module (`config`, `ddocr`, `hooks`, `hotkeys`,
`i18n`, `imaging`, `library`, `macros`, `player`, `recording`, `text`, `ui::tutorial`). Run
`cargo test -- --list` for the names.

## Deliberate differences

Text and numbers
- `casefold()` is `to_lowercase()`. They differ only on rare letters (`ß` → `ss` in Python).
- Number parsing accepts ASCII digits only. Python's `int()` also takes other Unicode digits.
- `format_number` never prints an exponent (`1e+20` in Python is `100000000000000000000` here).
- In the region fields of the OCR dialogs, a non-number X or Y is an error. Python read it as 0.

Data
- A DDOCR profile JSON whose fields have the wrong types fails to load (it shows in the list as
  broken). Python loaded it and failed later.
- No numpy: the image code runs on plain `Vec<u8>`.
- JSON files keep their key order (serde_json `preserve_order`), and what the Python kept in
  dicts keeps insertion order here (`Vec`), so files and lists come out in the same order.

Internals
- The i18n table and the data paths are global (`OnceLock`), set once at start.
- The DDOCR download uses WinINet (no C compiler needed), not `urllib`.
- The keyboard/mouse hooks run on their own thread and talk to the window through `Msg`.
  The `Recording` is created when recording starts and handed back when it ends.

Window (egui instead of Tk)
- Dialogs are modal layers inside the main window, not separate Tk windows. The Timer, Variables
  and Tutorial windows are real separate windows.
- Capturing a key (the key cell, hotkeys in Options) reads `GetAsyncKeyState`: Tk had the key
  event, egui doesn't report every Windows key.
- Ctrl+C on steps also puts them, as JSON text, on the Windows clipboard. egui only delivers Ctrl+V
  when the clipboard holds text, so the in-app paste needs it.
- Ctrl+F on a step inside a closed group opens the group, and that is saved to the file (Tk
  showed the row without changing the file).
- "Go to step #n" keeps pointing at the same step after inserting, deleting, moving, grouping or
  pasting. Python tracks the step object; Rust renumbers the targets after each change (`fix_gotos`).
- `--selftest` is gone: the same checks are the unit test above.
- The icon is inside the exe: `build.rs` writes `icon/ddmr.ico` as a `.res` file by hand (there is no
  resource compiler with this toolchain) and the linker takes it. The same file has the name and version
  that Windows shows in Properties > Details.
- Hotkeys: winit registers the keyboard for Raw Input, and Windows then stops calling our low-level
  keyboard hook while one of our windows is in front. `hooks::setup_raw_input` removes that registration.
- `App::logic` handles the hook messages, because eframe doesn't call `App::ui` while the window is
  minimized (recording with the button minimizes it).
- Debug builds only: with the environment variable `DDMR_TEST_INJECTED` set, the hook also accepts
  simulated keys, so the hotkeys can be tested by a script.
- Restarting after a language or theme change starts `ddmrecorder.exe` again with the same
  arguments (Python started `pythonw` with the script).

## Preserved quirks (keep them)

- Python's `upscale()` was never called. It was not ported, and it is now deleted from the Python too.
- After switching macros, the editor keeps the same row numbers selected (the Python did the same).
- `commit_fields` writes the name and the three number fields together and counts as one Undo step.
- The "already open" message keeps its text and names the exe instead of `pythonw.exe`.

## Fixed in both versions after the audit (2026-12-18, `txt\AUDITORIA_2026-12-18.md`)

The owner asked for these fixes. Python and Rust changed the same way, and each one has a test in
both (`code\tests.py` and the Rust test named in brackets):

1. Text mask uses `<=` against the Otsu level, so sharp two-tone text is read (`imaging::two_tone_image_keeps_the_text`).
2. Two macros with the same name sent to the trash in the same second get `name__deleted_<time> (2).json` (`library::same_name_in_trash_keeps_both`).
3. A `*.json.moving` file left by an interrupted `sync_files` is renamed back to `.json` when the library opens.
4. A `.json` that fails to open keeps its name: no macro is saved over it (3 and 4: `library::interrupted_sync_is_recovered_and_broken_files_are_kept`).
5. `write_atomic` flushes the file to disk (`fsync` / `sync_all`) before the rename.
6. Each DDOCR package is checked against its published SHA-256 (`DDOCR_SHA256`) before it is unpacked. Rust hashes with Windows BCrypt, no new crate (`ddocr::sha256_matches_known_values`). If a zip on the `ddocr-v1` release is ever replaced, change the hash in both files.
9. Rust only: the steps table keeps its rows, block pairs, group colours and times until the macro changes (`steps_gen`, bumped by `cur_mut` and undo/redo), instead of cloning the steps every frame.
10. Python: the unused `upscale` and `Library.ids` were deleted.

## Verification (2026-12-18, again on 2026-12-28)

- `cargo build`: no warnings.
- `cargo test`: 54 passed, 0 failed. `py -3.14 code\tests.py`: 7 passed (and 4 of them fail on the code from before the fixes).
- `cargo clippy --all-targets -- -D warnings`: clean.
- `cargo build --release`: OK.
- `ddmrecorder.exe --ddocr-check out.json`: Tesseract loaded (eng, por) and a test read worked.
- The main window opened with a test data folder (`--data`) and a sample macro (groups, If/Else,
  Repeat, variables, Go to). Library, F1–F12, editor and the steps table drew correctly; no
  `errors.log`.
- 2026-12-28, driven by a script with simulated mouse and keyboard: record, save, discard, F keys and
  stop with the window in front, behind and minimized; playback typing into another program;
  screenshot in 3 s; drag and drop in the library; closing while recording; the dialogs, timers,
  Variables and Tutorial windows (looked at one by one).
- Not tested: recording real mouse movement and 3D game cameras (simulated mouse input is ignored on
  purpose), DDOCR training and download from their windows.
