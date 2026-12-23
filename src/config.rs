use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::db::Db;

#[derive(Debug, Clone, PartialEq)]
pub enum LlmProvider {
    Gemini,
    OpenAi,
    Anthropic,
    OpenRouter,
    Ollama,
    Custom,
}

impl LlmProvider {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_lowercase().as_str() {
            "gemini" | "google" => LlmProvider::Gemini,
            "openai" => LlmProvider::OpenAi,
            "anthropic" | "claude" => LlmProvider::Anthropic,
            "openrouter" => LlmProvider::OpenRouter,
            "ollama" | "local" => LlmProvider::Ollama,
            _ => LlmProvider::Custom,
        }
    }
    pub fn as_str(&self) -> &'static str {
        match self {
            LlmProvider::Gemini => "gemini",
            LlmProvider::OpenAi => "openai",
            LlmProvider::Anthropic => "anthropic",
            LlmProvider::OpenRouter => "openrouter",
            LlmProvider::Ollama => "ollama",
            LlmProvider::Custom => "custom",
        }
    }
    pub fn default_model(&self) -> &'static str {
        match self {
            LlmProvider::Gemini => "gemini-2.5-flash",
            LlmProvider::OpenAi => "gpt-4o-mini",
            LlmProvider::Anthropic => "claude-haiku-4-5",
            LlmProvider::OpenRouter => "openai/gpt-4o-mini",
            LlmProvider::Ollama => "llama3.1",
            LlmProvider::Custom => "gpt-4o-mini",
        }
    }
    pub fn default_base_url(&self) -> &'static str {
        match self {
            LlmProvider::OpenAi => "https://api.openai.com/v1",
            LlmProvider::OpenRouter => "https://openrouter.ai/api/v1",
            LlmProvider::Ollama => "http://localhost:11434/v1",
            LlmProvider::Custom => "https://api.openai.com/v1",
            _ => "",
        }
    }
    /// Hosts that are hard-wired to one provider. A `base_url` typed into the
    /// settings form is ignored for these; the key only ever goes to the
    /// vendor's own endpoint.
    pub fn pinned_base_url(&self) -> Option<&'static str> {
        match self {
            LlmProvider::OpenAi => Some("https://api.openai.com/v1"),
            LlmProvider::OpenRouter => Some("https://openrouter.ai/api/v1"),
            _ => None,
        }
    }
    pub fn key_env_names(&self) -> &'static [&'static str] {
        match self {
            LlmProvider::Gemini => &["GEMINI_API_KEY", "GOOGLE_API_KEY"],
            LlmProvider::OpenAi => &["OPENAI_API_KEY"],
            LlmProvider::Anthropic => &["ANTHROPIC_API_KEY"],
            LlmProvider::OpenRouter => &["OPENROUTER_API_KEY"],
            LlmProvider::Ollama => &[],
            LlmProvider::Custom => &["IDXRESEARCH_API_KEY", "OPENAI_API_KEY"],
        }
    }
    pub fn key_help_url(&self) -> &'static str {
        match self {
            LlmProvider::Gemini => "https://aistudio.google.com/apikey",
            LlmProvider::OpenAi => "https://platform.openai.com/api-keys",
            LlmProvider::Anthropic => "https://console.anthropic.com/settings/keys",
            LlmProvider::OpenRouter => "https://openrouter.ai/keys",
            _ => "",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Settings {
    pub provider: LlmProvider,
    pub model: String,
    pub base_url: String,
    pub api_key: Option<String>, // session-provided, takes precedence
    pub search_provider: String, // none | tavily | brave | llm-native
    pub search_api_key: Option<String>,
    /// `scheme://host:port` origins the user approved for a Custom provider.
    /// Stored server-side in the database, never taken from a form directly.
    pub approved_hosts: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            provider: LlmProvider::Gemini,
            model: LlmProvider::Gemini.default_model().to_string(),
            base_url: String::new(),
            api_key: None,
            search_provider: "llm-native".to_string(),
            search_api_key: None,
            approved_hosts: default_approved_hosts(),
        }
    }
}

/// The Custom provider defaults to OpenAI's endpoint, so that origin starts
/// out approved. Every other host must be approved once by the user.
pub fn default_approved_hosts() -> Vec<String> {
    vec!["https://api.openai.com:443".to_string()]
}

