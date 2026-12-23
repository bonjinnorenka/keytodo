use jiff::{Timestamp, tz::TimeZone};
use keytodo_core::{DueInput, Error, KeyTodo, NewTask, Status, Task, TaskId, TaskPatch};
use rmcp::{
    ServerHandler,
    handler::server::wrapper::Parameters,
    model::{CallToolResult, Implementation, ServerCapabilities, ServerConfig},
    tool, tool_handler, tool_router,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const DEFAULT_LIMIT: usize = 100;

#[derive(Clone)]
pub(crate) struct Server {
    todo: KeyTodo,
    time_zone: TimeZone,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum StatusFilter {
    #[default]
    Active,
    Archive,
    All,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ListParams {
    /// active: open tasks (default), archive: completed tasks, all: both.
    status: Option<StatusFilter>,
    /// Only tasks in exactly this category.
    category: Option<String>,
    /// Only tasks that have every one of these tags.
    tags: Option<Vec<String>>,
    /// Maximum number of tasks to return (default 100). `total` in the result counts all matches.
    limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct IdParams {
    /// Task ID (ULID).
    id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct CreateParams {
    /// Task name, at most 100 bytes in UTF-8 (about 33 Japanese characters). Put details in description.
    name: String,
    /// Due date (2026-12-24, meaning 23:59 that day) or date-time (2026-12-24T18:00 in the server's time zone, or with an offset such as 2026-12-24T18:00:00+09:00).
    due: Option<String>,
    category: Option<String>,
    tags: Option<Vec<String>>,
    /// Free-form details.
    description: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct UpdateParams {
    /// Task ID (ULID).
    id: String,
    /// New name, at most 100 bytes in UTF-8.
    name: Option<String>,
    /// New due date or date-time, in the same formats as create_task. An empty string removes it.
    due: Option<String>,
    /// New category. An empty string removes it.
    category: Option<String>,
    /// Replaces all tags. An empty array removes them.
    tags: Option<Vec<String>>,
    /// Replaces the whole description. An empty string removes it.
    description: Option<String>,
}

#[derive(Debug, Serialize)]
struct TaskView {
    id: String,
    name: String,
    status: &'static str,
    due: Option<String>,
    category: Option<String>,
    tags: Vec<String>,
    updated_at: Option<String>,
}

#[tool_router]
impl Server {
    pub fn new(todo: KeyTodo, time_zone: TimeZone) -> Self {
        Self { todo, time_zone }
    }

    /// List tasks ordered by due date, without descriptions. Tasks with no due date come last.
    #[tool(annotations(read_only_hint = true, open_world_hint = false))]
    async fn list_tasks(&self, Parameters(params): Parameters<ListParams>) -> CallToolResult {
        let status = match params.status.unwrap_or_default() {
            StatusFilter::Active => Some(Status::Active),
            StatusFilter::Archive => Some(Status::Archive),
            StatusFilter::All => None,
        };
        let tags = params.tags.unwrap_or_default();
        let result = self.todo.list(status).await.map(|list| {
            let matches: Vec<Task> = list
                .tasks
                .into_iter()
                .filter(|task| params.category.is_none() || task.category == params.category)
                .filter(|task| tags.iter().all(|tag| task.tags.contains(tag)))
                .collect();
            json!({
                "total": matches.len(),
                "tasks": matches
                    .into_iter()
                    .take(params.limit.unwrap_or(DEFAULT_LIMIT))
                    .map(|task| self.view(task))
                    .collect::<Vec<_>>(),
                "skipped_objects": list.skipped_keys.len(),
            })
        });
        self.respond(result)
    }

    /// Get one task including its description.
    #[tool(annotations(read_only_hint = true, open_world_hint = false))]
    async fn get_task(&self, Parameters(params): Parameters<IdParams>) -> CallToolResult {
        let result = async {
            let detail = self.todo.get(params.id.parse()?).await?;
            Ok(json!({
                "task": self.view(detail.task),
                "description": detail.description,
            }))
        };
        self.respond(result.await)
    }

    /// Create an active task. Calling this twice creates two tasks; if it fails with an unclear outcome, check list_tasks before retrying.
    #[tool(annotations(
        destructive_hint = false,
        idempotent_hint = false,
        open_world_hint = false
    ))]
    async fn create_task(&self, Parameters(params): Parameters<CreateParams>) -> CallToolResult {
        let result = async {
            let task = NewTask {
                name: params.name,
                due: non_empty(params.due).map(|due| due.parse()).transpose()?,
                category: non_empty(params.category),
                tags: params.tags.unwrap_or_default(),
                description: params.description.unwrap_or_default(),
            };
            self.todo.create(task).await
        };
        self.respond_task(result.await)
    }

    /// Change the given fields of a task. Omitted fields keep their values.
    #[tool(annotations(
        destructive_hint = true,
        idempotent_hint = true,
        open_world_hint = false
    ))]
    async fn update_task(&self, Parameters(params): Parameters<UpdateParams>) -> CallToolResult {
        let result = async {
            let id: TaskId = params.id.parse()?;
            let due = match params.due {
                None => None,
                Some(due) if due.is_empty() => Some(None),
                Some(due) => Some(Some(due.parse::<DueInput>()?)),
            };
            let patch = TaskPatch {
                name: params.name,
                due,
                category: params.category.map(|category| non_empty(Some(category))),
                tags: params.tags,
                description: params.description,
            };
            self.todo.update(id, patch).await
        };
        self.respond_task(result.await)
    }

    /// Mark a task as completed by moving it to the archive.
    #[tool(annotations(
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = false
    ))]
    async fn complete_task(&self, Parameters(params): Parameters<IdParams>) -> CallToolResult {
        let result = async { self.todo.complete(params.id.parse()?).await };
        self.respond_task(result.await)
    }

    /// Reopen a completed task.
    #[tool(annotations(
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = false
    ))]
    async fn reopen_task(&self, Parameters(params): Parameters<IdParams>) -> CallToolResult {
        let result = async { self.todo.reopen(params.id.parse()?).await };
        self.respond_task(result.await)
    }

    /// Permanently delete a task. This cannot be undone; to finish a task use complete_task. `deleted` is false if the task did not exist.
    #[tool(annotations(
        destructive_hint = true,
        idempotent_hint = true,
        open_world_hint = false
    ))]
    async fn delete_task(&self, Parameters(params): Parameters<IdParams>) -> CallToolResult {
        let result = async {
            let deleted = self.todo.delete(params.id.parse()?).await?;
            Ok(json!({ "deleted": deleted }))
        };
        self.respond(result.await)
    }
}

