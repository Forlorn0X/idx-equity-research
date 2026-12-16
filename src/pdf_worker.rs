use crate::models::{FinancialStatement, Market};
use anyhow::{Context, Result};
use chrono::Datelike;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WorkerField {
    pub value: Option<f64>,
    pub page: Option<i64>,
    pub raw: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WorkerOutput {
    #[serde(default)]
    pub fields: HashMap<String, WorkerField>,
    #[serde(default)]
    pub scale: f64,
    #[serde(default)]
    pub currency: String,
    #[serde(default)]
    pub period_end: String,
    #[serde(default)]
    pub sections: HashMap<String, String>,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub pages: i64,
}

/// Canonical frozen sidecar filename; the release zip ships it next to the exe.
#[cfg(windows)]
const FROZEN_WORKER: &str = "idx-pdf-worker.exe";
#[cfg(not(windows))]
const FROZEN_WORKER: &str = "idx-pdf-worker";

/// Worker lookup order. Frozen sidecars come before a stray dev script, and
/// exe siblings come before CWD paths. Pure so the order is unit-testable.
fn candidate_paths_in(exe_dir: Option<&Path>, cwd: &Path) -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(dir) = exe_dir {
        v.push(dir.join(FROZEN_WORKER));
        v.push(dir.join("python-worker").join("worker.py"));
    }
    v.push(cwd.join(FROZEN_WORKER));
    v.push(cwd.join("python-worker").join("worker.py"));
    v
}

fn candidate_paths() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Ok(p) = std::env::var("IDX_PYTHON_WORKER") {
        v.push(PathBuf::from(p));
    }
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(Path::to_path_buf));
    let cwd = std::env::current_dir().unwrap_or_default();
    v.extend(candidate_paths_in(exe_dir.as_deref(), &cwd));
    v
}

pub fn locate_worker() -> Option<PathBuf> {
    candidate_paths().into_iter().find(|p| p.exists())
}

/// A frozen sidecar is a native binary; a dev worker is a .py script.
fn is_frozen_worker(worker: &Path) -> bool {
    worker.extension().map(|e| e == "exe").unwrap_or(false)
        || worker
            .file_stem()
            .and_then(|s| s.to_str())
            .map(|s| s.contains("idx-pdf-worker"))
            .unwrap_or(false)
}

fn python_candidates() -> Vec<String> {
    let mut v = Vec::new();
    if let Ok(p) = std::env::var("IDX_PYTHON") {
        v.push(p);
    }
    // Prefer the project's managed uv venv inside python-worker/.venv first
    for venv_py in [
        "python-worker/.venv/Scripts/python.exe",
        "python-worker/.venv/bin/python",
    ] {
        let pb = PathBuf::from(venv_py);
        if pb.exists() {
            v.push(pb.to_string_lossy().to_string());
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for rel in [
                "python-worker/.venv/Scripts/python.exe",
                "python-worker/.venv/bin/python",
            ] {
                let pb = dir.join(rel);
                if pb.exists() {
                    v.push(pb.to_string_lossy().to_string());
                }
            }
        }
    }
    v.push("python3".to_string());
    v.push("python".to_string());
    #[cfg(windows)]
    v.push("py".to_string());
    v
}

const WORKER_PROTOCOL: u32 = 1;
const VERSION_TIMEOUT: Duration = Duration::from_secs(20);
const TIMEOUT_FETCH: Duration = Duration::from_secs(180);
const TIMEOUT_EXTRACT: Duration = Duration::from_secs(60);
/// PID-wait timeout for PDF rendering only: a cold PyInstaller onefile start plus
/// a 30-page PyMuPDF Story render can approach a minute on slow machines. The
/// extraction timeout above stays tight on purpose.
const TIMEOUT_RENDER: Duration = Duration::from_secs(150);
/// The host parses stdout only from this marker on; warnings go to stderr.
const JSON_MARKER: &str = "IDXJSON:";

#[derive(Debug, Deserialize)]
struct WorkerVersion {
    #[serde(default)]
    protocol: u32,
    #[serde(default)]
    version: String,
}

#[derive(Debug, Clone)]
struct WorkerHandle {
    program: PathBuf,
    is_frozen: bool,
    /// Dev worker interpreter: (program, needs `-3`).
    python: Option<(String, bool)>,
}

