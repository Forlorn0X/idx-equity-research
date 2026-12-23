#![allow(clippy::type_complexity)]
#![allow(clippy::too_many_arguments)]
#![allow(clippy::field_reassign_with_default)]

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use idxresearch::{
    analysis, config, db, excel, llm,
    models::{Lang, Market},
    paths, web,
};
use std::path::PathBuf;
use std::time::Instant;

#[derive(Parser, Debug)]
#[command(
    name = "idxresearch",
    version,
    about = "IDX + US equity research: financials → annual report → ESG → model/DCF → thesis. Local-first, BYOK."
)]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand, Debug)]
enum Cmd {
    /// Generate a Markdown equity report (+ Excel model) for one ticker.
    Report {
        /// Ticker, e.g. BBCA, ICBP, AAPL, JPM
        ticker: String,
        /// Market: IDX or US (inferred for known tickers)
        #[arg(long)]
        market: Option<String>,
        /// Language: en | id | bilingual
        #[arg(long, default_value = "bilingual")]
        lang: String,
        /// Audited financial-statement PDF (required for IDX unless cached/uploaded)
        #[arg(long)]
        pdf: Option<PathBuf>,
        /// Annual report PDF (Layer 2 context) — optional
        #[arg(long)]
        annual_pdf: Option<PathBuf>,
        /// Sustainability report PDF (Layer 3) — optional
        #[arg(long)]
        esg_pdf: Option<PathBuf>,
        /// Revenue growth override for forecast (e.g. 0.08)
        #[arg(long)]
        growth: Option<f64>,
        /// WACC override (e.g. 0.11)
        #[arg(long)]
        wacc: Option<f64>,
        /// Terminal growth override (e.g. 0.03)
        #[arg(long)]
        terminal_g: Option<f64>,
        /// Skip AI narrative even if a key is configured
        #[arg(long)]
        no_llm: bool,
        /// Output directory
        #[arg(long, default_value = "outputs")]
        out_dir: PathBuf,
    },
    /// Launch the local web dashboard (browser UI served from this machine).
    Serve {
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        #[arg(long, default_value_t = 8787)]
        port: u16,
        #[arg(long)]
        no_open: bool,
        /// Allow listening on a non-loopback address. Every request then
        /// requires the per-run token printed at startup; there is no TLS.
        #[arg(long)]
        allow_network: bool,
    },
    /// Manage LLM API keys (BYOK). Stored in .env (gitignored) or env vars.
    Config {
        #[command(subcommand)]
        action: ConfigCmd,
    },
    /// Warm the cache for tickers (prices, SEC statements, news).
    Prefetch {
        /// Comma-separated tickers, e.g. BBCA,ICBP,AAPL
        tickers: String,
        #[arg(long)]
        market: Option<String>,
    },
}

#[derive(Subcommand, Debug)]
enum ConfigCmd {
    /// Set provider/model/key. Key may be passed via --key (prefer env or Settings UI).
    Set {
        #[arg(long, default_value = "gemini")]
        provider: String,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        key_env: Option<String>,
        #[arg(long)]
        base_url: Option<String>,
    },
    /// Show current configuration with masked key.
    Show,
    /// Test the configured LLM connection.
    Test,
}

