# Inkognize · 墨識

Photograph notebook pages. The app files each one in the right notebook, and asks when it isn't
sure. Everything is encrypted and stays on your own machines. The full plan is in
[docs/PLAN.md](docs/PLAN.md).

## Download

| System | Inkognize | [Cover program](#inkognize-covers), optional |
|---|---|---|
| Windows 10 and 11 | [Inkognize.exe](https://github.com/Garionhk/Inkognize/releases/latest/download/Inkognize.exe) | [Inkognize-Covers.exe](https://github.com/Garionhk/Inkognize/releases/latest/download/Inkognize-Covers.exe) |
| Linux, 64-bit PC | [Inkognize-Linux.tar.gz](https://github.com/Garionhk/Inkognize/releases/latest/download/Inkognize-Linux.tar.gz) | [Inkognize-Covers-Linux.tar.gz](https://github.com/Garionhk/Inkognize/releases/latest/download/Inkognize-Covers-Linux.tar.gz) |
| Mac, Apple and Intel | [Inkognize-Mac.tar.gz](https://github.com/Garionhk/Inkognize/releases/latest/download/Inkognize-Mac.tar.gz) | [Inkognize-Covers-Mac.tar.gz](https://github.com/Garionhk/Inkognize/releases/latest/download/Inkognize-Covers-Mac.tar.gz) |

The files are not signed, so Windows and macOS warn the first time. On Windows choose **More info →
Run anyway**. On a Mac, try to open it once, then allow it in System Settings → Privacy & Security.
[SHA256SUMS.txt](https://github.com/Garionhk/Inkognize/releases/latest/download/SHA256SUMS.txt) has the checksums.

To update, close the app, copy its folder as a backup, then replace the program file. Once a newer
version has opened the notes, older versions can no longer open them.

## Run it

Put the file in a folder of its own. On Linux and Mac, unpack it first (`tar -xzf`, or double-click on
a Mac).

Double-click `Inkognize.exe`, on a Mac `Inkognize`, or run `./Inkognize` in a terminal on Linux. It is
one file: nothing to install and no other files needed, except
[Ollama](https://ollama.com) with a vision model for reading (`ollama pull qwen2.5vl:7b`). It opens
the browser at http://127.0.0.1:7420. Keep its window open; closing it stops the app.

The notes go into `data` next to the program, with `config.txt` and `backups`. `Inkognize.exe --help`
lists options for other places and addresses.

## On a thumb drive

Inkognize is portable: the folder with the program holds everything, and nothing is installed or
kept on the computer, except choices such as the language in the browser.

1. Close Inkognize, then copy the program, `data` and `config.txt` into one folder on the drive. Add
   `backups` if you want those there too. Formats: NTFS for Windows only, exFAT for Windows, Mac and Linux.
2. Start the program from the drive. Its window says which folder the notes are in.
3. Before removing the drive: Settings → **Close Inkognize**, or close its window. Then eject it.

- For a Mac or Linux, put that system's program, of the same version, into the same folder. All use the same `data`.
- **Use one copy.** Two copies of `data` don't know about each other and can't be merged. When another
  Inkognize is open on the computer, the one on the drive says so and does not start.
- The programs for reading (Ollama) and for painting covers (ComfyUI) are not on the drive. Without them
  everything else works, and new photos wait until a computer has them.
- A drive gets lost easily. The notes are encrypted, so your password is all that protects them:
  use a long one and `normal_security = true`. Backups you make are encrypted too. Keep one elsewhere.
- Phones ask again whether to trust the address, since it is different on every computer.

**On your phone, same network:** open the encrypted address that the window shows, such as
`https://192.168.1.20:7443`. `other_devices = false` in `config.txt` turns it off.

The browser warns once, because the app makes its own certificate. Compare the SHA-256 fingerprint
with the one printed at the start, then continue. The certificate and its key are in
`data/https.pem`; delete it to get a new one.

With such a certificate, browsers may refuse the service worker, so opening the app while the PC is
off may not work. For that, use Tailscale on both devices, which has a trusted certificate:

```powershell
tailscale serve --bg 7420
```

Then open the `https://…ts.net` address it prints.

## Which model to choose

Inkognize works with any Ollama model that can see pictures. Settings has two choices: one model
for the page codes, one for the handwriting, which also writes titles, summaries and to-dos.

| | Codes | Handwriting |
|---|---|---|
| **Start here**, graphics card with 8 GB or more | `qwen2.5vl:7b` | `qwen2.5vl:7b` |
| **Better summaries**, 16 GB card and 32 GB memory | `qwen2.5vl:7b` | `qwen4:35b-a3b-q4_K_M` |

Measured on an RTX A4000 (16 GB) with 40 drawn test pages in English, Chinese and both, 16 of them
faint and crooked. Real handwriting is harder, so try your own pages.

| Model | Size | Per page | Characters wrong | Titles, summaries, to-dos |
|---|---|---|---|---|
| `qwen2.5vl:7b` | 6 GB | 3.6 s | 0.2 to 0.6% | Simple. Sometimes left empty on pages in two languages |
| `huihui_ai/qwen3.5-abliterated:9b` | 6.6 GB | 2.9 s | 0.1 to 0.5% | Uneven, some titles are useless |
| `qwen4:35b-a3b-q4_K_M` | 36 GB | 8.7 s | 0.7% on the hard pages | Best. Keeps Cantonese and names as written |

- All three read about equally well. The large one is worth it for the summaries, not the reading.
- `qwen4` needs 45 seconds to over 2 minutes to load and nearly fills 32 GB of memory. The model is
  unloaded when no page is waiting, so this happens for every batch of photos.
- Keep the small model for codes: pages are filed sooner, and `qwen4` only loads for the text.
- A new model is used for new pages. For older ones choose **Read again**; your corrections stay.
- The app never asks for a translation. A title or summary in a language or script the page doesn't
  use is discarded.

## Settings file

`config.txt` is read at start, and written with its explanations if it is missing. `backup_folder` says where backups go; empty means `backups` next to
the program. `normal_security` has two values:

| `normal_security` | Effect |
|---|---|
| `true` | Minimum password lengths, second password, waits after wrong passwords, lock after 30 minutes |
| `false` | For testing: any password, one password box, no waits, no automatic lock |

Without the file, it is `true`. After switching back to `true`, set up again or change the
password: a short one made while testing stays valid until then.

## Inkognize Covers

A second program that only paints covers, as a web page in the same look. It never touches the notes.
It needs [ComfyUI](https://www.comfy.org) with Krea 2, Z-Image, Flux 3 Klein or Qwen Image 2.1, or a
workflow of your own that was exported with "Export (API)".

Start `Inkognize-Covers.exe`; it opens http://127.0.0.1:7430. Covers are kept in the folder `covers`
next to it. To use one, press "Use my own picture" in Inkognize and choose the cover and its banner
together. With `--other-devices`, phones and other computers in the network can open it too, without a
password. Build it with `cargo build --release --bin inkognize-covers`.

## What works now (Phases 1 to 4 of the plan)

- Password, second password for when the first is forgotten, encrypted database and image files, auto-lock
- Notebook registration with codes, covers and paper look
- 26 covers to choose from, your own picture, or a new one painted by ComfyUI on the same PC. The app
  works without ComfyUI. The graphics card is never used by ComfyUI and Ollama at the same time by the app
- Upload of JPEG, PNG, WebP, HEIC and PDF. Every page of a PDF is filed like a photo, up to 500 pages
- Camera or upload, single page or spread, capture into one notebook, photos go straight to the PC and are not stored on the phone
- An open spread is split at the fold, also when the phone saved the photo lying on its side
- The server finds the page edges, also on light tables and under a finger, and says when a page is cut off
- Handwriting read by Ollama in the background, corrected by hand, never overwritten after a correction
- When Ollama is closed or busy, everything waits and is tried again every 15 minutes. The app shows the
  time of the next try. "Try again now" or a new photo asks at once, and one answer starts the whole queue
- Reading again for chosen pages, a notebook or everything, with the time it takes shown first
- Search in English and Chinese, by date and to-do. Pages that were read from paper may differ by a
  letter, typed notes must have the same word. Traditional and Simplified Chinese find each other. The lines that fit are marked on the page
- Title, summary, keywords, names, dates and to-dos for every page. Your own version always stays
- Suggestions for pages without a code: from the photo before or after, and from similar topics. They
  are never filed because of that alone. In a spread, the facing page also gives the page number
- Export of pages or whole notebooks: PDF (scan, vector or typed), SVG, Markdown, Word. PDFs need a
  Chinese font on the PC, which Windows has
- Notes for other apps: a ZIP with one Markdown file and picture per page, or written straight into an
  Obsidian vault, by hand or every 10 minutes. Notes changed in Obsidian are never replaced. These
  notes are not encrypted
- Notes typed in the app, in Markdown, between the photographed pages of a notebook, with pictures
- Drawing on typed notes and their pictures with a pen, a finger or the mouse. A drawing stays with its
  paragraph or picture when the text changes. Other apps get the drawn pages as pictures
- Blank sheets for drawing by hand: ruled, plain, squared or dotted. Their handwriting is read like that
  of photographed pages
- Import of Google Keep notes from the ZIP of Google Takeout: text, checklists, labels, links and
  pictures. The trash is left out, archived notes if you want. Recordings and bold text are not imported
- Import of Markdown notes and their pictures from Obsidian, Joplin, Notion, Logseq or Apple Notes: a
  folder on the PC, a ZIP or single files. The app first shows what it found. Importing again adds no
  copies; notes that changed in the other app become a newer version. PDFs and other files are left out
- Vector files keep the colors of your pens. In an SVG each pen is a group, so it can be recolored at
  once. Very light ink, such as a highlighter, is not traced
- A trash: deleted pages and photos wait there and can be put back in their old place. Only emptying it
  deletes for good, by hand or by itself after 30 days (other times, or never, in Settings). Older backups
  still contain a deleted photo
- Backup in one encrypted file, checked after writing, and restore
- Page detection, perspective, fold shadow and light correction, manual corners and rotation
- Code reading with two independent looks, the filing rules of the plan, Review screen, undo, versions
- English and Traditional Chinese

Not yet: flattening of curved pages (UVDoc).

## Backup

Settings → **Back up now** writes one file with everything, still encrypted, and reads it back as a
test. Keep a copy on another drive. It opens with the password that was valid when it was made.

To restore, start the app without data, for example on a new PC, and choose **Restore a backup** on
the first screen. Or:

```powershell
./Inkognize.exe restore "D:\Inkognize 2026-12-26 145104.zip"
```

## Measure code reading (Phase 0)

Name each photo after its code (`A01-12.jpg`, `A01-12 dark.jpg`, `none 3.jpg` for a page without
one, `A01-12+A01-13.jpg` for a spread), then:

```powershell
./Inkognize.exe probe D:\path\to\photos --model qwen2.5vl:7b
```

`python scripts/make_samples.py samples` draws practice photos. They are much easier than real
handwriting, so they only show that everything runs.

## How it is built

| File | Does |
|---|---|
| `src/code.rs` | Notebook codes and look-alike characters |
| `src/decide.rs` | The filing rules. No I/O, every row of the plan's table is tested |
| `src/imaging.rs` | Page cleanup, code box, line spacing. Plain Rust, no OpenCV |
| `src/reader.rs` | Asks Ollama to read codes and handwriting, unloads the model afterwards |
| `src/search.rs` | Finds words in the text of pages. No I/O |
| `src/lines.rs` | Finds the lines of writing on a page and matches them with the text |
| `src/digest.rs` | Titles, summaries, keywords and to-dos, without what a model invents |
| `src/ink.rs` | Finds the pens used on a page, for colored vector files |
| `src/export.rs` | PDF, SVG, Markdown and Word files |
| `src/import.rs`, `src/markdown.rs` | Notes from other apps and Google Keep, and what their Markdown means |
| `src/pad.rs` | What was drawn in the app, as PDF, SVG and pictures |
| `src/notes.rs` | One note per page for Obsidian and other apps |
| `src/backup.rs` | Backup and restore |
| `src/pdf.rs` | Draws the pages of uploaded PDFs |
| `src/start.rs` | Start by double-click: folder, browser, error window |
| `src/cipher.rs` | The database's encryption in Rust, in place of OpenSSL |
| `src/crypto.rs` | Keys and file encryption, adapted from Ghostline |
| `src/store.rs` | SQLCipher database and encrypted files |
| `src/worker.rs` | Three queues: cleaning, reading codes plus filing, and reading text |
| `src/config.rs`, `config.txt` | The settings file |
| `src/tls.rs` | The certificate for other devices on the network |
| `src/web.rs`, `web/` | API and the web app |

## Build it

Needs Rust and a C compiler: the Visual Studio C++ build tools on Windows, Xcode's command line
tools on a Mac, gcc on Linux.

```powershell
cargo build --release
```

The result is `target/release/inkognize`. On Windows, copy it over `Inkognize.exe` while the app is
closed.

`.github/workflows/build.yml` builds and tests all three systems on GitHub.

`cargo test` needs no Ollama.

## License

[Apache License 2.0](LICENSE)
