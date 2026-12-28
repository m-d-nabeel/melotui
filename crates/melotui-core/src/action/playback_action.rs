use crate::{
    AppMsg, AppState,
    domain::TrackId,
    message::cover::{CoverContext, CoverMsg},
    message::playback::PlaybackMsg,
    navigation::ids::SidebarNodeId,
    playback::state::{PlaybackStatus, RepeatMode},
    playback::{advance, context::PlaybackContext},
    state::{Notification, NotificationKind, VisualizerMode},
};

pub fn handle_request_play_selected(state: &mut AppState) -> Vec<AppMsg> {
    let mut target_track_id: Option<TrackId> = None;
    let mut from_queue = false;

    let mut should_update_context = false;

    let mut new_context_tracks: Vec<TrackId> = Vec::new();
    let mut new_context_groups: Vec<u32> = Vec::new();
    let mut new_context_start: usize = 0;
    let mut new_source_name = String::new();

    // queue selection (rotate)
    if state.is_queue_focused() {
        if let Some(qid) = state.session.nav.queue.selected_queue_id {
            let queue_items = &mut state.session.playback_queue.items;

            if let Some(idx) = queue_items.iter().position(|e| e.id == qid) {
                // rotate to front
                queue_items.rotate_left(idx);

                // play front
                if let Some(entry) = queue_items.front() {
                    target_track_id = Some(entry.track_id);
                    state.session.playback.active_queue_id = Some(entry.id);
                    from_queue = true;
                }
            }
        }
    }
    // tree selection
    else {
        let selected_node = state.session.nav.library.selected_id.clone();
        if let Some(node) = selected_node {
            match node {
                SidebarNodeId::Track { id, parent } => {
                    target_track_id = Some(id);
                    state.session.playback.active_node = Some(SidebarNodeId::Track {
                        id,
                        parent: parent.clone(),
                    });

                    should_update_context = true;

                    // resolve for all parents
                    new_context_tracks = state.library.resolve_track_ids_for_node(
                        &parent,
                        state.session.nav.library.sort_field,
                        state.session.nav.library.sort_direction,
                    );
                    // Computed here, before the empty-context fallback can
                    // replace `new_context_tracks`, keeping the two in
                    // lockstep rather than re-deriving groups wherever the
                    // context is eventually built.
                    new_context_groups = state.library.shuffle_group_keys(&new_context_tracks);

                    if new_context_tracks.is_empty() {
                        // fallback if no context support
                        new_context_tracks = vec![id];
                        new_context_groups = vec![0];
                        new_source_name = "Library Selection".to_string();
                    } else {
                        match *parent {
                            SidebarNodeId::Playlist(pid) => {
                                if let Some(playlist) = state.library.get_playlist(pid) {
                                    new_source_name = format!("Playlist: {}", playlist.name);
                                }
                            }
                            SidebarNodeId::Folder(_) => {
                                new_source_name = "Folder View".to_string();
                            }
                            SidebarNodeId::Artist(ref name) => {
                                new_source_name = format!("Artist: {name}");
                            }
                            SidebarNodeId::Album(ref name) => {
                                new_source_name = format!("Album: {name}");
                            }
                            SidebarNodeId::Genre(ref name) => {
                                new_source_name = format!("Genre: {name}");
                            }
                            SidebarNodeId::Year(ref year) => {
                                new_source_name = format!("Year: {year}");
                            }
                            _ => {
                                new_source_name = "Library Selection".to_string();
                            }
                        }
                    }

                    // Only used to position the cursor at build time; from then
                    // on the cursor moves by arithmetic, never by lookup.
                    if let Some(idx) = new_context_tracks.iter().position(|&x| x == id) {
                        new_context_start = idx;
                    }
                }

                _ => {
                    if state.session.nav.library.expanded_ids.contains(&node) {
                        state.session.nav.library.expanded_ids.remove(&node);
                    } else {
                        state.session.nav.library.expanded_ids.insert(node);
                    }
                    return vec![];
                }
            }
        }
    }

    // dispatch playback
    if let Some(id) = target_track_id {
        if should_update_context && !from_queue {
            let shuffle = state.session.playback.context.shuffle();
            state.session.playback.context = PlaybackContext::with_groups(
                new_context_tracks,
                new_context_groups,
                new_context_start,
                new_source_name,
                shuffle,
            );
            state.session.playback.active_queue_id = None;
        }

        start_playback(state, id, from_queue)
    } else {
        vec![]
    }
}

/// Starts whatever `advance::peek` chose, or reports the end of the run.
fn play_next_up(state: &mut AppState) -> Vec<AppMsg> {
    let decision = advance::peek(&state.session);
    let from_queue = matches!(decision, advance::NextUp::Queued { .. });

    match advance::commit(&mut state.session, &decision) {
        Some(track) => {
            if from_queue {
                state.session.playback.active_node = None;
            } else {
                update_active_node(state, track);
            }
            start_playback(state, track, from_queue)
        }
        None => {
            // Say so rather than silently doing nothing, which read as a
            // broken button.
            let source = state.get_playing_source_name().to_string();
            state.session.playback.status = PlaybackStatus::Stopped;
            state.session.notification.current = Some(Notification::new(
                NotificationKind::Info,
                format!("End of {source}"),
            ));
            vec![AppMsg::Playback(PlaybackMsg::DispatchStop)]
        }
    }
}

pub fn handle_request_next(state: &mut AppState) -> Vec<AppMsg> {
    // Pressing Next is a deliberate move past this track, so the queue entry it
    // came from is spent — exactly as if the track had played out. Repeat modes
    // that would replay or stop are deliberately not consulted here: an
    // explicit Next means "the next thing", whatever repeat is set to.
    advance::retire_active_queue_entry(&mut state.session);
    play_next_up(state)
}

pub fn handle_request_prev(state: &mut AppState) -> Vec<AppMsg> {
    // Standard transport behaviour: once a track is properly under way,
    // Previous restarts it rather than leaving the track.
    if state.session.playback.progress_ms > 3000 {
        return handle_request_seek_absolute(state, 0);
    }

    advance::retire_active_queue_entry(&mut state.session);

    if let Some(track) = advance::retreat(&mut state.session) {
        update_active_node(state, track);
        return start_playback(state, track, false);
    }

    // Nowhere further back: restart the current track.
    state.session.playback.progress_ms = 0;
    state.session.seek_epoch += 1;
    vec![AppMsg::Playback(PlaybackMsg::DispatchSeek {
        position_ms: 0,
        epoch: state.session.seek_epoch,
    })]
}

pub fn handle_audio_finished(state: &mut AppState) -> Vec<AppMsg> {
    track_ended(state, None)
}

/// The track ended and the audio thread went straight on with the one it
/// had been told to make ready, at `path`. If that is the track that
/// follows, it is simply the track playing now; if what follows has changed
/// since — the queue, the repeat mode — the right one is started instead.
pub fn handle_audio_advanced(state: &mut AppState, path: String) -> Vec<AppMsg> {
    let mut effects = track_ended(state, Some(std::path::Path::new(&path)));
    if state
        .get_playing_track()
        .is_some_and(|t| t.file_path == std::path::Path::new(&path))
        && state.is_playing()
    {
        // Its lyrics, as for any track that starts.
        effects.extend(handle_audio_started(state, path));
    }
    effects
}

/// What follows the end of a track. `carried_on` is the file the audio
/// thread is already playing in its place, if it went on without a gap.
fn track_ended(state: &mut AppState, carried_on: Option<&std::path::Path>) -> Vec<AppMsg> {
    let mut effects = vec![];
    if let Some(id) = state.session.playback.current {
        effects.push(AppMsg::Database(
            crate::message::database::DatabaseMsg::DispatchIncrementPlayCount(id),
        ));
    }

    state.session.playback.status = PlaybackStatus::Stopped;
    state.session.playback.progress_ms = 0;
    // Whether the track about to be made current is the one already
    // playing, and need not be started.
    let is_carried_on = |state: &AppState, id: TrackId| {
        carried_on.is_some_and(|path| {
            state
                .library
                .get_track(id)
                .is_some_and(|track| track.file_path == path)
        })
    };

    match state.session.repeat_mode {
        // Repeat-one: play the same track again, queue untouched.
        RepeatMode::Track => {
            if let Some(id) = state.session.playback.current {
                let from_queue = state.is_playing_from_queue();
                let already = is_carried_on(state, id);
                effects.extend(begin_track(state, id, from_queue, already));
                return effects;
            }
        }
        // "End After Track": stop here. The mode is left as the user set it,
        // so it keeps meaning what its label says on the next track too.
        RepeatMode::PlayOnce => {
            advance::retire_active_queue_entry(&mut state.session);
            state.session.preloaded = None;
            state.session.notification.current = Some(Notification::new(
                NotificationKind::Info,
                "Stopped — end after track",
            ));
            effects.push(AppMsg::Playback(PlaybackMsg::DispatchStop));
            return effects;
        }
        RepeatMode::Off | RepeatMode::Playlist => {}
    }

    advance::retire_active_queue_entry(&mut state.session);
    let decision = advance::peek(&state.session);
    let from_queue = matches!(decision, advance::NextUp::Queued { .. });
    match advance::commit(&mut state.session, &decision) {
        Some(track) => {
            if from_queue {
                state.session.playback.active_node = None;
            } else {
                update_active_node(state, track);
            }
            let already = is_carried_on(state, track);
            effects.extend(begin_track(state, track, from_queue, already));
        }
        None => {
            let source = state.get_playing_source_name().to_string();
            state.session.playback.status = PlaybackStatus::Stopped;
            state.session.preloaded = None;
            state.session.notification.current = Some(Notification::new(
                NotificationKind::Info,
                format!("End of {source}"),
            ));
            effects.push(AppMsg::Playback(PlaybackMsg::DispatchStop));
        }
    }
    effects
}

