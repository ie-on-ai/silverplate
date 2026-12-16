//! `silverplate serve`: the hosted checker over MCP's Streamable HTTP, stateless, with JSON
//! replies and no server-sent events. Built only with the `hosted` feature.
//!
//! Nothing a request carries (its body, headers or path) reaches stdout or stderr: stdout has
//! only the listening line and the counts lines, stderr only fixed messages and, before the
//! server listens, the operator's own config paths in a config that does not load. A counts line
//! holds the day, the run's start, the path's fixed name, numbers, and each finding's kind and
//! term (a list row's term or a markup marker), never the draft or an address.
//!
//! No `log` logger and no `tracing` subscriber may be installed in this binary: axum reports
//! its events through `tracing`, and through `log` when no subscriber is set, and those events
//! could carry request data.

use std::collections::{BTreeMap, HashMap};
use std::future::{Future, IntoFuture};
use std::io::Write;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use clap::Args;
use jiff::civil::Date;
use jiff::tz::{Offset, TimeZone};
use jiff::Timestamp;
use serde::Serialize;
use serde_json::{json, Value};
use tokio::sync::Semaphore;

use crate::mcp::{self, Mode};

type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// The listing paths: `/mcp/<name>` for each place the server is listed, so each is counted and
/// limited on its own.
const LISTINGS: [&str; 4] = ["chatgpt", "claude", "playmcp", "marketplace"];

/// The name of `/mcp` itself, in the limits and counts.
const DIRECT: &str = "direct";

/// The largest request body read: 1 MiB.
const MAX_BODY: usize = 1_048_576;

/// Korea's offset from UTC, all year: the counts' days are Korean days.
const KOREA: Offset = Offset::constant(9);

/// How long a stop waits for the requests being answered.
const GRACE: Duration = Duration::from_secs(5);

#[derive(Args)]
pub struct ServeArgs {
    /// The config folder whose default packs are served (the folder that holds config.toml).
    #[arg(long, value_name = "DIR")]
    config: PathBuf,

    /// The address to listen on.
    #[arg(long, value_name = "ADDR", default_value = "127.0.0.1")]
    bind: IpAddr,

    /// The port to listen on; 0 picks a free one.
    #[arg(long, value_name = "PORT", default_value_t = 8080)]
    port: u16,

    /// Requests per minute on each path; one more gets 429.
    #[arg(long, value_name = "N", default_value_t = 600)]
    path_limit: u32,

    /// Requests per minute on all paths together; one more gets 429.
    #[arg(long, value_name = "N", default_value_t = 1200)]
    total_limit: u32,

    /// MCP requests being answered at once, 1 to 256; one more gets 503 at once, not a place in
    /// a queue. A check of a large draft takes much memory, so this bounds what the server uses.
    #[arg(
        long,
        value_name = "N",
        default_value_t = 8,
        value_parser = clap::value_parser!(u16).range(1..=256)
    )]
    max_busy: u16,

    /// Seconds between counts lines, 1 to 86400: each time, a line of the day's counts for each
    /// path whose counts changed since its last line.
    #[arg(
        long,
        value_name = "SECONDS",
        default_value_t = 600,
        value_parser = clap::value_parser!(u64).range(1..=86_400)
    )]
    counts_every: u64,
}

