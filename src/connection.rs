// One endpoint resolver for the editor, Keychain and every model request.
use reqwest::Url;
pub const PROVIDERS: [(&str, &str, &str); 4] = [
    ("OpenAI", "gpt-6.3-astra", "https://api.openai.com/v1"),
    (
        "DeepSeek",
        "deepseek-flash",
        "https://api.deepseek.com/chat/completions",
    ),
    (
        "智谱 GLM",
        "glm-5.4",
        "https://open.bigmodel.cn/api/paas/v4",
    ),
    ("本地网关", "deepseek-flash", "http://127.0.0.1:8777/v1"),
];
pub const CUSTOM: usize = PROVIDERS.len();

pub fn endpoint(input: &str) -> Result<Url, String> {
    let raw = input.trim();
    if raw.is_empty() {
        return Err("请填写 API Host".into());
    }
    if raw.len() > 2048
        || raw
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
        || !raw.contains("://")
    {
        return Err("请填写完整的 http:// 或 https:// 地址".into());
    }
    let mut url = Url::parse(raw).map_err(|_| "API Host 格式有误")?;
    if url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("地址中不能包含账号、密钥、查询参数或片段".into());
    }
    if url.scheme() != "https" && !(url.scheme() == "http" && local(&url)) {
        return Err("远程地址请使用 HTTPS，本机可用 HTTP".into());
    }
    let path = url.path().trim_end_matches('/');
    let resolved = if path.is_empty() {
        "/v1/chat/completions".into()
    } else if path.ends_with("/chat/completions") {
        path.to_string()
    } else {
        format!("{path}/chat/completions")
    };
    url.set_path(&resolved);
    Ok(url)
}
pub fn local(url: &Url) -> bool {
    matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub host: String,
    pub model: String,
    pub url: Url,
    pub effort: usize,
}
impl Profile {
    pub fn efforts(&self) -> &'static [(&'static str, &'static str)] {
        if self.model.to_ascii_lowercase().contains("deepseek")
            || self.url.host_str() == Some("api.deepseek.com")
        {
            &[
                ("推理 · 默认", ""),
                ("推理 · 低", "low"),
                ("推理 · 高", "high"),
                ("推理 · 最高", "max"),
            ]
        } else {
            &[
                ("推理 · 默认", ""),
                ("推理 · 低", "low"),
                ("推理 · 中", "medium"),
                ("推理 · 高", "high"),
            ]
        }
    }
    pub fn effort_value(&self) -> &'static str {
        self.efforts().get(self.effort).map_or("", |e| e.1)
    }

    pub fn new(host: &str, model: &str) -> Result<Self, String> {
        let url = endpoint(host)?;
        let model = model.trim();
        if model.is_empty() || model.chars().any(char::is_control) {
            return Err("请填写有效的 Model".into());
        }
        Ok(Self {
            host: host.trim().trim_end_matches('/').into(),
            model: model.into(),
            url,
            effort: 0,
        })
    }
    pub fn restore(legacy_index: isize, host: Option<String>, model: Option<String>) -> Self {
        let legacy = Self::preset(legacy_index.clamp(0, 2) as usize);
        Self::new(
            host.as_deref().unwrap_or(&legacy.host),
            model.as_deref().unwrap_or(&legacy.model),
        )
        .unwrap_or(legacy)
    }
    pub fn preset(index: usize) -> Self {
        let (_, model, host) = PROVIDERS[index];
        Self::new(host, model).expect("valid built-in preset")
    }
    pub fn preset_id(url: &Url) -> usize {
        PROVIDERS
            .iter()
            .position(|(_, _, h)| endpoint(h).as_ref() == Ok(url))
            .unwrap_or(CUSTOM)
    }
    pub fn name(&self) -> &'static str {
        PROVIDERS
            .get(Self::preset_id(&self.url))
            .map(|p| p.0)
            .unwrap_or(if local(&self.url) {
                "本地网关"
            } else {
                "自定义"
            })
    }
    pub fn models_url(&self) -> Url {
        let mut url = self.url.clone();
        let prefix = url
            .path()
            .strip_suffix("/chat/completions")
            .expect("normalized chat endpoint");
        url.set_path(&format!("{prefix}/models"));
        url
    }
    pub fn account(&self) -> String {
        // Only these exact official destinations can reuse pre-0.5 credentials.
        let i = Self::preset_id(&self.url);
        if i < 3 {
            PROVIDERS[i].0.to_owned()
        } else {
            format!("chat:{}", self.url)
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gateway_paths() {
        for path in [
            "",
            "/",
            "/v1",
            "/v1/",
            "/v1/chat/completions",
            "/v1/chat/completions/",
        ] {
            let host = format!(" http://127.0.0.1:8777{path} ");
            assert_eq!(
                endpoint(&host).unwrap().as_str(),
                "http://127.0.0.1:8777/v1/chat/completions"
            );
        }
        assert_eq!(
            endpoint("https://gateway.example/api/v1/").unwrap().path(),
            "/api/v1/chat/completions"
        );
        assert!(endpoint("http://[::1]:8777").is_ok());
        assert!(endpoint("http://localhost:8777").is_ok());
    }
    #[test]
    fn unsafe_or_incomplete_addresses() {
        for host in [
            "",
            "localhost:9000",
            "ftp://localhost",
            "http://example.com",
            "http://127.0.0.1.example.com",
            "https://user:pass@host",
            "https://host/v1?token=abc",
            "https://host/#key",
            "http://localhost/\na",
        ] {
            assert!(endpoint(host).is_err(), "{host}")
        }
        assert!(Profile::new("https://example.org", " ").is_err());
    }
    #[test]
    fn scoped_credentials() {
        for (i, url) in [
            "https://api.openai.com/v1/chat/completions",
            "https://api.deepseek.com/chat/completions",
            "https://open.bigmodel.cn/api/paas/v4/chat/completions",
        ]
        .iter()
        .enumerate()
        {
            let preset = Profile::preset(i);
            assert_eq!(preset.url.as_str(), *url);
            assert_eq!(preset.account(), PROVIDERS[i].0);
        }
        let gateway = Profile::preset(3);
        assert_ne!(gateway.account(), Profile::preset(1).account());
        assert_eq!(
            gateway.account(),
            Profile::new("http://127.0.0.1:8777", "other")
                .unwrap()
                .account()
        );
        for url in [
            "http://127.0.0.1:8778",
            "http://127.0.0.1:8777/proxy/v1",
            "https://127.0.0.1:8777",
        ] {
            assert_ne!(
                gateway.account(),
                Profile::new(url, "deepseek-flash").unwrap().account()
            );
        }
    }

    #[test]
    fn restore_profiles() {
        let old = Profile::restore(1, None, Some("my-model".into()));
        assert_eq!(old.model, "my-model");
        assert_eq!(old.account(), "DeepSeek");
        let gateway = Profile::preset(3);
        assert_eq!(
            Profile::restore(1, Some(gateway.host.clone()), Some(gateway.model.clone())),
            gateway
        );
    }

    #[test]
    fn models_route() {
        for (base, expected) in [
            ("http://127.0.0.1:8777", "/v1/models"),
            ("https://example.org/a/v1/chat/completions", "/a/v1/models"),
            ("https://example.org/chat/completions", "/models"),
        ] {
            assert_eq!(
                Profile::new(base, "test").unwrap().models_url().path(),
                expected
            )
        }
    }
}
