use jiff::{Timestamp, tz::TimeZone};
use ulid::Ulid;

use crate::{
    Error, NewTask, Result, S3Config, Status, Task, TaskDetail, TaskId, TaskList, TaskPatch,
    key::{KeySpace, Version},
    s3::{CopyOutcome, Object, S3Client, is_no_such_key},
};

/// KeyTodoの操作一式。内部状態を持たず、安価にcloneできる。
///
/// 複数端末からの更新はLast Write Wins。ロックは行わず、次の規則でタスクの消失を防ぐ。
///
/// - 書き込みごとに新しいキーを使い、同じキーには二度と書き込まない。
/// - 新しい版は、確認できたどの版よりも大きい。
/// - 削除するのは、残す版よりも小さいことを確認したキーだけとする。
///
/// 版の大小はどの端末から見ても同じなので、最大の版は同時に操作しても削除されない。
#[derive(Debug, Clone)]
pub struct KeyTodo {
    s3: S3Client,
    keys: KeySpace,
    time_zone: TimeZone,
}

struct Stored {
    key: String,
    task: Task,
    version: Version,
    last_modified: Timestamp,
    /// 本文の長さがキーの記録と一致する。COPYを無視したストレージが作る空のオブジェクトは一致しない。
    complete: bool,
}

/// 同じIDのオブジェクト群。通常は1つだが、移動の途中で失敗すると複数になる。
struct Located {
    current: Stored,
    /// 不完全なもの、続いて古い順。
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
        let key = self
            .keys
            .validated_key(&task, new_version(None, new.description.len())?)?;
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
                    Some(item) if item.complete => stored.push(item),
                    Some(item) => skipped_keys.push(item.key),
                    // コンソール等が作るフォルダのマーカーは無視する。
                    None if object.key == prefix => {}
                    None => skipped_keys.push(object.key),
                }
            }
        }

        stored.sort_by(|a, b| a.task.id.cmp(&b.task.id).then_with(|| b.order(a)));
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
            let Stored { key, task, .. } = self.locate(id).await?.current;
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
        let mut found = self.find(id).await?;
        let Some(newest) = found.pop() else {
            return Ok(false);
        };
        // 最新のものを先に消すと、途中で失敗した場合に古い内容が復活してしまう。
        self.delete_all(found.into_iter().map(|s| s.key), None)
            .await?;
        self.delete_all([newest.key], None).await?;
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
    /// 状態が変わらなければ書き込みを省くため、削除に失敗した操作を再実行すると、
    /// 残った削除だけが行われる。
    async fn store(
        &self,
        located: Located,
        mut task: Task,
        description: Option<String>,
    ) -> Result<Task> {
        let Located { current, stale } = located;
        let mut obsolete: Vec<String> = stale.iter().map(|stored| stored.key.clone()).collect();
        if description.is_some() || task != current.task {
            let rev = stale
                .iter()
                .chain([&current])
                .map(|stored| stored.version.rev)
                .max();
            task.updated_at = match description {
                Some(description) => {
                    let version = new_version(rev, description.len())?;
                    let key = self.keys.validated_key(&task, version)?;
                    self.s3.put(&key, description.into_bytes()).await?;
                    None
                }
                None => match self.copy(&current, &task, rev, &mut obsolete).await {
                    Err(e) if is_no_such_key(&e) => {
                        return Err(Error::NotFound(task.id.to_string()));
                    }
                    result => result?,
                },
            };
            obsolete.push(current.key);
        }
        self.delete_all(obsolete, Some(&task)).await?;
        Ok(task)
    }

    /// 本文を保ったまま、新しいキーに複製する。残す版より小さい残骸は `obsolete` に加える。
    async fn copy(
        &self,
        source: &Stored,
        task: &Task,
        mut rev: Option<u32>,
        obsolete: &mut Vec<String>,
    ) -> Result<Option<Timestamp>> {
        let size = source.version.size as usize;
        // 本文が空なら複製は不要。COPYを無視したストレージが作る空のオブジェクトとも区別できない。
        let body = if size == 0 {
            Vec::new()
        } else {
            let version = new_version(rev, size)?;
            let key = self.keys.validated_key(task, version)?;
            match self.s3.copy(&source.key, &key).await? {
                CopyOutcome::Copied(last_modified) => return Ok(last_modified),
                CopyOutcome::Unsupported { residue: false } => {}
                CopyOutcome::Unsupported { residue: true } => {
                    // 実際には複製されていて、他の端末が最新版として扱っているかもしれない。
                    // すぐには消さず、より大きい版を書いてから他の古い版と同様に削除する。
                    rev = Some(version.rev);
                    obsolete.push(key);
                }
            }
            self.s3.get(&source.key).await?
        };
        if body.len() != size {
            return Err(Error::InvalidResponse {
                operation: "GET",
                message: "body length does not match the object key".into(),
            });
        }
        let key = self.keys.validated_key(task, new_version(rev, size)?)?;
        self.s3.put(&key, body).await?;
        Ok(None)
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
        let mut found = self.find(id).await?;
        match found.pop() {
            Some(current) if current.complete => Ok(Located {
                current,
                stale: found,
            }),
            _ => Err(Error::NotFound(id.to_string())),
        }
    }

    /// 同じIDの全オブジェクトを、不完全なもの、続いて古い順に返す。
    async fn find(&self, id: TaskId) -> Result<Vec<Stored>> {
        let mut found = Vec::new();
        for status in [Status::Active, Status::Archive] {
            let objects = self.s3.list(&self.keys.task_prefix(status, id)).await?;
            found.extend(objects.iter().filter_map(|object| self.stored(object)));
        }
        found.sort_by(Stored::order);
        Ok(found)
    }

    fn stored(&self, object: &Object) -> Option<Stored> {
        let (mut task, version) = self.keys.parse(&object.key)?;
        task.updated_at = Some(object.last_modified);
        Some(Stored {
            key: object.key.clone(),
            task,
            version,
            last_modified: object.last_modified,
            complete: object.size == u64::from(version.size),
        })
    }
}

impl Stored {
    /// 新しいものほど大きい。同じ版から同時に書かれたもの同士はLastModifiedで決め、
    /// 同時刻ならどの端末でも同じ結果になるようキーで決める。
    fn order(&self, other: &Self) -> std::cmp::Ordering {
        let rank = |s: &Self| (s.complete, s.version.rev, s.last_modified);
        rank(self)
            .cmp(&rank(other))
            .then_with(|| self.key.cmp(&other.key))
    }
}

/// `latest` は確認できた最大のrev。
fn new_version(latest: Option<u32>, size: usize) -> Result<Version> {
    let rev = match latest {
        None => 0,
        Some(rev) => rev
            .checked_add(1)
            .ok_or_else(|| Error::Validation("task has been updated too many times".into()))?,
    };
    Ok(Version {
        rev,
        nonce: Ulid::generate().random() as u64,
        size: u32::try_from(size)
            .map_err(|_| Error::Validation("description is too large".into()))?,
    })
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
