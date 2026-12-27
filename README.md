# ImageCrawler (Tauri Native) v2.0.1

Extract product images from a product page URL, pick 5 angles, and fill the
**All the PDP** template (24 square pages: SWOS UROS / TikTok·Shopee Switch /
Lazada / TikTok·Shopee UR) → export PDF / PPTX / JPEG.

This is the native successor to the Pake web version (v1.4.1). The Pake
version's URL fetch was blocked by WebView CORS and unreliable public
proxies; here fetching happens in Rust, directly.

## Engines

- **⚡ Native (default)** — Rust `ureq` direct HTTPS fetch. No CORS, no
  proxy. Works for Apple / brand sites and any server-rendered page.
  Images are also fetched natively (`fetch_image`), and exports save
  through a native save dialog.
- **🎭 Playwright (optional)** — for JS-rendered pages (Shopee / Lazada /
  TikTok). One-time install from inside the app: creates a Python venv in
  app-data, `pip install playwright`, downloads Chromium (**~150 MB**,
  progress shown). Needs Python 3 (python.org) on the Mac. Renders the
  page headlessly, scrolls for lazy images, then the same parser runs.
- Paste page source (⌘⌥U → ⌘A → ⌘C) remains as an always-works fallback.
- ImageScraper was evaluated and skipped: it overlaps the Native engine
  and does not run JavaScript.

## Build (GitHub Actions — recommended)

Muse's Linux sandbox cannot compile a macOS app; CI does it.

1. Create a GitHub repo (e.g. `elvin828/ImageCrawler`), unzip this project.
2. In Finder press **Cmd+Shift+.** so the hidden `.github` folder is
   included when copying/committing — without it, no workflow runs.
3. Terminal in the project folder:
   ```bash
   git init && git add . && git commit -m "ImageCrawler Tauri v2.0.1"
   git branch -M main
   git remote add origin https://github.com/elvin828/ImageCrawler.git
   git push -u origin main
   git tag v2.0.1 && git push origin v2.0.1
   ```
   (Push password = GitHub Personal Access Token with `repo` + `workflow`
   scopes.)
4. GitHub → **Actions** tab → wait for green → download
   `ImageCrawler-macOS-app` artifact (or the Release `.dmg` on a tag).
5. First launch: right-click app → **Open** (unsigned build, Gatekeeper).

## Build locally on Mac (alternative)

Needs Rust + Xcode Command Line Tools:

```bash
cargo install tauri-cli --version "^2" --locked
cargo tauri build --target universal-apple-darwin
```

## Notes / honest limits

- Unsigned: no Apple Developer signing/notarization; right-click Open once.
- Bot-walled / login pages may still refuse both engines; paste-source
  fallback covers those.
- Remove-background AI model downloads ~40 MB on first use (as before).
- Extracted image copyright belongs to the source site.
