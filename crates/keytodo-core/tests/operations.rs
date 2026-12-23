mod common;

use common::{FakeS3, Fault, Op};
use keytodo_core::{
    AddressingStyle, CopyMode, Error, KeyTodo, NewTask, Status, Task, TaskId, TaskPatch,
};

fn new_task(name: &str, description: &str) -> NewTask {
    NewTask {
        name: name.into(),
        description: description.into(),
        ..Default::default()
    }
}

fn rename(name: &str) -> TaskPatch {
    TaskPatch {
        name: Some(name.into()),
        ..Default::default()
    }
}

fn partial(error: Error) -> (Option<Task>, Vec<String>) {
    match error {
        Error::Partial {
            task,
            remaining_keys,
            ..
        } => (task.map(|t| *t), remaining_keys),
        other => panic!("expected a partial success, got {other:?}"),
    }
}

#[tokio::test]
async fn operations_use_the_specified_s3_requests() {
    let (fake, todo) = FakeS3::start_default().await;

    let task = todo.create(new_task("牛乳", "2本")).await.unwrap();
    assert_eq!(fake.take_log(), [Op::Put]);

    let listed = todo.list(Some(Status::Active)).await.unwrap();
    assert_eq!(listed.tasks[0].name, "牛乳");
    assert!(listed.tasks[0].updated_at.is_some());
    assert_eq!(fake.take_log(), [Op::List]);

    assert_eq!(todo.get(task.id).await.unwrap().description, "2本");
    assert_eq!(fake.take_log(), [Op::List, Op::List, Op::Get]);

    let description = TaskPatch {
        description: Some("3本".into()),
        ..Default::default()
    };
    todo.update(task.id, description).await.unwrap();
    assert_eq!(fake.take_log(), [Op::List, Op::List, Op::Put, Op::Delete]);

    todo.update(task.id, rename("豆乳")).await.unwrap();
    assert_eq!(fake.take_log(), [Op::List, Op::List, Op::Copy, Op::Delete]);

    let done = todo.complete(task.id).await.unwrap();
    assert_eq!((done.status, done.id), (Status::Archive, task.id));
    assert_eq!(fake.take_log(), [Op::List, Op::List, Op::Copy, Op::Delete]);
    assert!(
        todo.list(Some(Status::Active))
            .await
            .unwrap()
            .tasks
            .is_empty()
    );

    todo.reopen(task.id).await.unwrap();
    let detail = todo.get(task.id).await.unwrap();
    assert_eq!(detail.task.status, Status::Active);
    assert_eq!(
        (detail.task.name.as_str(), detail.description.as_str()),
        ("豆乳", "3本")
    );

    assert!(todo.delete(task.id).await.unwrap());
    assert!(fake.keys().is_empty());
    assert!(!todo.delete(task.id).await.unwrap());
    assert!(matches!(todo.get(task.id).await, Err(Error::NotFound(_))));
}

#[tokio::test]
async fn updating_everything_at_once_writes_then_deletes() {
    let (fake, todo) = FakeS3::start_default().await;
    let task = todo.create(new_task("a", "old")).await.unwrap();
    fake.take_log();
    let patch = TaskPatch {
        name: Some("b".into()),
        due: Some(Some("2026-12-24".parse().unwrap())),
        category: Some(Some("仕事".into())),
        tags: Some(vec!["x".into(), "y".into(), "x".into()]),
        description: Some("new".into()),
    };
    todo.update(task.id, patch).await.unwrap();
    assert_eq!(fake.take_log(), [Op::List, Op::List, Op::Put, Op::Delete]);

    let detail = todo.get(task.id).await.unwrap();
    assert_eq!(detail.description, "new");
    assert_eq!(detail.task.tags, ["x", "y"]);
    assert_eq!(detail.task.due.unwrap().to_string(), "2026-12-24T23:59:00Z");

    let clear = TaskPatch {
        due: Some(None),
        category: Some(None),
        tags: Some(vec![]),
        ..Default::default()
    };
    let cleared = todo.update(task.id, clear).await.unwrap();
    assert_eq!(
        (cleared.due, cleared.category, cleared.tags),
        (None, None, vec![])
    );
}