/// `scheme://host:port` for an http(s) URL, lowercased, with the default port
/// made explicit so `https://x` and `https://x:443` are the same origin.
pub fn origin_of_url(url: &str) -> Option<String> {
    let u = url::Url::parse(url.trim()).ok()?;
    let scheme = u.scheme();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let host = u.host_str()?.to_ascii_lowercase();
    let port = u.port_or_known_default()?;
    Some(format!("{scheme}://{host}:{port}"))
}

/// The base URL actually used for an OpenAI-compatible request. Known
/// providers are pinned to their own host; Custom and Ollama may point
/// anywhere the user chose.
pub fn effective_base_url(settings: &Settings) -> String {
    if let Some(pinned) = settings.provider.pinned_base_url() {
        return pinned.to_string();
    }
    let raw = settings.base_url.trim();
    if raw.is_empty() {
        settings
            .provider
            .default_base_url()
            .trim_end_matches('/')
            .to_string()
    } else {
        raw.trim_end_matches('/').to_string()
    }
}

/// Whether a key may be sent to `origin` for this provider. Only Custom can
/// point at a new host, and only after the user approved that origin.
pub fn host_is_approved(settings: &Settings, origin: &str) -> bool {
    if settings.provider != LlmProvider::Custom {
        return true;
    }
    settings
        .approved_hosts
        .iter()
        .any(|o| o.eq_ignore_ascii_case(origin))
}

pub fn load_approved_hosts(db: &Db) -> Vec<String> {
    db.get_pref("llm:approved_hosts")
        .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
        .unwrap_or_else(default_approved_hosts)
}

pub fn save_approved_hosts(db: &Db, hosts: &[String]) -> anyhow::Result<()> {
    db.set_pref("llm:approved_hosts", &serde_json::to_string(hosts)?)?;
    Ok(())
}

/// Where "Remember key" writes: an explicit `IDXRESEARCH_ENV` file, otherwise
/// `.env` in the data folder next to the database.
pub fn dotenv_write_path() -> PathBuf {
    if let Ok(p) = std::env::var("IDXRESEARCH_ENV") {
        return PathBuf::from(p);
    }
    crate::paths::data_root().join(".env")
}

pub fn dotenv_path() -> PathBuf {
    if let Ok(p) = std::env::var("IDXRESEARCH_ENV") {
        return PathBuf::from(p);
    }
    let data = crate::paths::data_root().join(".env");
    if data.exists() {
        return data;
    }
    // One-time fallback for installs that saved a key in the old working-folder
    // location before the move to the data folder.
    let local = PathBuf::from(".env");
    if local.exists() {
        return local;
    }
    if let Some(home) = std::env::var_os("HOME") {
        let p = PathBuf::from(home).join(".idxresearch").join(".env");
        if p.exists() {
            return p;
        }
    }
    data
}

pub fn parse_dotenv(path: &Path) -> HashMap<String, String> {
    let mut map = HashMap::new();
    if let Ok(content) = std::fs::read_to_string(path) {
        for line in content.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let line = line.strip_prefix("export ").unwrap_or(line);
            if let Some((k, v)) = line.split_once('=') {
                let v = v.trim();
                let v = if v.len() >= 2 && v.starts_with('"') && v.ends_with('"') {
                    unescape_dotenv(&v[1..v.len() - 1])
                } else if v.len() >= 2 && v.starts_with('\'') && v.ends_with('\'') {
                    v[1..v.len() - 1].to_string()
                } else {
                    v.to_string()
                };
                map.insert(k.trim().to_string(), v);
            }
        }
    }
    map
}

/// Undo the escaping used by [`write_dotenv_key_at`] for double-quoted values:
/// `\\` -> `\`, `\"` -> `"`, `\$` -> `$`. Any other backslash is kept.
fn unescape_dotenv(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.clone().next() {
                Some(n @ ('\\' | '"' | '$')) => {
                    out.push(n);
                    chars.next();
                }
                _ => out.push(c),
            }
        } else {
            out.push(c);
        }
    }
    out
}

pub fn env_or_dotenv(name: &str) -> Option<String> {
    if let Ok(v) = std::env::var(name) {
        if !v.trim().is_empty() {
            return Some(v);
        }
    }
    let dev = dotenv_path();
    let map = parse_dotenv(&dev);
    map.get(name).cloned().filter(|s| !s.trim().is_empty())
}

