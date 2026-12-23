# Security Policy

IDX Equity Research is a local-first app. It handles API keys and parses files you download, so
security reports matter.

## Supported versions

The latest tagged release and `main` receive fixes. Older tags do not.

## Reporting a vulnerability

1. Do not open a public issue.
2. Use GitHub's private reporting: the repository's **Security** tab, then
   **Report a vulnerability**. You can also message the maintainer on GitHub.
3. Include: the version, the steps to repeat the problem, and the impact you see.
4. You will get an answer within a few days. Please keep the report private until a fix is
   released.

## Security model (what the app assumes)

- **Local by default.** The dashboard binds to `127.0.0.1`. Binding any other address
  (for example `--host 0.0.0.0`) is refused unless you also pass `--allow-network`, which prints a
  warning: there is no TLS and no login in that mode, so use it only on a network you trust.
- **Per-run token.** Every run generates a random 64-character token. The browser gets it once from
  the URL printed at startup (and opened automatically), trades it for an `HttpOnly; SameSite=Strict`
  cookie, and is redirected to a clean address. Scripts and forms also send it as an `X-Idx-Token`
  header or a hidden `idx_token` field. On loopback it is required for every non-GET request and for
  the download routes (`/report/`, `/report-pdf/`, `/model/`); with `--allow-network` every request
  requires it. The token changes on each restart, so bookmarks to the bare `http://127.0.0.1:8787/`
  work for reading but need the current startup URL to upload, save or export.
- **Strict host and origin.** Requests must carry a `Host` header naming a loopback host
  (`localhost`, `*.localhost`, `127.0.0.1`, `::1`) — or, in network mode, the bound address itself.
  A bare LAN IP on a loopback bind is refused (DNS rebinding). Writes (`POST`, `PUT`, `PATCH`,
  `DELETE`) must also carry an `Origin` or `Referer` that matches the `Host` authority exactly
  (scheme, host and port); `Origin: null` is refused. GET requests that carry a foreign `Origin`
  or `Referer` are refused too. This applies on loopback as well — it is never skipped.
- **API keys stay with the host you chose.** Gemini, Anthropic, OpenAI and OpenRouter are pinned to
  their vendor endpoints; a `base_url` typed into Settings is ignored for them. A custom
  OpenAI-compatible endpoint may use any http(s) URL, but the key is sent only after you tick
  “Send my key to this host?” for that exact `scheme://host:port`; approvals are stored in the local
  database and can be revoked by unticking. Ollama never receives a key. The HTTP clients for the
  AI and search providers do not follow redirects, so a 3xx cannot carry a key to another server.
- **Where keys live.** The Settings session, an environment variable, or a `.env` file. “Remember”
  writes to `IDXRESEARCH_ENV` if set, otherwise `.env` in the data folder next to the database
  (`%LOCALAPPDATA%\idxresearch\.env` on Windows, `~/Library/Application Support/idxresearch/.env`
  on macOS, `~/.local/share/idxresearch/.env` on Linux). A `.env` left in the working folder or at
  `~/.idxresearch/.env` is still read once so existing installs keep working; move it to the data
  folder. Values are written double-quoted with escapes. On Unix the file is created with restricted
  permissions.
- **Browser hardening.** Pages carry a strict Content-Security-Policy: no inline scripts, no
  inline event handlers, `connect-src 'self'`, and framing limited to the app itself and local
  `blob:` PDFs. Scripts are served as static files.
- **Bounded inputs.** JSON bodies are capped at 1 MB, uploads at 100 MB per request and 50 MB per
  PDF (which must start with `%PDF-`); widget layouts are capped in depth, size and entry count;
  logos, QA questions and report exports are rate-limited and concurrency-limited.
- **Uploaded PDFs are parsed by the bundled Python worker with your user rights.** Treat unknown
  PDFs as untrusted input. Legacy data import skips symbolic links and stops on directory cycles.
- **Releases** include a SHA-256 file, and the build pins the Python PDF libraries and the Tauri
  CLI version.

