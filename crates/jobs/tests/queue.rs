//! The job queue: workers, priorities, exclusive keys, progress events,
//! cancellation reaching a subprocess, and persisted records.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use jobs::{JobEvent, JobOutput, JobQueue, JobSpec, JobState, JobStore, Priority, SqliteJobStore};

fn ok(v: i64) -> Result<JobOutput, String> {
    Ok(JobOutput {
        result: serde_json::json!(v),
        history_node_id: Some(v),
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn workers_run_in_parallel_and_priorities_order_the_queue() {
    let q = JobQueue::new(&tokio::runtime::Handle::current(), 2);
    let t0 = Instant::now();
    let a = q.submit(
        JobSpec::new("sleep", "a"),
        Box::new(|_| {
            std::thread::sleep(Duration::from_millis(300));
            ok(1)
        }),
    );
    let b = q.submit(
        JobSpec::new("sleep", "b"),
        Box::new(|_| {
            std::thread::sleep(Duration::from_millis(300));
            ok(2)
        }),
    );
    let ra = q.wait(a, None).await.unwrap();
    let rb = q.wait(b, None).await.unwrap();
    assert_eq!(ra.state, JobState::Succeeded);
    assert_eq!(rb.result, Some(serde_json::json!(2)));
    assert!(
        t0.elapsed() < Duration::from_millis(550),
        "{:?}",
        t0.elapsed()
    );

    // One worker: a blocker, then low and high; high runs first.
    let q = JobQueue::new(&tokio::runtime::Handle::current(), 1);
    let order = Arc::new(Mutex::new(Vec::new()));
    let blk = q.submit(
        JobSpec::new("x", "blocker"),
        Box::new(|_| {
            std::thread::sleep(Duration::from_millis(150));
            ok(0)
        }),
    );
    let mut ids = vec![];
    for (p, name) in [(Priority::Low, "low"), (Priority::High, "high")] {
        let o = order.clone();
        let mut s = JobSpec::new("x", name);
        s.priority = p;
        ids.push(q.submit(
            s,
            Box::new(move |_| {
                o.lock().unwrap().push(name);
                ok(0)
            }),
        ));
    }
    q.wait(blk, None).await.unwrap();
    for i in ids {
        q.wait(i, None).await.unwrap();
    }
    assert_eq!(*order.lock().unwrap(), vec!["high", "low"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exclusive_keys_serialise_and_events_report_progress() {
    let q = JobQueue::new(&tokio::runtime::Handle::current(), 4);
    let mut rx = q.subscribe();
    let live = Arc::new(Mutex::new((0, 0)));
    let mut ids = vec![];
    for _ in 0..3 {
        let l = live.clone();
        let mut s = JobSpec::new("x", "keyed");
        s.exclusive = Some("project".into());
        ids.push(q.submit(
            s,
            Box::new(move |ctx| {
                {
                    let mut g = l.lock().unwrap();
                    g.0 += 1;
                    g.1 = g.1.max(g.0);
                }
                ctx.progress(0.5, "half");
                std::thread::sleep(Duration::from_millis(50));
                l.lock().unwrap().0 -= 1;
                ok(0)
            }),
        ));
    }
    for i in &ids {
        q.wait(*i, None).await.unwrap();
    }
    assert_eq!(live.lock().unwrap().1, 1, "keyed jobs overlapped");
    let mut progress = 0;
    let mut finished = 0;
    while let Ok(e) = rx.try_recv() {
        match e {
            JobEvent::Progress { fraction, .. } => {
                assert_eq!(fraction, 0.5);
                progress += 1
            }
            JobEvent::Finished { .. } => finished += 1,
            _ => {}
        }
    }
    assert_eq!((progress, finished), (3, 3));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_kills_the_subprocess_and_skips_queued_jobs() {
    let sh = std::path::Path::new("/bin/sh");
    if !sh.exists() {
        return;
    }
    let q = JobQueue::new(&tokio::runtime::Handle::current(), 1);
    let running = q.submit(
        JobSpec::new("sleep", "subprocess"),
        Box::new(|ctx| {
            // What `Tools::with_cancel` does for every tool command.
            let r = tools::ToolCommand::new("/bin/sh")
                .args(["-c", "sleep 30"])
                .cancel_token(ctx.cancel_token().clone())
                .run();
            r.map(|_| JobOutput::default()).map_err(|e| e.to_string())
        }),
    );
    let queued = q.submit(JobSpec::new("x", "never"), Box::new(|_| ok(0)));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(q.get(running).unwrap().state, JobState::Running);
    let r = q.cancel(queued).unwrap();
    assert_eq!(r.state, JobState::Cancelled);
    let t0 = Instant::now();
    q.cancel(running).unwrap();
    let r = q
        .wait(running, Some(Duration::from_secs(10)))
        .await
        .unwrap();
    assert_eq!(r.state, JobState::Cancelled, "{r:?}");
    assert!(t0.elapsed() < Duration::from_secs(5));
    assert!(r.error.unwrap().contains("cancel"));
    assert!(q.cancel(running).is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn records_persist_and_restarts_show_interrupted_jobs() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("p.dubfit");
    let store: Arc<dyn JobStore> = Arc::new(SqliteJobStore::open(&db).unwrap());
    let q = JobQueue::new(&tokio::runtime::Handle::current(), 1);
    let mut s = JobSpec::new("analyze", "first");
    s.store = Some(store.clone());
    let a = q.submit(s, Box::new(|_| ok(7)));
    q.wait(a, None).await.unwrap();
    let mut s = JobSpec::new("render", "fails");
    s.store = Some(store.clone());
    let b = q.submit(s, Box::new(|_| Err("boom".into())));
    q.wait(b, None).await.unwrap();
    // A "crashed" process left one running.
    let mut stale = q.get(a).unwrap();
    stale.id = 99;
    stale.state = JobState::Running;
    stale.owner_pid = u32::MAX - 7; // no such process
    store.save(&stale).unwrap();

    // Restart: a new store and queue on the same file.
    let store2 = SqliteJobStore::open(&db).unwrap();
    assert_eq!(store2.mark_interrupted().unwrap(), 1);
    let recs = store2.list().unwrap();
    let st: Vec<_> = recs.iter().map(|r| (r.id, r.state)).collect();
    assert_eq!(
        st,
        vec![
            (a, JobState::Succeeded),
            (b, JobState::Failed),
            (99, JobState::Interrupted)
        ]
    );
    assert_eq!(recs[0].history_node_id, Some(7));
    // New ids continue after the persisted ones.
    let q2 = JobQueue::new(&tokio::runtime::Handle::current(), 1);
    let mut s = JobSpec::new("x", "after restart");
    s.store = Some(Arc::new(store2));
    assert_eq!(q2.submit(s, Box::new(|_| ok(0))), 100);
}

/// Stages with times, and every tool run of the job (through
/// the cancel token's sink) with its command, exit code and lines,
/// persisted and read back from a new store.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stages_and_tool_runs_are_recorded_and_persisted() {
    if !std::path::Path::new("/bin/sh").exists() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("p.dubfit");
    let store: Arc<dyn JobStore> = Arc::new(SqliteJobStore::open(&db).unwrap());
    let q = JobQueue::new(&tokio::runtime::Handle::current(), 1);
    let mut s = JobSpec::new("render", "stages");
    s.store = Some(store.clone());
    s.track = Some("2:1".into());
    let id = q.submit(
        s,
        Box::new(|ctx| {
            ctx.progress(0.0, "decoding");
            ctx.progress(0.2, "decoding");
            let _ = tools::ToolCommand::new("/bin/sh")
                .args(["-c", "echo hello; echo oops >&2; exit 2"])
                .cancel_token(ctx.cancel_token().clone())
                .run();
            ctx.progress(0.5, "encoding");
            Err("encoder failed".into())
        }),
    );
    let r = q.wait(id, None).await.unwrap();
    assert_eq!(r.state, JobState::Failed);
    assert_eq!(r.track.as_deref(), Some("2:1"));
    let st: Vec<_> = r
        .stages
        .iter()
        .map(|s| (s.name.as_str(), s.state))
        .collect();
    assert_eq!(
        st,
        [
            ("decoding", jobs::StageState::Done),
            ("encoding", jobs::StageState::Failed)
        ]
    );
    assert_eq!(r.stages[0].fraction, 0.2);
    assert!(r.stages[0].ended_ms.is_some() && r.stages[1].ended_ms.is_some());
    let live = q.log(id).unwrap();
    assert_eq!(live.runs.len(), 1);
    let run = &live.runs[0];
    assert_eq!(run.program, "sh");
    assert_eq!(run.exit_code, Some(2));
    assert_eq!(run.outcome.as_deref(), Some("failed"));
    assert!(
        run.lines
            .iter()
            .any(|l| l.stream == "out" && l.text == "hello")
    );
    assert!(
        run.lines
            .iter()
            .any(|l| l.stream == "err" && l.text == "oops")
    );
    // Another process reads the persisted copy.
    let again = SqliteJobStore::open(&db).unwrap();
    assert_eq!(again.load_log(id).unwrap().unwrap(), live);
    let rec = again
        .list()
        .unwrap()
        .into_iter()
        .find(|x| x.id == id)
        .unwrap();
    assert_eq!(rec.stages.len(), 2);
}

/// A quick job (High) starts at once on the quick lane while long jobs fill
/// every worker; Normal ones wait.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn quick_jobs_do_not_wait_behind_long_ones() {
    let q = JobQueue::new(&tokio::runtime::Handle::current(), 1);
    let long = q.submit(
        JobSpec::new("ads", "long"),
        Box::new(|_| {
            std::thread::sleep(Duration::from_millis(600));
            ok(0)
        }),
    );
    let normal = q.submit(JobSpec::new("ads", "normal"), Box::new(|_| ok(1)));
    let t0 = Instant::now();
    let mut s = JobSpec::new("rematch", "quick");
    s.priority = Priority::High;
    let quick = q.submit(s, Box::new(|_| ok(2)));
    let r = q.wait(quick, None).await.unwrap();
    assert_eq!(r.state, JobState::Succeeded);
    assert!(
        t0.elapsed() < Duration::from_millis(400),
        "{:?}",
        t0.elapsed()
    );
    // The Normal job still waited for the worker.
    let st = q.get(normal).unwrap();
    assert_eq!(st.state, JobState::Queued, "{st:?}");
    q.wait(long, None).await.unwrap();
    q.wait(normal, None).await.unwrap();
}

/// A running tool's progress reaches the record (`detail`,
/// `updated_ms`) and goes out as a progress event; a new stage clears it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tool_progress_reaches_the_record() {
    let q = JobQueue::new(&tokio::runtime::Handle::current(), 1);
    let mut ev = q.subscribe();
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    let id = q.submit(
        JobSpec::new("ads", "whisper"),
        Box::new(move |ctx| {
            ctx.progress(0.3, "transcribing");
            let p = tools::progress::tool_line(
                "faster-whisper-xxl",
                " 20% | 300/1500 | 01:00<<04:00 |  5.00 audio seconds/s",
            )
            .unwrap();
            ctx.cancel_token().sink().unwrap().progress(&p);
            let r = ctx.record().unwrap();
            assert_eq!(r.detail.as_ref().unwrap().progress.done, Some(300.0));
            assert!(r.updated_ms.is_some());
            ctx.progress(0.8, "classifying");
            assert!(ctx.record().unwrap().detail.is_none());
            let _ = rx.recv_timeout(Duration::from_secs(5));
            ok(1)
        }),
    );
    let mut seen = false;
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(5) {
        if let Ok(Ok(JobEvent::Progress {
            detail: Some(d), ..
        })) = tokio::time::timeout(Duration::from_millis(200), ev.recv()).await
        {
            assert_eq!(d.progress.tool, "whisper");
            assert_eq!(d.progress.rate, Some(5.0));
            seen = true;
            break;
        }
    }
    let _ = tx.send(());
    assert!(seen, "a progress event with the tool's detail");
    assert_eq!(q.wait(id, None).await.unwrap().state, JobState::Succeeded);
}
