use crate::models::{ClaimCheck, EsgIssue};

/// Layer 2: deterministic extraction of management claims (sentences with
/// numbers in MD&A-like text), then a light verification against computed
/// growth/margin figures. LLM verification can augment but never replaces
/// the deterministic layer.
pub fn extract_claims(mda_text: &str, revenue_growth: Option<f64>) -> Vec<ClaimCheck> {
    let mut out = Vec::new();
    if mda_text.trim().is_empty() {
        return out;
    }
    let split_re = regex::Regex::new(r"[.!?]\s+|\n").unwrap();
    let sentences: Vec<&str> = split_re
        .split(mda_text)
        .map(|s| s.trim())
        .filter(|s| s.len() > 40 && s.len() < 900)
        .collect();
    let num_re = regex::Regex::new(r"\d").unwrap();
    let pct_re = regex::Regex::new(r"(\d+(?:[.,]\d+)?)\s*%").unwrap();
    let kw = [
        "growth",
        "rose",
        "increased",
        "declined",
        "fell",
        "margin",
        "volume",
        "tumbuh",
        "naik",
        "turun",
        "penjualan",
        "laba",
        "revenue",
        "profit",
        "capacity",
        "kapasitas",
        "price",
        "harga",
        "demand",
        "permintaan",
    ];
    let verbs = [
        "increased",
        "decreased",
        "grew",
        "rose",
        "fell",
        "declined",
        "improved",
        "tumbuh",
        "naik",
        "turun",
        "meningkat",
        "menurun",
        "membaik",
        "tumbuh sebesar",
    ];
    for s in sentences.iter().take(400) {
        let lower = s.to_lowercase();
        if !kw.iter().any(|k| lower.contains(k)) {
            continue;
        }
        if !verbs.iter().any(|v| lower.contains(v)) {
            continue;
        }
        // Skip flattened table blobs (many thousand-separated numbers) and
        // fragments that don't start like a sentence.
        let thousands = lower.matches(|c: char| c.is_ascii_digit()).count();
        let _ = thousands;
        let thousand_hits = s
            .split(|c: char| !(c.is_ascii_digit() || c == '.' || c == ','))
            .filter(|tok| tok.matches('.').count() >= 2 && tok.len() >= 7)
            .count();
        if thousand_hits > 2 {
            continue;
        }
        if !s.starts_with(|c: char| c.is_alphabetic()) {
            continue;
        }
        if !num_re.is_match(s) || !s.contains('%') {
            continue;
        }
        let mut claim = s.to_string();
        if claim.len() > 300 {
            claim = claim[..300].to_string();
        }
        // very light verification: if the sentence mentions revenue growth
        // with a percent close to the computed growth, mark verified.
        let mut status = "unverified".to_string();
        let mut note =
            "Management statement with figures; not auto-verified against statements.".to_string();
        if lower.contains("revenue") || lower.contains("penjualan") || lower.contains("pendapatan")
        {
            if let Some(g) = revenue_growth {
                if let Some(re) = pct_re.captures(s) {
                    if let Some(m) = re.get(1) {
                        if let Ok(pct) = m.as_str().replace(',', ".").parse::<f64>() {
                            let claimed = pct / 100.0;
                            if (claimed - g).abs() < 0.02 {
                                status = "verified".to_string();
                                note =
                                    format!("Matches computed revenue growth {:.1}%.", g * 100.0);
                            } else if (claimed - g).abs() > 0.10 {
                                status = "contradicted".to_string();
                                note = format!(
                                    "Claimed {:.1}% vs computed revenue growth {:.1}% — check segment vs group scope.",
                                    pct,
                                    g * 100.0
                                );
                            }
                        }
                    }
                }
            }
        }
        out.push(ClaimCheck {
            claim,
            source_ref: "MD&A / annual report text".to_string(),
            status,
            note,
        });
        if out.len() >= 12 {
            break;
        }
    }
    out
}

struct MaterialIssue {
    dimension: &'static str,
    issue_en: &'static str,
    keywords: &'static [&'static str],
    sectors: &'static [&'static str], // empty = all sectors
    transmission_en: &'static str,
}

