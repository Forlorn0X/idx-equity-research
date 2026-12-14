use std::collections::HashMap;
use std::path::{Path, PathBuf};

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
        }
    }
}

pub fn dotenv_path() -> PathBuf {
    if let Ok(p) = std::env::var("IDXRESEARCH_ENV") {
        return PathBuf::from(p);
    }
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
    local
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
                let v = v.trim().trim_matches('"').trim_matches('\'');
                map.insert(k.trim().to_string(), v.to_string());
            }
        }
    }
    map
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

/// Write/update KEY=VALUE in the .env file (created if missing). File is
/// written with restricted permissions on Unix.
pub fn write_dotenv_key(name: &str, value: &str) -> anyhow::Result<PathBuf> {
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
    let path = dotenv_path();
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let mut lines: Vec<String> = Vec::new();
    let mut found = false;
    if path.exists() {
        if let Ok(content) = std::fs::read_to_string(&path) {
            for line in content.lines() {
                let trimmed = line.trim();
                if trimmed.starts_with(&format!("{}=", clean_name))
                    || trimmed.starts_with(&format!("export {}=", clean_name))
                {
                    lines.push(format!("{}={}", clean_name, clean_val));
                    found = true;
                } else {
                    lines.push(line.to_string());
                }
            }
        }
    }
    if !found {
        lines.push(format!("{}={}", clean_name, clean_val));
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
