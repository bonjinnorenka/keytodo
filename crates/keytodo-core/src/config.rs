use std::{fmt, str::FromStr, time::Duration};

use jiff::tz::TimeZone;

use crate::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AddressingStyle {
    /// `https://endpoint/bucket/key`
    #[default]
    Path,
    /// `https://bucket.endpoint/key`
    VirtualHosted,
}

impl FromStr for AddressingStyle {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self> {
        match value {
            "path" => Ok(Self::Path),
            "virtual" => Ok(Self::VirtualHosted),
            _ => Err(Error::Config(format!(
                "addressing style must be 'path' or 'virtual': {value:?}"
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CopyMode {
    /// COPYを試し、非対応と判断した場合のみGET・PUTで代替する。
    #[default]
    Auto,
    /// COPYのみを使う。
    Native,
    /// 常にGET・PUTを使う。
    GetPut,
}

impl FromStr for CopyMode {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self> {
        match value {
            "auto" => Ok(Self::Auto),
            "native" => Ok(Self::Native),
            "get-put" => Ok(Self::GetPut),
            _ => Err(Error::Config(format!(
                "copy mode must be 'auto', 'native' or 'get-put': {value:?}"
            ))),
        }
    }
}

#[derive(Clone)]
pub struct Credentials {
    pub access_key_id: String,
    pub secret_access_key: String,
    pub session_token: Option<String>,
}

impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Credentials(<redacted>)")
    }
}

#[derive(Debug, Clone)]
pub struct S3Config {
    pub endpoint: String,
    pub region: String,
    pub bucket: String,
    pub credentials: Credentials,
    /// この下に `v1/active/` と `v1/archive/` を置く。空文字列ならバケット直下。
    pub root_prefix: String,
    pub addressing_style: AddressingStyle,
    pub copy_mode: CopyMode,
    /// 日付のみ、またはオフセットなしの期限を解釈するタイムゾーン。
    pub time_zone: TimeZone,
    /// 1リクエストあたりのタイムアウト。
    pub timeout: Duration,
    /// LISTの1ページあたりの最大件数。Noneならストレージの既定値。
    pub list_page_size: Option<u16>,
}

impl S3Config {
    pub fn new(
        endpoint: impl Into<String>,
        region: impl Into<String>,
        bucket: impl Into<String>,
        credentials: Credentials,
    ) -> Self {
        Self {
            endpoint: endpoint.into(),
            region: region.into(),
            bucket: bucket.into(),
            credentials,
            root_prefix: "keytodo".into(),
            addressing_style: AddressingStyle::default(),
            copy_mode: CopyMode::default(),
            time_zone: TimeZone::UTC,
            timeout: Duration::from_secs(30),
            list_page_size: None,
        }
    }
}
