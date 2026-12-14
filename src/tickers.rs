use crate::models::Market;
use serde::Serialize;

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
    pub domain: String,
    pub is_private: bool,
    pub private_note: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchHit {
    pub ticker: String,
    pub name: String,
    pub market: String,
    pub exchange: String,
    pub sector: String,
    pub is_private: bool,
    pub logo: String,
}

#[allow(clippy::too_many_arguments)]
fn t(
    ticker: &str,
    name: &str,
    market: Market,
    is_bank: bool,
    sector: &str,
    peers: &[&str],
    aliases: &[&str],
    cik: Option<&str>,
    domain: &str,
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
        domain: domain.to_string(),
        is_private: false,
        private_note: None,
    }
}

#[allow(clippy::too_many_arguments)]
fn priv_co(
    ticker: &str,
    name: &str,
    market: Market,
    sector: &str,
    peers: &[&str],
    aliases: &[&str],
    domain: &str,
    note: &str,
) -> TickerInfo {
    TickerInfo {
        ticker: ticker.to_string(),
        name: name.to_string(),
        market,
        yahoo_symbol: String::new(),
        google_symbol: String::new(),
        is_bank: false,
        sector: sector.to_string(),
        peers: peers.iter().map(|s| s.to_string()).collect(),
        aliases: aliases.iter().map(|s| s.to_string()).collect(),
        cik: None,
        domain: domain.to_string(),
        is_private: true,
        private_note: Some(note.to_string()),
    }
}