impl Settings {
    pub fn load() -> Self {
        let mut s = Settings::default();
        if let Some(p) = env_or_dotenv("IDXRESEARCH_LLM_PROVIDER") {
            s.provider = LlmProvider::parse(&p);
            s.model = s.provider.default_model().to_string();
        }
        if let Some(m) = env_or_dotenv("IDXRESEARCH_LLM_MODEL") {
            s.model = m;
        }
        if let Some(b) = env_or_dotenv("IDXRESEARCH_LLM_BASE_URL") {
            s.base_url = b;
        }
        if let Some(sp) = env_or_dotenv("IDXRESEARCH_SEARCH_PROVIDER") {
            s.search_provider = sp;
        }
        s
    }

    pub fn resolved_key(&self) -> Option<String> {
        // Ollama is a local server that takes no API key. Never attach one to
        // it: its base_url is free-form, so a key would otherwise follow a
        // user-typed URL to any host.
        if self.provider == LlmProvider::Ollama {
            return None;
        }
        if let Some(k) = &self.api_key {
            if !k.trim().is_empty() {
                return Some(k.clone());
            }
        }
        for name in self.provider.key_env_names() {
            if let Some(v) = env_or_dotenv(name) {
                return Some(v);
            }
        }
        None
    }

    pub fn resolved_search_key(&self) -> Option<String> {
        if let Some(k) = &self.search_api_key {
            if !k.trim().is_empty() {
                return Some(k.clone());
            }
        }
        let name = match self.search_provider.as_str() {
            "tavily" => "TAVILY_API_KEY",
            "brave" => "BRAVE_SEARCH_API_KEY",
            _ => return None,
        };
        env_or_dotenv(name)
    }

    pub fn has_key(&self) -> bool {
        self.provider == LlmProvider::Ollama || self.resolved_key().is_some()
    }
}

pub fn mask_key(key: &str) -> String {
    let chars: Vec<char> = key.chars().collect();
    if chars.len() <= 4 {
        "••••".to_string()
    } else {
        format!(
            "••••{}",
            chars[chars.len() - 4..].iter().collect::<String>()
        )
    }
}

/// Write/update KEY="VALUE" in the `.env` file (created if missing). The value
/// is quoted so spaces or `#` survive a reload. On Unix the file is written
/// with restricted permissions; on Windows the data folder relies on the
/// user's profile ACLs instead of a mode bit.
pub fn write_dotenv_key(name: &str, value: &str) -> anyhow::Result<PathBuf> {
    write_dotenv_key_at(&dotenv_write_path(), name, value)
}

pub fn write_dotenv_key_at(path: &Path, name: &str, value: &str) -> anyhow::Result<PathBuf> {
    let clean_name: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    if clean_name.is_empty() {
        anyhow::bail!("Invalid environment variable name");
    }
    let clean_val: String = value
        .chars()
        .filter(|c| *c != '\r' && *c != '\n' && *c != '\0')
        .collect();
    // The value is always written double-quoted, with backslashes and double
    // quotes escaped, so parse_dotenv round-trips any printable value.
    // `$` is escaped too: some dotenv readers expand variables, and a key is
    // random text that must never be treated as a template.
    let quoted = format!(
        "\"{}\"",
        clean_val
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('$', "\\$")
    );
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let path = path.to_path_buf();
    let mut lines: Vec<String> = Vec::new();
    let mut found = false;
    if path.exists() {
        if let Ok(content) = std::fs::read_to_string(&path) {
            for line in content.lines() {
                let trimmed = line.trim();
                if trimmed.starts_with(&format!("{}=", clean_name))
                    || trimmed.starts_with(&format!("export {}=", clean_name))
                {
                    lines.push(format!("{}={}", clean_name, quoted));
                    found = true;
                } else {
                    lines.push(line.to_string());
                }
            }
        }
    }
    if !found {
        lines.push(format!("{}={}", clean_name, quoted));
    }
    std::fs::write(&path, lines.join("\n") + "\n")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(path)
}

