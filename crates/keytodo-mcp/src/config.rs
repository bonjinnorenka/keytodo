use std::{str::FromStr, time::Duration};

use jiff::tz::TimeZone;
use keytodo_core::{Credentials, Error, Result, S3Config};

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
}

impl Config {
    pub fn from_env() -> Result<Self> {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    /// 空文字列は未設定として扱う。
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
                // 認証がないため、明示しない限り外部には公開しない。
                host: get("KEYTODO_MCP_HOST").unwrap_or_else(|| "127.0.0.1".into()),
                port: number("PORT", &get("PORT").unwrap_or_else(|| "8080".into()))?,
                allowed_hosts: list("KEYTODO_MCP_ALLOWED_HOSTS", "localhost,127.0.0.1,::1"),
                allowed_origins: list("KEYTODO_MCP_ALLOWED_ORIGINS", ""),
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
    fn invalid_values_are_rejected() {
        for entry in [
            ("KEYTODO_S3_BUCKET", ""),
            ("KEYTODO_S3_ADDRESSING_STYLE", "dns"),
            ("KEYTODO_S3_COPY_MODE", "maybe"),
            ("KEYTODO_TIMEZONE", "Mars/Olympus"),
            ("PORT", "http"),
        ] {
            assert!(load(&[entry]).is_err(), "{entry:?}");
        }
    }
}
