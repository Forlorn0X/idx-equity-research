use crate::models::{FinancialStatement, Market};
use anyhow::{Context, Result};
use chrono::Datelike;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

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

fn candidate_paths() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Ok(p) = std::env::var("IDX_PYTHON_WORKER") {
        v.push(PathBuf::from(p));
    }
    // sibling of the running executable: python-worker/worker.py or frozen sidecar
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            v.push(dir.join("python-worker").join("worker.py"));
            v.push(dir.join("idx-pdf-worker.exe"));
            v.push(dir.join("idx-pdf-worker"));
        }
    }
    v.push(PathBuf::from("python-worker/worker.py"));
    v.push(PathBuf::from("idx-pdf-worker.exe"));
    v.push(PathBuf::from("idx-pdf-worker"));
    v
}

pub fn locate_worker() -> Option<PathBuf> {
    candidate_paths().into_iter().find(|p| p.exists())
}

fn python_candidates() -> Vec<String> {
    let mut v = Vec::new();
    if let Ok(p) = std::env::var("IDX_PYTHON") {
        v.push(p);
    }
    v.push("python3".to_string());
    v.push("python".to_string());
    #[cfg(windows)]
    v.push("py".to_string());
    v
}

/// Run the Python PDF worker on one PDF and parse its JSON output.
pub async fn extract_pdf(pdf_path: &Path) -> Result<WorkerOutput> {
    let worker = locate_worker().context(
        "Python PDF worker not found. Run from repo root, set IDX_PYTHON_WORKER, \
         or install deps: cd python-worker && uv sync (see README).",
    )?;
    let is_frozen = worker.extension().map(|e| e == "exe").unwrap_or(false)
        || worker
            .file_stem()
            .and_then(|s| s.to_str())
            .map(|s| s.contains("idx-pdf-worker"))
            .unwrap_or(false);

    let pdf_abs = pdf_path
        .canonicalize()
        .unwrap_or_else(|_| pdf_path.to_path_buf());

    let run = move |worker: PathBuf, pdf_abs: PathBuf, is_frozen: bool| -> Result<Vec<u8>> {
        let mut cmd;
        if is_frozen {
            cmd = std::process::Command::new(&worker);
            cmd.arg(&pdf_abs);
        } else {
            // try python candidates in order
            let mut last_err = String::new();
            for py in python_candidates() {
                let mut c = std::process::Command::new(&py);
                if py == "py" {
                    c.arg("-3");
                }
                c.arg(&worker).arg(&pdf_abs);
                match c.output() {
                    Ok(out) if out.status.success() => {
                        return Ok::<Vec<u8>, anyhow::Error>(out.stdout)
                    }
                    Ok(out) => {
                        last_err = format!(
                            "{} exited {}: {}",
                            py,
                            out.status,
                            &String::from_utf8_lossy(&out.stderr)[..600.min(out.stderr.len())]
                        );
                    }
                    Err(e) => last_err = format!("{py}: {e}"),
                }
            }
            anyhow::bail!("Python worker failed ({})", last_err);
        }
        let out = cmd.output().context("spawning frozen pdf worker")?;
        if !out.status.success() {
            anyhow::bail!(
                "pdf worker failed: {}",
                &String::from_utf8_lossy(&out.stderr)[..600.min(out.stderr.len())]
            );
        }
        Ok(out.stdout)
    };

    let stdout = tokio::task::spawn_blocking(move || run(worker, pdf_abs, is_frozen))
        .await
        .context("pdf worker task panicked")??;
    let text = String::from_utf8_lossy(&stdout).to_string();
    // worker must print exactly one JSON object on stdout
    let start = text.find('{').context("worker produced no JSON")?;
    let parsed: WorkerOutput =
        serde_json::from_str(&text[start..]).context("parsing worker JSON output")?;
    Ok(parsed)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct IdxBundle {
    #[serde(default)]
    pub financial: Option<String>,
    #[serde(default)]
    pub annual: Option<String>,
    #[serde(default)]
    pub esg: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

/// Ask the Python worker to discover + download IDX disclosure PDFs
/// (financial statements / annual report / sustainability) for a ticker.
/// Requires curl_cffi in the worker environment (see pyproject.toml).
pub async fn fetch_idx_bundle(ticker: &str, outdir: &std::path::Path) -> Result<IdxBundle> {
    let worker = locate_worker().context("Python PDF worker not found for IDX bundle fetch")?;
    let is_frozen = worker.extension().map(|e| e == "exe").unwrap_or(false)
        || worker
            .file_stem()
            .and_then(|s| s.to_str())
            .map(|s| s.contains("idx-pdf-worker"))
            .unwrap_or(false);
    let ticker_owned = ticker.to_uppercase();
    let outdir_owned = outdir.to_path_buf();
    let run = move |worker: PathBuf, is_frozen: bool| -> Result<Vec<u8>> {
        if is_frozen {
            let out = std::process::Command::new(&worker)
                .arg("--fetch-idx")
                .arg(&ticker_owned)
                .arg(&outdir_owned)
                .output()
                .context("spawning frozen pdf worker (fetch-idx)")?;
            if !out.status.success() {
                anyhow::bail!(
                    "fetch-idx failed: {}",
                    &String::from_utf8_lossy(&out.stderr)[..600.min(out.stderr.len())]
                );
            }
            return Ok(out.stdout);
        }
        let mut last_err = String::new();
        for py in python_candidates() {
            let mut c = std::process::Command::new(&py);
            if py == "py" {
                c.arg("-3");
            }
            c.arg(&worker)
                .arg("--fetch-idx")
                .arg(&ticker_owned)
                .arg(&outdir_owned);
            match c.output() {
                Ok(out) if out.status.success() => return Ok(out.stdout),
                Ok(out) => {
                    last_err = format!(
                        "{} exited {}: {}",
                        py,
                        out.status,
                        String::from_utf8_lossy(&out.stderr)[..600.min(out.stderr.len())]
                            .to_string()
                    );
                }
                Err(e) => last_err = format!("{py}: {e}"),
            }
        }
        anyhow::bail!("fetch-idx worker failed ({})", last_err)
    };
    let stdout = tokio::task::spawn_blocking(move || run(worker, is_frozen))
        .await
        .context("fetch-idx worker task panicked")??;
    let text = String::from_utf8_lossy(&stdout).to_string();
    let start = text.find('{').context("fetch-idx produced no JSON")?;
    let parsed: IdxBundle =
        serde_json::from_str(&text[start..]).context("parsing fetch-idx JSON")?;
    Ok(parsed)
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
