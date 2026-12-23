use jiff::tz::TimeZone;

use crate::{
    Error, NewTask, Result, S3Config, Status, Task, TaskDetail, TaskId, TaskList, TaskPatch,
    key::KeySpace,
    s3::{Object, S3Client, is_no_such_key},
};

/// KeyTodoの操作一式。内部状態を持たず、安価にcloneできる。
///
/// 複数端末からの更新はLast Write Wins。ロックは行わない。
#[derive(Debug, Clone)]
pub struct KeyTodo {
    s3: S3Client,
    keys: KeySpace,
    time_zone: TimeZone,
}

struct Stored {
    key: String,
    task: Task,
}

/// 同じIDのオブジェクト群。通常は1つだが、移動の途中で失敗すると複数になる。
struct Located {
    current: Stored,
    /// 古い順。
    stale: Vec<Stored>,
}

impl KeyTodo {
    pub fn new(config: &S3Config) -> Result<Self> {
        Ok(Self {
            s3: S3Client::new(config)?,
            keys: KeySpace::new(&config.root_prefix)?,
            time_zone: config.time_zone.clone(),
        })
    }

    /// タスクを作成する。呼び出しごとに新しいIDを採番するため、冪等ではない。
    pub async fn create(&self, new: NewTask) -> Result<Task> {
        let task = Task {
            id: TaskId::generate(),
            name: new.name,
            status: Status::Active,
            due: new
                .due
                .map(|due| due.resolve(&self.time_zone))
                .transpose()?,
            category: new.category,
            tags: unique(new.tags),
            updated_at: None,
        };
        let key = self.keys.validated_key(&task)?;
        self.s3.put(&key, new.description.into_bytes()).await?;
        Ok(task)
    }

    /// LISTのみでタスクを列挙する。`status` がNoneなら両方を対象とする。
    ///
    /// 同じIDの重複は、列挙した範囲の中で最新の1つにまとめる。
    pub async fn list(&self, status: Option<Status>) -> Result<TaskList> {
        let statuses = match status {
            Some(status) => vec![status],
            None => vec![Status::Active, Status::Archive],
        };
        let mut stored = Vec::new();
        let mut skipped_keys = Vec::new();
        for status in statuses {
            let prefix = self.keys.status_prefix(status);
            for object in self.s3.list(&prefix).await? {
                match self.stored(&object) {
                    Some(item) => stored.push(item),
                    // コンソール等が作るフォルダのマーカーは無視する。
                    None if object.key == prefix => {}
                    None => skipped_keys.push(object.key),
                }
            }
        }

        stored.sort_by(|a, b| a.task.id.cmp(&b.task.id).then_with(|| b.recency(a)));
        stored.dedup_by_key(|item| item.task.id);
        let mut tasks: Vec<Task> = stored.into_iter().map(|item| item.task).collect();
        tasks.sort_by_key(|task| (task.due.is_none(), task.due, task.id));
        Ok(TaskList {
            tasks,
            skipped_keys,
        })
    }

    pub async fn get(&self, id: TaskId) -> Result<TaskDetail> {
        let mut retried = false;
        loop {
            let Stored { key, task } = self.locate(id).await?.current;
            match self.s3.get(&key).await {
                Ok(body) => {
                    let description =
                        String::from_utf8(body).map_err(|_| Error::InvalidResponse {
                            operation: "GET",
                            message: "description is not valid UTF-8".into(),
                        })?;
                    return Ok(TaskDetail { task, description });
                }
                // LISTとGETの間に他の端末が移動した場合は、一度だけ探し直す。
                Err(e) if is_no_such_key(&e) && !retried => retried = true,
                Err(e) if is_no_such_key(&e) => return Err(Error::NotFound(id.to_string())),
                Err(e) => return Err(e),
            }
        }
    }

    pub async fn update(&self, id: TaskId, patch: TaskPatch) -> Result<Task> {
        if patch.is_empty() {
            return Err(Error::Validation("no fields to update".into()));
        }
        let due = match patch.due {
            Some(Some(due)) => Some(Some(due.resolve(&self.time_zone)?)),
            Some(None) => Some(None),
            None => None,
        };
        let located = self.locate(id).await?;
        let mut task = located.current.task.clone();
        if let Some(name) = patch.name {
            task.name = name;
        }
        if let Some(due) = due {
            task.due = due;
        }
        if let Some(category) = patch.category {
            task.category = category;
        }
        if let Some(tags) = patch.tags {
            task.tags = unique(tags);
        }
        self.store(located, task, patch.description).await
    }