/// Serves until SIGTERM or SIGINT, waits up to `GRACE` for the requests being answered, then
/// prints the counts and returns. A failure to listen is an error naming the address.
pub fn run(args: ServeArgs) -> Result<(), BoxError> {
    let since = korea_time(Timestamp::now());
    // The default hook prints the panic's message, which may hold request text.
    std::panic::set_hook(Box::new(|_| {
        let _ = writeln!(std::io::stderr(), "silverplate serve: internal error");
    }));
    if !args.config.is_dir() {
        return Err("--config is not a folder: give the folder that holds config.toml".into());
    }
    // A config that does not load would start, answer `/healthz`, and then fail every check.
    if let Some(reason) = mcp::hosted_config_problem(&args.config) {
        let dir = args.config.display();
        return Err(format!("the config at {dir} does not load: {reason}").into());
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let served = runtime.block_on(serve(args, since));
    // A check still running when the wait after a stop ran out is not waited for.
    runtime.shutdown_background();
    served
}

/// Serves the run that started at `since` (see `korea_time`).
async fn serve(args: ServeArgs, since: String) -> Result<(), BoxError> {
    // Caught before the listening line, so a stop sent once the line is out is never missed.
    let stop = stop_signal().map_err(|e| format!("cannot catch SIGTERM and SIGINT: {e}"))?;
    let addr = SocketAddr::new(args.bind, args.port);
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .map_err(|e| format!("cannot listen on {addr}: {e}"))?;
    let local = listener.local_addr()?;
    {
        let mut stdout = std::io::stdout().lock();
        writeln!(stdout, "silverplate serve: listening on {local}")?;
        stdout.flush()?;
    }
    let shared = Arc::new(Shared {
        folders: crate::folders::Folders::local(args.config),
        limits: Limits::new(args.path_limit, args.total_limit),
        busy: Arc::new(Semaphore::new(usize::from(args.max_busy))),
        counts: Mutex::new(Counts::new(korea_today(), since)),
    });
    tokio::spawn(report_every(
        Arc::clone(&shared),
        Duration::from_secs(args.counts_every),
    ));
    // At the stop the server takes no more connections, and ends once the requests being
    // answered are; the wait for them ends `GRACE` after the stop.
    let (stopping, stopped) = tokio::sync::oneshot::channel();
    let server = axum::serve(listener, router(Arc::clone(&shared)))
        .with_graceful_shutdown(async move {
            stop.await;
            let _ = stopping.send(());
        })
        .into_future();
    let grace = async move {
        match stopped.await {
            Ok(()) => tokio::time::sleep(GRACE).await,
            Err(_) => std::future::pending().await,
        }
    };
    tokio::select! {
        served = server => served?,
        () = grace => {}
    }
    // Requests still being answered now are cut off, and not counted.
    report(&shared.counts, true);
    Ok(())
}

/// Resolves at the first SIGTERM, how a container host stops the server, or SIGINT.
#[cfg(unix)]
fn stop_signal() -> std::io::Result<impl Future<Output = ()>> {
    use tokio::signal::unix::{signal, SignalKind};
    let mut term = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    Ok(async move {
        tokio::select! {
            _ = term.recv() => {}
            _ = interrupt.recv() => {}
        }
    })
}

/// Resolves at the first Ctrl-C.
#[cfg(not(unix))]
fn stop_signal() -> std::io::Result<impl Future<Output = ()>> {
    Ok(async {
        // If Ctrl-C cannot be caught, serve until killed.
        if tokio::signal::ctrl_c().await.is_err() {
            std::future::pending::<()>().await;
        }
    })
}

/// What every request reads: the config folder, the limits, the places for requests being
/// answered (`--max-busy`) and the counts.
struct Shared {
    folders: crate::folders::Folders,
    limits: Limits,
    busy: Arc<Semaphore>,
    counts: Mutex<Counts>,
}

/// `/mcp` and each listing path take POST only (GET and DELETE get 405); `/healthz` answers
/// `ok`; anything else is 404.
fn router(shared: Arc<Shared>) -> Router {
    let paths = std::iter::once(("/mcp".to_string(), DIRECT))
        .chain(LISTINGS.iter().map(|name| (format!("/mcp/{name}"), *name)));
    let mut router = Router::new().route("/healthz", get(|| async { "ok" }));
    for (route, name) in paths {
        router = router.route(
            &route,
            post(
                move |State(shared): State<Arc<Shared>>, headers: HeaderMap, body: Bytes| {
                    answer(name, shared, headers, body)
                },
            ),
        );
    }
    router
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .with_state(shared)
}

/// One POST on the MCP path named `path`. No `Mcp-Session-Id` is issued and one sent is
/// ignored; `Accept` is not checked.
async fn answer(
    path: &'static str,
    shared: Arc<Shared>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    // A place among the requests being answered is taken before the limits are asked, so a
    // request turned away with 503 has not used up a place in the minute; one turned away with
    // 429 gives its place back at once.
    let Ok(place) = Arc::clone(&shared.busy).try_acquire_owned() else {
        refuse(&shared.counts, path);
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            [(header::RETRY_AFTER, "1")],
            "busy: try again in a second",
        )
            .into_response();
    };
    if !shared.limits.admit(path) {
        refuse(&shared.counts, path);
        return (
            StatusCode::TOO_MANY_REQUESTS,
            [(header::RETRY_AFTER, "60")],
            "too many requests: try again in a minute",
        )
            .into_response();
    }
    if let Some(version) = headers.get("mcp-protocol-version") {
        let known = version
            .to_str()
            .is_ok_and(|v| mcp::PROTOCOL_VERSIONS.contains(&v));
        if !known {
            return (StatusCode::BAD_REQUEST, "unsupported MCP-Protocol-Version").into_response();
        }
    }
    // The handler reads the word lists from disk on every call. The place goes with the check
    // and is given back when the check ends, not when the caller hangs up: a check is not
    // stopped by that, so callers that hang up cannot run more than `--max-busy` at once.
    tokio::task::spawn_blocking(move || {
        let answered = respond(path, &shared, &body);
        drop(place);
        answered
    })
    .await
    .unwrap_or_else(|_| (StatusCode::INTERNAL_SERVER_ERROR, "internal error").into_response())
}

