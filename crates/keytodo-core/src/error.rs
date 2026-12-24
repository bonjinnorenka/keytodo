use crate::model::Task;

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// 入力値が仕様を満たさない。ストレージは変更されていない。
    #[error("invalid input: {0}")]
    Validation(String),

    #[error("invalid configuration: {0}")]
    Config(String),

    #[error("task not found: {0}")]
    NotFound(String),

    /// ストレージがエラー応答を返した。
    ///
    /// `code` と `message` はストレージが返したままの文字列で、リクエストの内容を含み得る。
    /// ログや第三者への応答に使わないこと。
    #[error("storage error during {operation}: HTTP {status} {code}: {message}")]
    Storage {
        operation: &'static str,
        status: u16,
        code: String,
        message: String,
    },

    /// 通信エラー。リクエストがストレージ側で適用済みかどうかは不明。
    #[error("request failed during {operation}: {}", with_causes(source.as_ref()))]
    Transport {
        operation: &'static str,
        source: Box<dyn std::error::Error + Send + Sync>,
    },

    /// ストレージの応答、または保存済みデータを解釈できない。
    #[error("invalid data from storage during {operation}: {message}")]
    InvalidResponse {
        operation: &'static str,
        message: String,
    },

    /// 書き込みは成功したが、古いオブジェクトの削除に失敗した。
    /// データは失われておらず、同じ操作の再実行で復旧できる。
    #[error(
        "partially completed: {} stale object(s) could not be deleted, retry the same operation: {source}",
        remaining_keys.len()
    )]
    Partial {
        /// 書き込みに成功した最新のタスク。削除操作の場合はNone。
        task: Option<Box<Task>>,
        remaining_keys: Vec<String>,
        source: Box<Error>,
    },
}

/// HTTPクライアントのエラーは「接続拒否」等の根本原因を文言に含まないため、sourceをたどって連結する。
fn with_causes(error: &(dyn std::error::Error + Send + Sync)) -> String {
    let mut message = error.to_string();
    let mut cause = std::error::Error::source(error);
    while let Some(error) = cause {
        message += &format!(": {error}");
        cause = error.source();
    }
    message
}