impl Server {
    fn view(&self, task: Task) -> TaskView {
        TaskView {
            id: task.id.to_string(),
            name: task.name,
            status: task.status.as_str(),
            due: task.due.map(|due| self.local_time(due.timestamp())),
            category: task.category,
            tags: task.tags,
            updated_at: task.updated_at.map(|time| self.local_time(time)),
        }
    }

    /// 設定されたタイムゾーンのオフセット付きISO 8601。
    fn local_time(&self, time: Timestamp) -> String {
        let offset = self.time_zone.to_offset(time);
        time.display_with_offset(offset).to_string()
    }

    fn respond_task(&self, result: Result<Task, Error>) -> CallToolResult {
        self.respond(result.map(|task| json!({ "task": self.view(task) })))
    }

    /// 失敗はモデルが読んで対処できるよう、プロトコルエラーではなくToolのエラーとして返す。
    fn respond(&self, result: Result<Value, Error>) -> CallToolResult {
        let error = match result {
            Ok(value) => return CallToolResult::structured(value),
            Err(error) => error,
        };
        let code = match &error {
            Error::Validation(_) => "invalid_input",
            Error::NotFound(_) => "not_found",
            Error::Partial { .. } => "partial_success",
            _ => "storage_error",
        };
        log::warn!("tool call failed: {code}{}", log_detail(&error));
        let mut body = json!({ "error": { "code": code, "message": error.to_string() } });
        if let Error::Partial {
            task: Some(task), ..
        } = error
        {
            body["task"] = json!(self.view(*task));
        }
        CallToolResult::structured_error(body)
    }
}

/// ログに出してよい情報だけを取り出す。入力値やストレージが返した文言には、
/// タスクの内容やObject Keyが含まれ得るため使わない。
fn log_detail(error: &Error) -> String {
    match error {
        Error::Storage {
            operation, status, ..
        } => format!(" ({operation}: HTTP {status})"),
        Error::Transport { .. } => format!(" ({error})"),
        Error::InvalidResponse { operation, .. } => format!(" ({operation}: invalid response)"),
        Error::Partial { source, .. } => log_detail(source),
        Error::Validation(_) | Error::Config(_) | Error::NotFound(_) => String::new(),
    }
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|value| !value.is_empty())
}

#[tool_handler]
impl ServerHandler for Server {
    fn get_info(&self) -> ServerConfig {
        let zone = self.time_zone.iana_name().unwrap_or("UTC");
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("keytodo", env!("CARGO_PKG_VERSION")))
            .with_instructions(format!(
                "Personal todo list. Dates without an offset are interpreted in {zone}. \
                 If a tool returns the error code partial_success, call it again with the same arguments."
            ))
    }
}