pub fn catalog() -> &'static [TickerInfo] {
    use std::sync::OnceLock;
    static CAT: OnceLock<Vec<TickerInfo>> = OnceLock::new();
    CAT.get_or_init(|| {
        vec![
            // ==================== IDX: BANKS & FINANCE ====================
            t("BBCA", "Bank Central Asia", Market::Idx, true, "banks", &["BBRI", "BMRI", "BBNI", "BRIS"], &["Bank Central Asia", "BCA"], None, "bca.co.id"),
            t("BBRI", "Bank Rakyat Indonesia", Market::Idx, true, "banks", &["BBCA", "BMRI", "BBNI", "BRIS"], &["Bank Rakyat Indonesia", "BRI"], None, "bri.co.id"),
            t("BMRI", "Bank Mandiri", Market::Idx, true, "banks", &["BBCA", "BBRI", "BBNI", "BRIS"], &["Bank Mandiri", "Mandiri"], None, "bankmandiri.co.id"),
            t("BBNI", "Bank Negara Indonesia", Market::Idx, true, "banks", &["BBCA", "BBRI", "BMRI", "BRIS"], &["Bank Negara Indonesia", "BNI"], None, "bni.co.id"),
            t("BRIS", "Bank Syariah Indonesia", Market::Idx, true, "banks", &["BBCA", "BBRI", "BMRI", "BBNI"], &["Bank Syariah Indonesia", "BSI"], None, "bankbsi.co.id"),
            t("BBTN", "Bank Tabungan Negara", Market::Idx, true, "banks", &["BBNI", "BBRI", "BRIS", "BNGA"], &["Bank Tabungan Negara", "BTN"], None, "btn.co.id"),
            t("BNGA", "Bank CIMB Niaga", Market::Idx, true, "banks", &["NISP", "BDMN", "BBNI", "BBTN"], &["CIMB Niaga", "Niaga"], None, "cimbniaga.co.id"),
            t("NISP", "Bank OCBC NISP", Market::Idx, true, "banks", &["BNGA", "BDMN", "BBCA", "BBNI"], &["OCBC NISP", "OCBC Indonesia"], None, "ocbc.id"),
            t("BDMN", "Bank Danamon Indonesia", Market::Idx, true, "banks", &["BNGA", "NISP", "BBNI", "BBTN"], &["Danamon"], None, "danamon.co.id"),
            t("ARTO", "Bank Jago", Market::Idx, true, "banks-digital", &["BBYB", "BBCA", "BRIS", "GOTO"], &["Bank Jago", "Jago"], None, "jago.com"),
            t("BBYB", "Bank Neo Commerce", Market::Idx, true, "banks-digital", &["ARTO", "BRIS", "BBTN"], &["Bank Neo Commerce", "Neo Bank"], None, "bankneocommerce.co.id"),

            // ==================== IDX: CONSUMER & PHARMA ====================
            t("ICBP", "Indofood CBP Sukses Makmur", Market::Idx, false, "consumer-food", &["INDF", "MYOR", "GOOD", "CPIN"], &["Indofood CBP", "Indomie"], None, "indofoodcbp.com"),
            t("INDF", "Indofood Sukses Makmur", Market::Idx, false, "consumer-food", &["ICBP", "MYOR", "GOOD", "UNVR"], &["Indofood"], None, "indofood.com"),
            t("MYOR", "Mayora Indah", Market::Idx, false, "consumer-food", &["ICBP", "INDF", "GOOD", "SIDO"], &["Mayora"], None, "mayora.com"),
            t("GOOD", "Garudafood Putra Putri Jaya", Market::Idx, false, "consumer-food", &["ICBP", "MYOR", "INDF", "CMRY"], &["Garudafood"], None, "garudafood.com"),
            t("CMRY", "Cisarua Mountain Dairy", Market::Idx, false, "consumer-food", &["ICBP", "MYOR", "GOOD", "ULTJ"], &["Cimory"], None, "cimory.com"),
            t("ULTJ", "Ultra Jaya Milk Industry", Market::Idx, false, "consumer-food", &["CMRY", "ICBP", "MYOR", "GOOD"], &["Ultrajaya", "Ultra Milk"], None, "ultrajaya.co.id"),
            t("UNVR", "Unilever Indonesia", Market::Idx, false, "consumer-staples", &["ICBP", "KLBF", "MYOR", "SIDO"], &["Unilever Indonesia", "Unilever"], None, "unilever.co.id"),
            t("KLBF", "Kalbe Farma", Market::Idx, false, "healthcare-pharma", &["SIDO", "MIKA", "HEAL", "UNVR"], &["Kalbe Farma", "Kalbe"], None, "kalbe.co.id"),
            t("SIDO", "Industri Jamu dan Farmasi Sido Muncul", Market::Idx, false, "healthcare-pharma", &["KLBF", "UNVR", "MYOR"], &["Sido Muncul", "Tolak Angin"], None, "sidomuncul.co.id"),
            t("MIKA", "Mitra Keluarga Karyasehat", Market::Idx, false, "healthcare", &["HEAL", "SILO", "KLBF"], &["Mitra Keluarga"], None, "mitrakeluarga.com"),
            t("HEAL", "Medikaloka Hermina", Market::Idx, false, "healthcare", &["MIKA", "SILO", "KLBF"], &["Hermina"], None, "herminahospitals.com"),
            t("SILO", "Siloam International Hospitals", Market::Idx, false, "healthcare", &["MIKA", "HEAL", "KLBF"], &["Siloam"], None, "siloamhospitals.com"),
            t("AMRT", "Sumber Alfaria Trijaya", Market::Idx, false, "consumer-retail", &["MAPI", "ACES", "MIDI", "LPPF"], &["Alfamart", "Alfaria"], None, "alfamart.co.id"),
            t("MAPI", "Mitra Adiperkasa", Market::Idx, false, "consumer-retail", &["ACES", "AMRT", "ERAA"], &["Mitra Adiperkasa", "MAP"], None, "map.co.id"),
            t("ACES", "Aspirasi Hidup Indonesia", Market::Idx, false, "consumer-retail", &["MAPI", "AMRT", "ERAA"], &["ACE Hardware Indonesia", "AZKO"], None, "ruparupa.com"),
            t("ERAA", "Erajaya Swasembada", Market::Idx, false, "consumer-retail", &["MAPI", "ACES", "AMRT"], &["Erajaya", "Erafone"], None, "erajaya.com"),
            t("CPIN", "Charoen Pokphand Indonesia", Market::Idx, false, "poultry-agri", &["JPFA", "ICBP", "INDF"], &["Charoen Pokphand"], None, "cp.co.id"),
            t("JPFA", "Japfa Comfeed Indonesia", Market::Idx, false, "poultry-agri", &["CPIN", "ICBP", "INDF"], &["Japfa"], None, "japfacomfeed.co.id"),
            t("HMSP", "Hanjaya Mandala Sampoerna", Market::Idx, false, "consumer-tobacco", &["GGRM", "UNVR", "ICBP"], &["Sampoerna"], None, "sampoerna.com"),
            t("GGRM", "Gudang Garam", Market::Idx, false, "consumer-tobacco", &["HMSP", "UNVR", "ICBP"], &["Gudang Garam"], None, "gudanggaramtbk.com"),

            // ==================== IDX: TELECOM, TOWERS & TECH ====================
            t("TLKM", "Telkom Indonesia", Market::Idx, false, "telecom", &["ISAT", "EXCL", "MTEL", "TOWR"], &["Telkom Indonesia", "Telkom", "Telkomsel"], None, "telkom.co.id"),
            t("ISAT", "Indosat Ooredoo Hutchison", Market::Idx, false, "telecom", &["TLKM", "EXCL", "TOWR", "TBIG"], &["Indosat", "IOH"], None, "ioh.co.id"),
            t("EXCL", "XL Axiata", Market::Idx, false, "telecom", &["TLKM", "ISAT", "TOWR", "TBIG"], &["XL Axiata", "XL"], None, "xlaxiata.co.id"),
            t("TOWR", "Sarana Menara Nusantara", Market::Idx, false, "telecom-towers", &["TBIG", "MTEL", "TLKM"], &["Protelindo", "Sarana Menara"], None, "ptsmn.co.id"),
            t("TBIG", "Tower Bersama Infrastructure", Market::Idx, false, "telecom-towers", &["TOWR", "MTEL", "TLKM"], &["Tower Bersama"], None, "tower-bersama.com"),
            t("MTEL", "Dayamitra Telekomunikasi", Market::Idx, false, "telecom-towers", &["TOWR", "TBIG", "TLKM"], &["Mitratel"], None, "mitratel.co.id"),
            t("GOTO", "GoTo Gojek Tokopedia", Market::Idx, false, "tech-internet", &["BUKA", "BELI", "EMTK", "TLKM"], &["GoTo", "Gojek", "Tokopedia"], None, "gotocompany.com"),
            t("BUKA", "Bukalapak.com", Market::Idx, false, "tech-internet", &["GOTO", "BELI", "EMTK"], &["Bukalapak"], None, "bukalapak.com"),
            t("BELI", "Global Digital Niaga", Market::Idx, false, "tech-internet", &["GOTO", "BUKA", "EMTK"], &["Blibli"], None, "blibli.com"),
            t("EMTK", "Elang Mahkota Teknologi", Market::Idx, false, "tech-internet", &["GOTO", "BUKA", "SCMA", "MNCN"], &["Emtek"], None, "emtek.co.id"),
            t("DCII", "DCI Indonesia", Market::Idx, false, "tech-datacenter", &["TLKM", "EMTK", "GOTO"], &["DCI Indonesia"], None, "dci-indonesia.com"),

            // ==================== IDX: ENERGY, MINING, MATERIALS & INDUSTRIALS ====================
            t("ASII", "Astra International", Market::Idx, false, "conglomerate", &["UNTR", "INDF", "AUTO", "SMGR"], &["Astra International", "Astra"], None, "astra.co.id"),
            t("UNTR", "United Tractors", Market::Idx, false, "energy-mining", &["ADRO", "ITMG", "PTBA", "ASII"], &["United Tractors"], None, "unitedtractors.com"),
            t("ADRO", "Alamtri Resources Indonesia (Adaro)", Market::Idx, false, "energy-coal", &["PTBA", "ITMG", "UNTR", "INDY"], &["Adaro Energy", "Adaro", "Alamtri"], None, "alamtri.com"),
            t("PTBA", "Bukit Asam", Market::Idx, false, "energy-coal", &["ADRO", "ITMG", "UNTR", "INDY"], &["Bukit Asam"], None, "ptba.co.id"),
            t("ITMG", "Indo Tambangraya Megah", Market::Idx, false, "energy-coal", &["ADRO", "PTBA", "UNTR", "INDY"], &["Indo Tambangraya", "ITM"], None, "itmg.co.id"),
            t("INDY", "Indika Energy", Market::Idx, false, "energy-coal", &["ADRO", "PTBA", "ITMG", "MEDC"], &["Indika Energy"], None, "indikaenergy.co.id"),
            t("PGAS", "Perusahaan Gas Negara", Market::Idx, false, "energy-oilgas", &["MEDC", "AKRA", "PGEO"], &["PGN", "Perusahaan Gas Negara"], None, "pgn.co.id"),
            t("MEDC", "Medco Energi Internasional", Market::Idx, false, "energy-oilgas", &["PGAS", "AKRA", "ADRO"], &["Medco Energi", "Medco"], None, "medcoenergi.com"),
            t("AKRA", "AKR Corporindo", Market::Idx, false, "energy-oilgas", &["PGAS", "MEDC", "UNTR"], &["AKR Corporindo", "AKR"], None, "akr.co.id"),
            t("PGEO", "Pertamina Geothermal Energy", Market::Idx, false, "energy-renewables", &["BREN", "PGAS", "MEDC"], &["Pertamina Geothermal"], None, "pge.pertamina.com"),
            t("BREN", "Barito Renewables Energy", Market::Idx, false, "energy-renewables", &["PGEO", "BRPT", "TPIA"], &["Barito Renewables"], None, "baritorenewables.co.id"),
            t("ANTM", "Aneka Tambang", Market::Idx, false, "mining-metals", &["INCO", "MDKA", "AMMN", "NCKL"], &["Aneka Tambang", "Antam"], None, "antam.com"),
            t("INCO", "Vale Indonesia", Market::Idx, false, "mining-metals", &["ANTM", "MDKA", "NCKL", "MBMA"], &["Vale Indonesia", "Vale"], None, "vale.com"),
            t("MDKA", "Merdeka Copper Gold", Market::Idx, false, "mining-metals", &["ANTM", "INCO", "AMMN", "MBMA"], &["Merdeka Copper Gold"], None, "merdekacoppergold.com"),
            t("AMMN", "Amman Mineral Internasional", Market::Idx, false, "mining-metals", &["MDKA", "ANTM", "INCO", "MBMA"], &["Amman Mineral"], None, "amman.co.id"),
            t("NCKL", "Trimegah Bangun Persada", Market::Idx, false, "mining-metals", &["INCO", "ANTM", "MBMA", "MDKA"], &["Harita Nickel"], None, "haritanickel.com"),
            t("MBMA", "Merdeka Battery Materials", Market::Idx, false, "mining-metals", &["NCKL", "INCO", "MDKA", "ANTM"], &["Merdeka Battery"], None, "merdekabattery.com"),
            t("TPIA", "Chandra Asri Pacific", Market::Idx, false, "materials-chem", &["BRPT", "INKP", "SMGR"], &["Chandra Asri"], None, "chandra-asri.com"),
            t("BRPT", "Barito Pacific", Market::Idx, false, "materials-chem", &["TPIA", "BREN", "INKP"], &["Barito Pacific"], None, "barito-pacific.com"),
            t("INKP", "Indah Kiat Pulp & Paper", Market::Idx, false, "materials-paper", &["TKIM", "TPIA", "SMGR"], &["Indah Kiat"], None, "asiapulppaper.com"),
            t("SMGR", "Semen Indonesia", Market::Idx, false, "materials-cement", &["INTP", "INKP", "ASII"], &["Semen Indonesia", "SIG"], None, "sig.id"),
            t("INTP", "Indocement Tunggal Prakarsa", Market::Idx, false, "materials-cement", &["SMGR", "INKP", "ASII"], &["Indocement", "Tiga Roda"], None, "indocement.co.id"),
            t("BSDE", "Bumi Serpong Damai", Market::Idx, false, "property", &["CTRA", "PWON", "SMRA"], &["BSD City", "Sinar Mas Land"], None, "bsdcity.com"),
            t("CTRA", "Ciputra Development", Market::Idx, false, "property", &["BSDE", "PWON", "SMRA"], &["Ciputra"], None, "ciputradevelopment.com"),
            t("PWON", "Pakuwon Jati", Market::Idx, false, "property", &["BSDE", "CTRA", "SMRA"], &["Pakuwon"], None, "pakuwonjati.com"),
            t("SMRA", "Summarecon Agung", Market::Idx, false, "property", &["BSDE", "CTRA", "PWON"], &["Summarecon"], None, "summarecon.com"),
            t("JSMR", "Jasa Marga", Market::Idx, false, "infrastructure", &["TLKM", "PGAS", "TOWR"], &["Jasa Marga"], None, "jasamarga.com"),

            // ==================== US: SEMICONDUCTORS ====================
            t("NVDA", "NVIDIA Corporation", Market::Us, false, "semiconductors", &["AMD", "AVGO", "INTC", "QCOM", "TSM"], &["NVIDIA", "Nvidia"], Some("0001045810"), "nvidia.com"),
            t("AMD", "Advanced Micro Devices", Market::Us, false, "semiconductors", &["NVDA", "INTC", "AVGO", "QCOM", "MRVL"], &["AMD", "Advanced Micro Devices"], Some("0000002488"), "amd.com"),
            t("AVGO", "Broadcom Inc.", Market::Us, false, "semiconductors", &["NVDA", "AMD", "QCOM", "TXN", "MRVL"], &["Broadcom"], Some("0001730168"), "broadcom.com"),
            t("INTC", "Intel Corporation", Market::Us, false, "semiconductors", &["AMD", "NVDA", "TSM", "TXN", "QCOM"], &["Intel"], Some("0000050863"), "intel.com"),
            t("QCOM", "Qualcomm Incorporated", Market::Us, false, "semiconductors", &["AVGO", "NVDA", "AMD", "TXN"], &["Qualcomm"], Some("0000804328"), "qualcomm.com"),
            t("TSM", "Taiwan Semiconductor (TSMC)", Market::Us, false, "semiconductors", &["NVDA", "INTC", "ASML", "AVGO"], &["TSMC", "Taiwan Semiconductor"], Some("0001046179"), "tsmc.com"),
            t("ASML", "ASML Holding", Market::Us, false, "semiconductors", &["TSM", "AMAT", "LRCX", "KLAC"], &["ASML"], Some("0000937966"), "asml.com"),
            t("MU", "Micron Technology", Market::Us, false, "semiconductors", &["AMD", "INTC", "NVDA", "TXN"], &["Micron"], Some("0000723125"), "micron.com"),
            t("TXN", "Texas Instruments", Market::Us, false, "semiconductors", &["AVGO", "QCOM", "INTC", "ADI"], &["Texas Instruments"], Some("0000097476"), "ti.com"),
            t("ARM", "Arm Holdings", Market::Us, false, "semiconductors", &["NVDA", "AMD", "QCOM", "AVGO"], &["ARM Holdings", "Arm"], Some("0001973239"), "arm.com"),

            // ==================== US: SOFTWARE, CLOUD & BIG TECH ====================
            t("MSFT", "Microsoft Corporation", Market::Us, false, "software-cloud", &["ORCL", "CRM", "ADBE", "GOOGL", "AMZN"], &["Microsoft"], Some("0000789019"), "microsoft.com"),
            t("AAPL", "Apple Inc.", Market::Us, false, "tech-hardware", &["MSFT", "GOOGL", "SONY", "DELL"], &["Apple"], Some("0000320193"), "apple.com"),
            t("GOOGL", "Alphabet Inc. (Google)", Market::Us, false, "internet-ai", &["META", "MSFT", "AMZN", "NFLX"], &["Google", "Alphabet"], Some("0001652044"), "abc.xyz"),
            t("GOOG", "Alphabet Inc. Class C", Market::Us, false, "internet-ai", &["META", "MSFT", "AMZN", "NFLX"], &["Google", "Alphabet"], Some("0001652044"), "abc.xyz"),
            t("AMZN", "Amazon.com Inc.", Market::Us, false, "ecommerce-cloud", &["MSFT", "GOOGL", "WMT", "META"], &["Amazon", "AWS"], Some("0001018724"), "amazon.com"),
            t("META", "Meta Platforms Inc.", Market::Us, false, "internet-ai", &["GOOGL", "NFLX", "SNAP", "AMZN"], &["Meta", "Facebook", "Instagram"], Some("0001326801"), "meta.com"),
            t("ORCL", "Oracle Corporation", Market::Us, false, "software-cloud", &["MSFT", "CRM", "SAP", "IBM"], &["Oracle"], Some("0001341439"), "oracle.com"),
            t("CRM", "Salesforce Inc.", Market::Us, false, "software-cloud", &["MSFT", "ORCL", "NOW", "ADBE"], &["Salesforce"], Some("0001108524"), "salesforce.com"),
            t("ADBE", "Adobe Inc.", Market::Us, false, "software-cloud", &["MSFT", "CRM", "NOW", "INTU"], &["Adobe"], Some("0000796343"), "adobe.com"),
            t("NOW", "ServiceNow Inc.", Market::Us, false, "software-cloud", &["CRM", "ORCL", "MSFT", "WDAY"], &["ServiceNow"], Some("0001373715"), "servicenow.com"),
            t("PLTR", "Palantir Technologies", Market::Us, false, "software-ai", &["SNOW", "CRM", "ORCL", "MSFT"], &["Palantir"], Some("0001321655"), "palantir.com"),
            t("SNOW", "Snowflake Inc.", Market::Us, false, "software-ai", &["PLTR", "ORCL", "MSFT", "CRM"], &["Snowflake"], Some("0001640147"), "snowflake.com"),
            t("IBM", "International Business Machines", Market::Us, false, "software-cloud", &["ORCL", "MSFT", "ACN", "CRM"], &["IBM"], Some("0000051143"), "ibm.com"),
            t("NFLX", "Netflix Inc.", Market::Us, false, "media-streaming", &["DIS", "META", "GOOGL", "WBD"], &["Netflix"], Some("0001065280"), "netflix.com"),
            t("UBER", "Uber Technologies", Market::Us, false, "internet-mobility", &["LYFT", "DASH", "ABNB", "AMZN"], &["Uber"], Some("0001543151"), "uber.com"),
            t("DELL", "Dell Technologies", Market::Us, false, "tech-hardware", &["HPQ", "AAPL", "HPE", "SMCI"], &["Dell"], Some("0001571996"), "dell.com"),
            t("SONY", "Sony Group Corporation", Market::Us, false, "tech-hardware", &["AAPL", "DIS", "NFLX"], &["Sony"], Some("0000313838"), "sony.com"),

            // ==================== US: BANKS, FINANCE & PAYMENTS ====================
            t("JPM", "JPMorgan Chase & Co.", Market::Us, true, "banks", &["BAC", "WFC", "C", "GS"], &["JPMorgan Chase", "JP Morgan"], Some("0000019617"), "jpmorganchase.com"),
            t("BAC", "Bank of America Corp.", Market::Us, true, "banks", &["JPM", "WFC", "C", "USB"], &["Bank of America", "BofA"], Some("0000070858"), "bankofamerica.com"),
            t("WFC", "Wells Fargo & Company", Market::Us, true, "banks", &["JPM", "BAC", "C", "USB"], &["Wells Fargo"], Some("0000072971"), "wellsfargo.com"),
            t("C", "Citigroup Inc.", Market::Us, true, "banks", &["JPM", "BAC", "WFC", "GS"], &["Citigroup", "Citi"], Some("0000831001"), "citigroup.com"),
            t("GS", "Goldman Sachs Group", Market::Us, true, "banks-investment", &["MS", "JPM", "BAC", "C"], &["Goldman Sachs"], Some("0000886982"), "goldmansachs.com"),
            t("MS", "Morgan Stanley", Market::Us, true, "banks-investment", &["GS", "JPM", "BAC", "BLK"], &["Morgan Stanley"], Some("0000895421"), "morganstanley.com"),
            t("BLK", "BlackRock Inc.", Market::Us, false, "asset-mgmt", &["MS", "GS", "SCHW", "JPM"], &["BlackRock"], Some("0001364742"), "blackrock.com"),
            t("V", "Visa Inc.", Market::Us, false, "payments", &["MA", "AXP", "PYPL", "SQ"], &["Visa"], Some("0001403161"), "visa.com"),
            t("MA", "Mastercard Incorporated", Market::Us, false, "payments", &["V", "AXP", "PYPL", "SQ"], &["Mastercard"], Some("0001141391"), "mastercard.com"),
            t("AXP", "American Express", Market::Us, false, "payments", &["V", "MA", "COF", "PYPL"], &["American Express", "Amex"], Some("0000004962"), "americanexpress.com"),
            t("PYPL", "PayPal Holdings", Market::Us, false, "payments", &["V", "MA", "SQ", "AXP"], &["PayPal"], Some("0001633917"), "paypal.com"),
            t("BRK-B", "Berkshire Hathaway Class B", Market::Us, false, "conglomerate", &["JPM", "BLK", "CB", "PGR"], &["Berkshire Hathaway"], Some("0001067983"), "berkshirehathaway.com"),

            // ==================== US: AUTO, EV, AEROSPACE & DEFENSE ====================
            t("TSLA", "Tesla Inc.", Market::Us, false, "auto-ev", &["RIVN", "F", "GM", "TM"], &["Tesla"], Some("0001318605"), "tesla.com"),
            t("RIVN", "Rivian Automotive", Market::Us, false, "auto-ev", &["TSLA", "F", "GM", "LCID"], &["Rivian"], Some("0001874178"), "rivian.com"),
            t("F", "Ford Motor Company", Market::Us, false, "auto-ev", &["GM", "TM", "TSLA", "STLA"], &["Ford"], Some("0000037996"), "ford.com"),
            t("GM", "General Motors", Market::Us, false, "auto-ev", &["F", "TM", "TSLA", "STLA"], &["General Motors"], Some("0001467858"), "gm.com"),
            t("TM", "Toyota Motor Corp.", Market::Us, false, "auto-ev", &["GM", "F", "TSLA", "HMC"], &["Toyota"], Some("0001094517"), "toyota.com"),
            t("RKLB", "Rocket Lab USA", Market::Us, false, "aerospace-space", &["LMT", "NOC", "LHX", "BA"], &["Rocket Lab"], Some("0001819994"), "rocketlabusa.com"),
            t("LMT", "Lockheed Martin", Market::Us, false, "aerospace-space", &["RTX", "NOC", "GD", "BA"], &["Lockheed Martin"], Some("0000936468"), "lockheedmartin.com"),
            t("RTX", "RTX Corporation", Market::Us, false, "aerospace-space", &["LMT", "NOC", "GD", "BA"], &["Raytheon", "RTX"], Some("0000101829"), "rtx.com"),
            t("NOC", "Northrop Grumman", Market::Us, false, "aerospace-space", &["LMT", "RTX", "GD", "BA"], &["Northrop Grumman"], Some("0001133421"), "northropgrumman.com"),
            t("BA", "The Boeing Company", Market::Us, false, "aerospace-space", &["LMT", "RTX", "GD", "NOC"], &["Boeing"], Some("0000012927"), "boeing.com"),

            // ==================== US: CONSUMER, RETAIL, HEALTH & ENERGY (NYSE) ====================
            t("WMT", "Walmart Inc.", Market::Us, false, "retail", &["COST", "TGT", "AMZN", "KR"], &["Walmart"], Some("0000104169"), "walmart.com"),
            t("COST", "Costco Wholesale", Market::Us, false, "retail", &["WMT", "TGT", "BJ", "AMZN"], &["Costco"], Some("0000909832"), "costco.com"),
            t("HD", "The Home Depot", Market::Us, false, "retail-home", &["LOW", "WMT", "COST"], &["Home Depot"], Some("0000354950"), "homedepot.com"),
            t("LOW", "Lowe's Companies", Market::Us, false, "retail-home", &["HD", "WMT", "COST"], &["Lowes"], Some("0000060667"), "lowes.com"),
            t("PG", "Procter & Gamble", Market::Us, false, "consumer-staples", &["CL", "KO", "PEP", "KMB"], &["Procter & Gamble", "P&G"], Some("0000080424"), "pg.com"),
            t("KO", "The Coca-Cola Company", Market::Us, false, "consumer-beverage", &["PEP", "MNST", "KDP", "PG"], &["Coca-Cola", "Coke"], Some("0000021344"), "coca-cola.com"),
            t("PEP", "PepsiCo Inc.", Market::Us, false, "consumer-beverage", &["KO", "MDLZ", "KDP", "PG"], &["PepsiCo", "Pepsi"], Some("0000077476"), "pepsico.com"),
            t("MCD", "McDonald's Corporation", Market::Us, false, "consumer-restaurants", &["SBUX", "YUM", "CMG", "QSR"], &["McDonalds"], Some("0000063908"), "mcdonalds.com"),
            t("SBUX", "Starbucks Corporation", Market::Us, false, "consumer-restaurants", &["MCD", "CMG", "YUM"], &["Starbucks"], Some("0000829224"), "starbucks.com"),
            t("DIS", "The Walt Disney Company", Market::Us, false, "media-streaming", &["NFLX", "CMCSA", "WBD", "PARA"], &["Disney"], Some("0001744489"), "thewaltdisneycompany.com"),
            t("NKE", "NIKE Inc.", Market::Us, false, "consumer-apparel", &["LULU", "DECK", "ADDYY"], &["Nike"], Some("0000320187"), "nike.com"),
            t("JNJ", "Johnson & Johnson", Market::Us, false, "healthcare-pharma", &["LLY", "PFE", "ABBV", "MRK"], &["Johnson & Johnson", "J&J"], Some("0000200406"), "jnj.com"),
            t("LLY", "Eli Lilly and Company", Market::Us, false, "healthcare-pharma", &["NVO", "JNJ", "ABBV", "MRK"], &["Eli Lilly"], Some("0000059478"), "lilly.com"),
            t("UNH", "UnitedHealth Group", Market::Us, false, "healthcare-managed", &["ELV", "CVS", "CI", "HUM"], &["UnitedHealth"], Some("0000731766"), "unitedhealthgroup.com"),
            t("ABBV", "AbbVie Inc.", Market::Us, false, "healthcare-pharma", &["JNJ", "LLY", "MRK", "PFE"], &["AbbVie"], Some("0001551152"), "abbvie.com"),
            t("MRK", "Merck & Co.", Market::Us, false, "healthcare-pharma", &["JNJ", "LLY", "PFE", "ABBV"], &["Merck"], Some("0000310158"), "merck.com"),
            t("PFE", "Pfizer Inc.", Market::Us, false, "healthcare-pharma", &["JNJ", "MRK", "ABBV", "BMY"], &["Pfizer"], Some("0000078003"), "pfizer.com"),
            t("XOM", "Exxon Mobil Corporation", Market::Us, false, "energy-oilgas", &["CVX", "COP", "SHEL", "SLB"], &["ExxonMobil", "Exxon"], Some("0000034088"), "exxonmobil.com"),
            t("CVX", "Chevron Corporation", Market::Us, false, "energy-oilgas", &["XOM", "COP", "SHEL", "EOG"], &["Chevron"], Some("0000093410"), "chevron.com"),
            t("COP", "ConocoPhillips", Market::Us, false, "energy-oilgas", &["XOM", "CVX", "EOG", "OXY"], &["ConocoPhillips"], Some("0001163165"), "conocophillips.com"),

            // ==================== NOTABLE PRIVATE / PRE-IPO COMPANIES ====================
            priv_co(
                "SPACEX",
                "SpaceX (Space Exploration Technologies)",
                Market::Us,
                "aerospace-space",
                &["RKLB", "LMT", "NOC", "BA"],
                &["SpaceX", "Starlink", "Space Exploration Technologies"],
                "spacex.com",
                "SpaceX is a privately held US company (not publicly listed on NYSE/NASDAQ), so live exchange share price and SEC 10-K filings do not exist. Below you can track recent news and benchmark against publicly traded aerospace & space peers.",
            ),
            priv_co(
                "ANTHROPIC",
                "Anthropic PBC",
                Market::Us,
                "ai-foundation-models",
                &["AMZN", "GOOGL", "MSFT", "NVDA", "META"],
                &["Anthropic", "Claude AI"],
                "anthropic.com",
                "Anthropic is a privately held AI safety & research company (not publicly listed on NYSE/NASDAQ), so live share price and SEC 10-K filings are unavailable. Below you can track news and benchmark against public AI & cloud hyperscaler peers.",
            ),
            priv_co(
                "OPENAI",
                "OpenAI",
                Market::Us,
                "ai-foundation-models",
                &["MSFT", "GOOGL", "META", "NVDA", "AMZN"],
                &["OpenAI", "ChatGPT"],
                "openai.com",
                "OpenAI is a privately held AI company (not publicly traded on NYSE/NASDAQ). Benchmark below against public AI & cloud peers.",
            ),
            priv_co(
                "STRIPE",
                "Stripe Inc.",
                Market::Us,
                "payments",
                &["V", "MA", "PYPL", "AXP"],
                &["Stripe"],
                "stripe.com",
                "Stripe is a privately held financial infrastructure company (not publicly traded). Benchmark below against public payments peers.",
            ),
            priv_co(
                "DATABRICKS",
                "Databricks Inc.",
                Market::Us,
                "software-ai",
                &["SNOW", "PLTR", "MSFT", "ORCL"],
                &["Databricks"],
                "databricks.com",
                "Databricks is a privately held data & AI company (not publicly traded). Benchmark below against public cloud data peers.",
            ),
            priv_co(
                "XAI",
                "xAI Corp.",
                Market::Us,
                "ai-foundation-models",
                &["NVDA", "MSFT", "GOOGL", "META"],
                &["xAI", "Grok"],
                "x.ai",
                "xAI is a privately held artificial intelligence company (not publicly traded). Benchmark below against public AI peers.",
            ),
            priv_co(
                "TRAVELOKA",
                "Traveloka",
                Market::Idx,
                "tech-internet",
                &["GOTO", "BUKA", "BELI", "EMTK"],
                &["Traveloka"],
                "traveloka.com",
                "Traveloka is a privately held Indonesian travel-tech company (not yet listed on IDX). Benchmark below against public IDX internet peers.",
            ),
            priv_co(
                "XENDIT",
                "Xendit",
                Market::Idx,
                "payments",
                &["GOTO", "ARTO", "BBCA", "BMRI"],
                &["Xendit"],
                "xendit.co",
                "Xendit is a privately held Indonesian fintech payment gateway (not yet listed on IDX). Benchmark below against public IDX fintech/bank peers.",
            ),
        ]
    })
}