fn pick_python() -> Option<(String, bool)> {
    for py in python_candidates() {
        let needs3 = py == "py";
        let mut c = std::process::Command::new(&py);
        if needs3 {
            c.arg("-3");
        }
        if c.arg("--version")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
        {
            return Some((py, needs3));
        }
    }
    None
}

/// Resolve the worker once per process: program, frozen flag, interpreter,
/// and the protocol handshake.
fn worker_handle() -> Result<&'static WorkerHandle> {
    static HANDLE: OnceLock<std::result::Result<WorkerHandle, String>> = OnceLock::new();
    match HANDLE.get_or_init(resolve_worker) {
        Ok(h) => Ok(h),
        Err(msg) => anyhow::bail!("{msg}"),
    }
}

fn resolve_worker() -> std::result::Result<WorkerHandle, String> {
    let program = locate_worker().ok_or_else(|| {
        "Python PDF worker not found. Run from repo root, set IDX_PYTHON_WORKER, \
         or install deps: cd python-worker && uv sync (see README)."
            .to_string()
    })?;
    let is_frozen = is_frozen_worker(&program);
    let python = if is_frozen {
        None
    } else {
        Some(pick_python().ok_or_else(|| {
            "No Python interpreter found for the PDF worker \
             (tried IDX_PYTHON, python-worker/.venv, python3, python, py)"
                .to_string()
        })?)
    };
    let handle = WorkerHandle {
        program,
        is_frozen,
        python,
    };
    check_worker_version(&handle)?;
    Ok(handle)
}

fn check_worker_version(h: &WorkerHandle) -> std::result::Result<(), String> {
    // A stale frozen sidecar cannot be fixed by the user at runtime, so a
    // mismatch is fatal there; a dev checkout may simply be mid-update.
    let strict = h.is_frozen;
    let mut cmd = worker_command(h);
    cmd.arg("--version");
    let out = match run_capture(cmd, VERSION_TIMEOUT) {
        Ok(out) => out,
        Err(e) => {
            let msg = format!("worker --version failed: {e}");
            if strict {
                return Err(msg);
            }
            eprintln!("warning: {msg} (continuing with dev worker)");
            return Ok(());
        }
    };
    match serde_json::from_slice::<WorkerVersion>(&out) {
        Ok(v) if v.protocol == WORKER_PROTOCOL => Ok(()),
        Ok(v) => {
            let msg = format!(
                "worker protocol {} does not match host protocol {} (worker version {}): \
                 update the worker or the app",
                v.protocol, WORKER_PROTOCOL, v.version
            );
            if strict {
                Err(msg)
            } else {
                eprintln!("warning: {msg} (continuing with dev worker)");
                Ok(())
            }
        }
        Err(_) => {
            let msg = "worker did not report a valid --version JSON".to_string();
            if strict {
                Err(msg)
            } else {
                eprintln!("warning: {msg} (continuing with dev worker)");
                Ok(())
            }
        }
    }
}

fn worker_command(h: &WorkerHandle) -> std::process::Command {
    let mut cmd = if h.is_frozen {
        std::process::Command::new(&h.program)
    } else {
        let (py, needs3) = h.python.as_ref().expect("dev worker has an interpreter");
        let mut c = std::process::Command::new(py);
        if *needs3 {
            c.arg("-3");
        }
        c.arg(&h.program);
        c
    };
    // Own process group so a timeout can kill the whole tree: PyInstaller
    // onefile spawns a child, and Child::kill alone leaves it running.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(CREATE_NEW_PROCESS_GROUP);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd
}

fn run_worker(args: &[OsString], timeout: Duration) -> Result<Vec<u8>> {
    let h = worker_handle()?;
    let mut cmd = worker_command(h);
    cmd.args(args);
    run_capture(cmd, timeout)
}

