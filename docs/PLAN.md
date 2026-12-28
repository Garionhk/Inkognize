# Inkognize · 墨識: Project Plan

> Working title, not final. Nothing in this plan depends on the name.
> Status: phases 1 to 4 are built, except curve flattening. Phase 5 is replaced by one executable per system.

## 1. Goal

People write ideas in paper notebooks, then forget which notebook they used. This app lets you photograph a page, files it in the right notebook with little or no input, cleans it up, turns it into text and vectors, and makes it searchable. Everything is stored encrypted and processed on your own machines.

**The one thing it must do better than others:** put each page in the right notebook, and ask when it isn't sure.

### Principles

1. **Never misfile silently.** A wrong guess loses the page again. When unsure, ask.
2. **Never lose the original.** Keep the untouched photo. Every other version can be rebuilt from it.
3. **Capture is fast, processing is slow.** Snapping pages never waits for AI. Processing runs in a queue.
4. **Local only.** No cloud services.

### Not in version 1

- Multiple users or sharing
- Native phone apps (the web UI runs in the phone browser)
- Real pen-stroke recovery (see 6.5)
- Handwriting languages other than English and Traditional Chinese

## 2. How it is used

1. **Register a notebook once.** The app gives the next free code, such as `A01`. Write it inside the front cover, then photograph the cover and one inside page.
2. **Write as normal.** Put the code in the corner of each page.
3. **Snap pages.** Single page or open spread, one after another.
4. **The app files them.** Only uncertain pages ask for a tap.
5. **Search later.** Results show the notebook, page number and the matching spot on the page.

**Old notebooks without codes:** use batch mode. Snap the cover, then every page. All of them go to that notebook until you snap another cover.

## 3. Notebook code

### Instructions for users

Format: **`A01-12`** = notebook A01, page 12.

1. Use the code the app gives you. Don't make up your own, so no code is used twice.
2. Write it inside the front cover.
3. Write it on every page, in the **top outer corner**: top left on left pages, top right on right pages.
4. Use one capital letter and two digits. The letters **I, O and Q** are never used.
5. Print it, don't join the characters. About **5 mm** tall, dark pen.
6. Draw a **box** around it, and keep other writing out of the box.
7. The page number is optional, but it lets the app sort pages and spot missing ones.

```
+--------+
| A01-12 |
+--------+
```

If you forget the code, snap the page anyway. The app will try to work it out.

### Format rules

- Character 1 is always a letter and characters 2-3 are always digits. This settles mix-ups such as `S`/`5` and `B`/`8`.
- 23 letters x 99 numbers (01-99) = **2,277 notebooks**.
- Codes are never reused, even after a notebook is archived.

## 4. Recognizing the notebook

### Signals, strongest first

| Signal | How it works | Limits |
|---|---|---|
| Handwritten code | Find the box in the outer corner, read it, compare with registered codes | Bad handwriting, code cropped out |
| Facing page match | One page of the spread is already stored, so match its image | Needs a spread photo |
| Active session | A cover was just photographed | User may switch books and forget |
| Paper look | Line spacing, dots or grid, margins, color, page shape, binding | Identical models look the same |
| Page number order | Fits the next expected page | Only a hint |
| Content | Ollama compares topic and dates with recent pages | Weak when topics are mixed |

### Decision rules

| Situation | Action |
|---|---|
| Code read clearly, paper look agrees | File automatically |
| Code read clearly, paper look disagrees | Ask, showing both covers |
| Code unclear, one registered code is close and paper look agrees | File automatically, mark "check me" |
| Code unclear, several codes are close | Show the top 2-3 covers to tap |
| Code not registered | Ask "New notebook?" |
| No code, facing page matches | File automatically |
| No code, active session, paper look agrees | File automatically |
| No code, only weak signals | Show the top 2-3 covers to tap |
| No useful signal | Send to **Unsorted** |

- Every decision stores its reasons, so you can see why a page was filed there.
- Every automatic filing can be undone with one tap.
- Unsorted pages are checked again whenever a new page is added.
- Same notebook and page number already stored: compare the images, then offer "new version" or "duplicate". Never overwrite.

**Known limit:** two identical notebooks, a fresh page, no code and no facing page cannot be told apart. The app must ask.

