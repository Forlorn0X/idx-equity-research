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

- The dashboard binds to `127.0.0.1` by default. There is no login. Anyone who can reach the
  address can use it, so do not expose it to an untrusted network (`--host 0.0.0.0` prints a
  warning).
- Requests are accepted only from local host names or bare IP addresses, and a foreign `Origin`
  or `Referer` is refused. This stops a web page open in your browser from posting to the local
  server.
- API keys live in the Settings session, an environment variable, or a local `.env` file. They are
  never sent anywhere except the provider you choose.
- Uploaded PDFs are parsed by the bundled Python worker with your user rights. Treat unknown PDFs
  as untrusted input.
- Release zips include a SHA-256 file.
