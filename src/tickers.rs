use crate::models::Market;

#[derive(Debug, Clone)]
pub struct TickerInfo {
    pub ticker: String,
    pub name: String,
    pub market: Market,
    pub yahoo_symbol: String,
    pub google_symbol: String,
    pub is_bank: bool,
    pub sector: String,
    pub peers: Vec<String>,
    pub aliases: Vec<String>,
    pub cik: Option<String>,
}

fn t(
    ticker: &str,
    name: &str,
    market: Market,
    is_bank: bool,
    sector: &str,
    peers: &[&str],
    aliases: &[&str],
    cik: Option<&str>,
) -> TickerInfo {
    let yahoo_symbol = match market {
        Market::Idx => format!("{}.JK", ticker),
        Market::Us => ticker.replace('.', "-"),
    };
    let google_symbol = match market {
        Market::Idx => format!("{}:IDX", ticker),
        Market::Us => format!("{}:NASDAQ", ticker),
    };
    TickerInfo {
        ticker: ticker.to_string(),
        name: name.to_string(),
        market,
        yahoo_symbol,
        google_symbol,
        is_bank,
        sector: sector.to_string(),
        peers: peers.iter().map(|s| s.to_string()).collect(),
        aliases: aliases.iter().map(|s| s.to_string()).collect(),
        cik: cik.map(|s| s.to_string()),
    }
}