    /// 完了済みのタスクに対しても成功する。
    pub async fn complete(&self, id: TaskId) -> Result<Task> {
        self.set_status(id, Status::Archive).await
    }

    /// 未完了のタスクに対しても成功する。
    pub async fn reopen(&self, id: TaskId) -> Result<Task> {
        self.set_status(id, Status::Active).await
    }

    /// タスクを削除する。戻り値は、対象が存在したかどうか。
    pub async fn delete(&self, id: TaskId) -> Result<bool> {
        let located = match self.locate(id).await {
            Ok(located) => located,
            Err(Error::NotFound(_)) => return Ok(false),
            Err(e) => return Err(e),
        };
        // 最新のものを先に消すと、途中で失敗した場合に古い内容が復活してしまう。
        self.delete_all(located.stale.into_iter().map(|s| s.key), None)
            .await?;
        self.delete_all([located.current.key], None).await?;
        Ok(true)
    }

    async fn set_status(&self, id: TaskId, status: Status) -> Result<Task> {
        let located = self.locate(id).await?;
        let mut task = located.current.task.clone();
        task.status = status;
        self.store(located, task, None).await
    }

    /// 新しい状態を書き込み、成功を確認してから同じIDの他のオブジェクトを削除する。
    ///
    /// 書き込み先が現在のキーと同じなら書き込みを省くため、削除に失敗した操作を
    /// 再実行すると、残った削除だけが行われる。
    async fn store(
        &self,
        located: Located,
        mut task: Task,
        description: Option<String>,
    ) -> Result<Task> {
        let Located { current, stale } = located;
        let key = self.keys.validated_key(&task)?;
        if let Some(description) = description {
            self.s3.put(&key, description.into_bytes()).await?;
            task.updated_at = None;
        } else if key != current.key {
            task.updated_at = match self.s3.copy(&current.key, &key).await {
                Err(e) if is_no_such_key(&e) => {
                    return Err(Error::NotFound(task.id.to_string()));
                }
                result => result?,
            };
        }

        let obsolete = stale
            .into_iter()
            .chain([current])
            .map(|stored| stored.key)
            .filter(|old| *old != key);
        self.delete_all(obsolete, Some(&task)).await?;
        Ok(task)
    }

    /// 一部が失敗しても残りの削除を試みる。
    async fn delete_all(
        &self,
        keys: impl IntoIterator<Item = String>,
        task: Option<&Task>,
    ) -> Result<()> {
        let mut remaining_keys = Vec::new();
        let mut first_error = None;
        for key in keys {
            if let Err(e) = self.s3.delete(&key).await {
                remaining_keys.push(key);
                first_error.get_or_insert(e);
            }
        }
        match first_error {
            None => Ok(()),
            Some(source) => Err(Error::Partial {
                task: task.cloned().map(Box::new),
                remaining_keys,
                source: Box::new(source),
            }),
        }
    }

    async fn locate(&self, id: TaskId) -> Result<Located> {
        let mut found = Vec::new();
        for status in [Status::Active, Status::Archive] {
            let objects = self.s3.list(&self.keys.task_prefix(status, id)).await?;
            found.extend(objects.iter().filter_map(|object| self.stored(object)));
        }
        found.sort_by(Stored::recency);
        let current = found.pop().ok_or_else(|| Error::NotFound(id.to_string()))?;
        Ok(Located {
            current,
            stale: found,
        })
    }

    fn stored(&self, object: &Object) -> Option<Stored> {
        let mut task = self.keys.parse(&object.key)?;
        task.updated_at = Some(object.last_modified);
        Some(Stored {
            key: object.key.clone(),
            task,
        })
    }
}

impl Stored {
    /// 新しいものほど大きい。LastModifiedは秒精度のストレージが多く、同値になり得るため、
    /// どの端末でも同じ結果になるようStatus(archiveを優先)とキーで順序を決める。
    fn recency(&self, other: &Self) -> std::cmp::Ordering {
        let rank = |s: &Self| (s.task.updated_at, s.task.status);
        rank(self)
            .cmp(&rank(other))
            .then_with(|| self.key.cmp(&other.key))
    }
}

fn unique(tags: Vec<String>) -> Vec<String> {
    let mut result: Vec<String> = Vec::with_capacity(tags.len());
    for tag in tags {
        if !result.contains(&tag) {
            result.push(tag);
        }
    }
    result
}