#[tokio::test]
async fn invalid_input_never_touches_existing_data() {
    let (fake, todo) = FakeS3::start_default().await;
    assert!(matches!(
        todo.create(new_task("", "")).await,
        Err(Error::Validation(_))
    ));
    assert!(fake.take_log().is_empty());

    let task = todo.create(new_task("a", "keep")).await.unwrap();
    let before = fake.keys();
    let too_long = TaskPatch {
        tags: Some((0..100).map(|i| format!("long-tag-{i}")).collect()),
        ..Default::default()
    };
    for patch in [rename(&"あ".repeat(34)), too_long, TaskPatch::default()] {
        assert!(matches!(
            todo.update(task.id, patch).await,
            Err(Error::Validation(_))
        ));
    }
    assert_eq!(fake.keys(), before);
}

#[tokio::test]
async fn listing_follows_every_page_and_sorts_by_due() {
    let (fake, mut config) = FakeS3::start().await;
    config.list_page_size = Some(2);
    let todo = KeyTodo::new(&config).unwrap();
    for i in 0..7 {
        let mut task = new_task(&format!("t{i}"), "");
        if i > 0 {
            task.due = Some(format!("2026-12-{:02}", 20 - i).parse().unwrap());
        }
        todo.create(task).await.unwrap();
    }
    fake.take_log();
    let names: Vec<_> = todo
        .list(None)
        .await
        .unwrap()
        .tasks
        .into_iter()
        .map(|t| t.name)
        .collect();
    assert_eq!(names, ["t6", "t5", "t4", "t3", "t2", "t1", "t0"]);
    assert_eq!(fake.take_log().len(), 5);
}

#[tokio::test]
async fn an_incomplete_listing_is_an_error() {
    let (fake, todo) = FakeS3::start_default().await;
    fake.fail(Op::List, 1, Fault::TruncateWithoutToken);
    assert!(matches!(
        todo.list(None).await,
        Err(Error::InvalidResponse { .. })
    ));
}

#[tokio::test]
async fn unknown_keys_are_reported_and_folder_markers_ignored() {
    let (fake, todo) = FakeS3::start_default().await;
    fake.insert("keytodo/v1/active/", "");
    fake.insert("keytodo/v1/active/memo.txt", "");
    let list = todo.list(None).await.unwrap();
    assert!(list.tasks.is_empty());
    assert_eq!(list.skipped_keys, ["keytodo/v1/active/memo.txt"]);
}

#[tokio::test]
async fn a_failed_copy_keeps_the_original() {
    for fault in [Fault::Status(500), Fault::ErrorInBody] {
        let (fake, todo) = FakeS3::start_default().await;
        let task = todo.create(new_task("a", "keep")).await.unwrap();
        let before = fake.keys();
        fake.fail(Op::Copy, 1, fault);
        assert!(matches!(
            todo.complete(task.id).await,
            Err(Error::Storage { .. })
        ));
        assert_eq!(fake.keys(), before);

        todo.complete(task.id).await.unwrap();
        assert_eq!(todo.get(task.id).await.unwrap().description, "keep");
    }
}

#[tokio::test]
async fn a_failed_delete_is_partial_and_recovers_by_retrying() {
    let (fake, todo) = FakeS3::start_default().await;
    let task = todo.create(new_task("a", "keep")).await.unwrap();
    let original = fake.keys();
    fake.fail(Op::Delete, 1, Fault::Status(503));

    let (moved, remaining) = partial(todo.complete(task.id).await.unwrap_err());
    assert_eq!(moved.unwrap().status, Status::Archive);
    assert_eq!(remaining, original);
    assert_eq!(fake.keys().len(), 2);

    // 重複していても、最新の状態が1件だけ見える。
    let all = todo.list(None).await.unwrap().tasks;
    assert_eq!((all.len(), all[0].status), (1, Status::Archive));

    fake.take_log();
    todo.complete(task.id).await.unwrap();
    assert_eq!(fake.take_log(), [Op::List, Op::List, Op::Delete]);
    assert_eq!(fake.keys().len(), 1);
    assert_eq!(todo.get(task.id).await.unwrap().description, "keep");
}

