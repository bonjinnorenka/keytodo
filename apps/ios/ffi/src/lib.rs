//! keytodo-core を UniFFI 経由で Swift から使うためのラッパー。
//!
//! keytodo-core は `unsafe_code = "forbid"` で UniFFI の生成コードを含められないため、
//! このクレートに分離している。公開する型は Swift 側のドメイン型に合わせて文字列ベースにする。

use std::sync::Arc;

use jiff::tz::TimeZone;
use keytodo_core::{
    AddressingStyle, CopyMode, Credentials, DueInput, Error as CoreError, KeyTodo, NewTask,
    S3Config, Status, Task, TaskId, TaskList, TaskPatch,
};

uniffi::setup_scaffolding!("keytodo");

// ---------------------------------------------------------------------------
// 接続設定(汎用S3互換。R2 以外のエンドポイントも指定できる)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum AddressingStyleSetting {
    /// `https://endpoint/bucket/key`(既定。MinIOなどで必要)
    Path,
    /// `https://bucket.endpoint/key`
    VirtualHosted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum CopyModeSetting {
    /// COPYを試し、非対応ならGET・PUTで代替(既定)
    Auto,
    /// COPYのみ
    Native,
    /// 常にGET・PUT
    GetPut,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct ConnectionSettings {
    /// `https://<account>.r2.cloudflarestorage.com` や `http://minio:9000` など。
    pub endpoint: String,
    /// 署名のリージョン。R2は `auto`、AWS S3やMinIOは `us-east-1` など。
    pub region: String,
    pub bucket: String,
    pub access_key_id: String,
    pub secret_access_key: String,
    /// 一時クレデンシャル用。通常はNone。
    pub session_token: Option<String>,
    /// この下に `v1/` を置く。空文字列ならバケット直下。既定は `keytodo`。
    pub root_prefix: String,
    pub addressing_style: AddressingStyleSetting,
    pub copy_mode: CopyModeSetting,
    /// 日付のみ/オフセットなしの期限を解釈するIANAタイムゾーン名。例: `Asia/Tokyo`。
    pub time_zone: String,
}

// ---------------------------------------------------------------------------
// タスク
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum TaskStatus {
    Active,
    Archive,
}

impl From<Status> for TaskStatus {
    fn from(status: Status) -> Self {
        match status {
            Status::Active => Self::Active,
            Status::Archive => Self::Archive,
        }
    }
}

impl From<TaskStatus> for Status {
    fn from(status: TaskStatus) -> Self {
        match status {
            TaskStatus::Active => Self::Active,
            TaskStatus::Archive => Self::Archive,
        }
    }
}

/// LISTだけで得られるタスク情報。日時はISO 8601(UTC)文字列。
#[derive(Debug, Clone, uniffi::Record)]
pub struct TaskInfo {
    /// ULID
    pub id: String,
    pub name: String,
    pub status: TaskStatus,
    /// 期限(UTC)。なければNone。
    pub due: Option<String>,
    pub category: Option<String>,
    pub tags: Vec<String>,
    /// S3のLastModified。書き込み直後はNoneになり得る。
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct TaskDetailInfo {
    pub task: TaskInfo,
    pub description: String,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct TaskListInfo {
    /// 期限の早い順。期限なしは末尾。
    pub tasks: Vec<TaskInfo>,
    /// 解釈できず読み飛ばしたオブジェクトキー。
    pub skipped_keys: Vec<String>,
}

/// フィールドの三態変更。`Keep` は変更なし、`Clear` は未設定に戻す。
#[derive(Debug, Clone, uniffi::Enum)]
pub enum FieldChange {
    Keep,
    Clear,
    Set { value: String },
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct NewTaskInput {
    pub name: String,
    /// `2026-12-24` / `2026-12-24T18:00` / オフセット付きISO 8601。
    /// 設定のタイムゾーンで解釈される。
    pub due: Option<String>,
    pub category: Option<String>,
    pub tags: Vec<String>,
    pub description: String,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct TaskPatchInput {
    /// Noneは変更なし。空文字はcore側のValidationエラーになる。
    pub name: Option<String>,
    pub due: FieldChange,
    pub category: FieldChange,
    /// Noneは変更なし。空配列は全削除。
    pub tags: Option<Vec<String>>,
    pub description: FieldChange,
}

// ---------------------------------------------------------------------------
// エラー
// ---------------------------------------------------------------------------

/// core の Error を Swift 側で扱いやすい分類に写す。
/// `Storage` はHTTPステータスだけを渡す。`code`/`message` はリクエスト内容を
/// 含み得るため外に出さない。
#[derive(Debug, uniffi::Error)]
pub enum KeyTodoError {
    /// 入力を直せばよい。
    Validation { message: String },
    /// 接続設定の問題。
    Config { message: String },
    NotFound,
    /// 書き込みは成功したが古いオブジェクトの削除が残っている。同じ操作の再実行で復旧する。
    Partial,
    /// 通信エラー。適用されたか不明。createの自動再試行はしないこと(重複する)。
    Transport,
    Storage { status: u16 },
    /// ストレージの応答または保存データを解釈できない。
    InvalidResponse,
}

impl std::fmt::Display for KeyTodoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Validation { message } => write!(f, "invalid input: {message}"),
            Self::Config { message } => write!(f, "invalid configuration: {message}"),
            Self::NotFound => write!(f, "task not found"),
            Self::Partial => write!(f, "partially completed, retry the same operation"),
            Self::Transport => write!(f, "request failed"),
            Self::Storage { status } => write!(f, "storage error: HTTP {status}"),
            Self::InvalidResponse => write!(f, "invalid data from storage"),
        }
    }
}

impl std::error::Error for KeyTodoError {}

fn map_error(error: CoreError) -> KeyTodoError {
    match error {
        CoreError::Validation(message) => KeyTodoError::Validation { message },
        CoreError::Config(message) => KeyTodoError::Config { message },
        CoreError::NotFound(_) => KeyTodoError::NotFound,
        CoreError::Partial { .. } => KeyTodoError::Partial,
        CoreError::Transport { .. } => KeyTodoError::Transport,
        CoreError::Storage { status, .. } => KeyTodoError::Storage { status },
        CoreError::InvalidResponse { .. } => KeyTodoError::InvalidResponse,
    }
}

// ---------------------------------------------------------------------------
// クライアント
// ---------------------------------------------------------------------------

#[derive(uniffi::Object)]
pub struct KeyTodoClient {
    inner: KeyTodo,
}

#[uniffi::export(async_runtime = "tokio")]
impl KeyTodoClient {
    #[uniffi::constructor]
    fn new(settings: ConnectionSettings) -> Result<Arc<Self>, KeyTodoError> {
        let config = S3Config {
            endpoint: settings.endpoint,
            region: settings.region,
            bucket: settings.bucket,
            credentials: Credentials {
                access_key_id: settings.access_key_id,
                secret_access_key: settings.secret_access_key,
                session_token: settings.session_token,
            },
            root_prefix: settings.root_prefix,
            addressing_style: match settings.addressing_style {
                AddressingStyleSetting::Path => AddressingStyle::Path,
                AddressingStyleSetting::VirtualHosted => AddressingStyle::VirtualHosted,
            },
            copy_mode: match settings.copy_mode {
                CopyModeSetting::Auto => CopyMode::Auto,
                CopyModeSetting::Native => CopyMode::Native,
                CopyModeSetting::GetPut => CopyMode::GetPut,
            },
            time_zone: TimeZone::get(&settings.time_zone).map_err(|_| {
                KeyTodoError::Validation {
                    message: format!("unknown time zone: {:?}", settings.time_zone),
                }
            })?,
            timeout: std::time::Duration::from_secs(30),
            list_page_size: None,
        };

        let inner = KeyTodo::new(&config).map_err(map_error)?;
        Ok(Arc::new(Self { inner }))
    }

    /// `status` がNoneならactive/archive両方を返す。
    async fn list(&self, status: Option<TaskStatus>) -> Result<TaskListInfo, KeyTodoError> {
        let status = status.map(Status::from);
        let list = self.inner.list(status).await.map_err(map_error)?;
        Ok(task_list_info(list))
    }

    async fn detail(&self, id: String) -> Result<TaskDetailInfo, KeyTodoError> {
        let detail = self
            .inner
            .get(parse_id(&id)?)
            .await
            .map_err(map_error)?;
        Ok(TaskDetailInfo {
            task: task_info(&detail.task),
            description: detail.description,
        })
    }

    async fn create(&self, draft: NewTaskInput) -> Result<TaskInfo, KeyTodoError> {
        let new = NewTask {
            name: draft.name,
            due: draft
                .due
                .map(|due| due.parse::<DueInput>())
                .transpose()
                .map_err(map_error)?,
            // MCP層と同じく、空文字のカテゴリは「未設定」として扱う。
            category: draft.category.filter(|c| !c.is_empty()),
            tags: draft.tags,
            description: draft.description,
        };
        let task = self.inner.create(new).await.map_err(map_error)?;
        Ok(task_info(&task))
    }

    async fn update(&self, id: String, patch: TaskPatchInput) -> Result<TaskInfo, KeyTodoError> {
        let patch = TaskPatch {
            name: patch.name,
            due: match patch.due {
                FieldChange::Keep => None,
                FieldChange::Clear => Some(None),
                FieldChange::Set { value } => Some(Some(
                    value.parse::<DueInput>().map_err(map_error)?,
                )),
            },
            category: match patch.category {
                FieldChange::Keep => None,
                FieldChange::Clear => Some(None),
                // 空文字は「未設定に戻す」(MCP層と同じ変換)。
                FieldChange::Set { value } if value.is_empty() => Some(None),
                FieldChange::Set { value } => Some(Some(value)),
            },
            tags: patch.tags,
            description: match patch.description {
                FieldChange::Keep => None,
                // 空文字の本文が「説明なし」として保存される。
                FieldChange::Clear => Some(String::new()),
                FieldChange::Set { value } => Some(value),
            },
        };
        let task = self
            .inner
            .update(parse_id(&id)?, patch)
            .await
            .map_err(map_error)?;
        Ok(task_info(&task))
    }

    async fn complete(&self, id: String) -> Result<TaskInfo, KeyTodoError> {
        let task = self
            .inner
            .complete(parse_id(&id)?)
            .await
            .map_err(map_error)?;
        Ok(task_info(&task))
    }

    async fn reopen(&self, id: String) -> Result<TaskInfo, KeyTodoError> {
        let task = self
            .inner
            .reopen(parse_id(&id)?)
            .await
            .map_err(map_error)?;
        Ok(task_info(&task))
    }

    async fn delete(&self, id: String) -> Result<bool, KeyTodoError> {
        self.inner.delete(parse_id(&id)?).await.map_err(map_error)
    }
}

fn parse_id(id: &str) -> Result<TaskId, KeyTodoError> {
    id.parse().map_err(map_error)
}

fn task_info(task: &Task) -> TaskInfo {
    TaskInfo {
        id: task.id.to_string(),
        name: task.name.clone(),
        status: task.status.into(),
        due: task.due.map(|due| due.to_string()),
        category: task.category.clone(),
        tags: task.tags.clone(),
        updated_at: task.updated_at.map(|time| time.to_string()),
    }
}

fn task_list_info(list: TaskList) -> TaskListInfo {
    TaskListInfo {
        tasks: list.tasks.iter().map(task_info).collect(),
        skipped_keys: list.skipped_keys,
    }
}