## 5. Architecture

```
Phone / PC browser
      | HTTPS
Rust server (Axum) --- job queue --- image + AI workers
      |                                   |
Encrypted SQLite + encrypted files      Ollama
```

One Rust program serves the web UI, the API and the workers. Ollama can run on the same PC or on another one on the network.

| Part | Choice | Notes |
|---|---|---|
| Web server | Axum | |
| Web UI | Installable web app (PWA) | Phone layout first |
| Database | SQLite + SQLCipher | Whole database encrypted |
| Image work | OpenCV bindings | Can be awkward to build on Windows; test early |
| Vision models | ONNX Runtime (`ort`) | GPU when present, CPU otherwise |
| Page flattening | UVDoc | About 30 MB; needs a working ONNX version |
| Text line detection | PaddleOCR detection model | Gives the text positions |
| Handwriting reading | Vision model in Ollama | Chosen by test, see Phase 0 |
| Vector tracing | VTracer | Written in Rust |
| PDF | `krilla` or `pdf-writer` | Must embed a Traditional Chinese font |

**Hardware:** aim for an RTX A4000 (16 GB). Load one large model at a time. The app must still work without a GPU, only slower.

## 6. Processing pipeline

Each stage saves its result, so a failed stage can be retried alone and old pages can be reprocessed with a better model.

### 6.1 Capture

- Live camera with page outline, blur warning and glare warning
- Single page, spread, and batch mode
- Upload of existing photos (JPEG, PNG, HEIC) and PDF
- Photos are not stored on the phone. Without a connection, the login page says that the server is off
- **HTTPS is required.** Browsers block the live camera on plain `http://` network addresses. Use a Tailscale certificate or a local one. Photo upload is the fallback.

### 6.2 Page cleanup

1. Fix rotation and find the page edges
2. Split a spread at the center fold
3. Correct perspective so the page is square
4. Flatten the curve near the fold
5. Remove the dark fold shadow and uneven light
6. Trim dark edges, background and fingers outside the writing
7. Save a color version and a clean high-contrast version

**Rules:** read the corner code *before* trimming, so trimming can't cut it off. If cleanup looks worse than the input, keep the simpler version. Allow manual corner adjustment.

### 6.3 Text (OCR)

1. Detect text lines and their positions
2. Read the text with the Ollama vision model
3. Match the text to the line positions
4. Mark doubtful parts for review

AI models can invent text that isn't on the page. So the scan always sits beside the text, corrections are easy, and corrected text is never replaced by a later run.

### 6.4 Keywords and summary

Ollama produces a title, keywords, dates, names, to-do items and a short summary. User edits always win over AI output.

### 6.5 Vector

- **Version 1:** VTracer turns the clean page into SVG. It traces the *outline* of the ink, so shapes scale and can be edited, but one pen line is a filled shape.
- **Later:** real pen strokes with Google's InkSight, as an optional Python service. Test on Traditional Chinese first.

### 6.6 Export

| Export | Looks like the page | Editable |
|---|---|---|
| Scan PDF with hidden text | Exact | No, but can be searched and copied |
| Vector PDF | Very close | Shapes, in a vector editor |
| Text PDF | Rebuilt layout, typed text plus drawings | Text, in a PDF editor |
| SVG | Very close | Shapes |
| Markdown / DOCX | Text only | Fully |

A PDF that looks exactly like the handwriting *and* edits like a Word file is not realistic. Offering separate exports is honest and more useful.

## 7. Data

| Table | Holds |
|---|---|
| `notebooks` | Code, title, cover, paper look profile, status |
| `pages` | Notebook, page number, side, current version, status |
| `page_versions` | Each capture of a page, with date |
| `files` | Encrypted file location, type, checksum |
| `text_lines` | Text, position, doubt mark, corrected by user or not |
| `keywords`, `page_keywords` | Keywords, and whether AI or user added them |
| `decisions` | How each page was filed and why |
| `jobs` | Queue, stage, attempts, errors |
| `search_index` | Full-text index |

### Search

- By text, keyword, notebook, date and to-do
- SQLite's built-in trigram search misses two-character Chinese words, so Chinese is also indexed in **character pairs**
- Small spelling differences are tolerated, because OCR makes mistakes
- Later: search by meaning, using an Ollama embedding model