fn run_capture(mut cmd: std::process::Command, timeout: Duration) -> Result<Vec<u8>> {
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = cmd.spawn().context("spawning pdf worker")?;
    let mut stdout = child.stdout.take().context("worker stdout pipe")?;
    let mut stderr = child.stderr.take().context("worker stderr pipe")?;
    // Drain both pipes on threads: a large JSON payload fills the pipe buffer
    // and the worker would block forever writing while we wait for exit.
    let out_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf);
        buf
    });
    let err_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stderr.read_to_end(&mut buf);
        buf
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait().context("waiting for pdf worker")? {
            Some(status) => break status,
            None if Instant::now() >= deadline => {
                kill_tree(&mut child);
                let _ = child.wait();
                let _ = out_thread.join();
                let _ = err_thread.join();
                anyhow::bail!("pdf worker timed out after {}s", timeout.as_secs());
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    let stdout = out_thread.join().unwrap_or_default();
    let stderr = err_thread.join().unwrap_or_default();
    if !status.success() {
        let err = String::from_utf8_lossy(&stderr);
        anyhow::bail!("pdf worker failed ({status}): {}", tail(&err, 600));
    }
    Ok(stdout)
}

fn kill_tree(child: &mut std::process::Child) {
    let pid = child.id().to_string();
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("taskkill")
            .args(["/T", "/F", "/PID", pid.as_str()])
            .output();
    }
    #[cfg(unix)]
    {
        // The child leads its own process group, so -PID targets the group.
        let group = format!("-{pid}");
        let _ = std::process::Command::new("kill")
            .args(["-9", group.as_str()])
            .output();
    }
    let _ = child.kill();
}

/// Last `n` chars of a log, on a char boundary.
fn tail(s: &str, n: usize) -> String {
    let count = s.chars().count();
    s.chars().skip(count.saturating_sub(n)).collect()
}

fn parse_worker_json<T: serde::de::DeserializeOwned>(stdout: &[u8], what: &str) -> Result<T> {
    let text = String::from_utf8_lossy(stdout);
    let start = text
        .find(JSON_MARKER)
        .with_context(|| format!("{what} produced no {JSON_MARKER} marker"))?
        + JSON_MARKER.len();
    serde_json::from_str(text[start..].trim()).with_context(|| format!("parsing {what} JSON"))
}

fn apply_timeout(default: Duration, override_secs: Option<u64>) -> Duration {
    override_secs
        .filter(|s| *s > 0)
        .map(Duration::from_secs)
        .unwrap_or(default)
}

fn worker_timeout(default: Duration) -> Duration {
    let o = std::env::var("IDXRESEARCH_WORKER_TIMEOUT")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok());
    apply_timeout(default, o)
}

async fn run_blocking(args: Vec<OsString>, timeout: Duration) -> Result<Vec<u8>> {
    tokio::task::spawn_blocking(move || run_worker(&args, timeout))
        .await
        .context("pdf worker task panicked")?
}