#[tokio::test]
async fn retrying_recovers_even_when_timestamps_are_equal() {
    let (fake, todo) = FakeS3::start_default().await;
    fake.freeze_clock();
    let task = todo.create(new_task("z", "old")).await.unwrap();
    let patch = TaskPatch {
        description: Some("new".into()),
        ..rename("a")
    };
    fake.fail(Op::Delete, 1, Fault::Status(503));
    partial(todo.update(task.id, patch.clone()).await.unwrap_err());
    todo.update(task.id, patch).await.unwrap();
    let detail = todo.get(task.id).await.unwrap();
    assert_eq!(
        (detail.task.name.as_str(), detail.description.as_str()),
        ("a", "new")
    );

    todo.complete(task.id).await.unwrap();
    fake.fail(Op::Delete, 1, Fault::Status(503));
    partial(todo.reopen(task.id).await.unwrap_err());
    assert_eq!(todo.reopen(task.id).await.unwrap().status, Status::Active);
    assert_eq!(fake.keys().len(), 1);
}

#[tokio::test]
async fn a_failed_task_deletion_never_resurrects_old_content() {
    let (fake, todo) = FakeS3::start_default().await;
    let task = todo.create(new_task("old", "")).await.unwrap();
    fake.fail(Op::Delete, 2, Fault::Status(503));
    partial(todo.update(task.id, rename("new")).await.unwrap_err());

    let (state, remaining) = partial(todo.delete(task.id).await.unwrap_err());
    assert!(state.is_none());
    assert_eq!(remaining.len(), 1);
    assert_eq!(todo.get(task.id).await.unwrap().task.name, "new");

    assert!(todo.delete(task.id).await.unwrap());
    assert!(fake.keys().is_empty());
}

#[tokio::test]
async fn unsupported_copy_falls_back_to_get_and_put() {
    // コピー先に何かが残り得る場合は、代替の書き込みが成功した後で片付ける。
    for (fault, cleanup) in [
        (Fault::Status(501), &[][..]),
        (Fault::IgnoreCopyHeader, &[Op::Delete]),
    ] {
        let (fake, todo) = FakeS3::start_default().await;
        let task = todo.create(new_task("a", "本文")).await.unwrap();
        fake.take_log();
        fake.fail(Op::Copy, 1, fault);
        todo.complete(task.id).await.unwrap();
        assert_eq!(
            fake.take_log(),
            [
                &[Op::List, Op::List, Op::Copy, Op::Get, Op::Put, Op::Delete][..],
                cleanup
            ]
            .concat()
        );
        assert_eq!(todo.get(task.id).await.unwrap().description, "本文");
        assert_eq!(fake.keys().len(), 1);
    }

    let (fake, mut config) = FakeS3::start().await;
    config.copy_mode = CopyMode::GetPut;
    let todo = KeyTodo::new(&config).unwrap();
    let task = todo.create(new_task("a", "本文")).await.unwrap();
    todo.complete(task.id).await.unwrap();
    assert!(!fake.take_log().contains(&Op::Copy));
}

#[tokio::test]
async fn an_empty_object_left_by_an_ignored_copy_never_wins() {
    // 代替のGETも失敗する場合と、代替を許可していない場合。
    for mode in [CopyMode::Auto, CopyMode::Native] {
        let (fake, mut config) = FakeS3::start().await;
        config.copy_mode = mode;
        let todo = KeyTodo::new(&config).unwrap();
        let task = todo.create(new_task("a", "本文")).await.unwrap();
        fake.fail(Op::Copy, 1, Fault::IgnoreCopyHeader);
        if mode == CopyMode::Auto {
            fake.fail(Op::Get, 1, Fault::Status(500));
        }
        assert!(todo.complete(task.id).await.is_err());
        let detail = todo.get(task.id).await.unwrap();
        assert_eq!(
            (detail.task.status, detail.description.as_str()),
            (Status::Active, "本文")
        );
    }
}