pub fn lookup(ticker_raw: &str, market_hint: Option<Market>) -> Option<TickerInfo> {
    let raw = ticker_raw.trim().to_uppercase();
    let clean = raw
        .trim_end_matches(".JK")
        .trim_end_matches(":IDX")
        .replace('.', "-");
    let clean_str = clean.as_str();
    let all = catalog();

    // Direct ticker match (exact market if hinted)
    if let Some(m) = market_hint {
        if let Some(found) = all.iter().find(|i| i.ticker == clean_str && i.market == m) {
            return Some(found.clone());
        }
    }
    if let Some(found) = all.iter().find(|i| i.ticker == clean_str) {
        return Some(found.clone());
    }
    // Name/alias match (so typing "NVIDIA" or "SpaceX" or "Anthropic" resolves directly!)
    let low = ticker_raw.trim().to_lowercase();
    if !low.is_empty() {
        if let Some(found) = all.iter().find(|i| {
            i.name.to_lowercase() == low || i.aliases.iter().any(|a| a.to_lowercase() == low)
        }) {
            return Some(found.clone());
        }
    }
    market_hint.map(|m| generic(clean_str, m))
}

pub fn domain_for(ticker: &str) -> Option<String> {
    let clean = ticker.trim().to_uppercase();
    catalog()
        .iter()
        .find(|i| i.ticker == clean)
        .map(|i| i.domain.clone())
        .filter(|d| !d.is_empty())
}