/// The answer to one body: the reply with 200, 202 for a notification or a response, or 400 with
/// the JSON-RPC error for a body that is not one JSON object.
fn respond(path: &'static str, shared: &Shared, body: &[u8]) -> Response {
    let text = match std::str::from_utf8(body) {
        Ok(text) => text,
        Err(e) => {
            let error = json!({
                "jsonrpc": "2.0",
                "id": null,
                "error": {"code": -32700, "message": format!("parse error: {e}")},
            });
            return (StatusCode::BAD_REQUEST, Json(error)).into_response();
        }
    };
    let request = match mcp::parse(text) {
        Ok(request) => request,
        Err(error) => return (StatusCode::BAD_REQUEST, Json(error)).into_response(),
    };
    let reply = mcp::handle_message(&request, &shared.folders, Path::new(""), Mode::Hosted);
    // An error with no id: the body was not one object.
    if let Some(error) = reply
        .as_ref()
        .filter(|r| r["id"].is_null() && r.get("error").is_some())
    {
        return (StatusCode::BAD_REQUEST, Json(error)).into_response();
    }
    observe(&shared.counts, path, &request, reply.as_ref());
    match reply {
        Some(reply) => Json(reply).into_response(),
        None => StatusCode::ACCEPTED.into_response(),
    }
}

/// Counts a request on `path` answered 429 or 503.
fn refuse(counts: &Mutex<Counts>, path: &'static str) {
    let today = korea_today();
    counts
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .refuse(today, path);
}

/// Called after each POST the handler took as a message, with the path's name, the request and
/// the reply (`None` for a notification or a response): counts it on the path if `counted` says
/// so.
fn observe(counts: &Mutex<Counts>, path: &'static str, request: &Value, reply: Option<&Value>) {
    let Some((used, findings)) = counted(request, reply) else {
        return;
    };
    let today = korea_today();
    counts
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .add(today, path, used, findings);
}

