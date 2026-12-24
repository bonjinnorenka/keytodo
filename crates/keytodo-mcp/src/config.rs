use std::{fmt, str::FromStr, time::Duration};

use jiff::tz::TimeZone;
use keytodo_core::{Credentials, Error, Result, S3Config};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone)]
pub struct Config {
    pub s3: S3Config,
    pub http: HttpConfig,
}

#[derive(Debug, Clone)]
pub struct HttpConfig {
    pub host: String,
    pub port: u16,
    /// 受け付けるHostヘッダー。`*` は検証しない。
    pub allowed_hosts: Vec<String>,
    /// 受け付けるOriginヘッダー。空ならOrigin付きのリクエストをすべて拒否する。
    pub allowed_origins: Vec<String>,
    /// `/mcp` に要求するBearerトークン。`None` なら認証しない。
    pub token: Option<Token>,
    /// トークンなしでの公開を明示的に許可する。[`HttpConfig::require_auth`] だけが参照する。
    pub allow_unauthenticated: bool,
}

impl HttpConfig {
    /// インターネットに公開される環境向け。トークンがなく、認証なしの明示もなければエラーにする。
    pub fn require_auth(&self) -> Result<()> {
        if self.token.is_some() || self.allow_unauthenticated {
            return Ok(());
        }
        Err(Error::Config(
            "KEYTODO_MCP_TOKEN is required (set KEYTODO_MCP_ALLOW_UNAUTHENTICATED=true \
             only if something else authenticates every request)"
                .into(),
        ))
    }
}

/// Bearerトークン。ログに出ないように `Debug` では値を隠す。
#[derive(Clone)]
pub struct Token(String);

impl Token {
    const MIN_LENGTH: usize = 32;

    /// 空白を含まない32文字以上のASCIIだけを受け付ける。
    pub fn new(value: impl Into<String>) -> Result<Self> {
        let value = value.into();
        if value.len() < Self::MIN_LENGTH || !value.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(Error::Config(format!(
                "KEYTODO_MCP_TOKEN must be at least {} ASCII characters without spaces",
                Self::MIN_LENGTH
            )));
        }
        Ok(Self(value))
    }

    /// 比較にかかる時間から内容を推測されないよう、ハッシュ値を全byte比較する。
    pub(crate) fn matches(&self, candidate: &str) -> bool {
        let expected = Sha256::digest(self.0.as_bytes());
        let actual = Sha256::digest(candidate.as_bytes());
        let difference = expected
            .iter()
            .zip(actual.iter())
            .fold(0, |acc, (a, b)| acc | (a ^ b));
        std::hint::black_box(difference) == 0
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(***)")
    }
}

impl Config {
    pub fn from_env() -> Result<Self> {
        // 読めない値を未設定とみなすと、認証なしで起動してしまう。
        if let Err(std::env::VarError::NotUnicode(_)) = std::env::var("KEYTODO_MCP_TOKEN") {
            return Err(Error::Config("KEYTODO_MCP_TOKEN must be ASCII".into()));
        }
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    /// 空文字列は未設定として扱う。ただし `KEYTODO_MCP_TOKEN` の空文字列はエラーにする。
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let get = |name: &str| lookup(name).filter(|value| !value.is_empty());
        let require =
            |name: &str| get(name).ok_or_else(|| Error::Config(format!("{name} is required")));
        let list = |name: &str, default: &str| -> Vec<String> {
            get(name)
                .unwrap_or_else(|| default.into())
                .split(',')
                .map(|item| item.trim().to_string())
                .filter(|item| !item.is_empty())
                .collect()
        };

        let mut s3 = S3Config::new(
            require("KEYTODO_S3_ENDPOINT")?,
            require("KEYTODO_S3_REGION")?,
            require("KEYTODO_S3_BUCKET")?,
            Credentials {
                access_key_id: require("KEYTODO_S3_ACCESS_KEY_ID")?,
                secret_access_key: require("KEYTODO_S3_SECRET_ACCESS_KEY")?,
                session_token: get("KEYTODO_S3_SESSION_TOKEN"),
            },
        );
        // Root Prefixだけは空文字列(バケット直下)に意味がある。
        if let Some(prefix) = lookup("KEYTODO_ROOT_PREFIX") {
            s3.root_prefix = prefix;
        }
        if let Some(style) = get("KEYTODO_S3_ADDRESSING_STYLE") {
            s3.addressing_style = style.parse()?;
        }
        if let Some(mode) = get("KEYTODO_S3_COPY_MODE") {
            s3.copy_mode = mode.parse()?;
        }
        if let Some(seconds) = get("KEYTODO_S3_TIMEOUT_SECONDS") {
            s3.timeout = Duration::from_secs(number("KEYTODO_S3_TIMEOUT_SECONDS", &seconds)?);
        }
        if let Some(name) = get("KEYTODO_TIMEZONE") {
            s3.time_zone = TimeZone::get(&name)
                .map_err(|e| Error::Config(format!("invalid KEYTODO_TIMEZONE: {e}")))?;
        }

        Ok(Self {
            s3,
            http: HttpConfig {
                // 認証は任意のため、明示しない限り外部には公開しない。
                host: get("KEYTODO_MCP_HOST").unwrap_or_else(|| "127.0.0.1".into()),
                port: number("PORT", &get("PORT").unwrap_or_else(|| "8080".into()))?,
                allowed_hosts: list("KEYTODO_MCP_ALLOWED_HOSTS", "localhost,127.0.0.1,::1"),
                allowed_origins: list("KEYTODO_MCP_ALLOWED_ORIGINS", ""),
                // 空の指定は設定ミスとみなし、認証なしにはしない。
                token: lookup("KEYTODO_MCP_TOKEN").map(Token::new).transpose()?,
                allow_unauthenticated: match get("KEYTODO_MCP_ALLOW_UNAUTHENTICATED").as_deref() {
                    None | Some("false") => false,
                    Some("true") => true,
                    Some(_) => {
                        return Err(Error::Config(
                            "KEYTODO_MCP_ALLOW_UNAUTHENTICATED must be true or false".into(),
                        ));
                    }
                },
            },
        })
    }
}