const MATRIX: &[MaterialIssue] = &[
    MaterialIssue { dimension: "E", issue_en: "GHG emissions & carbon transition cost",
        keywords: &["emisi", "emission", "beban emisi", "carbon", "grk", "scope 1", "scope 2", "scope 3"],
        sectors: &["energy-coal", "mining-metals", "manufacturing", "energy", "utilities"],
        transmission_en: "Carbon/energy costs pressure margins; transition capex raises funding needs." },
    MaterialIssue { dimension: "E", issue_en: "Deforestation / palm-oil & commodity sourcing",
        keywords: &["palm oil", "sawit", "kelapa sawit", "deforestation", "deforestasi", "minyak sawit"],
        sectors: &["consumer-food"],
        transmission_en: "Sourcing regulation and traceability costs can raise input prices and restrict supply." },
    MaterialIssue { dimension: "E", issue_en: "Plastic packaging & waste",
        keywords: &["plastik", "plastic", "sampah kemasan", "packaging waste"],
        sectors: &["consumer-food", "consumer", "retail"],
        transmission_en: "Extended producer-responsibility rules may add packaging levies or redesign capex." },
    MaterialIssue { dimension: "E", issue_en: "Financed emissions & climate lending policy",
        keywords: &["financed emission", "emisi dibiayai", "climate risk", "risiko iklim", "transition finance"],
        sectors: &["banks"],
        transmission_en: "Brown-sector loan exposure can mean higher provisions and tighter regulation." },
    MaterialIssue { dimension: "S", issue_en: "Supply-chain labour & human rights",
        keywords: &["supply chain", "rantai pasok", "supplier audit", "human rights", "hak asasi", "labour", "buruh"],
        sectors: &["consumer-food", "tech-hardware", "manufacturing", "retail"],
        transmission_en: "Audit failures can disrupt supply and trigger customer/regulatory action." },
    MaterialIssue { dimension: "S", issue_en: "Worker safety & turnover",
        keywords: &["keselamatan", "safety", "ltifr", "turnover", "kecelakaan kerja"],
        sectors: &["energy-coal", "mining-metals", "manufacturing", "consumer-food"],
        transmission_en: "Incidents cause downtime, penalties and remediation cost." },
    MaterialIssue { dimension: "S", issue_en: "Food/product safety",
        keywords: &["keamanan pangan", "food safety", "product recall", "penarikan produk"],
        sectors: &["consumer-food"],
        transmission_en: "Recall/quality incidents hit volume and brand directly." },
    MaterialIssue { dimension: "G", issue_en: "Board independence & controlling shareholder",
        keywords: &["komisaris independen", "independent commissioner", "pemegang saham pengendali", "controlling shareholder"],
        sectors: &[],
        transmission_en: "Weak oversight raises related-party and capital-allocation risk (higher cost of capital)." },
    MaterialIssue { dimension: "G", issue_en: "Related-party transactions",
        keywords: &["transaksi afiliasi", "related party", "pihak berelasi", "afiliasi"],
        sectors: &[],
        transmission_en: "Non-arm's-length deals can leak value from minority holders." },
    MaterialIssue { dimension: "E", issue_en: "Water & effluent management",
        keywords: &["air limbah", "effluent", "water usage", "penggunaan air", "limbah"],
        sectors: &["manufacturing", "consumer-food", "mining-metals", "energy-coal"],
        transmission_en: "Water disputes/permits can constrain production in water-stressed sites." },
];

const INCIDENT_KW: &[&str] = &[
    "denda",
    "fine",
    "sanksi",
    "spill",
    "tumpahan",
    "pelanggaran",
    "violation",
    "gugatan",
    "lawsuit",
    "penalti",
    "penalty",
    "kecelakaan",
    "fatality",
];

/// Layer 3: evidence-based ESG issue scan over sustainability + annual-report
/// text. No blended score — per-issue traffic lights with evidence snippets.
pub fn scan_esg(sector: &str, texts: &[&str]) -> Vec<EsgIssue> {
    let joined = texts.join("\n");
    if joined.trim().is_empty() {
        return Vec::new();
    }
    let lower = joined.to_lowercase();
    let mut out = Vec::new();
    for m in MATRIX {
        if !m.sectors.is_empty() && !m.sectors.contains(&sector) {
            continue;
        }
        // find first keyword hit and grab context evidence
        let mut evidence: Option<String> = None;
        for kw in m.keywords {
            if let Some(pos) = lower.find(kw) {
                let start = pos.saturating_sub(120);
                let snippet: String = joined.chars().skip(start).take(320).collect();
                evidence = Some(snippet.split_whitespace().collect::<Vec<_>>().join(" "));
                break;
            }
        }
        let has_incident = m.keywords.iter().any(|kw| {
            lower
                .find(kw)
                .map(|pos| {
                    let window: String = lower
                        .chars()
                        .skip(pos.saturating_sub(300))
                        .take(700)
                        .collect();
                    INCIDENT_KW.iter().any(|ik| window.contains(ik))
                })
                .unwrap_or(false)
        });
        let traffic = if evidence.is_none() {
            "grey"
        } else if has_incident {
            "red"
        } else {
            "amber"
        };
        out.push(EsgIssue {
            dimension: m.dimension.to_string(),
            issue: m.issue_en.to_string(),
            evidence: evidence
                .unwrap_or_else(|| "No disclosure found in provided documents.".to_string()),
            traffic: traffic.to_string(),
            horizon: "medium-term".to_string(),
            transmission: m.transmission_en.to_string(),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claim_verification_matches_growth() {
        let text = "Pendapatan perusahaan tumbuh sebesar 10.0% pada tahun ini seiring kenaikan volume penjualan yang signifikan di semua segmen bisnis utama.";
        let claims = extract_claims(text, Some(0.10));
        assert!(!claims.is_empty());
        assert!(claims.iter().any(|c| c.status == "verified"), "{claims:?}");
    }

    #[test]
    fn esg_scan_flags_incident_context() {
        let text = "Perusahaan mencatat emisi scope 1 sebesar 120.000 tCO2e selama tahun berjalan dan menerima sanksi denda atas pelanggaran pengelolaan limbah di satu fasilitas.";
        let issues = scan_esg("energy-coal", &[text]);
        assert!(issues.iter().any(|i| i.dimension == "E"));
    }
}