/// What a message counts as: a successful `tools/call` of `check_text`, with the key
/// `"<kind>: <term>"` of each finding; a successful `tools/call` of `writing_guide`; or a
/// successful `prompts/get`. `None` for anything else. Of the request it reads only the method and
/// the tool's name, of a check's reply only each finding's kind and term.
fn counted(request: &Value, reply: Option<&Value>) -> Option<(Use, Vec<String>)> {
    let result = reply?.get("result")?;
    if result.get("isError").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let used = match (request["method"].as_str(), request["params"]["name"].as_str()) {
        (Some("tools/call"), Some("check_text")) => Use::Check,
        (Some("tools/call"), Some("writing_guide")) => Use::Guide,
        (Some("prompts/get"), _) => Use::Prompt,
        _ => return None,
    };
    let findings = match used {
        Use::Check => result["structuredContent"]["findings"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default(),
        Use::Guide | Use::Prompt => &[],
    };
    let keys = findings
        .iter()
        .filter_map(|finding| {
            let kind = finding["kind"].as_str()?;
            let term = finding["term"].as_str()?;
            Some(format!("{kind}: {term}"))
        })
        .collect();
    Some((used, keys))
}

/// What a counted call is counted as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Use {
    Check,
    Guide,
    Prompt,
}

/// One path's counts for the day.
#[derive(Default)]
struct Tally {
    checks: u64,
    guides: u64,
    prompts: u64,
    /// Requests answered 429 or 503.
    refused: u64,
    /// By `"<kind>: <term>"`.
    findings: BTreeMap<String, u64>,
    /// Changed since the path's last line.
    changed: bool,
}

/// The reach counts of the day in Korea, per path, in memory only; and the last lines of a day
/// that has ended, until they are printed.
struct Counts {
    day: Date,
    /// When this run started (see `korea_time`): the same in every line of the run, so lines of
    /// runs that overlap in a day can be told apart.
    since: String,
    paths: BTreeMap<&'static str, Tally>,
    ended: Vec<String>,
}

impl Counts {
    fn new(day: Date, since: String) -> Counts {
        Counts {
            day,
            since,
            paths: BTreeMap::new(),
            ended: Vec::new(),
        }
    }

    /// Moves on to `today` if it is a later day: a line for each path changed since its last line
    /// waits in `ended`, and the counts start again. An earlier day, read just before another
    /// thread moved on or from a clock set back, counts in the current day.
    fn turn(&mut self, today: Date) {
        if today <= self.day {
            return;
        }
        for (path, tally) in &self.paths {
            if tally.changed {
                self.ended.push(line(self.day, path, &self.since, tally));
            }
        }
        self.paths.clear();
        self.day = today;
    }

    /// Counts one call on `path`, with the keys of a check's findings.
    fn add(&mut self, today: Date, path: &'static str, used: Use, findings: Vec<String>) {
        self.turn(today);
        let tally = self.paths.entry(path).or_default();
        match used {
            Use::Check => tally.checks += 1,
            Use::Guide => tally.guides += 1,
            Use::Prompt => tally.prompts += 1,
        }
        for key in findings {
            *tally.findings.entry(key).or_default() += 1;
        }
        tally.changed = true;
    }

    /// Counts one request on `path` answered 429 or 503.
    fn refuse(&mut self, today: Date, path: &'static str) {
        self.turn(today);
        let tally = self.paths.entry(path).or_default();
        tally.refused += 1;
        tally.changed = true;
    }

    /// The lines due now: an ended day's first, then a line for each path changed since its last
    /// line, or with `all` for each path with any count.
    fn lines(&mut self, today: Date, all: bool) -> Vec<String> {
        self.turn(today);
        let mut lines = std::mem::take(&mut self.ended);
        for (path, tally) in &mut self.paths {
            if tally.changed || all {
                lines.push(line(self.day, path, &self.since, tally));
                tally.changed = false;
            }
        }
        lines
    }
}

/// One counts line, its fields in this order.
#[derive(Serialize)]
struct Line<'a> {
    counts: String,
    path: &'a str,
    since: &'a str,
    checks: u64,
    guides: u64,
    prompts: u64,
    refused: u64,
    findings: &'a BTreeMap<String, u64>,
}