/// Run the Python PDF worker on one PDF and parse its JSON output.
pub async fn extract_pdf(pdf_path: &Path) -> Result<WorkerOutput> {
    let pdf_abs = pdf_path
        .canonicalize()
        .unwrap_or_else(|_| pdf_path.to_path_buf());
    let args = vec![pdf_abs.into_os_string()];
    let stdout = run_blocking(args, worker_timeout(TIMEOUT_EXTRACT)).await?;
    parse_worker_json(&stdout, "pdf extraction")
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct IdxYearPdf {
    #[serde(default)]
    pub year: i64,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub title: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct IdxBundle {
    #[serde(default)]
    pub financial: Option<String>,
    #[serde(default)]
    pub financials: Vec<IdxYearPdf>,
    #[serde(default)]
    pub annual: Option<String>,
    #[serde(default)]
    pub esg: Option<String>,
    #[serde(default)]
    pub titles: HashMap<String, String>,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ExtractedChunk {
    #[serde(default)]
    pub doc_kind: String,
    #[serde(default)]
    pub page: i64,
    #[serde(default)]
    pub section: String,
    #[serde(default)]
    pub text: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SectionsOutput {
    #[serde(default)]
    pub sections: HashMap<String, String>,
    #[serde(default)]
    pub highlights: HashMap<String, Vec<String>>,
    #[serde(default)]
    pub chunks: Vec<ExtractedChunk>,
    #[serde(default)]
    pub pages: i64,
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// Ask the Python worker to discover + download IDX disclosure PDFs
/// (financial statements / annual report / sustainability) for a ticker.
/// Requires curl_cffi in the worker environment (see pyproject.toml).
pub async fn fetch_idx_bundle(ticker: &str, outdir: &std::path::Path) -> Result<IdxBundle> {
    let args = vec![
        OsString::from("--fetch-idx"),
        OsString::from(ticker.to_uppercase()),
        outdir.as_os_str().to_os_string(),
    ];
    let stdout = run_blocking(args, worker_timeout(TIMEOUT_FETCH)).await?;
    parse_worker_json(&stdout, "fetch-idx")
}

/// Download real official US / Global ADR filings via Python us_harvester:
/// - 5 years of official SEC EDGAR Audited Financial Statements PDFs
/// - Real official Annual Report (SEC Form ARS / IR Annual PDF / complete 10-K or 20-F)
/// - Real official corporate Sustainability / ESG Report PDF
pub async fn fetch_us_bundle(
    ticker: &str,
    cik: &str,
    outdir: &std::path::Path,
    domain: Option<&str>,
) -> Result<IdxBundle> {
    let mut args = vec![
        OsString::from("--fetch-us"),
        OsString::from(ticker.to_uppercase()),
        OsString::from(cik),
        outdir.as_os_str().to_os_string(),
    ];
    if let Some(d) = domain.map(str::trim).filter(|d| !d.is_empty()) {
        args.push(OsString::from(d));
    }
    let stdout = run_blocking(args, worker_timeout(TIMEOUT_FETCH)).await?;
    parse_worker_json(&stdout, "fetch-us")
}

/// Fast text-only section, page-cited highlights, and FTS5 chunk extraction
/// for Financial Statement, Annual Report, and Sustainability Report PDFs (~1-3s even on 600p PDFs).
pub async fn extract_pdf_intel(pdf_path: &Path, kind: &str) -> Result<SectionsOutput> {
    let pdf_abs = pdf_path
        .canonicalize()
        .unwrap_or_else(|_| pdf_path.to_path_buf());
    let args = vec![
        OsString::from("--extract-sections"),
        pdf_abs.into_os_string(),
        OsString::from(kind),
    ];
    let stdout = run_blocking(args, worker_timeout(TIMEOUT_EXTRACT)).await?;
    parse_worker_json(&stdout, "extract-sections")
}

/// Convenience wrapper returning only the extracted sections map.
pub async fn extract_pdf_sections(pdf_path: &Path, kind: &str) -> Result<HashMap<String, String>> {
    Ok(extract_pdf_intel(pdf_path, kind).await?.sections)
}

/// Render a clean multi-page institutional PDF dossier (financial / annual / esg)
/// from a verified JSON payload via the Python PyMuPDF worker.
///
/// The worker writes `out_pdf` itself, so a killed worker could leave a
/// truncated file at the cache path, which the caller would then treat as a
/// finished PDF. The worker therefore writes into a unique partial path, and
/// only a complete, well-formed PDF is renamed onto `out_pdf` atomically.
pub async fn render_filing_pdf(payload: &serde_json::Value, out_pdf: &Path) -> Result<()> {
    if let Some(parent) = out_pdf.parent() {
        let _ = tokio::fs::create_dir_all(parent).await;
    }
    let stamp = chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0);
    let json_path = out_pdf.with_extension(format!("req_{stamp}.json"));
    let partial = out_pdf.with_extension(format!("partial_{stamp}.pdf"));
    let json_bytes = serde_json::to_vec(payload)?;
    tokio::fs::write(&json_path, &json_bytes).await?;

    let args = vec![
        OsString::from("--render-pdf"),
        json_path.clone().into_os_string(),
        partial.clone().into_os_string(),
    ];
    let res = run_blocking(args, worker_timeout(TIMEOUT_RENDER)).await;
    let _ = tokio::fs::remove_file(&json_path).await;
    // The worker stages `<partial>.raw.pdf` and `<partial>.part` and removes the
    // raw file on success; clean any leftovers on every path. The names carry
    // this call's stamp, so nothing unrelated is touched.
    let raw_tmp = PathBuf::from(format!("{}.raw.pdf", partial.display()));
    let final_tmp = PathBuf::from(format!("{}.part", partial.display()));
    let _ = tokio::fs::remove_file(&raw_tmp).await;
    let _ = tokio::fs::remove_file(&final_tmp).await;
    if let Err(e) = res {
        let _ = tokio::fs::remove_file(&partial).await;
        return Err(e);
    }
    let bytes = tokio::fs::read(&partial)
        .await
        .context("reading rendered PDF")?;
    if !is_complete_pdf(&bytes) {
        let _ = tokio::fs::remove_file(&partial).await;
        anyhow::bail!("rendered file is not a complete PDF");
    }
    tokio::fs::rename(&partial, out_pdf)
        .await
        .context("moving rendered PDF into place")?;
    Ok(())
}

/// A real PDF starts with `%PDF` and ends with the `%%EOF` trailer (possibly
/// followed by whitespace). A truncated write fails one of the two checks.
fn is_complete_pdf(bytes: &[u8]) -> bool {
    if !bytes.starts_with(b"%PDF") || bytes.len() < 64 {
        return false;
    }
    let tail_start = bytes.len().saturating_sub(1024);
    let tail = String::from_utf8_lossy(&bytes[tail_start..]);
    tail.trim_end().ends_with("%%EOF")
}

fn getf(out: &WorkerOutput, key: &str) -> Option<f64> {
    out.fields.get(key).and_then(|f| f.value).map(|v| {
        // worker returns raw printed numbers; apply detected scale here
        let scale = if out.scale > 0.0 { out.scale } else { 1.0 };
        v * scale
    })
}

pub fn statement_from_worker(
    out: &WorkerOutput,
    ticker: &str,
    company_name: &str,
    market: Market,
    is_bank: bool,
    source: &str,
) -> FinancialStatement {
    let period_end = if out.period_end.is_empty() {
        format!("{}-12-31", chrono::Utc::now().year())
    } else {
        out.period_end.clone()
    };
    let fy: i64 = period_end
        .get(0..4)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let currency = if out.currency.is_empty() {
        match market {
            Market::Idx => "IDR".to_string(),
            Market::Us => "USD".to_string(),
        }
    } else {
        out.currency.clone()
    };
    let revenue = getf(out, "revenue");
    let gross_profit = getf(out, "gross_profit").or_else(|| match (revenue, getf(out, "cogs")) {
        (Some(r), Some(c)) => Some(r - c.abs()),
        _ => None,
    });
    let operating_income = getf(out, "operating_income");
    let depreciation = getf(out, "depreciation");
    let ebitda = getf(out, "ebitda").or_else(|| match (operating_income, depreciation) {
        (Some(o), Some(d)) => Some(o + d.abs()),
        (Some(o), None) => Some(o),
        _ => None,
    });
    FinancialStatement {
        ticker: ticker.to_uppercase(),
        company_name: company_name.to_string(),
        market,
        period_end,
        fiscal_year: fy,
        currency,
        is_bank,
        source: source.to_string(),
        field_sources: Default::default(),
        revenue,
        cogs: getf(out, "cogs"),
        gross_profit,
        operating_income,
        ebitda,
        depreciation,
        interest_expense: getf(out, "interest_expense"),
        interest_income: getf(out, "interest_income"),
        tax_expense: getf(out, "tax_expense"),
        pretax_income: getf(out, "pretax_income"),
        net_income: getf(out, "net_income"),
        other_income: getf(out, "other_income"),
        total_assets: getf(out, "total_assets"),
        total_liabilities: getf(out, "total_liabilities"),
        total_equity: getf(out, "total_equity"),
        cash: getf(out, "cash"),
        receivables: getf(out, "receivables"),
        inventory: getf(out, "inventory"),
        payables: getf(out, "payables"),
        total_debt: getf(out, "total_debt"),
        current_assets: getf(out, "current_assets"),
        current_liabilities: getf(out, "current_liabilities"),
        capex: getf(out, "capex"),
        cfo: getf(out, "cfo"),
        dividends_paid: getf(out, "dividends_paid"),
        // shares are an actual count, NOT scaled by money scale
        shares_outstanding: out.fields.get("shares_outstanding").and_then(|f| f.value),
        net_ppe: getf(out, "net_ppe"),
        loans: getf(out, "loans"),
        deposits: getf(out, "deposits"),
        operating_expense: getf(out, "operating_expense"),
        // Ratios (CAR/NPL) are fractions, not money — do not apply money scale.
        car: out.fields.get("car").and_then(|f| f.value),
        npl_gross: out.fields.get("npl_gross").and_then(|f| f.value),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidate_order_prefers_exe_siblings_and_frozen_binary() {
        let v = candidate_paths_in(Some(Path::new("app")), Path::new("work"));
        let names: Vec<String> = v
            .iter()
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .collect();
        assert_eq!(
            names,
            vec![
                format!("app/{FROZEN_WORKER}"),
                "app/python-worker/worker.py".to_string(),
                format!("work/{FROZEN_WORKER}"),
                "work/python-worker/worker.py".to_string(),
            ]
        );
    }

    #[test]
    fn exe_sibling_name_matches_release_zip_layout() {
        let v = candidate_paths_in(Some(Path::new("dist")), Path::new("."));
        assert_eq!(v[0], Path::new("dist").join(FROZEN_WORKER));
        #[cfg(windows)]
        assert_eq!(FROZEN_WORKER, "idx-pdf-worker.exe");
        #[cfg(unix)]
        assert_eq!(FROZEN_WORKER, "idx-pdf-worker");
    }

    #[test]
    fn no_exe_dir_still_checks_cwd() {
        let v = candidate_paths_in(None, Path::new("work"));
        assert_eq!(v.len(), 2);
        assert_eq!(v[0], Path::new("work").join(FROZEN_WORKER));
    }

    #[test]
    fn parses_json_only_after_marker() {
        let v: serde_json::Value =
            parse_worker_json(b"warning on stdout\nIDXJSON:{\"pages\": 2}\n", "test").unwrap();
        assert_eq!(v["pages"], 2);
        assert!(parse_worker_json::<serde_json::Value>(b"{\"pages\": 2}", "test").is_err());
    }

    #[test]
    fn timeout_override_wins_only_when_positive() {
        assert_eq!(
            apply_timeout(Duration::from_secs(60), None),
            Duration::from_secs(60)
        );
        assert_eq!(
            apply_timeout(Duration::from_secs(60), Some(5)),
            Duration::from_secs(5)
        );
        assert_eq!(
            apply_timeout(Duration::from_secs(60), Some(0)),
            Duration::from_secs(60)
        );
    }

    #[test]
    fn tail_is_char_safe_and_short() {
        assert_eq!(tail("abcdef", 3), "def");
        assert_eq!(tail("ab", 3), "ab");
        assert_eq!(tail("żółć", 2), "łć");
    }

    #[test]
    fn only_a_complete_pdf_counts() {
        let mut good = b"%PDF-1.7\n".to_vec();
        good.extend(std::iter::repeat_n(b'x', 200));
        good.extend_from_slice(b"\nstartxref\n0\n%%EOF\n");
        assert!(is_complete_pdf(&good));
        // A truncated write keeps the header but loses the trailer.
        let truncated = &good[..good.len() - 12];
        assert!(!is_complete_pdf(truncated));
        assert!(!is_complete_pdf(b"not a pdf"));
        assert!(!is_complete_pdf(b"%PDF-1.7 short"));
    }

    #[cfg(windows)]
    fn sleeper() -> std::process::Command {
        let mut c = std::process::Command::new("cmd");
        c.args(["/C", "ping -n 30 127.0.0.1 >nul"]);
        c
    }
    #[cfg(unix)]
    fn sleeper() -> std::process::Command {
        let mut c = std::process::Command::new("sleep");
        c.arg("30");
        c
    }

    #[test]
    fn run_capture_kills_a_hung_worker() {
        let t0 = Instant::now();
        let err = run_capture(sleeper(), Duration::from_millis(300)).unwrap_err();
        assert!(err.to_string().contains("timed out"), "{err}");
        assert!(t0.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn run_capture_returns_stdout_and_stderr_tail() {
        #[cfg(windows)]
        let (ok, bad) = {
            let mut ok = std::process::Command::new("cmd");
            ok.args(["/C", "echo hello"]);
            let mut bad = std::process::Command::new("cmd");
            bad.args(["/C", "echo boom 1>&2 & exit 3"]);
            (ok, bad)
        };
        #[cfg(unix)]
        let (ok, bad) = {
            let mut ok = std::process::Command::new("echo");
            ok.arg("hello");
            let mut bad = std::process::Command::new("sh");
            bad.args(["-c", "echo boom >&2; exit 3"]);
            (ok, bad)
        };
        let out = run_capture(ok, Duration::from_secs(10)).unwrap();
        assert_eq!(String::from_utf8_lossy(&out).trim(), "hello");
        let err = run_capture(bad, Duration::from_secs(10))
            .unwrap_err()
            .to_string();
        assert!(err.contains("boom"), "{err}");
    }
}