fn parse_market(s: &Option<String>) -> Option<Market> {
    s.as_ref().map(|x| match x.trim().to_uppercase().as_str() {
        "US" | "USA" | "NASDAQ" | "NYSE" => Market::Us,
        _ => Market::Idx,
    })
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let data_root = paths::data_root();
    paths::ensure_dirs(&data_root)?;
    if paths::import_legacy_data(&data_root)? {
        eprintln!(
            "paths: imported the old data/ folder into {}",
            data_root.display()
        );
    }
    let database = db::Db::open()?;
    let settings = config::Settings::load();

    match cli.cmd {
        None => {
            // Default: launch dashboard
            web::serve(database, settings, "127.0.0.1".into(), 8787, true, false).await
        }
        Some(Cmd::Serve {
            host,
            port,
            no_open,
            allow_network,
        }) => web::serve(database, settings, host, port, !no_open, allow_network).await,
        Some(Cmd::Report {
            ticker,
            market,
            lang,
            pdf,
            annual_pdf,
            esg_pdf,
            growth,
            wacc,
            terminal_g,
            no_llm,
            out_dir,
        }) => {
            let t0 = Instant::now();
            let req = analysis::AnalysisRequest {
                ticker: ticker.clone(),
                market: parse_market(&market),
                lang: Lang::parse(&lang),
                pdf,
                annual_pdf,
                esg_pdf,
                growth_override: growth,
                wacc_override: wacc,
                terminal_override: terminal_g,
                use_llm: !no_llm,
            };
            let a = analysis::analyze(&database, &settings, &req).await?;
            let lang_s = Lang::parse(&lang).as_str().to_string();
            std::fs::create_dir_all(&out_dir)?;
            let md_path = out_dir.join(format!(
                "report_{}_{}_{}.md",
                a.info.ticker, a.latest.fiscal_year, lang_s
            ));
            let md = analysis::render_markdown(&a, Lang::parse(&lang));
            std::fs::write(&md_path, &md)?;
            let xlsx_path = out_dir.join(format!(
                "model_{}_{}.xlsx",
                a.info.ticker, a.latest.fiscal_year
            ));
            let secs = database
                .get_sections(&a.info.ticker, a.info.market)
                .unwrap_or_default();
            let mda_text = secs.get("mda").cloned().unwrap_or_default();
            let risk_text = secs.get("risk").cloned().unwrap_or_default();
            let esg_text = secs.get("sustainability").cloned().unwrap_or_default();
            if let Err(e) = excel::write_full_model(
                xlsx_path.to_str().context("non-UTF8 output path")?,
                &a,
                &mda_text,
                &risk_text,
                &esg_text,
            ) {
                eprintln!("warning: Excel export failed: {e}");
            }
            println!("Report : {}", md_path.display());
            println!("Excel  : {}", xlsx_path.display());
            println!(
                "Verdict: {} | weighted value {} vs price {}",
                a.valuation.verdict_en,
                a.valuation
                    .weighted_value
                    .map(|x| format!("{x:.2}"))
                    .unwrap_or_else(|| "n/a".into()),
                a.valuation
                    .current_price
                    .map(|x| format!("{x:.2}"))
                    .unwrap_or_else(|| "n/a".into())
            );
            println!(
                "Elapsed: {:.1}s ({} fiscal years used)",
                t0.elapsed().as_secs_f64(),
                a.statements.len()
            );
            Ok(())
        }
        Some(Cmd::Prefetch { tickers, market }) => {
            let mkt = parse_market(&market);
            for t in tickers.split(',') {
                let t = t.trim();
                if t.is_empty() {
                    continue;
                }
                let req = analysis::AnalysisRequest {
                    ticker: t.to_string(),
                    market: mkt,
                    lang: Lang::En,
                    use_llm: false,
                    ..Default::default()
                };
                match analysis::analyze(&database, &settings, &req).await {
                    Ok(_) => println!("{t}: cached ✓"),
                    Err(e) => println!("{t}: skipped ({e})"),
                }
            }
            Ok(())
        }
        Some(Cmd::Config { action }) => match action {
            ConfigCmd::Show => {
                let key = settings.resolved_key();
                println!("provider : {}", settings.provider.as_str());
                println!("model    : {}", settings.model);
                println!(
                    "base_url : {}",
                    if settings.base_url.is_empty() {
                        settings.provider.default_base_url()
                    } else {
                        &settings.base_url
                    }
                );
                println!(
                    "api_key  : {}",
                    key.as_deref()
                        .map(config::mask_key)
                        .unwrap_or_else(|| "(not set)".into())
                );
                println!(
                    "search   : {} ({})",
                    settings.search_provider,
                    settings
                        .resolved_search_key()
                        .as_deref()
                        .map(config::mask_key)
                        .unwrap_or_else(|| "(no key)".into())
                );
                println!("get a key: {}", settings.provider.key_help_url());
                Ok(())
            }
            ConfigCmd::Set {
                provider,
                model,
                key_env,
                base_url,
            } => {
                let p = config::LlmProvider::parse(&provider);
                config::write_dotenv_key("IDXRESEARCH_LLM_PROVIDER", p.as_str())?;
                if let Some(m) = model {
                    config::write_dotenv_key("IDXRESEARCH_LLM_MODEL", &m)?;
                }
                if let Some(b) = base_url {
                    config::write_dotenv_key("IDXRESEARCH_LLM_BASE_URL", &b)?;
                }
                if let Some(env_name) = key_env {
                    let val = std::env::var(&env_name)
                        .with_context(|| format!("environment variable {env_name} is not set"))?;
                    let target = p
                        .key_env_names()
                        .first()
                        .copied()
                        .unwrap_or("IDXRESEARCH_API_KEY");
                    config::write_dotenv_key(target, &val)?;
                    println!(
                        "Saved {} from env {} ({})",
                        target,
                        env_name,
                        config::mask_key(&val)
                    );
                }
                println!(
                    "Provider {} configured. Run `idxresearch config test` to verify.",
                    p.as_str()
                );
                Ok(())
            }
            ConfigCmd::Test => {
                let out = llm::test_connection(&settings).await?;
                println!("✓ {out}");
                Ok(())
            }
        },
    }
}
