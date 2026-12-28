use std::{
    io::{BufRead, BufReader},
    path::PathBuf,
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

use melotui_bus::{channel::IpcWorker, command::DownloadCommand, event::IpcEvent};
use melotui_core::state::DownloadCandidate;

use crate::{
    progress::parse_progress,
    tags::{REPORT, Reports, retag},
};

pub(crate) enum InternalEvent {
    Progress(u8),
    ItemFinished,
    Finished,
    Failed(String),
    LyricsFetched(PathBuf),
    LyricsFailed {
        save_path: PathBuf,
        error: String,
    },
    LyricsSearchResults {
        lrclib_results: Vec<melotui_core::state::lyrics::LyricsCandidate>,
        ovh_results: Vec<melotui_core::state::lyrics::LyricsCandidate>,
    },
    SearchResult {
        id: u64,
        candidate: DownloadCandidate,
    },
    SearchFinished {
        id: u64,
        error: Option<String>,
    },
}

/// A search under way: the flag that stops it, and its thread.
struct Search {
    cancel: Arc<AtomicBool>,
    thread: thread::JoinHandle<()>,
}

impl Search {
    /// Stops the search, waiting until the yt-dlp it runs are gone.
    fn stop(self) {
        self.cancel.store(true, Ordering::SeqCst);
        if self.thread.join().is_err() {
            tracing::error!("The search's thread had panicked");
        }
    }
}

pub fn run(worker: impl IpcWorker<DownloadCommand>) {
    tracing::info!("Download worker started");

    // bridge download thread -> ipc
    let (internal_tx, internal_rx) = mpsc::channel::<InternalEvent>();

    // cancellation flag
    let mut cancel_flag: Option<Arc<AtomicBool>> = None;
    // The download running, to wait on at shutdown.
    let mut download: Option<thread::JoinHandle<()>> = None;
    // The search for something to download under way.
    let mut search: Option<Search> = None;

    loop {
        // Always use timeout so we can periodically check internal_rx for background task events
        let cmd = worker.recv_timeout(Duration::from_millis(100));

        if let Some(cmd) = cmd {
            tracing::debug!("Worker received command: {:?}", cmd);

            match cmd {
                DownloadCommand::Request {
                    query,
                    download_path,
                    cookies_from_browser,
                } => {
                    if cancel_flag.is_some() {
                        tracing::warn!("Download already running, ignoring");
                        continue;
                    }

                    tracing::info!("Starting download for: {}", query);

                    let flag = Arc::new(AtomicBool::new(false));
                    cancel_flag = Some(flag.clone());

                    let tx = internal_tx.clone();

                    download = Some(thread::spawn(move || {
                        download_task(query, download_path, cookies_from_browser, tx, flag);
                    }));
                }

                DownloadCommand::FetchLyrics {
                    track_name,
                    artist_name,
                    album_name,
                    duration_secs,
                    title_alone,
                    save_path,
                    provider,
                    provider_id,
                } => {
                    tracing::info!(
                        "Starting lyrics fetch for: {} - {}",
                        artist_name,
                        track_name
                    );
                    let tx_clone = internal_tx.clone();
                    thread::spawn(move || {
                        fetch_lyrics_task(
                            track_name,
                            artist_name,
                            album_name,
                            duration_secs,
                            title_alone,
                            save_path,
                            provider,
                            provider_id,
                            tx_clone,
                        );
                    });
                }

                DownloadCommand::SearchLyrics { query } => {
                    tracing::info!("Starting lyrics search for: {}", query);
                    let tx = internal_tx.clone();
                    thread::spawn(move || {
                        search_lyrics_task(query, tx);
                    });
                }

                DownloadCommand::Search {
                    id,
                    query,
                    cookies_from_browser,
                } => {
                    tracing::info!("Searching for downloads: {}", query);
                    if let Some(search) = search.take() {
                        search.stop();
                    }
                    let cancel = Arc::new(AtomicBool::new(false));
                    let (tx, flag) = (internal_tx.clone(), cancel.clone());
                    search = Some(Search {
                        cancel,
                        thread: thread::spawn(move || {
                            crate::search::run(
                                id,
                                &query,
                                cookies_from_browser.as_deref(),
                                &tx,
                                &flag,
                            );
                        }),
                    });
                }

                DownloadCommand::CancelSearch => {
                    if let Some(search) = search.take() {
                        search.stop();
                    }
                }

                DownloadCommand::Cancel => {
                    if let Some(flag) = &cancel_flag {
                        tracing::info!("Signaling cancellation...");
                        flag.store(true, Ordering::SeqCst);
                    }
                }

                DownloadCommand::Shutdown => {
                    tracing::info!("Worker: shutdown requested");
                    if let Some(flag) = &cancel_flag {
                        flag.store(true, Ordering::SeqCst);
                    }
                    if let Some(search) = search.take() {
                        search.stop();
                    }
                    // Waited for: the download's thread is what stops yt-dlp,
                    // and the process ending first left yt-dlp running.
                    if let Some(download) = download.take()
                        && download.join().is_err()
                    {
                        tracing::error!("The download's thread had panicked");
                    }
                    break;
                }
            }
        }

        // drain internal events from child process
        while let Ok(evt) = internal_rx.try_recv() {
            match evt {
                InternalEvent::Progress(percent) => {
                    worker.send(IpcEvent::DownloadProgress { percent });
                }
                InternalEvent::ItemFinished => {
                    worker.send(IpcEvent::DownloadItemFinished);
                }
                InternalEvent::Finished => {
                    worker.send(IpcEvent::DownloadFinished);
                    cancel_flag = None;
                }
                InternalEvent::Failed(error) => {
                    worker.send(IpcEvent::DownloadFailed { error });
                    cancel_flag = None;
                }
                InternalEvent::LyricsFetched(save_path) => {
                    worker.send(IpcEvent::LyricsFetched { save_path });
                }
                InternalEvent::LyricsFailed { save_path, error } => {
                    worker.send(IpcEvent::LyricsFetchFailed { save_path, error });
                }
                InternalEvent::SearchResult { id, candidate } => {
                    worker.send(IpcEvent::DownloadSearchResult { id, candidate });
                }
                InternalEvent::SearchFinished { id, error } => {
                    worker.send(IpcEvent::DownloadSearchFinished { id, error });
                }
                InternalEvent::LyricsSearchResults {
                    lrclib_results,
                    ovh_results,
                } => {
                    worker.send(IpcEvent::LyricsSearchResults {
                        lrclib_results,
                        ovh_results,
                    });
                }
            }
        }
    }

    tracing::info!("Download worker exited");
}

fn download_task(
    query: String,
    dl_path: PathBuf,
    cookies_from_browser: Option<String>,
    tx: mpsc::Sender<InternalEvent>,
    cancel: Arc<AtomicBool>,
) {
    tracing::debug!("YT-DLP Thread Spawned, root: {:?}", dl_path);

    let target = if query.starts_with("http://") || query.starts_with("https://") {
        query
    } else {
        format!("ytsearch1:{query}")
    };

    let mut reports = Reports::new(std::env::temp_dir().join(format!(
        "melotui-download-{}-{}.jsonl",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    )));

    let mut command = Command::new("yt-dlp");
    command
        .args(yt_dlp_args(
            &target,
            &dl_path,
            &reports.template(),
            cookies_from_browser.as_deref(),
        ))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    in_a_group_of_its_own(&mut command);
    let cmd = command.spawn();

    let mut child = match cmd {
        Ok(c) => c,
        Err(e) => {
            let _ = tx.send(InternalEvent::Failed(format!(
                "Failed to start yt-dlp: {e}"
            )));
            return;
        }
    };

    // read stdout/stderr

    let stderr = child.stderr.take().unwrap();
    let stdout = child.stdout.take().unwrap();

    let tx_err = tx.clone();
    let cancel_err = cancel.clone();
    // The last thing yt-dlp said went wrong, for saying why it failed.
    let last_error = Arc::new(std::sync::Mutex::new(None::<String>));
    let said = last_error.clone();

    // stderr reader
    let stderr_reader = thread::spawn(move || {
        let reader = BufReader::new(stderr);
        for line in reader.lines().map_while(Result::ok) {
            if cancel_err.load(Ordering::SeqCst) {
                return;
            }
            if let Some(error) = error_in(&line)
                && let Ok(mut said) = said.lock()
            {
                tracing::warn!("yt-dlp: {line}");
                *said = Some(error.to_string());
            }
            // check progress on stderr
            if let Some(pct) = parse_progress(&line) {
                let _ = tx_err.send(InternalEvent::Progress(pct));
            }
        }
    });

    let tx_out = tx.clone();
    let cancel_out = cancel.clone();

    // stdout reader
    thread::spawn(move || {
        let reader = BufReader::new(stdout);
        for line in reader.lines().map_while(Result::ok) {
            if cancel_out.load(Ordering::SeqCst) {
                return;
            }
            tracing::debug!("yt-dlp: {}", line);
            // check progress on stdout
            if let Some(pct) = parse_progress(&line) {
                let _ = tx_out.send(InternalEvent::Progress(pct));
            }
            if line.contains("MELOTUI_ITEM_FINISHED") {
                for report in reports.take_new() {
                    match retag(&report) {
                        Ok(path) => tracing::info!("Tagged {path:?} with its song"),
                        Err(e) => tracing::warn!("Could not tag a download: {e}"),
                    }
                }
                let _ = tx_out.send(InternalEvent::ItemFinished);
            }
        }
    });

    // monitor process
    loop {
        if cancel.load(Ordering::SeqCst) {
            tracing::info!("Killing yt-dlp process...");
            kill_with_its_children(&mut child);
            let _ = tx.send(InternalEvent::Failed("Cancelled".into()));
            return;
        }

        match child.try_wait() {
            Ok(Some(status)) => {
                if status.success() {
                    let _ = tx.send(InternalEvent::Finished);
                } else {
                    // Its last words are read to the end first.
                    let _ = stderr_reader.join();
                    let said = last_error.lock().ok().and_then(|mut said| said.take());
                    let _ = tx.send(InternalEvent::Failed(why_it_failed(
                        said.as_deref(),
                        &status.to_string(),
                    )));
                }
                return;
            }
            Ok(None) => {
                thread::sleep(Duration::from_millis(100));
            }
            Err(e) => {
                let _ = tx.send(InternalEvent::Failed(e.to_string()));
                return;
            }
        }
    }
}

/// Has `command` start its process as the head of a process group of its
/// own, so that it and whatever it starts can be stopped together.
pub(crate) fn in_a_group_of_its_own(command: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    #[cfg(not(unix))]
    let _ = command;
}

/// Stops `child` and the processes it started.
///
/// yt-dlp runs ffmpeg to take the audio out and embed the cover, and killing
/// yt-dlp alone left an ffmpeg that was part way through running on, writing
/// to a file nobody wanted any more.
pub(crate) fn kill_with_its_children(child: &mut std::process::Child) {
    // The group is the child's own: it was started with `process_group(0)`,
    // so the group's id is its pid — still its own, as it has not yet been
    // waited for.
    #[cfg(unix)]
    if let Ok(group) = i32::try_from(child.id()) {
        use nix::sys::signal::{Signal, killpg};
        let _ = killpg(nix::unistd::Pid::from_raw(group), Signal::SIGKILL);
    }
    #[cfg(windows)]
    {
        let _ = Command::new("taskkill")
            .args(["/T", "/F", "/PID", &child.id().to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// The error in a line of yt-dlp's output, if it is one: what follows
/// `ERROR:`.
pub(crate) fn error_in(line: &str) -> Option<&str> {
    let (_, error) = line.split_once("ERROR:")?;
    Some(error.trim()).filter(|e| !e.is_empty())
}

/// Why a download failed, for the screen: what yt-dlp said, shortened to
/// fit, or failing that how it exited — which was all that was said before,
/// "Exit code: exit status: 1" for a video that is private, a network that
/// is down and a missing ffmpeg alike.
pub(crate) fn why_it_failed(said: Option<&str>, status: &str) -> String {
    const MOST: usize = 160;
    match said {
        Some(said) if said.chars().count() > MOST => {
            format!("{}…", said.chars().take(MOST).collect::<String>())
        }
        Some(said) => said.to_string(),
        None => format!("yt-dlp failed ({status})"),
    }
}

/// What yt-dlp is run with to download `target` into `dl_path`, reporting
/// each item to `report_template`, with the cookies of `cookies_from_browser`
/// if a browser is named.
fn yt_dlp_args(
    target: &str,
    dl_path: &std::path::Path,
    report_template: &str,
    cookies_from_browser: Option<&str>,
) -> Vec<String> {
    let mut args: Vec<String> = [
        // The best AAC there is, kept exactly as it is sent: no larger
        // than it came, and nothing lost to a second encoding. YouTube
        // sends Opus too, and counts it the better of the two, but the
        // player has no decoder for Opus. Only where there is no AAC at
        // all is the audio put into FLAC, which keeps what it is given at
        // several times the size.
        "-x",
        "-f",
        "bestaudio[ext=m4a]/bestaudio/best",
        "--audio-format",
        "m4a>m4a/flac",
        // A link to one video of a playlist is a request for that video;
        // without this it brought the whole playlist down with it.
        "--no-playlist",
        "--embed-thumbnail",
        "--add-metadata",
        "--newline", // needed for parsing
    ]
    .map(String::from)
    .to_vec();
    if let Some(browser) = cookies_from_browser {
        args.extend(["--cookies-from-browser".into(), browser.into()]);
    }
    args.extend([
        "--output".into(),
        format!("{}/%(title)s.%(ext)s", dl_path.display()),
        // Reported before the --exec below runs, so each item's report is
        // there by the time it is said to be finished.
        "--print-to-file".into(),
        REPORT.into(),
        report_template.into(),
        "--exec".into(),
        "echo MELOTUI_ITEM_FINISHED".into(),
        // After `--`, so that nothing in it is taken for an option.
        "--".into(),
        target.into(),
    ]);
    args
}

const USER_AGENT: &str = concat!(
    "melotui/",
    env!("CARGO_PKG_VERSION"),
    " (https://github.com/m-d-nabeel/melotui)"
);

/// Writes `lyrics` to `path`, making the folder it goes in if need be.
fn save_lyrics(path: &std::path::Path, lyrics: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, lyrics)
}

/// The lyrics in an LRCLIB record: synced if it has them, plain otherwise,
/// none for an instrumental or a record left empty.
fn lyrics_of(record: &serde_json::Value) -> Option<String> {
    ["syncedLyrics", "plainLyrics"].iter().find_map(|key| {
        record
            .get(*key)
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
    })
}

/// LRCLIB's search results worth offering: those with lyrics, synced
/// first, each song once — it holds many copies of some, and instrumentals
/// with none, which were offered and then failed to fetch.
fn candidates(
    results: Vec<serde_json::Value>,
) -> Vec<melotui_core::state::lyrics::LyricsCandidate> {
    use melotui_core::state::lyrics::{LyricsApi, LyricsCandidate};
    let field = |r: &serde_json::Value, key: &str| {
        r.get(key)
            .and_then(|v| v.as_str())
            .unwrap_or("Unknown")
            .trim()
            .to_string()
    };
    let mut offered: Vec<LyricsCandidate> = Vec::new();
    for record in results.iter().filter(|r| lyrics_of(r).is_some()) {
        let candidate = LyricsCandidate {
            api: LyricsApi::Lrclib,
            track_name: field(record, "trackName"),
            artist_name: field(record, "artistName"),
            is_synced: record
                .get("syncedLyrics")
                .and_then(|v| v.as_str())
                .is_some_and(|s| !s.trim().is_empty()),
            provider_id: record
                .get("id")
                .and_then(serde_json::Value::as_i64)
                .map(|id| id.to_string()),
        };
        let same = |c: &LyricsCandidate| {
            c.is_synced == candidate.is_synced
                && c.track_name.to_lowercase() == candidate.track_name.to_lowercase()
                && c.artist_name.to_lowercase() == candidate.artist_name.to_lowercase()
        };
        if !offered.iter().any(same) {
            offered.push(candidate);
        }
    }
    offered.sort_by_key(|c| !c.is_synced);
    offered.truncate(MAX_CANDIDATES);
    offered
}

/// How many results a lyrics search offers from each service.
const MAX_CANDIDATES: usize = 8;

/// The best of LRCLIB's search results for a song `duration` seconds long:
/// one with lyrics, synced before plain, nearest in length first, and none
/// more than `MAX_DRIFT` seconds off — that is another recording, or another
/// song. A music video runs longer than the song for its intro, hence the
/// leeway.
fn best_match(results: Vec<serde_json::Value>, duration: Option<u64>) -> Option<serde_json::Value> {
    const MAX_DRIFT: f64 = 15.0;
    let text = |r: &serde_json::Value, key: &str| {
        r.get(key)
            .and_then(|v| v.as_str())
            .is_some_and(|s| !s.trim().is_empty())
    };
    let drift = |r: &serde_json::Value| match duration {
        Some(d) => r
            .get("duration")
            .and_then(serde_json::Value::as_f64)
            .map_or(f64::INFINITY, |len| (len - d as f64).abs()),
        None => 0.0,
    };
    results
        .into_iter()
        .filter(|r| lyrics_of(r).is_some() && drift(r) <= MAX_DRIFT)
        .min_by(|a, b| {
            let rank = |r: &serde_json::Value| (!text(r, "syncedLyrics"), drift(r));
            rank(a)
                .partial_cmp(&rank(b))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
}

#[allow(clippy::too_many_arguments)]
fn fetch_lyrics_task(
    track_name: String,
    artist_name: String,
    album_name: Option<String>,
    duration_secs: Option<u64>,
    title_alone: bool,
    save_path: PathBuf,
    provider: Option<String>,
    provider_id: Option<String>,
    tx: mpsc::Sender<InternalEvent>,
) {
    tracing::debug!(
        "Fetching lyrics for: {} - {} (provider: {:?}, id: {:?})",
        artist_name,
        track_name,
        provider,
        provider_id
    );

    let try_lrclib = provider.as_deref() == Some("lrclib") || provider.is_none();
    let try_ovh = provider.as_deref() == Some("ovh") || provider.is_none();

    // Why LRCLIB could not be asked, if it could not: told rather than
    // "no lyrics found" when it was only busy.
    let trouble = std::cell::RefCell::new(None);
    let lrclib_get = |url: &str, query: &[(&str, &str)]| -> Option<serde_json::Value> {
        lrclib(url, query).unwrap_or_else(|e| {
            *trouble.borrow_mut() = Some(e);
            None
        })
    };
    let lrclib_search = |q: &str| -> Option<String> {
        let results = lrclib_get("https://lrclib.net/api/search", &[("q", q)])?;
        let results = serde_json::from_value::<Vec<serde_json::Value>>(results).ok()?;
        best_match(results, duration_secs)
            .as_ref()
            .and_then(lyrics_of)
    };

    if try_lrclib {
        let duration = duration_secs.map(|d| d.to_string());
        let lyrics = if let Some(id) = &provider_id {
            // Chosen from a search: that record, and no other.
            lrclib_get(&format!("https://lrclib.net/api/get/{id}"), &[])
                .as_ref()
                .and_then(lyrics_of)
        } else {
            // The song by its tags; then searched for by artist and title;
            // then, the length known to tell it from others of the name, by
            // title alone, for a song whose "artist" is its label or the
            // channel it was downloaded from. Not when the artist was typed:
            // another's song of the name and length would be saved for it.
            let exact = (!artist_name.is_empty())
                .then(|| {
                    let mut query = vec![
                        ("track_name", track_name.as_str()),
                        ("artist_name", artist_name.as_str()),
                    ];
                    if let Some(album) = &album_name {
                        query.push(("album_name", album));
                    }
                    if let Some(duration) = &duration {
                        query.push(("duration", duration));
                    }
                    lrclib_get("https://lrclib.net/api/get", &query)
                })
                .flatten()
                .as_ref()
                .and_then(lyrics_of);
            exact
                .or_else(|| {
                    (!artist_name.is_empty())
                        .then(|| lrclib_search(&format!("{artist_name} {track_name}")))
                        .flatten()
                })
                .or_else(|| {
                    (artist_name.is_empty() || (title_alone && duration_secs.is_some()))
                        .then(|| lrclib_search(&track_name))
                        .flatten()
                })
        };

        if let Some(lyrics) = lyrics {
            save_and_tell(&save_path, &lyrics, &tx);
            return;
        }
    }

    // Then lyrics.ovh, which has plain lyrics only.
    if try_ovh && !artist_name.is_empty() {
        let url = format!(
            "https://api.lyrics.ovh/v1/{}/{}",
            encode(&artist_name),
            encode(&track_name)
        );
        if let Ok(mut response) = get(&url, &[])
            && response.status() == 200
            && let Ok(json) = response.body_mut().read_json::<serde_json::Value>()
            && let Some(lyrics) = json.get("lyrics").and_then(|v| v.as_str())
            && !lyrics.trim().is_empty()
        {
            save_and_tell(&save_path, lyrics, &tx);
            return;
        }
    }

    let song = if artist_name.is_empty() {
        track_name
    } else {
        format!("{artist_name} – {track_name}")
    };
    let error = match trouble.into_inner() {
        Some(trouble) => format!("{trouble}; try again in a moment"),
        None => format!("no lyrics found for {song}"),
    };
    tracing::info!("No lyrics for {song}: {error}");
    let _ = tx.send(InternalEvent::LyricsFailed { save_path, error });
}

/// GETs `url` from LRCLIB with `query`: the answer, or `None` where it has
/// nothing (404), or why it could not be asked. Busy, LRCLIB turns requests
/// away, in bursts, with a 503 and a second to wait in Retry-After; they
/// are made again, waiting a little longer each time as the burst may last,
/// for up to a quarter of a minute in all before giving up.
fn lrclib(url: &str, query: &[(&str, &str)]) -> Result<Option<serde_json::Value>, String> {
    const TRIES: u64 = 6;
    for attempt in 1..=TRIES {
        let mut response =
            get(url, query).map_err(|e| format!("LRCLIB could not be reached: {e}"))?;
        let code = response.status().as_u16();
        let retry_after = response
            .headers()
            .get("retry-after")
            .and_then(|value| value.to_str().ok());
        match what_to_do(code, attempt, TRIES, retry_after) {
            Answer::Read => {
                return response
                    .body_mut()
                    .read_json()
                    .map(Some)
                    .map_err(|e| format!("LRCLIB's answer could not be read: {e}"));
            }
            Answer::Nothing => return Ok(None),
            Answer::AskAgainIn(wait) => {
                tracing::debug!("LRCLIB answered {code}, asking again in {wait}s");
                thread::sleep(Duration::from_secs(wait));
            }
            Answer::Busy => return Err(format!("LRCLIB is busy (it answered {code})")),
        }
    }
    Err("LRCLIB is busy".into())
}

/// What an answer from LRCLIB, by its status, comes to.
#[derive(Debug, PartialEq, Eq)]
enum Answer {
    /// It has what was asked for: read it.
    Read,
    /// It has nothing by that name.
    Nothing,
    /// It is busy: ask again after this many seconds.
    AskAgainIn(u64),
    /// It is busy, or will not answer, and asking again has been tried.
    Busy,
}

/// What to do with the answer to the `attempt`th of `tries` requests, given
/// its status and what it said in Retry-After. Busy, it is asked again,
/// waiting as long as it says — a second, usually — or a second more each
/// time if that is longer, and never more than five.
fn what_to_do(code: u16, attempt: u64, tries: u64, retry_after: Option<&str>) -> Answer {
    match code {
        200..=299 => Answer::Read,
        404 => Answer::Nothing,
        429 | 500.. if attempt < tries => Answer::AskAgainIn(
            retry_after
                .and_then(|s| s.trim().parse::<u64>().ok())
                .unwrap_or(1)
                .max(attempt)
                .clamp(1, 5),
        ),
        _ => Answer::Busy,
    }
}

/// GETs `url` with `query`, answering with whatever came back, whatever its
/// status: an error is only that nothing came back at all. Thirty seconds
/// are allowed for all of it.
fn get(url: &str, query: &[(&str, &str)]) -> Result<ureq::http::Response<ureq::Body>, ureq::Error> {
    let mut request = ureq::get(url).header("User-Agent", USER_AGENT);
    for (key, value) in query {
        request = request.query(key, value);
    }
    request
        .config()
        .timeout_global(Some(Duration::from_secs(30)))
        // A 404 is "no such lyrics" and a 503 "ask again in a second", and
        // the second says how long in a header: answers to be read, both.
        .http_status_as_error(false)
        .build()
        .call()
}

/// Saves `lyrics` at `save_path` and says how that went.
fn save_and_tell(save_path: &std::path::Path, lyrics: &str, tx: &mpsc::Sender<InternalEvent>) {
    let event = match save_lyrics(save_path, lyrics) {
        Ok(()) => {
            tracing::info!("Lyrics saved to {save_path:?}");
            InternalEvent::LyricsFetched(save_path.to_path_buf())
        }
        Err(e) => {
            tracing::error!("Failed to write lyrics to {save_path:?}: {e}");
            InternalEvent::LyricsFailed {
                save_path: save_path.to_path_buf(),
                error: format!("could not write the lyrics file: {e}"),
            }
        }
    };
    let _ = tx.send(event);
}

/// `text` as one segment of a URL's path.
fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn search_lyrics_task(query: String, tx: mpsc::Sender<InternalEvent>) {
    tracing::debug!("Searching lyrics for query: {}", query);

    let mut lrclib_results = Vec::new();
    let mut ovh_results = Vec::new();

    // 1. LRCLIB Search
    match lrclib("https://lrclib.net/api/search", &[("q", &query)]) {
        Ok(Some(results)) => {
            lrclib_results = candidates(serde_json::from_value(results).unwrap_or_default());
        }
        Ok(None) => {}
        Err(e) => tracing::warn!("Lyrics search on LRCLIB failed: {e}"),
    }

    // 2. OVH Suggest
    let suggest = format!("https://api.lyrics.ovh/suggest/{}", encode(&query));
    if let Ok(mut res) = get(&suggest, &[])
        && res.status() == 200
        && let Ok(json) = res.body_mut().read_json::<serde_json::Value>()
        && let Some(data) = json.get("data").and_then(|v| v.as_array())
    {
        for item in data.iter().take(MAX_CANDIDATES) {
            let track_name = item
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("Unknown")
                .to_string();
            let artist_name = item
                .get("artist")
                .and_then(|a| a.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("Unknown")
                .to_string();

            ovh_results.push(melotui_core::state::lyrics::LyricsCandidate {
                api: melotui_core::state::lyrics::LyricsApi::Ovh,
                track_name,
                artist_name,
                is_synced: false,
                provider_id: None,
            });
        }
    }

    let _ = tx.send(InternalEvent::LyricsSearchResults {
        lrclib_results,
        ovh_results,
    });
}

#[cfg(test)]
mod download_tests {
    use super::{error_in, why_it_failed, yt_dlp_args};
    use std::path::Path;

    fn args(target: &str) -> Vec<String> {
        yt_dlp_args(target, Path::new("/music"), "/tmp/report.jsonl", None)
    }

    /// Runs a download to its end, returning what it reported.
    fn download(target: &str, into: &Path) -> Vec<super::InternalEvent> {
        let (tx, rx) = std::sync::mpsc::channel();
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        super::download_task(target.into(), into.to_path_buf(), None, tx, cancel);
        rx.try_iter().collect()
    }

    #[test]
    #[cfg(unix)]
    fn stopping_a_download_stops_what_it_started_too() {
        use std::io::{BufRead, BufReader};
        use std::process::{Command, Stdio};

        // A shell that starts a process of its own, as yt-dlp starts ffmpeg,
        // and says which.
        let mut command = Command::new("sh");
        command
            .args(["-c", "sleep 60 & echo $!; wait"])
            .stdout(Stdio::piped());
        super::in_a_group_of_its_own(&mut command);
        let mut child = command.spawn().unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let grandchild: i32 = line.trim().parse().unwrap();
        // No signal: only whether the process is there.
        let alive = || nix::sys::signal::kill(nix::unistd::Pid::from_raw(grandchild), None).is_ok();
        assert!(alive());

        super::kill_with_its_children(&mut child);

        let gone = (0..200).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(10));
            !alive()
        });
        assert!(gone, "the process it started is still running");
    }

    #[test]
    #[ignore = "needs yt-dlp, ffmpeg and the network: cargo test -p melotui-download -- --ignored"]
    fn a_real_download_arrives_as_audio_the_player_reads_and_is_tagged() {
        use lofty::file::{AudioFile, TaggedFileExt};
        use lofty::tag::Accessor;

        let dir = tempfile::tempdir().unwrap();
        // "Me at the zoo": nineteen seconds, and there since 2005.
        let events = download("https://www.youtube.com/watch?v=jNQXAC9IVRw", dir.path());
        assert!(
            events
                .iter()
                .any(|e| matches!(e, super::InternalEvent::Finished)),
            "it did not finish"
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e, super::InternalEvent::ItemFinished)),
            "the item was not reported"
        );

        let files: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        assert_eq!(files.len(), 1, "{files:?}");
        let ext = files[0]
            .extension()
            .unwrap()
            .to_string_lossy()
            .to_lowercase();
        assert_eq!(
            ext, "m4a",
            "not what the player is known to play: {files:?}"
        );
        let file = lofty::read_from_path(&files[0]).expect("unreadable by the tag library");
        assert!(file.properties().duration().as_secs() >= 15);
        let tag = file.primary_tag().expect("no tags");
        assert!(tag.title().is_some_and(|t| !t.is_empty()));
        assert!(!tag.pictures().is_empty(), "the thumbnail was not embedded");
    }

    #[test]
    #[ignore = "needs yt-dlp and the network"]
    fn a_real_download_that_fails_says_what_yt_dlp_said() {
        let dir = tempfile::tempdir().unwrap();
        let events = download("https://www.youtube.com/watch?v=xxxxxxxxxxx", dir.path());
        let why = events
            .iter()
            .find_map(|e| match e {
                super::InternalEvent::Failed(why) => Some(why.clone()),
                _ => None,
            })
            .expect("it did not fail");
        assert!(
            !why.starts_with("yt-dlp failed ("),
            "only the exit code: {why}"
        );
        assert!(
            why.to_lowercase().contains("unavailable") || why.contains("youtube"),
            "{why}"
        );
    }

    #[test]
    fn a_link_to_one_video_of_a_playlist_downloads_that_video() {
        let args = args("https://www.youtube.com/watch?v=abc&list=PL123");
        assert!(args.iter().any(|a| a == "--no-playlist"), "{args:?}");
    }

    #[test]
    fn a_failed_download_says_what_yt_dlp_said() {
        let line = "ERROR: [youtube] abc: Private video. Sign in if you've been granted access";
        let said = error_in(line);
        assert_eq!(
            said,
            Some("[youtube] abc: Private video. Sign in if you've been granted access")
        );
        assert_eq!(error_in("[download]  42.0% of 3.5MiB"), None);
        assert_eq!(error_in("ERROR:   "), None);

        assert_eq!(why_it_failed(said, "exit status: 1"), said.unwrap());
        assert_eq!(
            why_it_failed(None, "exit status: 1"),
            "yt-dlp failed (exit status: 1)"
        );
        let long = "x".repeat(500);
        assert_eq!(why_it_failed(Some(&long), "").chars().count(), 161);
    }

    #[test]
    fn a_download_arrives_in_a_format_the_player_decodes() {
        // Left as YouTube counts best, it is Opus, which the player cannot
        // decode: the song arrived, was listed, and would not play.
        let args = args("ytsearch1:a song");
        let after = |option: &str| {
            let at = args.iter().position(|a| a == option).expect(option);
            args[at + 1].as_str()
        };
        // AAC first, as it is; anything else into FLAC.
        assert!(after("-f").starts_with("bestaudio[ext=m4a]/"), "{args:?}");
        assert_eq!(after("--audio-format"), "m4a>m4a/flac");
    }

    #[test]
    fn a_browsers_cookies_are_used_only_when_one_is_named() {
        assert!(
            !args("ytsearch1:a song")
                .iter()
                .any(|a| a.contains("cookies"))
        );
        let with = yt_dlp_args("ytsearch1:a song", Path::new("/music"), "/r", Some("brave"));
        let at = with.iter().position(|a| a == "--cookies-from-browser");
        assert_eq!(at.map(|at| with[at + 1].as_str()), Some("brave"));
        // And what is downloaded is still last, after `--`.
        assert_eq!(with[with.len() - 2], "--");
    }

    #[test]
    fn what_is_downloaded_comes_last_where_it_cannot_be_an_option() {
        let args = args("ytsearch1:--exec rm");
        let n = args.len();
        assert_eq!(&args[n - 2..], ["--", "ytsearch1:--exec rm"]);
        assert!(args.contains(&"/music/%(title)s.%(ext)s".to_string()));
    }
}

#[cfg(test)]
mod lyrics_match_tests {
    use super::{Answer, best_match, what_to_do};

    #[test]
    fn a_busy_lrclib_is_asked_again_and_a_missing_song_is_not() {
        assert_eq!(what_to_do(200, 1, 6, None), Answer::Read);
        assert_eq!(what_to_do(404, 1, 6, None), Answer::Nothing);
        // Busy: as long as it says, a second if it does not, longer as the
        // tries go on, never more than five.
        assert_eq!(what_to_do(503, 1, 6, Some("1")), Answer::AskAgainIn(1));
        assert_eq!(what_to_do(503, 1, 6, None), Answer::AskAgainIn(1));
        assert_eq!(what_to_do(429, 3, 6, Some(" 1 ")), Answer::AskAgainIn(3));
        assert_eq!(what_to_do(503, 2, 6, Some("60")), Answer::AskAgainIn(5));
        assert_eq!(what_to_do(503, 2, 6, Some("soon")), Answer::AskAgainIn(2));
        // The last try, and what asking again will not mend.
        assert_eq!(what_to_do(503, 6, 6, Some("1")), Answer::Busy);
        assert_eq!(what_to_do(400, 1, 6, None), Answer::Busy);
        assert_eq!(what_to_do(403, 1, 6, None), Answer::Busy);
    }

    #[test]
    #[ignore = "needs the network: cargo test -p melotui-download -- --ignored"]
    fn lrclib_answers_for_real_with_lyrics_and_with_nothing() {
        // A song it has had for years, by its record's exact name.
        let found = super::lrclib(
            "https://lrclib.net/api/get",
            &[
                ("track_name", "Never Gonna Give You Up"),
                ("artist_name", "Rick Astley"),
            ],
        )
        .expect("LRCLIB could not be asked");
        let lyrics = found
            .as_ref()
            .and_then(super::lyrics_of)
            .expect("no lyrics");
        assert!(lyrics.to_lowercase().contains("strangers"), "{lyrics}");

        // And one it cannot have: nothing, which is not an error.
        let missing = super::lrclib(
            "https://lrclib.net/api/get",
            &[
                ("track_name", "zzqx no such song 7f3a"),
                ("artist_name", "zzqx nobody 7f3a"),
            ],
        );
        assert_eq!(missing, Ok(None));

        // The search, and what is offered from it.
        let results = super::lrclib(
            "https://lrclib.net/api/search",
            &[("q", "rick astley never gonna")],
        )
        .unwrap()
        .unwrap();
        let offered = super::candidates(serde_json::from_value(results).unwrap());
        assert!(!offered.is_empty());
    }

    use serde_json::json;

    #[test]
    fn a_search_offers_songs_with_lyrics_synced_first_each_once() {
        // As LRCLIB answered "Kuch To Hai": copies, and an instrumental
        // without lyrics where the synced ones should have been.
        let results = vec![
            json!({"id": 6670370, "artistName": "Satyam Anandjee", "trackName": "Kuch To Hai Tere Mere Darmiyaan", "plainLyrics": "words", "syncedLyrics": null}),
            json!({"id": 6670369, "artistName": "Satyam Anandjee", "trackName": "Kuch To Hai Tere Mere Darmiyaan", "plainLyrics": "words", "syncedLyrics": null}),
            json!({"id": 34354413, "artistName": "Amaal Mallik", "trackName": "Kuch To Hai", "instrumental": true, "plainLyrics": null, "syncedLyrics": null}),
            json!({"id": 10879685, "artistName": "Jubin Nautiyal", "trackName": "Kuch to Hai", "plainLyrics": "words", "syncedLyrics": "[00:01.00] words"}),
            json!({"id": 38208616, "artistName": "Armaan Malik", "trackName": "Kuch To Hai", "plainLyrics": "words", "syncedLyrics": "[00:01.00] words"}),
            json!({"id": 39447653, "artistName": "Armaan Malik", "trackName": "Kuch To Hai", "plainLyrics": "words", "syncedLyrics": "[00:01.00] words"}),
            json!({"id": 1, "artistName": "Someone", "trackName": "Blank", "plainLyrics": "  ", "syncedLyrics": ""}),
        ];
        let offered: Vec<(String, bool)> = super::candidates(results)
            .into_iter()
            .map(|c| (format!("{}: {}", c.artist_name, c.track_name), c.is_synced))
            .collect();
        assert_eq!(
            offered,
            vec![
                ("Jubin Nautiyal: Kuch to Hai".to_string(), true),
                ("Armaan Malik: Kuch To Hai".to_string(), true),
                (
                    "Satyam Anandjee: Kuch To Hai Tere Mere Darmiyaan".to_string(),
                    false
                ),
            ]
        );
    }

    #[test]
    fn an_instrumental_record_has_no_lyrics_to_save() {
        assert_eq!(
            super::lyrics_of(&json!({"instrumental": true, "plainLyrics": null})),
            None
        );
        assert_eq!(
            super::lyrics_of(&json!({"plainLyrics": "plain", "syncedLyrics": "[00:01.00] synced"}))
                .as_deref(),
            Some("[00:01.00] synced")
        );
        assert_eq!(super::encode("AC/DC & Co"), "AC%2FDC%20%26%20Co");
    }

    #[test]
    fn synced_lyrics_of_the_right_length_win_and_other_songs_lose() {
        let results = vec![
            json!({"id": 1, "duration": 236.0, "plainLyrics": "plain", "syncedLyrics": null}),
            json!({"id": 2, "duration": 240.0, "plainLyrics": "plain", "syncedLyrics": "[00:01.00] a"}),
            json!({"id": 3, "duration": 410.0, "plainLyrics": "plain", "syncedLyrics": "[00:01.00] b"}),
            json!({"id": 4, "duration": 235.0, "plainLyrics": "", "syncedLyrics": ""}),
        ];
        let best = best_match(results.clone(), Some(235)).unwrap();
        assert_eq!(
            best["id"], 2,
            "synced, five seconds off, before plain and one off"
        );
        let none_close = best_match(results[2..3].to_vec(), Some(235));
        assert!(none_close.is_none(), "175 seconds off is another recording");
        assert_eq!(
            best_match(results, None).unwrap()["id"],
            2,
            "no length known: synced first"
        );
    }
}