fn number<T: FromStr>(name: &str, value: &str) -> Result<T> {
    value
        .parse()
        .map_err(|_| Error::Config(format!("{name} must be a number: {value:?}")))
}

#[cfg(test)]
mod tests {
    use keytodo_core::{AddressingStyle, CopyMode};

    use super::*;

    fn load(extra: &[(&str, &str)]) -> Result<Config> {
        let base = [
            ("KEYTODO_S3_ENDPOINT", "https://s3.example.com"),
            ("KEYTODO_S3_REGION", "auto"),
            ("KEYTODO_S3_BUCKET", "bucket"),
            ("KEYTODO_S3_ACCESS_KEY_ID", "id"),
            ("KEYTODO_S3_SECRET_ACCESS_KEY", "secret"),
        ];
        Config::from_lookup(|name| {
            extra
                .iter()
                .chain(&base)
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.to_string())
        })
    }

    #[test]
    fn defaults_are_private() {
        let config = load(&[]).unwrap();
        assert_eq!(config.http.host, "127.0.0.1");
        assert_eq!(config.http.port, 8080);
        assert!(!config.http.allowed_hosts.contains(&"*".to_string()));
        assert!(config.http.allowed_origins.is_empty());
        assert!(config.http.token.is_none());
        assert!(!config.http.allow_unauthenticated);
        assert_eq!(config.s3.root_prefix, "keytodo");
    }

    #[test]
    fn every_option_is_read() {
        let config = load(&[
            ("KEYTODO_S3_SESSION_TOKEN", "token"),
            ("KEYTODO_ROOT_PREFIX", ""),
            ("KEYTODO_S3_ADDRESSING_STYLE", "virtual"),
            ("KEYTODO_S3_COPY_MODE", "get-put"),
            ("KEYTODO_S3_TIMEOUT_SECONDS", "5"),
            ("KEYTODO_TIMEZONE", "Asia/Tokyo"),
            ("KEYTODO_MCP_HOST", "0.0.0.0"),
            ("PORT", "9000"),
            ("KEYTODO_MCP_ALLOWED_HOSTS", "a.example.com, b.example.com"),
        ])
        .unwrap();
        assert_eq!(
            config.s3.credentials.session_token.as_deref(),
            Some("token")
        );
        assert_eq!(config.s3.root_prefix, "");
        assert_eq!(config.s3.addressing_style, AddressingStyle::VirtualHosted);
        assert_eq!(config.s3.copy_mode, CopyMode::GetPut);
        assert_eq!(config.s3.timeout, Duration::from_secs(5));
        assert_eq!(config.s3.time_zone.iana_name(), Some("Asia/Tokyo"));
        assert_eq!(
            (config.http.host.as_str(), config.http.port),
            ("0.0.0.0", 9000)
        );
        assert_eq!(
            config.http.allowed_hosts,
            ["a.example.com", "b.example.com"]
        );
    }

    #[test]
    fn public_deployments_need_a_token_or_an_explicit_opt_out() {
        assert!(load(&[]).unwrap().http.require_auth().is_err());
        let token = "0123456789abcdef0123456789abcdef";
        let config = load(&[("KEYTODO_MCP_TOKEN", token)]).unwrap();
        config.http.require_auth().unwrap();
        assert!(!format!("{config:?}").contains(token));
        let config = load(&[("KEYTODO_MCP_ALLOW_UNAUTHENTICATED", "true")]).unwrap();
        config.http.require_auth().unwrap();
    }

    #[test]
    fn invalid_values_are_rejected() {
        for entry in [
            ("KEYTODO_S3_BUCKET", ""),
            ("KEYTODO_S3_ADDRESSING_STYLE", "dns"),
            ("KEYTODO_S3_COPY_MODE", "maybe"),
            ("KEYTODO_TIMEZONE", "Mars/Olympus"),
            ("PORT", "http"),
            ("KEYTODO_MCP_TOKEN", ""),
            ("KEYTODO_MCP_TOKEN", "too-short"),
            ("KEYTODO_MCP_TOKEN", "0123456789abcdef 0123456789abcdef"),
            ("KEYTODO_MCP_ALLOW_UNAUTHENTICATED", "yes"),
        ] {
            assert!(load(&[entry]).is_err(), "{entry:?}");
        }
    }
}
