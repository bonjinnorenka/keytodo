//! 実際のS3互換ストレージに対する統合テスト。
//!
//! `scripts/test-storage.sh` から実行する。接続先は `KEYTODO_TEST_S3_*` で指定する。

use std::env;

use keytodo_core::{
    AddressingStyle, CopyMode, Credentials, Error, KeyTodo, MAX_KEY_BYTES, NewTask, S3Config,
    Status, TaskPatch,
};

fn config(test: &str) -> S3Config {
    let var = |name: &str| {
        let name = format!("KEYTODO_TEST_S3_{name}");
        env::var(&name).unwrap_or_else(|_| panic!("{name} is required"))
    };
    let mut config = S3Config::new(
        var("ENDPOINT"),
        var("REGION"),
        var("BUCKET"),
        Credentials {
            access_key_id: var("ACCESS_KEY_ID"),
            secret_access_key: var("SECRET_ACCESS_KEY"),
            session_token: None,
        },
    );
    // エンコードが必要な文字も含め、テストの実行ごとに分離する。
    let nonce = jiff::Timestamp::now().as_nanosecond();
    config.root_prefix = format!("テスト +&<{test}>/{nonce}");
    config
}

async fn lifecycle(config: S3Config) {
    let todo = KeyTodo::new(&config).unwrap();
    let new = NewTask {
        name: "牛乳を買う🥛 a/b.c~d?&=%+".into(),
        due: Some("2026-12-24".parse().unwrap()),
        category: Some("買い物".into()),
        tags: vec!["急ぎ".into(), "a~b".into()],
        description: "2本\n<低脂肪> & \"特売\"".into(),
    };
    let created = todo.create(new.clone()).await.unwrap();

    let listed = todo.list(Some(Status::Active)).await.unwrap();
    assert!(listed.skipped_keys.is_empty());
    let [task] = &listed.tasks[..] else {
        panic!("expected one task: {listed:?}");
    };
    assert_eq!((&task.name, &task.tags), (&new.name, &new.tags));
    assert_eq!(
        todo.get(created.id).await.unwrap().description,
        new.description
    );

    let patch = TaskPatch {
        name: Some("豆乳".into()),
        ..Default::default()
    };
    todo.update(created.id, patch).await.unwrap();
    todo.complete(created.id).await.unwrap();
    todo.complete(created.id).await.unwrap();
    let detail = todo.get(created.id).await.unwrap();
    assert_eq!(
        (detail.task.status, detail.task.name.as_str()),
        (Status::Archive, "豆乳")
    );
    assert_eq!(detail.description, new.description);

    todo.reopen(created.id).await.unwrap();
    let patch = TaskPatch {
        description: Some(String::new()),
        ..Default::default()
    };
    todo.update(created.id, patch).await.unwrap();
    assert_eq!(todo.get(created.id).await.unwrap().description, "");

    assert!(todo.delete(created.id).await.unwrap());
    assert!(todo.list(None).await.unwrap().tasks.is_empty());
    assert!(matches!(
        todo.get(created.id).await,
        Err(Error::NotFound(_))
    ));
}

#[tokio::test]
#[ignore = "requires S3-compatible storage"]
async fn lifecycle_with_native_copy() {
    let mut config = config("native");
    config.copy_mode = CopyMode::Native;
    lifecycle(config).await;
}

#[tokio::test]
#[ignore = "requires S3-compatible storage"]
async fn lifecycle_with_get_put() {
    let mut config = config("get-put");
    config.copy_mode = CopyMode::GetPut;
    lifecycle(config).await;
}

#[tokio::test]
#[ignore = "requires S3-compatible storage"]
async fn lifecycle_with_virtual_hosted_style() {
    let mut config = config("virtual");
    config.endpoint = env::var("KEYTODO_TEST_S3_VIRTUAL_ENDPOINT")
        .expect("KEYTODO_TEST_S3_VIRTUAL_ENDPOINT is required");
    config.addressing_style = AddressingStyle::VirtualHosted;
    lifecycle(config).await;
}

#[tokio::test]
#[ignore = "requires S3-compatible storage"]
async fn pagination() {
    let mut config = config("pages");
    config.list_page_size = Some(2);
    let todo = KeyTodo::new(&config).unwrap();
    for i in 0..5 {
        let task = NewTask {
            name: format!("task {i}"),
            ..Default::default()
        };
        todo.create(task).await.unwrap();
    }
    let tasks = todo.list(None).await.unwrap().tasks;
    assert_eq!(tasks.len(), 5);
    for task in tasks {
        todo.delete(task.id).await.unwrap();
    }
}

#[tokio::test]
#[ignore = "requires S3-compatible storage"]
async fn longest_key_is_accepted_and_can_be_completed() {
    let mut config = config("long");
    config.root_prefix = format!("long-{}", jiff::Timestamp::now().as_nanosecond());
    let todo = KeyTodo::new(&config).unwrap();
    let mut length = MAX_KEY_BYTES;
    let task = loop {
        let new = NewTask {
            name: "a".repeat(100),
            category: Some("c".repeat(length)),
            description: "keep".into(),
            ..Default::default()
        };
        match todo.create(new).await {
            Ok(task) => break task,
            Err(Error::Validation(_)) => length -= 1,
            Err(e) => panic!("{e}"),
        }
    };
    todo.complete(task.id).await.unwrap();
    assert_eq!(todo.get(task.id).await.unwrap().description, "keep");
    assert!(todo.delete(task.id).await.unwrap());
}

#[tokio::test]
#[ignore = "requires S3-compatible storage"]
async fn wrong_credentials_are_reported() {
    let mut config = config("auth");
    config.credentials.secret_access_key = "wrong".into();
    let error = KeyTodo::new(&config).unwrap().list(None).await.unwrap_err();
    assert!(
        matches!(error, Error::Storage { status: 403, .. }),
        "{error}"
    );
}
