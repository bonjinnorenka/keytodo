use jiff::{Timestamp, tz::TimeZone};
use keytodo_core::{DueInput, Error, KeyTodo, NewTask, Status, Task, TaskId, TaskPatch};
use schemars::{JsonSchema, generate::SchemaSettings};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

const DEFAULT_LIMIT: usize = 100;

pub(crate) struct Tools {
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

impl Tools {
    pub fn new(todo: KeyTodo, time_zone: TimeZone) -> Self {
        Self { todo, time_zone }
    }

    pub fn instructions(&self) -> String {
        let zone = self.time_zone.iana_name().unwrap_or("UTC");
        format!(
            "Personal todo list. Dates without an offset are interpreted in {zone}. \
             If a tool returns the error code partial_success, call it again with the same arguments."
        )
    }

    /// `tools/list` の内容。
    pub fn definitions(&self) -> Value {
        let read = json!({ "readOnlyHint": true, "openWorldHint": false });
        let write = |destructive: bool, idempotent: bool| {
            json!({
                "destructiveHint": destructive,
                "idempotentHint": idempotent,
                "openWorldHint": false,
            })
        };
        json!([
            definition::<IdParams>(
                "complete_task",
                "Mark a task as completed by moving it to the archive.",
                write(false, true),
            ),
            definition::<CreateParams>(
                "create_task",
                "Create an active task. Calling this twice creates two tasks; if it fails with an unclear outcome, check list_tasks before retrying.",
                write(false, false),
            ),
            definition::<IdParams>(
                "delete_task",
                "Permanently delete a task. This cannot be undone; to finish a task use complete_task. `deleted` is false if the task did not exist.",
                write(true, true),
            ),
            definition::<IdParams>(
                "get_task",
                "Get one task including its description.",
                read.clone()
            ),
            definition::<ListParams>(
                "list_tasks",
                "List tasks ordered by due date, without descriptions. Tasks with no due date come last.",
                read,
            ),
            definition::<IdParams>(
                "reopen_task",
                "Reopen a completed task.",
                write(false, true)
            ),
            definition::<UpdateParams>(
                "update_task",
                "Change the given fields of a task. Omitted fields keep their values.",
                write(true, true),
            ),
        ])
    }

    /// `tools/call` の結果。存在しないToolならNone。
    pub async fn call(&self, name: &str, arguments: Value) -> Option<Value> {
        Some(match name {
            "complete_task" => run(arguments, |params| self.complete_task(params)).await,
            "create_task" => run(arguments, |params| self.create_task(params)).await,
            "delete_task" => run(arguments, |params| self.delete_task(params)).await,
            "get_task" => run(arguments, |params| self.get_task(params)).await,
            "list_tasks" => run(arguments, |params| self.list_tasks(params)).await,
            "reopen_task" => run(arguments, |params| self.reopen_task(params)).await,
            "update_task" => run(arguments, |params| self.update_task(params)).await,
            _ => return None,
        })
    }

    async fn list_tasks(&self, params: ListParams) -> Value {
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

    async fn get_task(&self, params: IdParams) -> Value {
        let result = async {
            let detail = self.todo.get(params.id.parse()?).await?;
            Ok(json!({
                "task": self.view(detail.task),
                "description": detail.description,
            }))
        };
        self.respond(result.await)
    }

    async fn create_task(&self, params: CreateParams) -> Value {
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

    async fn update_task(&self, params: UpdateParams) -> Value {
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

    async fn complete_task(&self, params: IdParams) -> Value {
        let result = async { self.todo.complete(params.id.parse()?).await };
        self.respond_task(result.await)
    }

    async fn reopen_task(&self, params: IdParams) -> Value {
        let result = async { self.todo.reopen(params.id.parse()?).await };
        self.respond_task(result.await)
    }

    async fn delete_task(&self, params: IdParams) -> Value {
        let result = async {
            let deleted = self.todo.delete(params.id.parse()?).await?;
            Ok(json!({ "deleted": deleted }))
        };
        self.respond(result.await)
    }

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

    fn respond_task(&self, result: Result<Task, Error>) -> Value {
        self.respond(result.map(|task| json!({ "task": self.view(task) })))
    }

    /// 失敗はモデルが読んで対処できるよう、プロトコルエラーではなくToolのエラーとして返す。
    fn respond(&self, result: Result<Value, Error>) -> Value {
        let error = match result {
            Ok(value) => return tool_result(value, false),
            Err(error) => error,
        };
        let code = match &error {
            Error::Validation(_) => "invalid_input",
            Error::NotFound(_) => "not_found",
            Error::Partial { .. } => "partial_success",
            _ => "storage_error",
        };
        // 入力の誤りは値を含むため、ログには種類だけを残す。
        let (message, detail) = match &error {
            Error::Validation(_) | Error::NotFound(_) => (error.to_string(), String::new()),
            _ => {
                let message = safe_message(&error);
                (message.clone(), format!(": {message}"))
            }
        };
        log::warn!("tool call failed: {code}{detail}");
        let mut body = json!({ "error": { "code": code, "message": message } });
        if let Error::Partial {
            task: Some(task), ..
        } = error
        {
            body["task"] = json!(self.view(*task));
        }
        tool_result(body, true)
    }
}

/// ログとクライアントに出してよい情報だけでエラーを説明する。ストレージが返した文言には、
/// リクエストの認証情報やObject Keyが含まれ得るため使わない。
fn safe_message(error: &Error) -> String {
    match error {
        Error::Storage {
            operation, status, ..
        } => format!("storage returned HTTP {status} during {operation}"),
        Error::Transport { .. } => error.to_string(),
        Error::InvalidResponse { operation, .. } => {
            format!("storage returned invalid data during {operation}")
        }
        Error::Partial {
            remaining_keys,
            source,
            ..
        } => format!(
            "partially completed: {} stale object(s) could not be deleted, retry the same operation ({})",
            remaining_keys.len(),
            safe_message(source)
        ),
        Error::Validation(_) | Error::Config(_) | Error::NotFound(_) => "invalid request".into(),
    }
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|value| !value.is_empty())
}

fn definition<T: JsonSchema>(name: &str, description: &str, annotations: Value) -> Value {
    let mut schema = SchemaSettings::draft2020_12()
        .into_generator()
        .into_root_schema_for::<T>();
    schema.remove("title");
    json!({
        "name": name,
        "description": description,
        "inputSchema": schema,
        "annotations": annotations,
    })
}

/// 引数を解釈してToolを実行する。解釈できない場合もモデルが直せるようToolのエラーにする。
async fn run<T: DeserializeOwned, F: Future<Output = Value>>(
    arguments: Value,
    tool: impl FnOnce(T) -> F,
) -> Value {
    match serde_json::from_value(arguments) {
        Ok(params) => tool(params).await,
        Err(e) => {
            let text = format!("failed to deserialize parameters: {e}");
            json!({ "content": [{ "type": "text", "text": text }], "isError": true })
        }
    }
}

fn tool_result(value: Value, is_error: bool) -> Value {
    json!({
        "content": [{ "type": "text", "text": value.to_string() }],
        "structuredContent": value,
        "isError": is_error,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_failures_do_not_expose_storage_messages_or_keys() {
        let error = Error::Partial {
            task: None,
            remaining_keys: vec!["secret-key".into()],
            source: Box::new(Error::Storage {
                operation: "DELETE",
                status: 503,
                code: "secret-code".into(),
                message: "secret-token".into(),
            }),
        };
        let message = safe_message(&error);
        assert!(!message.contains("secret"), "{message}");
        assert!(
            message.contains("retry") && message.contains("503"),
            "{message}"
        );
    }
}