pub fn lookup(ticker_raw: &str, market_hint: Option<Market>) -> Option<TickerInfo> {
    let raw = ticker_raw.trim().to_uppercase();
    let clean = raw
        .trim_end_matches(".JK")
        .trim_end_matches(":IDX")
        .replace('.', "-");
    let clean = clean.as_str();

    let idx: Vec<TickerInfo> = vec![
        t(
            "BBCA",
            "Bank Central Asia",
            Market::Idx,
            true,
            "banks",
            &["BBRI", "BMRI", "BBNI"],
            &["Bank Central Asia", "BCA"],
            None,
        ),
        t(
            "BBRI",
            "Bank Rakyat Indonesia",
            Market::Idx,
            true,
            "banks",
            &["BBCA", "BMRI", "BBNI"],
            &["Bank Rakyat Indonesia", "BRI"],
            None,
        ),
        t(
            "BMRI",
            "Bank Mandiri",
            Market::Idx,
            true,
            "banks",
            &["BBCA", "BBRI", "BBNI"],
            &["Bank Mandiri", "Mandiri"],
            None,
        ),
        t(
            "BBNI",
            "Bank Negara Indonesia",
            Market::Idx,
            true,
            "banks",
            &["BBCA", "BBRI", "BMRI"],
            &["Bank Negara Indonesia", "BNI"],
            None,
        ),
        t(
            "ICBP",
            "Indofood CBP Sukses Makmur",
            Market::Idx,
            false,
            "consumer-food",
            &["INDF", "MYOR", "GOOD"],
            &["Indofood CBP", "Indofood CBP Sukses Makmur"],
            None,
        ),
        t(
            "INDF",
            "Indofood Sukses Makmur",
            Market::Idx,
            false,
            "consumer-food",
            &["ICBP", "MYOR", "GOOD"],
            &["Indofood Sukses Makmur", "Indofood"],
            None,
        ),
        t(
            "MYOR",
            "Mayora Indah",
            Market::Idx,
            false,
            "consumer-food",
            &["ICBP", "INDF", "GOOD"],
            &["Mayora Indah", "Mayora"],
            None,
        ),
        t(
            "GOOD",
            "Garudafood Putra Putri Jaya",
            Market::Idx,
            false,
            "consumer-food",
            &["ICBP", "MYOR", "INDF"],
            &["Garudafood"],
            None,
        ),
        t(
            "TLKM",
            "Telkom Indonesia",
            Market::Idx,
            false,
            "telecom",
            &["EXCL", "ISAT"],
            &["Telkom Indonesia", "Telkom"],
            None,
        ),
        t(
            "ASII",
            "Astra International",
            Market::Idx,
            false,
            "conglomerate",
            &["INDF"],
            &["Astra International", "Astra"],
            None,
        ),
        t(
            "GOTO",
            "GoTo Gojek Tokopedia",
            Market::Idx,
            false,
            "tech",
            &[],
            &["GoTo Gojek Tokopedia", "GoTo"],
            None,
        ),
        t(
            "ANTM",
            "Aneka Tambang",
            Market::Idx,
            false,
            "mining-metals",
            &["MDKA", "INCO"],
            &["Aneka Tambang", "Antam"],
            None,
        ),
        t(
            "ADRO",
            "Adaro Energy",
            Market::Idx,
            false,
            "energy-coal",
            &["PTBA", "ITMG"],
            &["Adaro Energy", "Adaro"],
            None,
        ),
        t(
            "PTBA",
            "Bukit Asam",
            Market::Idx,
            false,
            "energy-coal",
            &["ADRO", "ITMG"],
            &["Bukit Asam"],
            None,
        ),
    ];
    let us: Vec<TickerInfo> = vec![
        t(
            "AAPL",
            "Apple Inc.",
            Market::Us,
            false,
            "tech-hardware",
            &["MSFT", "NVDA"],
            &["Apple"],
            Some("0000320193"),
        ),
        t(
            "MSFT",
            "Microsoft",
            Market::Us,
            false,
            "tech-software",
            &["AAPL", "NVDA"],
            &["Microsoft"],
            Some("0000789019"),
        ),
        t(
            "NVDA",
            "NVIDIA",
            Market::Us,
            false,
            "tech-semiconductor",
            &["AAPL", "MSFT"],
            &["NVIDIA"],
            Some("0001045810"),
        ),
        t(
            "JPM",
            "JPMorgan Chase",
            Market::Us,
            true,
            "banks",
            &["BAC", "WFC"],
            &["JPMorgan Chase", "JP Morgan"],
            Some("0000019617"),
        ),
        t(
            "BAC",
            "Bank of America",
            Market::Us,
            true,
            "banks",
            &["JPM", "WFC"],
            &["Bank of America"],
            Some("0000070858"),
        ),
        t(
            "WFC",
            "Wells Fargo",
            Market::Us,
            true,
            "banks",
            &["JPM", "BAC"],
            &["Wells Fargo"],
            Some("0000072971"),
        ),
        t(
            "BRK-B",
            "Berkshire Hathaway B",
            Market::Us,
            false,
            "conglomerate",
            &["JPM"],
            &["Berkshire Hathaway"],
            Some("0001067983"),
        ),
    ];

    let all: Vec<&TickerInfo> = idx.iter().chain(us.iter()).collect();
    match market_hint {
        Some(m) => {
            let pool: &[TickerInfo] = if m == Market::Idx { &idx } else { &us };
            if let Some(found) = pool.iter().find(|i| i.ticker == clean) {
                return Some(found.clone());
            }
            Some(generic(clean, m))
        }
        None => {
            if let Some(found) = all.iter().find(|i| i.ticker == clean) {
                return Some((*found).clone());
            }
            None
        }
    }
}

pub fn generic(ticker: &str, market: Market) -> TickerInfo {
    let is_idx_4 = market == Market::Idx;
    TickerInfo {
        ticker: ticker.to_string(),
        name: ticker.to_string(),
        market,
        yahoo_symbol: if is_idx_4 {
            format!("{}.JK", ticker)
        } else {
            ticker.replace('.', "-")
        },
        google_symbol: match market {
            Market::Idx => format!("{}:IDX", ticker),
            Market::Us => format!("{}:NASDAQ", ticker),
        },
        is_bank: false,
        sector: "general".to_string(),
        peers: vec![],
        aliases: vec![ticker.to_string()],
        cik: None,
    }
}

pub fn pilots() -> Vec<String> {
    [
        "BBCA", "BBRI", "BMRI", "BBNI", "ICBP", "TLKM", "AAPL", "JPM",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

pub fn liquid_idx() -> Vec<String> {
    [
        "BBCA", "BBRI", "BMRI", "BBNI", "TLKM", "ASII", "ICBP", "INDF", "GOTO", "ANTM",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}