## 8. Security

| Item | Plan |
|---|---|
| Password | Turned into a key with Argon2id. The password itself is never stored |
| Master key | Random, locked by the password key, so changing password doesn't re-encrypt everything |
| Database | SQLCipher, including the search index and keywords |
| Images and exports | Each file encrypted with XChaCha20-Poly1305 |
| Recovery | Second password, chosen at setup (changed from a one-time recovery key) |
| Session | Auto-lock, login attempt limits |
| Logs | Never contain note text |
| Backup | One encrypted file, with a tested restore |

**Say these plainly to users:**

- Forget both passwords, and the notes are gone.
- While unlocked, the server can read the notes. It must, to run OCR and search. This protects a stolen disk or backup, not a hacked running server.
- After a restart, processing waits until you unlock.
- If Ollama is on another PC, page images travel to it. Ollama's own connection is plain HTTP, so use Tailscale or an HTTPS proxy.

## 9. Screens

1. **Capture:** camera, mode switch, last pages and where they went
2. **Review:** pages needing a tap, and Unsorted
3. **Notebooks:** cover shelf, missing pages
4. **Page:** scan, clean, vector and text views, side-by-side correction, export
5. **Search:** results with the matching spot highlighted
6. **Settings:** Ollama address and models, security, backup, code instructions to print

Interface languages: English and Traditional Chinese.

## 10. Build phases

Targets are starting proposals. Adjust them after Phase 0.

### Phase 0: Test the risky parts

Small experiments only, no app.

- **Test set:** 5 notebooks, including 2 identical ones, 20 pages each. Half with codes, half without. Mix English and Traditional Chinese, good and bad light. Type the correct text for 20 pages.
- Compare 2-3 Ollama vision models on accuracy, speed and invented text
- Check that UVDoc runs from Rust and handles real fold curves
- Measure how often the code is found and read
- Build OpenCV and SQLCipher together on Windows

**Continue if:** at least 95% of clear codes are read correctly, no more than 1% of pages are misfiled without asking, and the text is good enough to find a page by keyword.

### Phase 1: Capture and file

Server, login, encryption, notebook registration, camera, cleanup, code reading, decision rules, Review screen.

**Done when:** 100 pages from 5 notebooks can be captured on a phone and filed, and the raw data folder shows no readable content.

### Phase 2: Read and search

Ollama OCR, corrections, keywords, search in both languages, backup and restore.

**Done when:** a two-character Chinese word finds the right page, and a backup restores on another PC.

### Phase 3: No-code recognition

Paper look, facing page match, page order, content signals, rechecking Unsorted.

**Done when:** most no-code pages are filed or offered in the top 3, still within the 1% misfile limit.

### Phase 4: Vector and export

SVG, all three PDF types, Markdown, DOCX.

**Done when:** each file opens correctly in common apps, with Chinese text intact.

### Phase 5: Release

Not needed: the app is only for its author. Instead, it is one self-contained executable each for Windows, Linux and Mac. No Docker.

### Later

InkSight strokes, search by meaning, asking questions about your notes, calendar and to-do export, printable pages with codes.

## 11. Main risks

| Risk | Response |
|---|---|
| Poor Traditional Chinese handwriting OCR | Test first; swap models by setting; easy corrections; search tolerates errors |
| Flattening distorts handwriting | Compare before and after; keep the simple version |
| Code cut off or written over | Read before trimming; box rule; other signals |
| OpenCV hard to build in Rust | Try early; fall back to pure Rust imaging |
| Model or library license blocks release | Check every license before Phase 5 |
| Scope too big | Phases 1-2 are already a useful product |

## 12. Decisions needed

1. **Name:** is Inkognize · 墨識 accepted?
2. **Where it runs:** the Ollama PC, or an always-on machine that sends work to it? *Suggested: the Ollama PC first, as it is simpler and keeps pages on one machine.*
3. **Audience:** yourself, your channel's viewers, or a paid product? *This affects the installer and licenses.*
4. **Open source?** If so, which license?
5. **Old plan:** should the handwriting-to-vector app become this project's OCR and vector part? *Suggested: yes.*

## 13. First step

Collect the Phase 0 test set. It needs no code, and every later choice depends on it.