#[tokio::test]
async fn invalid_configuration_is_rejected() {
    let (_fake, config) = FakeS3::start().await;
    let rejected = |change: fn(&mut keytodo_core::S3Config)| {
        let mut config = config.clone();
        change(&mut config);
        matches!(KeyTodo::new(&config), Err(Error::Config(_)))
    };
    assert!(rejected(|c| c.endpoint = "localhost:9000".into()));
    assert!(rejected(
        |c| c.endpoint = "https://user:pass@example.com".into()
    ));
    assert!(rejected(|c| c.bucket = "a/b".into()));
    assert!(rejected(|c| c.region.clear()));
    assert!(rejected(|c| c.root_prefix = "../x".into()));
    assert!(rejected(
        |c| c.addressing_style = AddressingStyle::VirtualHosted
    ));
    assert!(!format!("{config:?}").contains("secret\""));
}

#[tokio::test]
async fn transport_errors_include_the_root_cause() {
    let (_fake, mut config) = FakeS3::start().await;
    config.endpoint = "http://127.0.0.1:1".into();
    let error = KeyTodo::new(&config).unwrap().list(None).await.unwrap_err();
    assert!(matches!(error, Error::Transport { .. }));
    assert!(
        error.to_string().to_lowercase().contains("refused"),
        "{error}"
    );
}

#[tokio::test]
async fn data_survives_when_copy_fallback_and_cleanup_both_fail() {
    for (mode, failing) in [
        (CopyMode::Auto, Some(Op::Get)),
        (CopyMode::Auto, Some(Op::Put)),
        (CopyMode::Native, None),
    ] {
        let (fake, mut config) = FakeS3::start().await;
        config.copy_mode = mode;
        let todo = KeyTodo::new(&config).unwrap();
        let task = todo.create(new_task("a", "本文")).await.unwrap();
        fake.fail(Op::Copy, 1, Fault::IgnoreCopyHeader);
        if let Some(op) = failing {
            fake.fail(op, 1, Fault::Status(500));
        }
        assert!(todo.complete(task.id).await.is_err());
        assert_eq!(fake.keys().len(), 2, "the empty copy must remain");

        // 残った空のオブジェクトは採用されない。
        let detail = todo.get(task.id).await.unwrap();
        assert_eq!(
            (detail.task.status, detail.description.as_str()),
            (Status::Active, "本文")
        );
        let list = todo.list(None).await.unwrap();
        assert_eq!((list.tasks.len(), list.skipped_keys.len()), (1, 1));

        // 再実行で元の内容のまま完了し、空のオブジェクトも片付く。
        todo.complete(task.id).await.unwrap();
        let detail = todo.get(task.id).await.unwrap();
        assert_eq!(
            (detail.task.status, detail.description.as_str()),
            (Status::Archive, "本文")
        );
        assert_eq!(fake.keys().len(), 1);
    }
}

#[derive(Clone, Copy, Debug)]
enum Action {
    Complete,
    Reopen,
    Rename,
    Describe,
}

impl Action {
    async fn run(self, todo: &KeyTodo, id: TaskId) -> Result<Task, Error> {
        match self {
            Self::Complete => todo.complete(id).await,
            Self::Reopen => todo.reopen(id).await,
            Self::Rename => todo.update(id, rename("renamed")).await,
            Self::Describe => {
                let patch = TaskPatch {
                    description: Some("edited".into()),
                    ..Default::default()
                };
                todo.update(id, patch).await
            }
        }
    }
}