/// How long before a track ends the next is made ready.
const PRELOAD_WITHIN_MS: u64 = 10_000;

/// The file that will follow the track playing, if that can be told now:
/// the track itself when repeating it, none when ending after it, and
/// otherwise what is next in the queue or the playlist. Past the end of a
/// shuffled pass the next track is not chosen until it is dealt.
fn what_follows(state: &AppState) -> Option<std::path::PathBuf> {
    let track = match state.session.repeat_mode {
        RepeatMode::Track => state.session.playback.current?,
        RepeatMode::PlayOnce => return None,
        // The queue entry playing now is passed over by `peek` as it is,
        // so this is what the end of the track will find.
        RepeatMode::Off | RepeatMode::Playlist => match advance::peek(&state.session) {
            advance::NextUp::Queued { track, .. } | advance::NextUp::Context(track) => track,
            advance::NextUp::ContextUnknown | advance::NextUp::Exhausted => return None,
        },
    };
    state.library.get_track(track).map(|t| t.file_path.clone())
}

/// Near the end of a track, has the audio thread make ready what follows,
/// and tells it again whenever that changes — a track queued, shuffle
/// turned on — so that what carries on is what should.
fn preload_what_follows(state: &mut AppState) -> Vec<AppMsg> {
    if !state.config.audio.gapless {
        return vec![];
    }
    let playback = &state.session.playback;
    let near_the_end = playback.duration_ms.is_some_and(|duration| {
        duration > 0 && duration.saturating_sub(playback.progress_ms) <= PRELOAD_WITHIN_MS
    });
    let wanted = if near_the_end {
        what_follows(state)
    } else {
        None
    };
    if wanted == state.session.preloaded {
        return vec![];
    }
    state.session.preloaded.clone_from(&wanted);
    vec![AppMsg::Playback(PlaybackMsg::DispatchPreload {
        path: wanted,
    })]
}

pub fn handle_request_toggle_playback(state: &mut AppState) -> Vec<AppMsg> {
    match state.playback_status() {
        PlaybackStatus::Playing => {
            state.session.playback.status = PlaybackStatus::Paused;
            vec![AppMsg::Playback(PlaybackMsg::DispatchPause)]
        }
        PlaybackStatus::Paused => {
            if state.session.playback.current.is_some() {
                state.session.playback.status = PlaybackStatus::Playing;
                vec![AppMsg::Playback(PlaybackMsg::DispatchResume)]
            } else {
                vec![]
            }
        }
        PlaybackStatus::Stopped => {
            if let Some(id) = state.session.playback.current
                && let Some(meta) = state.library.get_track(id)
            {
                state.session.playback.status = PlaybackStatus::Playing;
                return vec![AppMsg::Playback(PlaybackMsg::DispatchPlay {
                    path: meta.file_path.clone(),
                })];
            }
            vec![]
        }
    }
}

pub fn handle_request_stop(state: &mut AppState) -> Vec<AppMsg> {
    state.session.playback.status = PlaybackStatus::Stopped;
    state.session.playback.progress_ms = 0;
    vec![AppMsg::Playback(PlaybackMsg::DispatchStop)]
}

pub fn handle_request_seek_relative(state: &mut AppState, offset_seconds: i64) -> Vec<AppMsg> {
    if !state.is_playing() && !state.is_paused() {
        return vec![];
    }

    let cur = state.progress_ms() as i64;
    let dur = state.total_duration_ms() as i64;

    // if duration is 0 (e.g. unknown or stream), we just allow seeking from current progress,
    // though realistically a stream shouldn't be seekable. We clamp at 0.
    let max_dur = if dur == 0 { i64::MAX } else { dur };

    let new_ms = (cur + offset_seconds * 1000).clamp(0, max_dur);

    state.session.seek_epoch += 1;
    state.session.playback.progress_ms = new_ms as u64;
    sync_lyrics_line(state);
    vec![AppMsg::Playback(PlaybackMsg::DispatchSeek {
        position_ms: new_ms as u64,
        epoch: state.session.seek_epoch,
    })]
}

pub fn handle_request_seek_absolute(state: &mut AppState, position_seconds: u64) -> Vec<AppMsg> {
    if !state.is_playing() && !state.is_paused() {
        return vec![];
    }

    let dur = state.total_duration_ms();
    let max_dur = if dur == 0 { u64::MAX } else { dur };

    let new_ms = (position_seconds * 1000).clamp(0, max_dur);

    state.session.seek_epoch += 1;
    state.session.playback.progress_ms = new_ms;
    sync_lyrics_line(state);
    vec![AppMsg::Playback(PlaybackMsg::DispatchSeek {
        position_ms: new_ms,
        epoch: state.session.seek_epoch,
    })]
}

pub fn handle_audio_progress(state: &mut AppState, position_ms: u64, epoch: u64) -> Vec<AppMsg> {
    if state.is_playing() && epoch >= state.session.seek_epoch {
        state.session.playback.progress_ms = position_ms;
        sync_lyrics_line(state);
        return preload_what_follows(state);
    }
    vec![]
}

/// How many tracks in a row may fail to play before playback stops rather
/// than moving on: with the music's drive gone every track fails, and moving
/// on would run through the whole library in a moment.
const MAX_FAILED_IN_A_ROW: u8 = 3;

/// The file at `path` could not be played: playback moves on to the next
/// track, as if this one had ended, rather than staying on "playing" a track
/// that is not.
pub fn handle_audio_error(state: &mut AppState, path: String, error: String) -> Vec<AppMsg> {
    let failed = std::path::Path::new(&path);
    let is_current = state
        .get_playing_track()
        .is_some_and(|track| track.file_path == failed);
    if !is_current {
        // Something else has been asked for since; only say what happened.
        // Unless the track that was current is no longer in the library —
        // its file deleted, and a scan finding that out as this arrived:
        // then nothing is playing, and the bar is not left saying it is
        // paused part way through a track that is not there.
        if state.get_playing_track().is_none() {
            state.session.playback.status = PlaybackStatus::Stopped;
            state.session.playback.progress_ms = 0;
        }
        state.set_notification(NotificationKind::Error, error);
        return vec![];
    }

    // Made ready paused — the last session's track, put back at start — it
    // was not playing, and its file being gone is no reason for the next
    // track to start up by itself as the app opens.
    let was_playing = state.is_playing();
    state.session.playback.status = PlaybackStatus::Stopped;
    state.session.playback.progress_ms = 0;
    if !was_playing {
        state.set_notification(NotificationKind::Error, error);
        return vec![AppMsg::Playback(PlaybackMsg::DispatchStop)];
    }
    state.session.failed_in_a_row = state.session.failed_in_a_row.saturating_add(1);
    // Let the next track start at once, though it comes within a second.
    state.session.last_play_time = None;

    let gives_up = state.session.failed_in_a_row >= MAX_FAILED_IN_A_ROW;
    // Repeating this track, or ending after it, there is no next to move to.
    let stays = !matches!(
        state.session.repeat_mode,
        RepeatMode::Off | RepeatMode::Playlist
    );
    if gives_up || stays {
        let message = if gives_up {
            format!("{error} — stopped after {MAX_FAILED_IN_A_ROW} tracks that could not be played")
        } else {
            error
        };
        state.set_notification(NotificationKind::Error, message);
        return vec![AppMsg::Playback(PlaybackMsg::DispatchStop)];
    }

    advance::retire_active_queue_entry(&mut state.session);
    let effects = play_next_up(state);
    // Said after moving on, so it is not covered by "Playing …".
    state.set_notification(NotificationKind::Error, format!("{error} — skipped"));
    effects
}