/// The counts line of `path` on `day` in the run that started at `since`: one JSON object.
fn line(day: Date, path: &str, since: &str, tally: &Tally) -> String {
    let line = Line {
        counts: day.to_string(),
        path,
        since,
        checks: tally.checks,
        guides: tally.guides,
        prompts: tally.prompts,
        refused: tally.refused,
        findings: &tally.findings,
    };
    serde_json::to_string(&line).expect("strings and numbers are always JSON")
}

/// The day in Korea at `at`.
fn korea_day(at: Timestamp) -> Date {
    KOREA.to_datetime(at).date()
}

fn korea_today() -> Date {
    korea_day(Timestamp::now())
}

/// `at` in Korea to the second, RFC 3339: `2026-12-08T20:45:18+09:00`.
fn korea_time(at: Timestamp) -> String {
    at.to_zoned(TimeZone::fixed(KOREA))
        .strftime("%Y-%m-%dT%H:%M:%S%:z")
        .to_string()
}

/// Every `every`, prints a line for each path whose counts changed since its last line.
async fn report_every(shared: Arc<Shared>, every: Duration) {
    let mut ticks = tokio::time::interval_at(tokio::time::Instant::now() + every, every);
    loop {
        ticks.tick().await;
        report(&shared.counts, false);
    }
}

/// Prints the lines due now (see `Counts::lines`) to stdout.
fn report(counts: &Mutex<Counts>, all: bool) {
    let today = korea_today();
    let mut counts = counts.lock().unwrap_or_else(PoisonError::into_inner);
    // Written under the lock, so the timer's lines and the stop's never interleave.
    let mut stdout = std::io::stdout().lock();
    for line in counts.lines(today, all) {
        let _ = writeln!(stdout, "{line}");
    }
    let _ = stdout.flush();
}

/// Fixed one-minute windows counted from the start, in memory: per path and in total, never per
/// caller, since a platform's users all reach the server from that platform's addresses.
struct Limits {
    per_path: u32,
    total: u32,
    started: Instant,
    window: Mutex<Window>,
}

#[derive(Default)]
struct Window {
    minute: u64,
    total: u32,
    per_path: HashMap<&'static str, u32>,
}

impl Limits {
    fn new(per_path: u32, total: u32) -> Limits {
        Limits {
            per_path,
            total,
            started: Instant::now(),
            window: Mutex::new(Window::default()),
        }
    }

