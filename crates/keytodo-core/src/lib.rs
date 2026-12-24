//! KeyTodo Core
//!
//! S3互換オブジェクトストレージだけをデータベースとして使うTodo管理ライブラリ。
//! 1タスクを1オブジェクトとし、一覧に必要な情報はすべてObject Keyに格納する。
//! 特定の非同期ランタイムやHTTPサーバーには依存しない。

mod config;
mod due;
mod error;
mod key;
mod model;
mod s3;
mod service;
mod sigv4;
mod transport;

pub use config::{AddressingStyle, CopyMode, Credentials, S3Config};
pub use due::{Due, DueInput};
pub use error::{Error, Result};
pub use key::{MAX_KEY_BYTES, MAX_NAME_BYTES};
pub use model::{NewTask, Status, Task, TaskDetail, TaskId, TaskList, TaskPatch};
pub use service::KeyTodo;
