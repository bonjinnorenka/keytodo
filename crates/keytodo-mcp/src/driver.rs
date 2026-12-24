//! tokio::spawnを使うfutureをWorkers上で完了させる。
//!
//! Workersにはtokioのランタイムがなく、スレッドを止めて待つこともできない。そこで
//! リクエストごとにcurrent_threadランタイムを作り、進められる分だけ進めてはJSの
//! イベントループに制御を返す。ランタイムを共有すると、あるリクエストのI/Oを別の
//! リクエストから進めることになり、Workersに拒否される。

use std::{future::Future, time::Duration};

use tokio::runtime::Builder;
use worker::Delay;

/// 1回の実行でspawnされたタスクに順番を回す回数。
const TURNS: usize = 32;
const MAX_WAIT_MS: u64 = 10;

pub(crate) async fn drive<F>(future: F) -> F::Output
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    let runtime = Builder::new_current_thread()
        .build()
        .expect("current_thread runtime without drivers");
    let task = runtime.spawn(future);
    let mut wait = 0;
    loop {
        runtime.block_on(async {
            for _ in 0..TURNS {
                if task.is_finished() {
                    break;
                }
                tokio::task::yield_now().await;
            }
        });
        if task.is_finished() {
            break;
        }
        // I/Oの完了は通知されないため、間隔を広げながら確認する。
        Delay::from(Duration::from_millis(wait)).await;
        wait = (wait * 2).clamp(1, MAX_WAIT_MS);
    }
    runtime
        .block_on(task)
        .expect("panic aborts on wasm32, and the task is never cancelled")
}