pub fn handle_toggle_art(state: &mut AppState) -> Vec<AppMsg> {
    state.session.visualizer_mode = match state.session.visualizer_mode {
        VisualizerMode::Spectrum => VisualizerMode::AlbumArt,
        VisualizerMode::AlbumArt => VisualizerMode::Spectrum,
    };

    vec![state.visualizer_dispatch()]
}

pub fn handle_cycle_visualizer_style(state: &mut AppState) -> Vec<AppMsg> {
    let style = state.spectrum_style().next();
    set_visualizer_style(state, style);
    vec![state.visualizer_dispatch()]
}

/// The visualizer drawn in `style` where it is on screen: in the DSP studio
/// while it is open, which keeps its own, and otherwise on the main screen,
/// shown there in place of the art.
pub fn set_visualizer_style(state: &mut AppState, style: crate::state::SpectrumStyle) {
    let in_studio = state.session.ui.show_dsp_studio;
    let said = format!(
        "{}: {}",
        if in_studio {
            "DSP studio visualizer"
        } else {
            "Visualizer Style"
        },
        style.as_str()
    );
    if in_studio {
        state.session.dsp_spectrum_style = style;
    } else {
        state.session.visualizer_mode = VisualizerMode::Spectrum;
        state.session.spectrum_style = style;
    }
    state.session.notification.current =
        Some(Notification::new(NotificationKind::Info, said).with_duration(2));
}

pub fn handle_dispatch_play(_: &mut AppState, _: std::path::PathBuf) -> Vec<AppMsg> {
    vec![]
}
pub fn handle_dispatch_pause(_: &mut AppState) -> Vec<AppMsg> {
    vec![]
}
pub fn handle_dispatch_resume(_: &mut AppState) -> Vec<AppMsg> {
    vec![]
}
pub fn handle_dispatch_stop(_: &mut AppState) -> Vec<AppMsg> {
    vec![]
}
pub fn handle_dispatch_seek(_: &mut AppState, _: u64, _: u64) -> Vec<AppMsg> {
    vec![]
}
pub fn handle_audio_started(state: &mut AppState, path: String) -> Vec<AppMsg> {
    state.session.failed_in_a_row = 0;
    let audio = std::path::PathBuf::from(&path);
    let track = state
        .get_playing_track()
        .filter(|t| t.file_path == audio)
        .cloned();
    state.session.lyrics.data = crate::state::lyrics::LyricsData::load_for(
        &audio,
        track.as_ref(),
        &state.session.lyrics.store,
    );
    sync_lyrics_line(state);
    fit_lyrics_panel(state);
    fetch_missing_lyrics(state, &audio, track.as_ref())
}

/// Opens the lyrics panel for a song with lyrics, unless it was closed by
/// hand, and closes it again for one without if it was opened for lyrics.
pub fn fit_lyrics_panel(state: &mut AppState) {
    let has_lyrics = !matches!(
        state.session.lyrics.data,
        crate::state::lyrics::LyricsData::None
    );
    let lyrics = &mut state.session.lyrics;
    let ui = &mut state.session.ui;
    if has_lyrics {
        if !ui.show_lyrics && !lyrics.panel_closed {
            ui.show_lyrics = true;
            lyrics.panel_opened_for_lyrics = true;
        }
    } else if lyrics.panel_opened_for_lyrics {
        ui.show_lyrics = false;
        lyrics.panel_opened_for_lyrics = false;
    }
}

/// Records the lyrics panel being opened or closed by hand.
pub fn lyrics_panel_set_by_hand(state: &mut AppState, show: bool) {
    state.session.ui.show_lyrics = show;
    state.session.lyrics.panel_closed = !show;
    state.session.lyrics.panel_opened_for_lyrics = false;
}

/// Fetches lyrics for the song at `audio` if it has none, fetching is on,
/// and they have not been looked for already this run.
fn fetch_missing_lyrics(
    state: &mut AppState,
    audio: &std::path::Path,
    track: Option<&crate::domain::TrackMeta>,
) -> Vec<AppMsg> {
    let wanted = state.config.lyrics.auto_fetch
        && matches!(
            state.session.lyrics.data,
            crate::state::lyrics::LyricsData::None
        );
    let Some(track) = track.filter(|_| wanted) else {
        return vec![];
    };
    let lyrics = &mut state.session.lyrics;
    let Some(save_path) =
        crate::state::lyrics::stored_path(&lyrics.store, &track.title, track.artist.as_deref())
    else {
        return vec![];
    };
    if !lyrics.fetched.insert(audio.to_path_buf()) {
        return vec![];
    }
    lyrics.fetching_unasked.insert(save_path.clone());
    vec![AppMsg::Download(
        crate::message::download::DownloadMsg::RequestFetchLyrics {
            track_name: track.title.clone(),
            artist_name: track.artist.clone().unwrap_or_default(),
            album_name: track.album.clone(),
            duration_secs: Some(track.duration_ms / 1000).filter(|&d| d > 0),
            title_alone: true,
            save_path,
            provider: None,
            provider_id: None,
        },
    )]
}

/// Points the lyrics at the line for where playback is — after progress, and
/// after a seek, which while paused brings no progress to do it.
fn sync_lyrics_line(state: &mut AppState) {
    // Shown later than the position by the configured offset: the position
    // is of audio on its way to being heard.
    let position = state.session.playback.progress_ms as i64 - state.config.lyrics.offset_ms;
    state.session.lyrics.active_line_index = match &state.session.lyrics.data {
        crate::state::lyrics::LyricsData::Synced(lyrics) => lyrics.find_timed_line_index(position),
        _ => None,
    };
}
pub fn handle_audio_paused(_: &mut AppState) -> Vec<AppMsg> {
    vec![]
}
pub fn handle_audio_resumed(_: &mut AppState) -> Vec<AppMsg> {
    vec![]
}

fn start_playback(state: &mut AppState, id: TrackId, from_queue: bool) -> Vec<AppMsg> {
    begin_track(state, id, from_queue, false)
}

/// Makes `id` the track playing. `already_playing` when the audio thread
/// has it playing as this is called — it carried on from the track before,
/// with no gap — and is not to be told to start it.
fn begin_track(
    state: &mut AppState,
    id: TrackId,
    from_queue: bool,
    already_playing: bool,
) -> Vec<AppMsg> {
    // throttle if same track requested within 1s
    let now = std::time::Instant::now();
    if !already_playing
        && state.session.playback.current == Some(id)
        && state
            .session
            .last_play_time
            .is_some_and(|last| now.duration_since(last) < std::time::Duration::from_secs(1))
    {
        return vec![];
    }

    state.session.last_play_time = Some(now);

    let Some(meta) = state.library.get_track(id) else {
        return vec![];
    };

    // Extract all needed values before mutating state (borrow checker)
    let title = meta.title.clone();
    let file_path = meta.file_path.clone();
    let has_cover = meta.has_cover;
    let duration_ms = meta.duration_ms;

    state.session.playback.current = Some(id);
    state.session.playback.playing_from_queue = from_queue;
    state.session.playback.status = PlaybackStatus::Playing;
    state.session.playback.progress_ms = 0;
    state.session.playback.duration_ms = Some(duration_ms);
    // Whatever was made ready to follow the last track is spent, or gone.
    state.session.preloaded = None;

    state.current_cover = None;

    // Clear stale track_info cover — if the info panel is open, it should
    // show the new track's art, not the previous track's.
    if state.session.nav.show_track_info {
        state.clear_track_info_cover();
    }

    state.session.notification.current = Some(Notification::new(
        NotificationKind::Info,
        format!("Playing {title}"),
    ));

    let mut effects = vec![];
    if !already_playing {
        effects.push(AppMsg::Playback(PlaybackMsg::DispatchPlay {
            path: file_path.clone(),
        }));
    }
    effects.push(state.visualizer_dispatch());

    // request async cover load
    if has_cover {
        effects.push(AppMsg::Cover(CoverMsg::RequestLoad {
            id,
            path: file_path.clone(),
            context: CoverContext::Playback,
        }));

        // Also load for track_info panel if it's visible
        if state.session.nav.show_track_info {
            effects.push(AppMsg::Cover(CoverMsg::RequestLoad {
                id,
                path: file_path,
                context: CoverContext::Info,
            }));
        }
    }

    effects
}