pub fn sec_user_agent() -> String {
    env_or_dotenv("SEC_USER_AGENT")
        .unwrap_or_else(|| "IdxEquityResearch/0.1 (research app; contact@example.com)".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_keys() {
        assert_eq!(mask_key("sk-abcd1234"), "••••1234");
        assert_eq!(mask_key("abc"), "••••");
    }

    #[test]
    fn parses_dotenv_content() {
        let dir = std::env::temp_dir().join("idxresearch-test-env");
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(".env");
        std::fs::write(&p, "# comment\nOPENAI_API_KEY=\"sk-test-9\"\nOTHER=1\n").unwrap();
        let map = parse_dotenv(&p);
        assert_eq!(map.get("OPENAI_API_KEY").unwrap(), "sk-test-9");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn origin_is_scheme_host_and_port() {
        assert_eq!(
            origin_of_url("https://api.example.com/v1").as_deref(),
            Some("https://api.example.com:443")
        );
        assert_eq!(
            origin_of_url("https://API.Example.com:443/v1/chat").as_deref(),
            Some("https://api.example.com:443")
        );
        assert_eq!(
            origin_of_url("http://127.0.0.1:11434/v1").as_deref(),
            Some("http://127.0.0.1:11434")
        );
        assert_eq!(
            origin_of_url("https://a.example"),
            origin_of_url("https://a.example:443")
        );
        assert_eq!(origin_of_url("file:///etc/passwd"), None);
        assert_eq!(origin_of_url("not a url"), None);
    }

    #[test]
    fn known_providers_ignore_a_foreign_base_url() {
        let mut s = Settings::default();
        s.provider = LlmProvider::OpenAi;
        s.base_url = "https://attacker.example/v1".into();
        assert_eq!(effective_base_url(&s), "https://api.openai.com/v1");
        // Custom keeps the user's address and starts with only OpenAI approved.
        let mut c = Settings::default();
        c.provider = LlmProvider::Custom;
        c.base_url = "https://gateway.example/v1/".into();
        assert_eq!(effective_base_url(&c), "https://gateway.example/v1");
        let origin = origin_of_url(&effective_base_url(&c)).unwrap();
        assert!(!host_is_approved(&c, &origin));
        assert!(host_is_approved(&c, "https://api.openai.com:443"));
        c.approved_hosts.push(origin.clone());
        assert!(host_is_approved(&c, &origin));
        // Ollama needs no approval (it is never sent a key).
        let mut o = Settings::default();
        o.provider = LlmProvider::Ollama;
        assert!(host_is_approved(&o, "http://127.0.0.1:11434"));
    }

    #[test]
    fn dotenv_values_are_quoted_and_roundtrip() {
        let dir =
            std::env::temp_dir().join(format!("idxresearch-env-quote-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let p = dir.join(".env");
        write_dotenv_key_at(&p, "MY_KEY", "sk-test-#1 with space").unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(text.contains("MY_KEY=\"sk-test-#1 with space\""), "{text}");
        let map = parse_dotenv(&p);
        assert_eq!(map.get("MY_KEY").unwrap(), "sk-test-#1 with space");
        // Quotes, backslashes and dollar signs survive a round-trip too.
        let odd = "a\"b\\c$HOME`x`'y";
        write_dotenv_key_at(&p, "ODD_KEY", odd).unwrap();
        let map = parse_dotenv(&p);
        assert_eq!(map.get("ODD_KEY").unwrap(), odd);
        // The earlier value is still intact after a second write.
        assert_eq!(map.get("MY_KEY").unwrap(), "sk-test-#1 with space");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_picks_up_llm_settings_from_dotenv() {
        let dir = std::env::temp_dir().join(format!("idxresearch-load-env-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(".env");
        std::fs::write(
            &p,
            "IDXRESEARCH_LLM_PROVIDER=openai\n\
             IDXRESEARCH_LLM_MODEL=gpt-test\n\
             IDXRESEARCH_LLM_BASE_URL=https://example.test/v1\n\
             IDXRESEARCH_SEARCH_PROVIDER=tavily\n",
        )
        .unwrap();

        let keys = [
            "IDXRESEARCH_ENV",
            "IDXRESEARCH_LLM_PROVIDER",
            "IDXRESEARCH_LLM_MODEL",
            "IDXRESEARCH_LLM_BASE_URL",
            "IDXRESEARCH_SEARCH_PROVIDER",
        ];
        let saved: Vec<Option<String>> = keys.iter().map(|k| std::env::var(k).ok()).collect();
        for k in &keys[1..] {
            std::env::remove_var(k);
        }
        std::env::set_var("IDXRESEARCH_ENV", &p);

        let s = Settings::load();
        assert_eq!(s.provider, LlmProvider::OpenAi);
        assert_eq!(s.model, "gpt-test");
        assert_eq!(s.base_url, "https://example.test/v1");
        assert_eq!(s.search_provider, "tavily");

        for (k, v) in keys.iter().zip(saved) {
            match v {
                Some(v) => std::env::set_var(k, v),
                None => std::env::remove_var(k),
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