/// Industry-based peer suggestions when a stock isn't in the curated catalog.
pub fn sector_peers(sector_or_industry: &str, market: Market, exclude: &str) -> Vec<String> {
    let s = sector_or_industry.to_lowercase();
    let excl = exclude.to_uppercase();
    let candidates: &[&str] = match market {
        Market::Idx => {
            if s.contains("bank") || s.contains("financ") {
                &["BBCA", "BBRI", "BMRI", "BBNI", "BRIS"]
            } else if s.contains("telecom") || s.contains("communic") {
                &["TLKM", "ISAT", "EXCL", "TOWR", "MTEL"]
            } else if s.contains("food") || s.contains("bever") || s.contains("consumer") {
                &["ICBP", "INDF", "MYOR", "UNVR", "AMRT"]
            } else if s.contains("coal")
                || s.contains("energy")
                || s.contains("oil")
                || s.contains("gas")
            {
                &["ADRO", "PTBA", "ITMG", "UNTR", "MEDC"]
            } else if s.contains("metal") || s.contains("mining") || s.contains("material") {
                &["ANTM", "INCO", "MDKA", "AMMN", "SMGR"]
            } else if s.contains("health") || s.contains("pharma") || s.contains("hosp") {
                &["KLBF", "MIKA", "HEAL", "SIDO", "SILO"]
            } else if s.contains("tech") || s.contains("internet") || s.contains("soft") {
                &["GOTO", "BUKA", "BELI", "EMTK", "DCII"]
            } else if s.contains("real") || s.contains("prop") {
                &["BSDE", "CTRA", "PWON", "SMRA"]
            } else {
                &["BBCA", "TLKM", "ASII", "ICBP"]
            }
        }
        Market::Us => {
            if s.contains("semi") || s.contains("chip") {
                &["NVDA", "AMD", "AVGO", "INTC", "QCOM", "TSM"]
            } else if s.contains("soft") || s.contains("cloud") || s.contains("saas") {
                &["MSFT", "ORCL", "CRM", "ADBE", "NOW"]
            } else if s.contains("internet")
                || s.contains("interactive")
                || s.contains("media")
                || s.contains("ai")
            {
                &["GOOGL", "META", "AMZN", "NFLX", "MSFT"]
            } else if s.contains("bank") || s.contains("capital") || s.contains("financ") {
                &["JPM", "BAC", "WFC", "C", "GS"]
            } else if s.contains("payment") || s.contains("credit") || s.contains("fintech") {
                &["V", "MA", "AXP", "PYPL"]
            } else if s.contains("auto") || s.contains("vehicle") {
                &["TSLA", "F", "GM", "TM", "RIVN"]
            } else if s.contains("aero") || s.contains("defense") || s.contains("space") {
                &["LMT", "RTX", "NOC", "BA", "RKLB"]
            } else if s.contains("oil") || s.contains("gas") || s.contains("energy") {
                &["XOM", "CVX", "COP"]
            } else if s.contains("health")
                || s.contains("pharma")
                || s.contains("bio")
                || s.contains("drug")
            {
                &["JNJ", "LLY", "ABBV", "MRK", "PFE", "UNH"]
            } else if s.contains("retail") || s.contains("merch") || s.contains("store") {
                &["WMT", "COST", "HD", "LOW", "AMZN"]
            } else if s.contains("consumer")
                || s.contains("bever")
                || s.contains("household")
                || s.contains("food")
            {
                &["PG", "KO", "PEP", "WMT", "COST"]
            } else if s.contains("hard") || s.contains("electr") || s.contains("tech") {
                &["AAPL", "MSFT", "DELL", "SONY", "NVDA"]
            } else {
                &["MSFT", "AAPL", "GOOGL", "AMZN"]
            }
        }
    };
    candidates
        .iter()
        .filter(|&&c| c != excl)
        .take(4)
        .map(|s| s.to_string())
        .collect()
}