fn update_active_node(state: &mut AppState, new_id: TrackId) {
    let parent_box =
        if let Some(SidebarNodeId::Track { parent, .. }) = &state.session.playback.active_node {
            Some(parent.clone())
        } else {
            None
        };

    if let Some(p) = parent_box {
        let new_node = SidebarNodeId::Track {
            id: new_id,
            parent: p.clone(),
        };
        state.session.playback.active_node = Some(new_node.clone());

        if !state.is_playing_from_queue()
            && let Some(SidebarNodeId::Track {
                parent: ref sel_p, ..
            }) = state.session.nav.library.selected_id
            && *sel_p == p
        {
            state.session.nav.library.selected_id = Some(new_node.clone());

            let nav = &state.session.nav.library;
            let total_rows = crate::library::projector::get_row_count(&state.library, nav);
            if let Some(idx) =
                crate::library::projector::get_index_of(&state.library, nav, &new_node)
            {
                let (_, h) = state.terminal_size();
                if h > 3 {
                    let viewport_height = (h - 3) as usize;
                    let scrolloff = state.scrolloff().min(viewport_height / 2);

                    if state.session.nav.library.scroll_offset > idx {
                        state.session.nav.library.scroll_offset = idx.saturating_sub(scrolloff);
                    } else if idx
                        >= state.session.nav.library.scroll_offset + viewport_height - scrolloff
                    {
                        let target_offset = idx + scrolloff + 1;
                        let raw_offset = target_offset.saturating_sub(viewport_height);
                        let max_offset = total_rows.saturating_sub(viewport_height);
                        state.session.nav.library.scroll_offset = raw_offset.min(max_offset);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{domain::TrackMeta, library::snapshot::Library};
    use std::collections::HashMap;

    /// Builds a state playing `tracks[start]` from a context of all of them.
    fn playing_context(ids: &[u64], start: usize) -> AppState {
        let mut tracks = HashMap::new();
        for &id in ids {
            let tid = TrackId(id);
            tracks.insert(
                tid,
                TrackMeta {
                    id: tid,
                    file_path: format!("/tmp/{id}.mp3").into(),
                    title: format!("T{id}"),
                    artist: None,
                    album: None,
                    genre: None,
                    year: None,
                    is_favorite: false,
                    track_number: None,
                    play_count: 0,
                    last_played_at: None,
                    duration_ms: 10_000,
                    bitrate: None,
                    sample_rate: None,
                    format: "mp3".into(),
                    has_cover: false,
                    file_size_bytes: 0,
                },
            );
        }
        let library = Library::new(vec![std::path::PathBuf::from("/tmp")], vec![], tracks);
        let mut state = AppState::new(library, &crate::config::AppConfig::default());
        let order: Vec<TrackId> = ids.iter().copied().map(TrackId).collect();
        state.session.playback.current = Some(order[start]);
        state.session.playback.context =
            PlaybackContext::new(order, start, "Album: Test".into(), false);
        state
    }

    /// Bypasses the "same track within 1s" throttle in `start_playback`.
    fn untick(state: &mut AppState) {
        state.session.last_play_time = Some(
            std::time::Instant::now()
                .checked_sub(std::time::Duration::from_secs(2))
                .unwrap(),
        );
    }

    #[test]
    fn seeking_while_paused_moves_the_lyrics_to_the_line_for_there() {
        let mut state = test_state_with_track();
        state.session.lyrics.data = crate::state::lyrics::LyricsData::from_text(
            "[00:01.00] One\n[00:10.00] Two\n[00:20.00] Three".into(),
        );
        state.session.playback.current = Some(TrackId(1));
        state.session.playback.status = PlaybackStatus::Paused;
        handle_request_seek_absolute(&mut state, 12);
        assert_eq!(state.session.lyrics.active_line_index, Some(1));
        // The test track is ten seconds long: from its end, back eight.
        handle_request_seek_relative(&mut state, -8);
        assert_eq!(state.session.lyrics.active_line_index, Some(0));
    }

    #[test]
    fn next_walks_the_same_order_the_tree_displays() {
        // Scanned (and so id-assigned) as Zebra, Apple, Mango; the tree, sorted
        // by title (the default), shows Apple, Mango, Zebra. Next used to walk
        // the id order instead, so picking the first track shown (Apple) and
        // pressing Next played Mango — right by the tree, wrong reason — while
        // picking the *second* track shown (Mango) and pressing Next jumped to
        // Zebra, skipping over Apple, which is the "jumps around" symptom.
        let mut tracks = HashMap::new();
        for (id, title) in [(1, "Zebra Song"), (2, "Apple Song"), (3, "Mango Song")] {
            tracks.insert(
                TrackId(id),
                TrackMeta {
                    id: TrackId(id),
                    file_path: format!("/tmp/{title}.flac").into(),
                    title: title.into(),
                    artist: Some("Artist X".into()),
                    album: None,
                    genre: None,
                    year: None,
                    is_favorite: false,
                    track_number: None,
                    play_count: 0,
                    last_played_at: None,
                    duration_ms: 10_000,
                    bitrate: None,
                    sample_rate: None,
                    format: "flac".into(),
                    has_cover: false,
                    file_size_bytes: 0,
                },
            );
        }
        let library = Library::new(vec![std::path::PathBuf::from("/tmp")], vec![], tracks);
        let mut state = AppState::new(library, &crate::config::AppConfig::default());

        // Select "Mango Song" (TrackId 3) — the second track the tree shows.
        state.session.nav.library.selected_id = Some(SidebarNodeId::Track {
            id: TrackId(3),
            parent: Box::new(SidebarNodeId::Artist("Artist X".into())),
        });
        handle_request_play_selected(&mut state);
        assert_eq!(
            state.session.playback.context.tracks(),
            &[TrackId(2), TrackId(3), TrackId(1)],
            "context must hold tracks in title order, matching the tree"
        );
        assert_eq!(state.get_playing_track().unwrap().title, "Mango Song");

        untick(&mut state);
        handle_request_next(&mut state);
        assert_eq!(
            state.get_playing_track().unwrap().title,
            "Zebra Song",
            "Next after the tree's 2nd track must play its 3rd, not skip around"
        );
    }

    #[test]
    fn shuffling_a_multi_artist_selection_declusters_by_artist() {
        // Two artists, 6 tracks each, selected via a Genre node (so the context
        // spans more than one artist). Enabling shuffle end-to-end through
        // handle_request_play_selected + handle_toggle_shuffle must produce a
        // context that actually avoids playing the same artist back to back —
        // proving the group keys reach PlaybackContext, not just that
        // shuffle_group_keys works in isolation.
        let mut tracks = HashMap::new();
        for n in 1..=6u64 {
            tracks.insert(
                TrackId(n),
                TrackMeta {
                    id: TrackId(n),
                    file_path: format!("/tmp/a{n}.mp3").into(),
                    title: format!("A{n}"),
                    artist: Some("Artist A".into()),
                    album: None,
                    genre: Some("Rock".into()),
                    year: None,
                    is_favorite: false,
                    track_number: None,
                    play_count: 0,
                    last_played_at: None,
                    duration_ms: 10_000,
                    bitrate: None,
                    sample_rate: None,
                    format: "mp3".into(),
                    has_cover: false,
                    file_size_bytes: 0,
                },
            );
            tracks.insert(
                TrackId(100 + n),
                TrackMeta {
                    id: TrackId(100 + n),
                    file_path: format!("/tmp/b{n}.mp3").into(),
                    title: format!("B{n}"),
                    artist: Some("Artist B".into()),
                    album: None,
                    genre: Some("Rock".into()),
                    year: None,
                    is_favorite: false,
                    track_number: None,
                    play_count: 0,
                    last_played_at: None,
                    duration_ms: 10_000,
                    bitrate: None,
                    sample_rate: None,
                    format: "mp3".into(),
                    has_cover: false,
                    file_size_bytes: 0,
                },
            );
        }
        let library = Library::new(vec![std::path::PathBuf::from("/tmp")], vec![], tracks);
        let mut state = AppState::new(library, &crate::config::AppConfig::default());

        state.session.nav.library.selected_id = Some(SidebarNodeId::Track {
            id: TrackId(1),
            parent: Box::new(SidebarNodeId::Genre("Rock".into())),
        });
        handle_request_play_selected(&mut state);
        crate::action::library_action::handle_toggle_shuffle(&mut state);
        assert!(state.shuffle_active());

        let mut prev_artist = state.get_playing_track().unwrap().artist.clone();
        let mut forced_repeats = 0;
        for _ in 0..11 {
            untick(&mut state);
            handle_request_next(&mut state);
            let artist = state.get_playing_track().unwrap().artist.clone();
            if artist == prev_artist {
                forced_repeats += 1;
            }
            prev_artist = artist;
        }

        assert!(
            forced_repeats <= 1,
            "{forced_repeats} same-artist repeats across 12 plays of 2 artists x 6 tracks \
             is what an artist-blind shuffle would do, not a declustered one"
        );
    }

    #[test]
    fn next_and_natural_end_choose_the_same_track() {
        // A queued track must be honoured whichever way the current one ends.
        // These used to disagree: finishing played the queued track, pressing
        // Next skipped it and played the next context track instead.
        for press_next in [false, true] {
            let mut state = playing_context(&[1, 2, 3], 0);
            state.session.playback_queue.add_track(TrackId(9));
            state.library.tracks.insert(
                TrackId(9),
                state.library.tracks.get(&TrackId(1)).unwrap().clone(),
            );
            state.session.playback_queue.items[0].track_id = TrackId(9);
            untick(&mut state);

            if press_next {
                handle_request_next(&mut state);
            } else {
                handle_audio_finished(&mut state);
            }
            assert_eq!(
                state.session.playback.current,
                Some(TrackId(9)),
                "queued track must win (press_next = {press_next})"
            );
            assert!(state.is_playing_from_queue());
        }
    }

    #[test]
    fn next_walks_a_context_containing_the_same_track_twice() {
        // The cursor used to be recovered by searching for the track id, so the
        // second copy of a track was unreachable and playback looped forever
        // over the first few entries.
        let mut state = playing_context(&[1, 2, 3], 0);
        state.session.playback.context = PlaybackContext::new(
            vec![TrackId(1), TrackId(2), TrackId(1)],
            0,
            "P".into(),
            false,
        );
        state.session.repeat_mode = RepeatMode::Off;

        let mut visited = vec![state.session.playback.context.natural_position()];
        for _ in 0..2 {
            untick(&mut state);
            handle_request_next(&mut state);
            visited.push(state.session.playback.context.natural_position());
        }
        assert_eq!(
            visited,
            vec![0, 1, 2],
            "must reach the repeated entry at index 2"
        );
    }

    #[test]
    fn next_past_the_last_track_stops_and_says_so() {
        let mut state = playing_context(&[1, 2, 3], 2);
        state.session.repeat_mode = RepeatMode::Off;
        untick(&mut state);

        let effects = handle_request_next(&mut state);

        assert!(
            matches!(state.playback_status(), PlaybackStatus::Stopped),
            "running off the end must stop rather than silently do nothing"
        );
        assert!(
            state
                .current_notification()
                .is_some_and(|n| n.message.starts_with("End of")),
            "the user must be told the run is over"
        );
        assert!(
            effects
                .iter()
                .any(|e| matches!(e, AppMsg::Playback(PlaybackMsg::DispatchStop)))
        );
    }

    /// The path of the track playing, as the audio worker reports it.
    fn playing_path(state: &AppState) -> String {
        state
            .get_playing_track()
            .unwrap()
            .file_path
            .to_string_lossy()
            .to_string()
    }

    fn plays(effects: &[AppMsg]) -> bool {
        effects
            .iter()
            .any(|e| matches!(e, AppMsg::Playback(PlaybackMsg::DispatchPlay { .. })))
    }

    /// What the audio thread is told to make ready, if anything is said.
    fn preload_sent(effects: &[AppMsg]) -> Option<Option<String>> {
        effects.iter().find_map(|e| match e {
            AppMsg::Playback(PlaybackMsg::DispatchPreload { path }) => {
                Some(path.as_ref().map(|p| p.to_string_lossy().to_string()))
            }
            _ => None,
        })
    }

    /// Playing track 1 of `ids`, ten seconds long, as the audio reports it.
    fn under_way(ids: &[u64]) -> AppState {
        let mut state = playing_context(ids, 0);
        state.session.playback.status = PlaybackStatus::Playing;
        state.session.playback.duration_ms = Some(60_000);
        state
    }

    #[test]
    fn the_next_track_is_made_ready_as_the_one_playing_nears_its_end() {
        let mut state = under_way(&[1, 2, 3]);

        // Far from the end: nothing.
        assert_eq!(
            preload_sent(&handle_audio_progress(&mut state, 20_000, 0)),
            None
        );
        // Within ten seconds of it: the next track, said once.
        let said = preload_sent(&handle_audio_progress(&mut state, 51_000, 0));
        assert_eq!(said, Some(Some("/tmp/2.mp3".to_string())));
        assert_eq!(
            preload_sent(&handle_audio_progress(&mut state, 52_000, 0)),
            None
        );

        // A track queued meanwhile comes first, and is made ready instead.
        state.session.playback_queue.add_track(TrackId(3));
        let said = preload_sent(&handle_audio_progress(&mut state, 53_000, 0));
        assert_eq!(said, Some(Some("/tmp/3.mp3".to_string())));

        // Sought back from the end, it is taken back.
        let said = preload_sent(&handle_audio_progress(&mut state, 5_000, 0));
        assert_eq!(said, Some(None));
    }

    #[test]
    fn what_is_made_ready_follows_the_repeat_mode() {
        let mut state = under_way(&[1, 2, 3]);
        state.session.repeat_mode = RepeatMode::Track;
        let said = preload_sent(&handle_audio_progress(&mut state, 55_000, 0));
        assert_eq!(
            said,
            Some(Some("/tmp/1.mp3".to_string())),
            "repeating: itself"
        );

        state.session.repeat_mode = RepeatMode::PlayOnce;
        let said = preload_sent(&handle_audio_progress(&mut state, 56_000, 0));
        assert_eq!(said, Some(None), "ending after it: nothing");

        // The last track, with nothing after it.
        let mut state = playing_context(&[1, 2], 1);
        state.session.playback.status = PlaybackStatus::Playing;
        state.session.playback.duration_ms = Some(60_000);
        assert_eq!(
            preload_sent(&handle_audio_progress(&mut state, 55_000, 0)),
            None
        );
    }

    #[test]
    fn with_gapless_off_nothing_is_made_ready() {
        let mut state = under_way(&[1, 2, 3]);
        state.config.audio.gapless = false;
        assert_eq!(
            preload_sent(&handle_audio_progress(&mut state, 55_000, 0)),
            None
        );
    }

    #[test]
    fn a_track_that_carried_on_is_the_track_playing_and_is_not_started_again() {
        let mut state = under_way(&[1, 2, 3]);
        handle_audio_progress(&mut state, 55_000, 0);

        let effects = handle_audio_advanced(&mut state, "/tmp/2.mp3".into());

        assert_eq!(state.session.playback.current, Some(TrackId(2)));
        assert!(matches!(state.playback_status(), PlaybackStatus::Playing));
        assert_eq!(state.session.playback.progress_ms, 0);
        assert!(!plays(&effects), "told to start what is already playing");
        // The one that ended is counted as played.
        assert!(effects.iter().any(|e| matches!(
            e,
            AppMsg::Database(
                crate::message::database::DatabaseMsg::DispatchIncrementPlayCount(TrackId(1))
            )
        )));
        assert_eq!(state.session.preloaded, None, "ready for the one after");
    }

    #[test]
    fn if_what_follows_changed_at_the_last_moment_the_right_track_is_started() {
        let mut state = under_way(&[1, 2, 3]);
        handle_audio_progress(&mut state, 55_000, 0);
        // Queued in the instant before the end, too late to be made ready.
        state.session.playback_queue.add_track(TrackId(3));

        let effects = handle_audio_advanced(&mut state, "/tmp/2.mp3".into());

        assert_eq!(state.session.playback.current, Some(TrackId(3)));
        assert!(
            effects.iter().any(|e| matches!(
                e,
                AppMsg::Playback(PlaybackMsg::DispatchPlay { path }) if path.ends_with("3.mp3")
            )),
            "the audio thread was left playing the wrong track"
        );
    }

    #[test]
    fn a_repeated_track_carries_on_into_itself() {
        let mut state = under_way(&[1, 2, 3]);
        state.session.repeat_mode = RepeatMode::Track;
        handle_audio_progress(&mut state, 55_000, 0);
        let effects = handle_audio_advanced(&mut state, "/tmp/1.mp3".into());
        assert_eq!(state.session.playback.current, Some(TrackId(1)));
        assert!(matches!(state.playback_status(), PlaybackStatus::Playing));
        assert!(!plays(&effects));
    }

    #[test]
    fn a_track_that_cannot_be_played_is_skipped() {
        let mut state = playing_context(&[1, 2, 3], 0);
        state.session.playback.status = PlaybackStatus::Playing;
        let broken = playing_path(&state);

        let effects = handle_audio_error(&mut state, broken, "Cannot play it: bad".into());

        assert_eq!(state.session.playback.current, Some(TrackId(2)));
        assert!(plays(&effects), "the next track was not started");
        assert!(matches!(state.playback_status(), PlaybackStatus::Playing));
        let said = &state.current_notification().unwrap().message;
        assert!(said.contains("Cannot play it"), "{said}");
        // No play is counted for a track that did not play.
        assert!(!effects.iter().any(|e| matches!(e, AppMsg::Database(_))));
    }

    #[test]
    fn with_every_track_failing_playback_stops_instead_of_running_through_them_all() {
        let mut state = playing_context(&[1, 2, 3, 4, 5, 6], 0);
        state.session.playback.status = PlaybackStatus::Playing;
        let mut last = vec![];
        for _ in 0..MAX_FAILED_IN_A_ROW {
            let broken = playing_path(&state);
            last = handle_audio_error(&mut state, broken, "Cannot play it".into());
        }
        assert!(!plays(&last), "still moving on");
        assert!(matches!(state.playback_status(), PlaybackStatus::Stopped));
        assert_eq!(state.session.playback.current, Some(TrackId(3)));

        // One that plays starts the count again.
        let path = playing_path(&state);
        handle_audio_started(&mut state, path);
        assert_eq!(state.session.failed_in_a_row, 0);
    }

    #[test]
    fn a_failure_of_a_track_no_longer_wanted_changes_nothing() {
        let mut state = playing_context(&[1, 2, 3], 1);
        let before = state.playback_status().clone();
        let effects = handle_audio_error(&mut state, "/gone/earlier.mp3".into(), "Cannot".into());
        assert!(effects.is_empty());
        assert_eq!(state.session.playback.current, Some(TrackId(2)));
        assert_eq!(*state.playback_status(), before);
        assert_eq!(state.session.failed_in_a_row, 0);
    }

    #[test]
    fn a_paused_track_that_cannot_be_played_does_not_start_the_next_one() {
        // As the last session's track is put back at start: made ready,
        // paused. With its file gone, the app opened playing the next song.
        let mut state = playing_context(&[1, 2, 3], 0);
        state.session.playback.status = PlaybackStatus::Paused;
        let broken = playing_path(&state);

        let effects = handle_audio_error(&mut state, broken, "Cannot play it: gone".into());

        assert!(!plays(&effects), "the next track started by itself");
        assert_eq!(state.session.playback.current, Some(TrackId(1)));
        assert!(matches!(state.playback_status(), PlaybackStatus::Stopped));
        let said = &state.current_notification().unwrap().message;
        assert!(said.contains("Cannot play it"), "{said}");
    }

    #[test]
    fn a_track_gone_from_the_library_as_it_failed_is_not_left_paused() {
        // The last session's track, its file deleted since: put back paused
        // where it was, and pruned by the scan at start before the audio
        // thread's word that it could not be opened is read.
        let mut state = playing_context(&[1, 2, 3], 0);
        state.session.playback.status = PlaybackStatus::Paused;
        state.session.playback.progress_ms = 2_400;
        let gone = playing_path(&state);
        state.library = Library::new(vec![], vec![], HashMap::new());

        let effects = handle_audio_error(&mut state, gone, "Cannot play it: gone".into());

        assert!(effects.is_empty());
        assert!(matches!(state.playback_status(), PlaybackStatus::Stopped));
        assert_eq!(state.session.playback.progress_ms, 0);
    }

    #[test]
    fn repeating_a_track_that_cannot_be_played_stops_rather_than_trying_for_ever() {
        let mut state = playing_context(&[1, 2, 3], 0);
        state.session.playback.status = PlaybackStatus::Playing;
        state.session.repeat_mode = RepeatMode::Track;
        let broken = playing_path(&state);
        let effects = handle_audio_error(&mut state, broken, "Cannot".into());
        assert!(!plays(&effects));
        assert!(matches!(state.playback_status(), PlaybackStatus::Stopped));
    }

    #[test]
    fn play_once_ends_playback_after_the_current_track() {
        // The UI labels this mode "End After Track"; nothing used to read it.
        let mut state = playing_context(&[1, 2, 3], 0);
        state.session.repeat_mode = RepeatMode::PlayOnce;
        untick(&mut state);

        let effects = handle_audio_finished(&mut state);

        assert_eq!(
            state.session.playback.current,
            Some(TrackId(1)),
            "playback must not move on to the next track"
        );
        assert!(matches!(state.playback_status(), PlaybackStatus::Stopped));
        assert!(
            effects
                .iter()
                .any(|e| matches!(e, AppMsg::Playback(PlaybackMsg::DispatchStop)))
        );
    }

    #[test]
    fn repeat_one_replays_but_an_explicit_next_still_moves_on() {
        let mut state = playing_context(&[1, 2, 3], 0);
        state.session.repeat_mode = RepeatMode::Track;

        untick(&mut state);
        handle_audio_finished(&mut state);
        assert_eq!(
            state.session.playback.current,
            Some(TrackId(1)),
            "repeat-one replays"
        );

        untick(&mut state);
        handle_request_next(&mut state);
        assert_eq!(
            state.session.playback.current,
            Some(TrackId(2)),
            "an explicit Next overrides repeat-one"
        );
    }

    #[test]
    fn prev_restarts_the_track_once_it_is_under_way() {
        let mut state = playing_context(&[1, 2, 3], 1);
        state.session.playback.progress_ms = 8_000;
        untick(&mut state);

        handle_request_prev(&mut state);
        assert_eq!(
            state.session.playback.current,
            Some(TrackId(2)),
            "past the grace period, Previous restarts rather than leaves the track"
        );

        state.session.playback.progress_ms = 500;
        untick(&mut state);
        handle_request_prev(&mut state);
        assert_eq!(state.session.playback.current, Some(TrackId(1)));
    }

    #[test]
    fn up_next_matches_what_next_actually_plays() {
        // The prediction and the transport share one decision point, so this
        // holds by construction; the test guards the wiring.
        let mut state = playing_context(&[1, 2, 3], 0);
        state.session.playback_queue.add_track(TrackId(3));

        let predicted = state.predict_next_song();
        untick(&mut state);
        handle_request_next(&mut state);
        let actual = state
            .get_playing_track()
            .map(|t| t.title.clone())
            .unwrap_or_default();

        assert_eq!(predicted, actual);
    }

    fn test_state_with_track() -> AppState {
        let mut tracks = HashMap::new();
        let track_id = crate::domain::ids::TrackId(1);
        tracks.insert(
            track_id,
            TrackMeta {
                id: track_id,
                file_path: std::path::PathBuf::from("/tmp/test.mp3"),
                title: "Test Track".into(),
                artist: None,
                album: None,
                genre: None,
                year: None,
                is_favorite: false,
                track_number: None,
                play_count: 0,
                last_played_at: None,
                duration_ms: 10000,
                bitrate: None,
                sample_rate: None,
                format: "mp3".into(),
                has_cover: false,
                file_size_bytes: 1024,
            },
        );

        let library = Library::new(vec![std::path::PathBuf::from("/tmp")], vec![], tracks);
        let mut state = AppState::new(library, &crate::config::AppConfig::default());

        state.session.playback.current = Some(track_id);
        state.session.playback.duration_ms = Some(10000);
        state
    }

    #[test]
    fn test_toggle_play_pause_cycle() {
        let mut state = test_state_with_track();
        state.session.playback.status = PlaybackStatus::Playing;

        // Playing -> Paused
        let effects = handle_request_toggle_playback(&mut state);
        assert_eq!(state.session.playback.status, PlaybackStatus::Paused);
        assert!(matches!(
            effects[0],
            AppMsg::Playback(PlaybackMsg::DispatchPause)
        ));

        // Paused -> Playing
        let effects = handle_request_toggle_playback(&mut state);
        assert_eq!(state.session.playback.status, PlaybackStatus::Playing);
        assert!(matches!(
            effects[0],
            AppMsg::Playback(PlaybackMsg::DispatchResume)
        ));
    }

    #[test]
    fn test_seek_absolute_clamps_to_duration() {
        let mut state = test_state_with_track();
        state.session.playback.status = PlaybackStatus::Playing;
        state.session.playback.duration_ms = Some(10000);
        state.session.playback.progress_ms = 5000;

        let effects = handle_request_seek_absolute(&mut state, 20); // Absolute 20s (20000ms) > 10000ms

        assert_eq!(state.session.playback.progress_ms, 10000);
        match effects.first().unwrap() {
            AppMsg::Playback(PlaybackMsg::DispatchSeek { position_ms, .. }) => {
                assert_eq!(*position_ms, 10000);
            }
            _ => panic!("Expected DispatchSeek"),
        }
    }

    #[test]
    fn test_seek_relative_clamps_to_duration() {
        let mut state = test_state_with_track();
        state.session.playback.status = PlaybackStatus::Playing;
        state.session.playback.duration_ms = Some(10000);
        state.session.playback.progress_ms = 5000;

        let effects = handle_request_seek_relative(&mut state, 15); // +15s -> 20000ms > 10000ms

        assert_eq!(state.session.playback.progress_ms, 10000);
        match effects.first().unwrap() {
            AppMsg::Playback(PlaybackMsg::DispatchSeek { position_ms, .. }) => {
                assert_eq!(*position_ms, 10000);
            }
            _ => panic!("Expected DispatchSeek"),
        }
    }

    #[test]
    fn test_seek_relative_clamps_to_zero() {
        let mut state = test_state_with_track();
        state.session.playback.status = PlaybackStatus::Playing;
        state.session.playback.duration_ms = Some(10000);
        state.session.playback.progress_ms = 5000;

        let effects = handle_request_seek_relative(&mut state, -10); // -10s -> -5000ms < 0

        assert_eq!(state.session.playback.progress_ms, 0);
        match effects.first().unwrap() {
            AppMsg::Playback(PlaybackMsg::DispatchSeek { position_ms, .. }) => {
                assert_eq!(*position_ms, 0);
            }
            _ => panic!("Expected DispatchSeek"),
        }
    }

    #[test]
    fn test_seek_ignored_when_stopped() {
        let mut state = test_state_with_track();
        state.session.playback.status = PlaybackStatus::Stopped;
        state.session.playback.duration_ms = Some(10000);
        state.session.playback.progress_ms = 0;

        let effects = handle_request_seek_relative(&mut state, 5);
        assert!(effects.is_empty(), "Seek should be ignored when stopped");

        let effects_abs = handle_request_seek_absolute(&mut state, 5);
        assert!(
            effects_abs.is_empty(),
            "Absolute seek should be ignored when stopped"
        );
    }

    #[test]
    fn test_stop_resets_progress() {
        let mut state = test_state_with_track();
        state.session.playback.status = PlaybackStatus::Playing;
        state.session.playback.progress_ms = 5000;

        let effects = handle_request_stop(&mut state);
        assert_eq!(state.session.playback.status, PlaybackStatus::Stopped);
        assert_eq!(state.session.playback.progress_ms, 0);
        assert!(matches!(
            effects[0],
            AppMsg::Playback(PlaybackMsg::DispatchStop)
        ));
    }

    #[test]
    fn test_skip_next_and_prev_after_session_restore() {
        use crate::navigation::ids::SidebarNodeId;
        use crate::state::session_store::PersistedSession;
        use std::path::PathBuf;

        let mut tracks = HashMap::new();
        for id in 1..=3 {
            let track_id = TrackId(id);
            tracks.insert(
                track_id,
                TrackMeta {
                    id: track_id,
                    file_path: PathBuf::from(format!("/home/user/Music/Album/track{id}.mp3")),
                    title: format!("Track {id}"),
                    artist: Some("Artist".into()),
                    album: Some("Album".into()),
                    genre: None,
                    year: None,
                    is_favorite: false,
                    track_number: Some(id as u32),
                    play_count: 0,
                    last_played_at: None,
                    duration_ms: 180000,
                    bitrate: None,
                    sample_rate: None,
                    format: "mp3".into(),
                    has_cover: false,
                    file_size_bytes: 1024,
                },
            );
        }

        let library = Library::new(vec![PathBuf::from("/home/user/Music")], vec![], tracks);

        // --- Step 1: Normal App Session ---
        // Start app, select Track 2 in sidebar, and play it.
        let mut original_state =
            AppState::new(library.clone(), &crate::config::AppConfig::default());
        let folder_node = SidebarNodeId::Folder(PathBuf::from("/home/user/Music/Album"));
        original_state.session.nav.library.selected_id = Some(SidebarNodeId::Track {
            id: TrackId(2),
            parent: Box::new(folder_node),
        });

        // Trigger normal playback selection action
        handle_request_play_selected(&mut original_state);
        assert_eq!(original_state.session.playback.current, Some(TrackId(2)));
        assert_eq!(
            original_state.session.playback.context.tracks(),
            &[TrackId(1), TrackId(2), TrackId(3)]
        );
        assert_eq!(
            original_state.session.playback.context.natural_position(),
            1
        );

        // --- Step 2: Simulate App Shutdown & Session Persistence ---
        // PersistedSession::from_app_state serializes the state exactly as saved to last_session.toml
        let persisted = PersistedSession::from_app_state(&original_state);
        let toml_str = toml::to_string(&persisted).expect("Serialization failed");

        // --- Step 3: Simulate App Relaunch (runtime.rs LibraryLoaded flow) ---
        let mut restored_state = AppState::new(library, &crate::config::AppConfig::default());
        let loaded_session: PersistedSession =
            toml::from_str(&toml_str).expect("Deserialization failed");

        // Execute exact runtime restoration sequence from runtime.rs
        loaded_session.apply_to_app_state(&mut restored_state);
        restored_state.ensure_library_selection();

        // Verify state after full restoration
        assert_eq!(restored_state.session.playback.current, Some(TrackId(2)));
        assert_eq!(
            restored_state.session.playback.context.tracks(),
            &[TrackId(1), TrackId(2), TrackId(3)]
        );
        assert_eq!(
            restored_state.session.playback.context.natural_position(),
            1
        );

        // --- Step 4: Verify Skip Next works identically after session restore ---
        // Advance time to bypass 1s same-track play throttle
        restored_state.session.last_play_time = Some(
            std::time::Instant::now()
                .checked_sub(std::time::Duration::from_secs(2))
                .unwrap(),
        );
        let next_effects = handle_request_next(&mut restored_state);
        assert!(
            !next_effects.is_empty(),
            "Skip next should produce playback actions"
        );
        assert_eq!(restored_state.session.playback.current, Some(TrackId(3)));
        assert_eq!(
            restored_state.session.playback.context.natural_position(),
            2
        );

        // --- Step 5: Verify Skip Prev works identically after session restore ---
        restored_state.session.playback.progress_ms = 0; // Ensure progress is at start so it skips to previous track
        restored_state.session.last_play_time = Some(
            std::time::Instant::now()
                .checked_sub(std::time::Duration::from_secs(2))
                .unwrap(),
        );
        let prev_effects = handle_request_prev(&mut restored_state);
        assert!(
            !prev_effects.is_empty(),
            "Skip prev should produce playback actions"
        );
        assert_eq!(restored_state.session.playback.current, Some(TrackId(2)));
        assert_eq!(
            restored_state.session.playback.context.natural_position(),
            1
        );
    }
}

#[cfg(test)]
mod lyrics_tests {
    use super::*;
    use crate::{
        domain::{TrackMeta, ids::TrackId},
        library::snapshot::Library,
        message::download::DownloadMsg,
        state::lyrics::LyricsData,
    };
    use std::{collections::HashMap, path::PathBuf};

    const SYNCED: &str = "[00:01.00] First line\n[00:03.00] Second line";

    #[test]
    fn lyrics_are_shown_later_by_the_offset_asked_for() {
        let (mut state, _dir, song) = playing(Some(SYNCED));
        handle_audio_started(&mut state, song);
        state.session.playback.status = PlaybackStatus::Playing;
        let line_at = |state: &mut AppState, ms: u64| {
            handle_audio_progress(state, ms, state.session.seek_epoch);
            state.session.lyrics.active_line_index
        };

        // In step with the position: the second line at its three seconds.
        let second = line_at(&mut state, 3_050);
        assert_ne!(second, line_at(&mut state, 2_950));

        // Headphones a quarter of a second late: the line waits for them.
        state.config.lyrics.offset_ms = 250;
        assert_ne!(
            line_at(&mut state, 3_050),
            second,
            "shown before it is heard"
        );
        assert_eq!(line_at(&mut state, 3_300), second);
    }

    /// A song playing, LiSA's 紅蓮華, with lyrics kept in the test's folder.
    fn playing(lyrics_beside: Option<&str>) -> (AppState, tempfile::TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        let song = dir.path().join("LiSA『紅蓮華』-MUSiC CLiP-.flac");
        std::fs::write(&song, b"not really audio").unwrap();
        if let Some(text) = lyrics_beside {
            std::fs::write(song.with_extension("lrc"), text).unwrap();
        }
        let id = TrackId(1);
        let track = TrackMeta {
            id,
            file_path: song.clone(),
            title: "紅蓮華".into(),
            artist: Some("LiSA".into()),
            album: Some("LEO-NiNE".into()),
            genre: None,
            year: None,
            is_favorite: false,
            track_number: None,
            play_count: 0,
            last_played_at: None,
            duration_ms: 235_000,
            bitrate: None,
            sample_rate: None,
            format: "flac".into(),
            has_cover: false,
            file_size_bytes: 16,
        };
        let library = Library::new(
            vec![dir.path().to_path_buf()],
            vec![],
            HashMap::from([(id, track)]),
        );
        let mut state = AppState::new(library, &crate::config::AppConfig::default());
        state.session.playback.current = Some(id);
        state.session.lyrics.store = dir.path().join("lyrics");
        (state, dir, song.to_string_lossy().into_owned())
    }

    fn fetch_requested(msgs: &[AppMsg]) -> Option<(Option<String>, Option<u64>, PathBuf)> {
        msgs.iter().find_map(|m| match m {
            AppMsg::Download(DownloadMsg::RequestFetchLyrics {
                album_name,
                duration_secs,
                save_path,
                ..
            }) => Some((album_name.clone(), *duration_secs, save_path.clone())),
            _ => None,
        })
    }

    #[test]
    fn a_song_without_lyrics_has_them_fetched_once_into_the_store_quietly() {
        let (mut state, dir, song) = playing(None);
        let (album, duration, save_path) =
            fetch_requested(&handle_audio_started(&mut state, song.clone())).expect("a fetch");
        assert_eq!(album.as_deref(), Some("LEO-NiNE"));
        assert_eq!(duration, Some(235));
        assert_eq!(save_path, dir.path().join("lyrics/LiSA - 紅蓮華.lrc"));
        assert!(
            fetch_requested(&handle_audio_started(&mut state, song)).is_none(),
            "not asked again the next time it plays"
        );

        // They come: loaded, the panel opens, and nothing pops up.
        std::fs::create_dir_all(save_path.parent().unwrap()).unwrap();
        std::fs::write(&save_path, SYNCED).unwrap();
        crate::action::download_action::handle_lyrics_fetched(&mut state, save_path);
        assert!(matches!(state.session.lyrics.data, LyricsData::Synced(_)));
        assert!(state.session.ui.show_lyrics);
        assert!(state.session.notification.current.is_none());
    }

    #[test]
    fn lyrics_that_cannot_be_found_unasked_say_nothing() {
        let (mut state, _dir, song) = playing(None);
        let (_, _, save_path) = fetch_requested(&handle_audio_started(&mut state, song)).unwrap();
        crate::action::download_action::handle_lyrics_fetch_failed(
            &mut state,
            save_path,
            "404".into(),
        );
        assert!(state.session.notification.current.is_none());
        assert!(!state.session.ui.show_lyrics);
    }

    #[test]
    fn songs_skipped_through_keep_their_fetches_quiet_and_asked_ones_still_speak() {
        use crate::action::download_action::{handle_lyrics_fetch_failed, handle_lyrics_fetched};
        let (mut state, dir, song) = playing(None);
        let (_, _, this_song) = fetch_requested(&handle_audio_started(&mut state, song)).unwrap();
        // The next song started, and its lyrics went looking too.
        let next_song = dir.path().join("lyrics/Next - Song.lrc");
        state
            .session
            .lyrics
            .fetching_unasked
            .insert(next_song.clone());

        // This song's come after: nothing pops up, and the panel is not
        // forced open as though they had been asked for.
        std::fs::create_dir_all(this_song.parent().unwrap()).unwrap();
        std::fs::write(&this_song, SYNCED).unwrap();
        state.session.lyrics.panel_closed = true;
        handle_lyrics_fetched(&mut state, this_song);
        assert!(state.session.notification.current.is_none());
        assert!(state.session.lyrics.panel_closed);

        // A fetch asked for fails while the next song's is still out: said.
        let asked = dir.path().join("lyrics/Asked - For.lrc");
        handle_lyrics_fetch_failed(&mut state, asked, "no lyrics found".into());
        assert!(state.session.notification.current.take().is_some());

        // And the next song's own failure stays quiet.
        handle_lyrics_fetch_failed(&mut state, next_song, "no lyrics found".into());
        assert!(state.session.notification.current.is_none());
        assert!(state.session.lyrics.fetching_unasked.is_empty());
    }

    #[test]
    fn lyrics_commands_know_the_song_playing() {
        use crate::action::ui_action::handle_submit_command;
        let (mut state, _dir, song) = playing(None);
        state.config.lyrics.auto_fetch = false;
        handle_audio_started(&mut state, song);

        // A search without a query looks for the song playing, by title.
        let searched = handle_submit_command(&mut state, "lyrics search".into());
        assert!(matches!(
            searched.as_slice(),
            [AppMsg::Download(DownloadMsg::RequestSearchLyrics { query })] if query == "紅蓮華"
        ));

        // A fetch by hand asks with the song's length and album, as one
        // unasked does.
        let (album, duration, _) =
            fetch_requested(&handle_submit_command(&mut state, "lyrics fetch".into())).unwrap();
        assert_eq!((album.as_deref(), duration), (Some("LEO-NiNE"), Some(235)));

        // The tags' artist may be a label's name, and the title is then
        // looked for alone. An artist typed is the one meant.
        let by_title_alone = |state: &mut AppState, command: &str| {
            handle_submit_command(state, command.into())
                .iter()
                .find_map(|m| match m {
                    AppMsg::Download(DownloadMsg::RequestFetchLyrics { title_alone, .. }) => {
                        Some(*title_alone)
                    }
                    _ => None,
                })
        };
        assert_eq!(by_title_alone(&mut state, "lyrics fetch"), Some(true));
        assert_eq!(
            by_title_alone(&mut state, "lyrics fetch The 1975 - Chocolate"),
            Some(false)
        );

        // `Artist - Title`, split where spaced.
        let fetched = handle_submit_command(&mut state, "lyrics fetch Jay-Z - 99 Problems".into());
        assert!(fetched.iter().any(|m| matches!(
            m,
            AppMsg::Download(DownloadMsg::RequestFetchLyrics { track_name, artist_name, .. })
                if track_name == "99 Problems" && artist_name == "Jay-Z"
        )));
    }

    #[test]
    fn lyrics_chosen_in_a_search_beat_a_lrc_beside_the_song() {
        let (mut state, dir, song) = playing(Some("[00:01.00] Beside"));
        handle_audio_started(&mut state, song);
        let line = |state: &AppState| match &state.session.lyrics.data {
            LyricsData::Synced(lyrics) => lyrics.get_timed_lines()[0].1.to_string(),
            other => panic!("{other:?}"),
        };
        assert_eq!(line(&state), "Beside");

        let chosen = dir.path().join("lyrics/LiSA - 紅蓮華.lrc");
        std::fs::create_dir_all(chosen.parent().unwrap()).unwrap();
        std::fs::write(&chosen, "[00:01.00] Chosen").unwrap();
        crate::action::download_action::handle_lyrics_fetched(&mut state, chosen);
        assert_eq!(line(&state), "Chosen");
    }

    #[test]
    fn nothing_is_fetched_with_fetching_turned_off() {
        let (mut state, _dir, song) = playing(None);
        state.config.lyrics.auto_fetch = false;
        assert!(fetch_requested(&handle_audio_started(&mut state, song)).is_none());
    }

    #[test]
    fn the_lyrics_panel_opens_for_lyrics_but_stays_as_set_by_hand() {
        let (mut state, _dir, song) = playing(Some(SYNCED));
        handle_audio_started(&mut state, song.clone());
        assert!(state.session.ui.show_lyrics, "opened for the song's lyrics");

        // A song without: the panel opened for lyrics closes again.
        std::fs::remove_file(PathBuf::from(&song).with_extension("lrc")).unwrap();
        state.config.lyrics.auto_fetch = false;
        handle_audio_started(&mut state, song.clone());
        assert!(!state.session.ui.show_lyrics);

        // Closed by hand, it stays closed for songs with lyrics.
        std::fs::write(PathBuf::from(&song).with_extension("lrc"), SYNCED).unwrap();
        handle_audio_started(&mut state, song.clone());
        crate::action::ui_action::handle_toggle_lyrics(&mut state);
        assert!(!state.session.ui.show_lyrics);
        handle_audio_started(&mut state, song.clone());
        assert!(!state.session.ui.show_lyrics, "closed by hand stays closed");

        // Opened by hand, it stays open for songs without.
        crate::action::ui_action::handle_toggle_lyrics(&mut state);
        std::fs::remove_file(PathBuf::from(&song).with_extension("lrc")).unwrap();
        handle_audio_started(&mut state, song);
        assert!(state.session.ui.show_lyrics, "opened by hand stays open");
    }
}