/// 2つの操作のリクエストが取り得るすべての順序を試し、タスクが失われないことを確認する。
///
/// `copy_fault` を指定すると、COPYは常にその挙動になる。
async fn explore(
    [first, second]: [Action; 2],
    description: &str,
    copy_fault: Option<Fault>,
    setups: &[&[Action]],
) {
    let (fake, config) = FakeS3::start().await;
    // 時刻では新旧を区別できない、最も厳しい条件で確認する。
    fake.freeze_clock();
    if let Some(fault) = copy_fault {
        fake.fail(Op::Copy, usize::MAX, fault);
    }
    let client = |access_key: &str| {
        let mut config = config.clone();
        config.credentials.access_key_id = access_key.into();
        KeyTodo::new(&config).unwrap()
    };
    let (a, b) = (client("a"), client("b"));

    for setup in setups {
        let mut schedule = Vec::new();
        loop {
            fake.0.lock().unwrap().objects.clear();
            let id = a.create(new_task("a", description)).await.unwrap().id;
            for (i, action) in setup.iter().enumerate() {
                if i + 1 == setup.len() {
                    fake.fail(Op::Delete, 1, Fault::Status(503));
                    partial(action.run(&a, id).await.unwrap_err());
                } else {
                    action.run(&a, id).await.unwrap();
                }
            }

            let choices = fake
                .interleave(first.run(&a, id), second.run(&b, id), &schedule)
                .await;
            let context = format!(
                "{first:?} / {second:?}, {copy_fault:?}, setup {setup:?}, order {choices:?}"
            );
            let detail = a.get(id).await.unwrap_or_else(|e| panic!("{e}: {context}"));
            assert!(
                [description, "edited"].contains(&detail.description.as_str()),
                "{context}"
            );
            // その後の操作で1つに収束する。
            a.complete(id).await.unwrap();
            assert_eq!(fake.keys().len(), 1, "{context}");

            // 深さ優先で次の順序へ。
            schedule = choices;
            while schedule.pop_if(|last| *last).is_some() {}
            match schedule.last_mut() {
                Some(last) => *last = true,
                None => break,
            }
        }
    }
}

/// 重複なし、完了が新しい重複、再オープンが新しい重複。
const SETUPS: &[&[Action]] = &[
    &[],
    &[Action::Complete],
    &[Action::Complete, Action::Reopen],
];

#[tokio::test]
async fn concurrent_complete_and_reopen_never_lose_the_task() {
    explore([Action::Complete, Action::Reopen], "keep", None, SETUPS).await;
}

#[tokio::test]
async fn concurrent_updates_never_lose_the_task() {
    explore([Action::Rename, Action::Reopen], "keep", None, SETUPS).await;
    explore([Action::Describe, Action::Complete], "keep", None, SETUPS).await;
}

#[tokio::test]
async fn concurrent_updates_never_lose_an_empty_task_without_copy_support() {
    for fault in [Fault::IgnoreCopyHeader, Fault::CopyWithoutResult] {
        for actions in [
            [Action::Complete, Action::Complete],
            [Action::Complete, Action::Reopen],
        ] {
            explore(actions, "", Some(fault), SETUPS).await;
        }
    }
}

// 代替処理はリクエストが多く順序の数が膨らむため、重複のない状態からだけ試す。
#[tokio::test]
async fn concurrent_updates_never_lose_the_task_when_copy_is_ignored() {
    let actions = [Action::Complete, Action::Complete];
    explore(actions, "keep", Some(Fault::IgnoreCopyHeader), &[&[]]).await;
}

#[tokio::test]
async fn concurrent_updates_never_lose_the_task_when_copy_returns_no_result() {
    let actions = [Action::Complete, Action::Complete];
    explore(actions, "keep", Some(Fault::CopyWithoutResult), &[&[]]).await;
}

#[tokio::test]
async fn path_segments_stay_within_255_bytes() {
    let (fake, todo) = FakeS3::start_default().await;
    let task = NewTask {
        name: "あ".repeat(33),
        category: Some("分類".repeat(20)),
        tags: (0..10).map(|i| format!("長いタグその{i}")).collect(),
        description: "本文".into(),
        ..Default::default()
    };
    let id = todo.create(task.clone()).await.unwrap().id;
    todo.complete(id).await.unwrap();
    for key in fake.keys() {
        assert!(key.len() > 255);
        assert!(key.split('/').all(|segment| segment.len() <= 255), "{key}");
    }
    let detail = todo.get(id).await.unwrap();
    assert_eq!(detail.task.name, task.name);
    assert_eq!(detail.task.category, task.category);
    assert_eq!(detail.task.tags, task.tags);
    assert_eq!(detail.description, "本文");
}