    /// Counts a request on `path` in the current minute, or false when the path or the total is
    /// at its limit; a refused request is not counted.
    fn admit(&self, path: &'static str) -> bool {
        let minute = self.started.elapsed().as_secs() / 60;
        let mut guard = self.window.lock().unwrap_or_else(PoisonError::into_inner);
        let window = &mut *guard;
        if window.minute != minute {
            *window = Window {
                minute,
                ..Window::default()
            };
        }
        let on_path = window.per_path.entry(path).or_insert(0);
        if *on_path >= self.per_path || window.total >= self.total {
            return false;
        }
        *on_path += 1;
        window.total += 1;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(text: &str) -> Date {
        text.parse().unwrap()
    }

    /// The start of the run in the tests' counts.
    const SINCE: &str = "2026-12-07T08:00:00+09:00";

    fn counts(day: Date) -> Counts {
        Counts::new(day, SINCE.to_string())
    }

    fn request(method: &str, name: &str) -> Value {
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": method,
            "params": {"name": name, "arguments": {"text": "the draft"}},
        })
    }

    fn result(result: Value) -> Value {
        json!({"jsonrpc": "2.0", "id": 1, "result": result})
    }

    #[test]
    fn the_start_is_korean_time_to_the_second() {
        let at = |text: &str| text.parse::<Timestamp>().unwrap();
        assert_eq!(
            korea_time(at("2026-12-08T11:45:18.987Z")),
            "2026-12-08T20:45:18+09:00"
        );
        assert_eq!(
            korea_time(at("2026-12-07T15:00:00Z")),
            "2026-12-08T00:00:00+09:00"
        );
    }

    #[test]
    fn days_are_korean() {
        let at = |text: &str| text.parse::<Timestamp>().unwrap();
        assert_eq!(korea_day(at("2026-12-07T14:59:59Z")), day("2026-12-07"));
        assert_eq!(korea_day(at("2026-12-07T15:00:00Z")), day("2026-12-08"));
    }

    #[test]
    fn only_successful_calls_count_and_findings_by_kind_and_term() {
        let check = request("tools/call", "check_text");
        let found = result(json!({
            "content": [{"type": "text", "text": "the draft"}],
            "structuredContent": {
                "clean": false,
                "findings": [
                    {
                        "file": "(text)",
                        "where": "line 1",
                        "kind": "replace",
                        "term": "deep dive",
                        "gloss": "detailed review",
                    },
                    {"file": "(text)", "where": "line 2", "kind": "markup", "term": "**", "gloss": "g"},
                ],
                "warnings": [],
            },
        }));
        assert_eq!(
            counted(&check, Some(&found)),
            Some((
                Use::Check,
                vec!["replace: deep dive".to_string(), "markup: **".to_string()]
            ))
        );
        let tool_error = result(json!({"content": [], "isError": true}));
        assert_eq!(counted(&check, Some(&tool_error)), None);
        let rpc_error = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "error": {"code": -32602, "message": "m"},
        });
        assert_eq!(counted(&check, Some(&rpc_error)), None);
        assert_eq!(counted(&check, None), None);
        let guide = result(json!({
            "content": [],
            "structuredContent": {"guide": "g", "warnings": []},
        }));
        assert_eq!(
            counted(&request("tools/call", "writing_guide"), Some(&guide)),
            Some((Use::Guide, vec![]))
        );
        let prompt = result(json!({"description": "d", "messages": []}));
        assert_eq!(
            counted(&request("prompts/get", "golden_apple"), Some(&prompt)),
            Some((Use::Prompt, vec![]))
        );
        assert_eq!(counted(&request("initialize", ""), Some(&result(json!({})))), None);
        assert_eq!(counted(&json!([1]), Some(&found)), None);
    }

    #[test]
    fn lines_for_changed_paths_and_the_last_of_each_day() {
        let monday = day("2026-12-07");
        let tuesday = day("2026-12-08");
        let mut counts = counts(monday);
        counts.add(monday, "chatgpt", Use::Check, vec!["replace: deep dive".into()]);
        counts.add(monday, "direct", Use::Guide, vec![]);
        assert_eq!(
            counts.lines(monday, false),
            [
                r#"{"counts":"2026-12-07","path":"chatgpt","since":"2026-12-07T08:00:00+09:00","checks":1,"guides":0,"prompts":0,"refused":0,"findings":{"replace: deep dive":1}}"#,
                r#"{"counts":"2026-12-07","path":"direct","since":"2026-12-07T08:00:00+09:00","checks":0,"guides":1,"prompts":0,"refused":0,"findings":{}}"#,
            ]
        );
        assert!(counts.lines(monday, false).is_empty());
        counts.add(monday, "chatgpt", Use::Check, vec!["replace: deep dive".into()]);
        // The first call of Tuesday ends Monday: chatgpt's last line of Monday waits to be printed.
        counts.add(tuesday, "claude", Use::Prompt, vec![]);
        assert_eq!(
            counts.lines(tuesday, false),
            [
                r#"{"counts":"2026-12-07","path":"chatgpt","since":"2026-12-07T08:00:00+09:00","checks":2,"guides":0,"prompts":0,"refused":0,"findings":{"replace: deep dive":2}}"#,
                r#"{"counts":"2026-12-08","path":"claude","since":"2026-12-07T08:00:00+09:00","checks":0,"guides":0,"prompts":1,"refused":0,"findings":{}}"#,
            ]
        );
        // At a stop, each path with any count, changed or not.
        assert_eq!(
            counts.lines(tuesday, true),
            [r#"{"counts":"2026-12-08","path":"claude","since":"2026-12-07T08:00:00+09:00","checks":0,"guides":0,"prompts":1,"refused":0,"findings":{}}"#]
        );
        // A call that read Monday's date after Tuesday began counts in Tuesday.
        counts.add(monday, "claude", Use::Prompt, vec![]);
        assert_eq!(
            counts.lines(monday, false),
            [r#"{"counts":"2026-12-08","path":"claude","since":"2026-12-07T08:00:00+09:00","checks":0,"guides":0,"prompts":2,"refused":0,"findings":{}}"#]
        );
    }

    #[test]
    fn a_refused_request_is_counted_and_gives_its_path_a_line() {
        let monday = day("2026-12-07");
        let tuesday = day("2026-12-08");
        let mut counts = counts(monday);
        counts.refuse(monday, "playmcp");
        counts.add(monday, "playmcp", Use::Check, vec![]);
        counts.refuse(monday, "playmcp");
        assert_eq!(
            counts.lines(monday, false),
            [r#"{"counts":"2026-12-07","path":"playmcp","since":"2026-12-07T08:00:00+09:00","checks":1,"guides":0,"prompts":0,"refused":2,"findings":{}}"#]
        );
        // A refusal is counted in its day like a call: the first of Tuesday ends Monday.
        counts.refuse(tuesday, "marketplace");
        assert_eq!(
            counts.lines(tuesday, false),
            [r#"{"counts":"2026-12-08","path":"marketplace","since":"2026-12-07T08:00:00+09:00","checks":0,"guides":0,"prompts":0,"refused":1,"findings":{}}"#]
        );
    }

    #[test]
    fn a_busy_server_answers_503_and_keeps_the_minute_s_places() {
        let shared = Arc::new(Shared {
            folders: crate::folders::Folders::local(
                Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/config"),
            ),
            limits: Limits::new(1, 1),
            busy: Arc::new(Semaphore::new(1)),
            counts: Mutex::new(counts(korea_today())),
        });
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let initialize = Bytes::from(
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}).to_string(),
        );
        let ask = || {
            runtime.block_on(answer(
                "chatgpt",
                Arc::clone(&shared),
                HeaderMap::new(),
                initialize.clone(),
            ))
        };
        // The test holds the only place, as a check in progress would.
        let held = Arc::clone(&shared.busy).try_acquire_owned().unwrap();
        let busy = ask();
        assert_eq!(busy.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(busy.headers()[header::RETRY_AFTER], "1");
        drop(held);
        // The 503 used no place in the minute: with a limit of one, the next request is served,
        // and its place is given back once it is answered.
        assert_eq!(ask().status(), StatusCode::OK);
        assert_eq!(shared.busy.available_permits(), 1);
        assert_eq!(ask().status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(shared.busy.available_permits(), 1);
        let lines = shared.counts.lock().unwrap().lines(korea_today(), true);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains(r#""path":"chatgpt""#), "{}", lines[0]);
        assert!(lines[0].contains(r#""checks":0,"guides":0,"prompts":0,"refused":2,"#), "{}", lines[0]);
    }

    #[test]
    fn a_day_with_no_later_call_still_gets_its_last_line() {
        let monday = day("2026-12-07");
        let mut counts = counts(monday);
        counts.add(monday, "playmcp", Use::Check, vec![]);
        assert_eq!(
            counts.lines(day("2026-12-08"), false),
            [r#"{"counts":"2026-12-07","path":"playmcp","since":"2026-12-07T08:00:00+09:00","checks":1,"guides":0,"prompts":0,"refused":0,"findings":{}}"#]
        );
        assert!(counts.lines(day("2026-12-08"), true).is_empty());
    }
}