pub fn generic(ticker: &str, market: Market) -> TickerInfo {
    let is_idx = market == Market::Idx;
    TickerInfo {
        ticker: ticker.to_string(),
        name: ticker.to_string(),
        market,
        yahoo_symbol: if is_idx {
            format!("{}.JK", ticker)
        } else {
            ticker.replace('.', "-")
        },
        google_symbol: match market {
            Market::Idx => format!("{}:IDX", ticker),
            Market::Us => format!("{}:NYSE", ticker),
        },
        is_bank: false,
        sector: "general".to_string(),
        peers: vec![],
        aliases: vec![ticker.to_string()],
        cik: None,
        domain: String::new(),
        is_private: false,
        private_note: None,
    }
}

pub fn search_local(query: &str, market_filter: Option<Market>, limit: usize) -> Vec<SearchHit> {
    let q = query.trim().to_lowercase();
    let mut scored: Vec<(i32, SearchHit)> = Vec::new();
    for info in catalog() {
        if let Some(mf) = market_filter {
            if info.market != mf {
                continue;
            }
        }
        let tl = info.ticker.to_lowercase();
        let nl = info.name.to_lowercase();
        let sl = info.sector.to_lowercase();
        let score = if q.is_empty() {
            10
        } else if tl == q {
            1000
        } else if tl.starts_with(&q) {
            800
        } else if nl == q || info.aliases.iter().any(|a| a.to_lowercase() == q) {
            750
        } else if nl.starts_with(&q)
            || info
                .aliases
                .iter()
                .any(|a| a.to_lowercase().starts_with(&q))
        {
            600
        } else if nl.contains(&q) || info.aliases.iter().any(|a| a.to_lowercase().contains(&q)) {
            400
        } else if tl.contains(&q) || sl.contains(&q) {
            250
        } else {
            0
        };
        if score > 0 {
            let exch = if info.is_private {
                "PRIVATE".to_string()
            } else if info.market == Market::Idx {
                "IDX".to_string()
            } else {
                "US".to_string()
            };
            scored.push((
                score,
                SearchHit {
                    ticker: info.ticker.clone(),
                    name: info.name.clone(),
                    market: info.market.as_str().to_string(),
                    exchange: exch,
                    sector: info.sector.clone(),
                    is_private: info.is_private,
                    logo: format!("/api/logo/{}", info.ticker),
                },
            ));
        }
    }
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.ticker.cmp(&b.1.ticker)));
    scored.into_iter().take(limit).map(|(_, h)| h).collect()
}

#[allow(dead_code)]
pub fn pilots() -> Vec<String> {
    [
        "BBCA", "BBRI", "BMRI", "BBNI", "ICBP", "TLKM", "NVDA", "MSFT", "AAPL", "JPM",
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

pub fn liquid_nyse() -> Vec<String> {
    [
        "JPM", "V", "WMT", "JNJ", "XOM", "UNH", "HD", "PG", "MA", "BAC", "KO", "DIS",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}
