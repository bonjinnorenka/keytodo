use std::{fmt, str::FromStr};

use jiff::Timestamp;
use ulid::Ulid;

use crate::{Due, DueInput, Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TaskId(Ulid);

impl TaskId {
    pub(crate) fn generate() -> Self {
        Self(Ulid::generate())
    }
}

impl fmt::Display for TaskId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl FromStr for TaskId {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self> {
        Ulid::from_string(value)
            .map(Self)
            .map_err(|_| Error::Validation(format!("task id must be a ULID: {value:?}")))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Status {
    Active,
    Archive,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Archive => "archive",
        }
    }
}

/// LISTだけで得られるタスクの情報。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    pub id: TaskId,
    pub name: String,
    pub status: Status,
    pub due: Option<Due>,
    pub category: Option<String>,
    pub tags: Vec<String>,
    /// S3のLastModified。PUTの応答には含まれないため、書き込み直後はNoneになり得る。
    pub updated_at: Option<Timestamp>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskDetail {
    pub task: Task,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskList {
    /// 期限の早い順。期限なしは末尾。
    pub tasks: Vec<Task>,
    /// KeyTodoの形式として解釈できない、または書き込みが不完全なため、読み飛ばしたキー。
    pub skipped_keys: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct NewTask {
    pub name: String,
    pub due: Option<DueInput>,
    pub category: Option<String>,
    pub tags: Vec<String>,
    pub description: String,
}

/// タスクの変更内容。外側のNoneは「変更しない」、`Some(None)` は「未設定に戻す」。
#[derive(Debug, Clone, Default)]
pub struct TaskPatch {
    pub name: Option<String>,
    pub due: Option<Option<DueInput>>,
    pub category: Option<Option<String>>,
    pub tags: Option<Vec<String>>,
    pub description: Option<String>,
}

impl TaskPatch {
    pub fn is_empty(&self) -> bool {
        self.name.is_none()
            && self.due.is_none()
            && self.category.is_none()
            && self.tags.is_none()
            && self.description.is_none()
    }
}
