use tempfile::TempDir;
use tokensave::bench::{
    measure_baseline, parse_queries, run_bench, run_queries, BenchOptions, OutputFormat,
};
use tokensave::tokensave::TokenSave;

#[tokio::test]
async fn bench_runs_and_returns_report() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(
        tmp.path().join("a.rs"),
        "pub fn hello() {}\npub fn world() {}\n",
    )
    .unwrap();
    let cg = TokenSave::init(tmp.path()).await.unwrap();

    let queries_path = tmp.path().join("q.toml");
    std::fs::write(
        &queries_path,
        r#"[[query]]
task = "where is hello defined"

[[query]]
task = "what does world do"
"#,
    )
    .unwrap();

    let report = run_bench(
        &cg,
        &queries_path,
        BenchOptions {
            format: OutputFormat::Json,
            max_nodes: 20,
        },
    )
    .await
    .expect("bench run");

    assert_eq!(report.results.len(), 2);
    assert_eq!(report.aggregate.queries, 2);
    for r in &report.results {
        assert!(
            r.baseline_tokens > 0,
            "baseline must be > 0 for query: {}",
            r.task
        );
    }
}

#[tokio::test]
async fn progress_reports_each_query_with_its_baseline_facts() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("a.rs"), "pub fn hello() {}\n").unwrap();
    let cg = TokenSave::init(tmp.path()).await.unwrap();
    let queries =
        parse_queries("[[query]]\ntask = \"find hello\"\n[[query]]\ntask = \"call hello\"\n")
            .unwrap();
    let mut seen = Vec::new();
    let report = run_queries(&cg, &queries, &BenchOptions::default(), |progress| {
        assert_eq!(progress.total, 2);
        let latest = progress.completed.last().unwrap();
        assert_eq!(latest.baseline_tokens, progress.baseline.tokens);
        seen.push(latest.task.clone());
    })
    .await
    .unwrap();
    assert_eq!(seen, ["find hello", "call hello"]);
    assert_eq!(report.results.len(), 2);

    let files = ["a.rs".to_string(), "missing.rs".to_string()];
    let raised = measure_baseline(tmp.path(), &files, 100);
    assert_eq!((raised.tokens, raised.floor_applied), (100, true));
    assert_eq!(raised.unreadable_files, 1);
    let measured = measure_baseline(tmp.path(), &files, 1);
    assert_eq!((measured.tokens, measured.floor_applied), (4, false));
}

#[tokio::test]
async fn tui_json_matches_bench_without_changing_the_index() {
    let tmp = TempDir::new().unwrap();
    let project = tmp.path().join("project");
    let home = tmp.path().join("home");
    let empty = tmp.path().join("empty");
    for directory in [&project, &home, &empty] {
        std::fs::create_dir(directory).unwrap();
    }
    std::fs::write(
        project.join("a.rs"),
        "pub fn hello() {}\npub fn world() { hello(); }\n",
    )
    .unwrap();
    let cg = TokenSave::init(&project).await.unwrap();
    cg.index_all().await.unwrap();
    cg.checkpoint().await.unwrap();
    drop(cg);
    let queries = tmp.path().join("q.toml");
    std::fs::write(&queries, "[[query]]\ntask = \"where is hello defined\"\n").unwrap();
    let run = |command: &[&str], path: &std::path::Path| {
        std::process::Command::new(env!("CARGO_BIN_EXE_tokensave"))
            .args(command)
            .arg("--json")
            .arg("--queries")
            .arg(&queries)
            .arg("--path")
            .arg(path)
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("TOKENSAVE_SKIP_AGENT_MAINTENANCE", "1")
            .env("GIT_CEILING_DIRECTORIES", tmp.path())
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap()
    };
    let expected = run(&["bench"], &project);
    assert!(expected.status.success());
    let database = tokensave::config::get_tokensave_dir(&project).join("tokensave.db");
    let before = std::fs::read(&database).unwrap();
    let actual = run(&["tui", "bench"], &project);
    assert!(
        actual.status.success(),
        "{}",
        String::from_utf8_lossy(&actual.stderr)
    );
    assert_eq!(actual.stdout, expected.stdout);
    assert_eq!(std::fs::read(&database).unwrap(), before);

    let missing = run(&["tui", "bench"], &empty);
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("tokensave init"));
    assert!(std::fs::read_dir(&empty).unwrap().next().is_none());
}

#[cfg(unix)]
#[test]
fn a_named_pipe_counts_as_unreadable_instead_of_blocking() {
    let tmp = TempDir::new().unwrap();
    let status = std::process::Command::new("mkfifo")
        .arg(tmp.path().join("a.rs"))
        .status()
        .unwrap();
    assert!(status.success());
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let measured = measure_baseline(tmp.path(), &["a.rs".to_string()], 1);
        sender.send(measured.unreadable_files).ok();
    });
    let unreadable = receiver
        .recv_timeout(std::time::Duration::from_secs(20))
        .expect("the baseline must not wait for a pipe");
    assert_eq!(unreadable, 1);
}
