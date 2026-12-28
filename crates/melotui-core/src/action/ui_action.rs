use crate::state::audio::Effect;
use crate::{
    AppMsg, AppState, Command, UIMode,
    command::{LyricsView, Macro, Panel, Reset},
    domain::{PlaylistId, PlaylistMeta},
    message::{
        audio::AudioMsg, download::DownloadMsg, library::LibraryMsg, navigation::NavigationMsg,
        playback::PlaybackMsg, ui::UIMsg,
    },
    navigation::ids::SidebarNodeId,
    state::{
        Notification, NotificationKind,
        ui::{ConfirmDialog, FocusMode, PlaylistPickerState, PresetPickerState},
        visualizer::{SpectrumStyle, is_cava_available},
    },
};
use tui_input::InputRequest;

pub fn handle_open_help(state: &mut AppState) -> Vec<AppMsg> {
    state.session.ui.show_help = true;
    state.session.ui.help_scroll = 0;
    vec![]
}

pub fn handle_scroll_help(state: &mut AppState, by: i32, max: u16) -> Vec<AppMsg> {
    let scroll = i64::from(state.session.ui.help_scroll) + i64::from(by);
    state.session.ui.help_scroll = scroll.clamp(0, i64::from(max)) as u16;
    vec![]
}

pub fn handle_lyrics_selector_move_up(state: &mut AppState) -> Vec<AppMsg> {
    if let Some(ref mut search_state) = state.session.lyrics.search_state {
        search_state.selected_row = search_state.selected_row.saturating_sub(1);
    }
    vec![]
}

pub fn handle_lyrics_selector_move_down(state: &mut AppState) -> Vec<AppMsg> {
    if let Some(ref mut search_state) = state.session.lyrics.search_state {
        let max_rows = if search_state.selected_column == 0 {
            search_state.lrclib_results.len()
        } else {
            search_state.ovh_results.len()
        };
        if max_rows > 0 && search_state.selected_row < max_rows - 1 {
            search_state.selected_row += 1;
        }
    }
    vec![]
}

pub fn handle_lyrics_selector_move_left(state: &mut AppState) -> Vec<AppMsg> {
    if let Some(ref mut search_state) = state.session.lyrics.search_state {
        search_state.selected_column = 0;
        let max_rows = search_state.lrclib_results.len();
        if max_rows > 0 && search_state.selected_row >= max_rows {
            search_state.selected_row = max_rows - 1;
        } else if max_rows == 0 {
            search_state.selected_row = 0;
        }
    }
    vec![]
}

pub fn handle_lyrics_selector_move_right(state: &mut AppState) -> Vec<AppMsg> {
    if let Some(ref mut search_state) = state.session.lyrics.search_state {
        search_state.selected_column = 1;
        let max_rows = search_state.ovh_results.len();
        if max_rows > 0 && search_state.selected_row >= max_rows {
            search_state.selected_row = max_rows - 1;
        } else if max_rows == 0 {
            search_state.selected_row = 0;
        }
    }
    vec![]
}

pub fn handle_lyrics_selector_submit(state: &mut AppState) -> Vec<AppMsg> {
    if let Some(search_state) = state.session.lyrics.search_state.take() {
        let candidate = if search_state.selected_column == 0 {
            search_state
                .lrclib_results
                .get(search_state.selected_row)
                .cloned()
        } else {
            search_state
                .ovh_results
                .get(search_state.selected_row)
                .cloned()
        };

        if let Some(c) = candidate {
            // We dispatch FetchLyrics using the candidate's exact artist/track,
            // relying on our existing FetchLyrics logic which queries LRCLIB and OVH in order.
            // Wait, we need to guarantee it fetches the *exact* one.
            // Since we use the exact `track_name` and `artist_name`, both APIs will find it properly.
            if let Some(track) = state.get_playing_track() {
                let Some(save_path) = crate::state::lyrics::stored_path(
                    &state.session.lyrics.store,
                    &track.title,
                    track.artist.as_deref(),
                ) else {
                    return vec![];
                };

                // LRCLIB, busy, can take some seconds to answer.
                state.session.notification.current = Some(Notification::new(
                    NotificationKind::Info,
                    format!("Fetching lyrics: {} – {}…", c.artist_name, c.track_name),
                ));

                let provider = match c.api {
                    crate::state::lyrics::LyricsApi::Lrclib => "lrclib".to_string(),
                    crate::state::lyrics::LyricsApi::Ovh => "ovh".to_string(),
                };

                return vec![AppMsg::Download(
                    crate::message::download::DownloadMsg::RequestFetchLyrics {
                        track_name: c.track_name,
                        artist_name: c.artist_name,
                        album_name: None,
                        duration_secs: None,
                        title_alone: false,
                        save_path,
                        provider: Some(provider),
                        provider_id: c.provider_id,
                    },
                )];
            }
        }
    }
    vec![]
}

pub fn handle_lyrics_selector_cancel(state: &mut AppState) -> Vec<AppMsg> {
    state.session.lyrics.search_state = None;
    vec![]
}

/// Switches to the theme `name`, read again from its file if it has one:
/// one being edited is seen as it now is. With no name, says which theme is
/// in use and which there are.
fn set_theme(state: &mut AppState, name: Option<String>) -> Vec<AppMsg> {
    let said = match name {
        None => {
            let name = &state.session.ui.theme.name;
            // An alias, say which theme it is.
            let is = crate::theme::built_in(name)
                .filter(|built| built != name)
                .map(|built| format!(" ({built})"))
                .unwrap_or_default();
            Notification::new(
                NotificationKind::Info,
                format!(
                    "Theme: {name}{is}. Tab after :theme lists all {}",
                    crate::theme::available().len()
                ),
            )
            .with_duration(6)
        }
        Some(name) => match crate::theme::ThemeChoice::load(&name) {
            Ok(mut theme) => {
                theme.generation = state.session.ui.theme.generation + 1;
                state.session.ui.theme = theme;
                Notification::new(NotificationKind::Info, format!("Theme: {name}"))
            }
            Err(why) => Notification::new(NotificationKind::Error, why).with_duration(5),
        },
    };
    state.session.notification.current = Some(said);
    vec![]
}

pub fn handle_show_confirm(
    state: &mut AppState,
    message: String,
    on_confirm: Box<AppMsg>,
) -> Vec<AppMsg> {
    state.session.ui.mode = UIMode::Confirm;
    state.session.ui.confirm_dialog = Some(ConfirmDialog {
        message,
        on_confirm,
    });
    vec![]
}

pub fn handle_confirm_yes(state: &mut AppState) -> Vec<AppMsg> {
    let action = state
        .session
        .ui
        .confirm_dialog
        .take()
        .map(|d| *d.on_confirm);
    state.session.ui.mode = UIMode::Normal;
    match action {
        Some(msg) => vec![msg],
        None => vec![],
    }
}

pub fn handle_confirm_no(state: &mut AppState) -> Vec<AppMsg> {
    state.session.ui.confirm_dialog = None;
    state.session.ui.mode = UIMode::Normal;
    vec![]
}

pub fn handle_delete_playlist_confirm(state: &mut AppState) -> Vec<AppMsg> {
    let pid = match state.get_library_selection() {
        Some(SidebarNodeId::Playlist(id)) => *id,
        _ => return vec![],
    };
    confirm_delete_playlist(state, pid)
}

/// Asks before the playlist is deleted, by its key or by `:pl del`.
fn confirm_delete_playlist(state: &mut AppState, pid: PlaylistId) -> Vec<AppMsg> {
    let name = match state.library.get_playlist(pid) {
        Some(p) => p.name.clone(),
        None => return vec![],
    };
    handle_show_confirm(
        state,
        format!("Delete playlist \"{name}\"?"),
        Box::new(AppMsg::Library(LibraryMsg::RequestDeletePlaylist(name))),
    )
}

pub fn handle_enter_playlist_picker(state: &mut AppState) -> Vec<AppMsg> {
    let track_id = match state.get_library_selection() {
        Some(SidebarNodeId::Track { id, .. }) => *id,
        _ => {
            state.session.notification.current = Some(Notification::new(
                NotificationKind::Warning,
                "Select a track first",
            ));
            return vec![];
        }
    };

    state.session.ui.mode = UIMode::PlaylistPicker;
    state.session.ui.playlist_picker = PlaylistPickerState {
        query: String::new(),
        selection: 0,
        scroll_offset: 0,
        track_id: Some(track_id),
    };
    vec![]
}

pub fn handle_exit_playlist_picker(state: &mut AppState) -> Vec<AppMsg> {
    state.session.ui.mode = UIMode::Normal;
    state.session.ui.playlist_picker = Default::default();
    vec![]
}

pub fn handle_playlist_picker_move_up(state: &mut AppState) -> Vec<AppMsg> {
    let picker = &mut state.session.ui.playlist_picker;
    picker.selection = picker.selection.saturating_sub(1);
    if picker.selection < picker.scroll_offset {
        picker.scroll_offset = picker.selection;
    }
    vec![]
}

pub fn handle_playlist_picker_move_down(state: &mut AppState) -> Vec<AppMsg> {
    let max_idx = picker_max_index(state);
    let picker = &mut state.session.ui.playlist_picker;
    if picker.selection < max_idx {
        picker.selection += 1;
    }
    let viewport = state.config.ui.playlist_picker_max_visible;
    if picker.selection >= picker.scroll_offset + viewport {
        picker.scroll_offset = picker.selection + 1 - viewport;
    }
    vec![]
}

pub fn handle_playlist_picker_update_query(state: &mut AppState, c: char) -> Vec<AppMsg> {
    state.session.ui.playlist_picker.query.push(c);
    state.session.ui.playlist_picker.selection = 0;
    state.session.ui.playlist_picker.scroll_offset = 0;
    vec![]
}

pub fn handle_playlist_picker_backspace(state: &mut AppState) -> Vec<AppMsg> {
    state.session.ui.playlist_picker.query.pop();
    state.session.ui.playlist_picker.selection = 0;
    state.session.ui.playlist_picker.scroll_offset = 0;
    vec![]
}

/// total item count for the filtered picker list (including the "Create" option)
fn picker_total_items(state: &AppState) -> usize {
    let query = state.session.ui.playlist_picker.query.trim().to_lowercase();
    let filtered = state
        .library
        .playlist_order
        .iter()
        .filter_map(|pid| state.library.playlists.get(pid))
        .filter(|p| p.name.to_lowercase().contains(&query))
        .count();

    let exact = state
        .library
        .playlist_order
        .iter()
        .filter_map(|pid| state.library.playlists.get(pid))
        .any(|p| p.name.to_lowercase() == query);

    if !query.is_empty() && !exact {
        filtered + 1
    } else {
        filtered
    }
}

fn picker_max_index(state: &AppState) -> usize {
    picker_total_items(state).saturating_sub(1)
}

pub fn handle_submit_playlist_picker(state: &mut AppState) -> Vec<AppMsg> {
    let picker = &state.session.ui.playlist_picker;
    let Some(track_id) = picker.track_id else {
        return vec![]; // should not happen
    };

    let query = picker.query.trim();

    let lower_query = query.to_lowercase();
    let playlists: Vec<&PlaylistMeta> = state
        .library
        .playlist_order
        .iter()
        .filter_map(|pid| state.library.playlists.get(pid))
        .filter(|p| p.name.to_lowercase().contains(&lower_query))
        .collect();

    // selection logic:
    // in bounds: picked existing
    // out of bounds/empty: create new

    let mut msgs = vec![];

    if picker.selection < playlists.len() {
        // picked existing
        let playlist = playlists[picker.selection];
        msgs.push(AppMsg::Library(LibraryMsg::RequestAddToPlaylist {
            playlist_id: playlist.id,
            track_id,
        }));
    } else if !query.is_empty() {
        // create playlist then add track once ID arrives
        msgs.push(AppMsg::Library(LibraryMsg::RequestCreatePlaylist(
            query.to_string(),
        )));
        state.session.ui.pending_add_track = Some(track_id);
    }

    // close picker
    msgs.push(AppMsg::UI(UIMsg::ExitPlaylistPicker));

    state.session.ui.mode = UIMode::Normal;
    state.session.ui.playlist_picker = Default::default();

    msgs
}

pub fn handle_close_help(state: &mut AppState) -> Vec<AppMsg> {
    state.session.ui.show_help = false;
    vec![]
}

pub fn handle_resize(state: &mut AppState, w: u16, h: u16) -> Vec<AppMsg> {
    state.session.ui.terminal_size = (w, h);
    vec![]
}

pub fn handle_toggle_lyrics(state: &mut AppState) -> Vec<AppMsg> {
    let show = !state.session.ui.show_lyrics;
    crate::action::playback_action::lyrics_panel_set_by_hand(state, show);
    vec![]
}

pub fn handle_toggle_playback_panel(state: &mut AppState) -> Vec<AppMsg> {
    state.session.ui.show_playback = !state.session.ui.show_playback;
    vec![]
}

pub fn handle_enter_command_mode(state: &mut AppState) -> Vec<AppMsg> {
    tracing::debug!("Enter Command Mode");
    state.session.ui.mode = UIMode::Command;
    state.session.ui.command_buffer.reset();
    state.session.ui.autocomplete_cycle = 0;
    state.session.ui.autocomplete_prefix = None;
    // Read once here rather than on every keystroke, for completing them;
    // the output devices come from the audio thread.
    state.session.ui.command_presets = crate::state::DspPreset::list().unwrap_or_default();
    vec![AppMsg::Audio(AudioMsg::RequestOutputDevices)]
}

/// Opens the command bar with `find ` typed, ready for what to look for.
/// Searching was a command among fifty, found by reading the help; this is
/// the key everyone tries first.
pub fn handle_enter_search(state: &mut AppState) -> Vec<AppMsg> {
    let effects = handle_enter_command_mode(state);
    state.session.ui.command_buffer = tui_input::Input::new("find ".to_string());
    effects
}

pub fn handle_exit_command_mode(state: &mut AppState) -> Vec<AppMsg> {
    state.session.ui.mode = UIMode::Normal;
    state.session.ui.command_buffer.reset();
    state.session.ui.history_index = None;
    vec![]
}

pub fn handle_command_input(state: &mut AppState, req: InputRequest) -> Vec<AppMsg> {
    state.session.ui.autocomplete_cycle = 0;
    state.session.ui.autocomplete_prefix = None;
    state.session.ui.history_index = None;
    state.session.ui.command_buffer.handle(req);
    vec![]
}

pub fn handle_submit_command(state: &mut AppState, input: String) -> Vec<AppMsg> {
    tracing::info!("SubmitCommand called with :{:?}", input);

    // Save to history if it's not empty
    if !input.trim().is_empty() {
        state.session.ui.command_history.push(input.clone());
    }
    state.session.ui.history_index = None;

    process_command_input(state, input)
}

fn process_command_input(state: &mut AppState, input: String) -> Vec<AppMsg> {
    state.session.ui.mode = UIMode::Normal;
    state.session.ui.command_buffer.reset();

    let input = input.trim();
    if input.is_empty() {
        return vec![];
    }

    match Command::parse(input) {
        Command::SeekRelative(offset) => {
            vec![AppMsg::Playback(PlaybackMsg::RequestSeekRelative(offset))]
        }
        Command::SeekAbsolute(pos) => {
            vec![AppMsg::Playback(PlaybackMsg::RequestSeekAbsolute(pos))]
        }
        Command::Quit => {
            vec![AppMsg::RequestQuit]
        }
        Command::Theme { name } => set_theme(state, name),
        Command::Rescan => {
            vec![AppMsg::Library(LibraryMsg::RequestScanLibrary)]
        }
        Command::Download { query } => {
            vec![AppMsg::Download(DownloadMsg::RequestDownload { query })]
        }
        Command::DownloadSearch { query } => {
            vec![AppMsg::Download(DownloadMsg::RequestSearchDownloads {
                query,
            })]
        }
        Command::FetchLyrics { query } => {
            if let Some(track) = state.get_playing_track() {
                // `Artist - Title`, split where it is spaced, as Jay-Z is not.
                // With the artist given, a song of the name by another is not
                // the one asked for.
                let title_alone = query.is_none();
                let (track_name, artist_name, album_name) = match query {
                    Some(q) => match q.split_once(" - ") {
                        Some((a, t)) => (t.trim().to_string(), a.trim().to_string(), None),
                        None => (q, String::new(), None),
                    },
                    None => (
                        track.title.clone(),
                        track.artist.clone().unwrap_or_default(),
                        track.album.clone(),
                    ),
                };
                // The song playing's length, to tell its lyrics from those
                // of others of the same name.
                let duration_secs = Some(track.duration_ms / 1000).filter(|&d| d > 0);

                if track_name.is_empty() {
                    state.session.notification.current = Some(Notification::new(
                        NotificationKind::Warning,
                        "Cannot fetch lyrics: missing track name",
                    ));
                    return vec![];
                }

                // Kept under the song playing, for it to be found again,
                // whatever was searched for.
                let Some(save_path) = crate::state::lyrics::stored_path(
                    &state.session.lyrics.store,
                    &track.title,
                    track.artist.as_deref(),
                ) else {
                    return vec![];
                };

                state.session.notification.current = Some(Notification::new(
                    NotificationKind::Info,
                    format!("Fetching lyrics for {track_name}..."),
                ));
                vec![AppMsg::Download(DownloadMsg::RequestFetchLyrics {
                    track_name,
                    artist_name,
                    album_name,
                    duration_secs,
                    title_alone,
                    save_path,
                    provider: None,
                    provider_id: None,
                })]
            } else {
                state.session.notification.current = Some(Notification::new(
                    NotificationKind::Warning,
                    "No track is currently playing",
                ));
                vec![]
            }
        }
        Command::ChangeVisualizer { arg } => {
            if arg == SpectrumStyle::Cava && !is_cava_available() {
                state.session.notification.current = Some(
                    Notification::new(
                        NotificationKind::Warning,
                        "CAVA is not available. Install CAVA for the CAVA visualizer style.",
                    )
                    .with_duration(5),
                );
                vec![]
            } else {
                crate::action::playback_action::set_visualizer_style(state, arg);
                vec![state.visualizer_dispatch()]
            }
        }
        Command::SearchLyrics { query } => {
            // Without a query, the song playing by its title alone: its
            // artist may be the label or channel it came from, and the
            // results say whose each is.
            let query = query.or_else(|| state.get_playing_track().map(|t| t.title.clone()));
            match query {
                Some(query) => vec![AppMsg::Download(DownloadMsg::RequestSearchLyrics { query })],
                None => {
                    state.session.notification.current = Some(Notification::new(
                        NotificationKind::Warning,
                        "Search for what? Nothing is playing",
                    ));
                    vec![]
                }
            }
        }
        Command::Search { field, query } => {
            vec![AppMsg::Library(LibraryMsg::Search { field, query })]
        }
        Command::ClearSearch => {
            state.session.nav.library.search = Default::default();
            vec![]
        }
        Command::CreatePlaylist { name } => {
            vec![AppMsg::Library(LibraryMsg::RequestCreatePlaylist(name))]
        }
        Command::DeletePlaylist { name } => {
            let Some(pid) = state.library.find_playlist_by_name(&name) else {
                state.session.notification.current = Some(Notification::new(
                    NotificationKind::Warning,
                    format!("Playlist '{name}' not found"),
                ));
                return vec![];
            };
            confirm_delete_playlist(state, pid)
        }
        Command::AddToPlaylist { name } => {
            // resolve selected track
            let track_id = match state.get_library_selection() {
                Some(SidebarNodeId::Track { id, .. }) => *id,
                _ => {
                    state.session.notification.current = Some(Notification::new(
                        NotificationKind::Warning,
                        "Select a track first",
                    ));
                    return vec![];
                }
            };

            let Some(playlist_id) = state.library.find_playlist_by_name(&name) else {
                state.session.notification.current = Some(Notification::new(
                    NotificationKind::Warning,
                    format!("Playlist '{name}' not found"),
                ));
                return vec![];
            };

            vec![AppMsg::Library(LibraryMsg::RequestAddToPlaylist {
                playlist_id,
                track_id,
            })]
        }
        Command::RemoveFromPlaylist { name } => {
            let track_id = match state.get_library_selection() {
                Some(SidebarNodeId::Track { id, .. }) => *id,
                _ => {
                    state.session.notification.current = Some(Notification::new(
                        NotificationKind::Warning,
                        "Select a track first",
                    ));
                    return vec![];
                }
            };

            let Some(playlist_id) = state.library.find_playlist_by_name(&name) else {
                state.session.notification.current = Some(Notification::new(
                    NotificationKind::Warning,
                    format!("Playlist '{name}' not found"),
                ));
                return vec![];
            };

            vec![AppMsg::Library(LibraryMsg::RequestRemoveFromPlaylist {
                playlist_id,
                track_id,
            })]
        }
        Command::Invalid(why) => {
            let mut chars = why.chars();
            let why = chars
                .next()
                .map(|first| first.to_uppercase().chain(chars).collect::<String>())
                .unwrap_or_default();
            state.session.notification.current =
                Some(Notification::new(NotificationKind::Error, why));
            vec![]
        }
        Command::Help => handle_open_help(state),
        Command::Play => vec![AppMsg::Playback(PlaybackMsg::RequestPlay)],
        Command::Pause => vec![AppMsg::Playback(PlaybackMsg::RequestPause)],
        Command::Stop => vec![AppMsg::Playback(PlaybackMsg::RequestStop)],
        Command::Next => vec![AppMsg::Playback(PlaybackMsg::RequestPlayNext)],
        Command::Prev => vec![AppMsg::Playback(PlaybackMsg::RequestPlayPrev)],
        Command::Volume(amount) => {
            let current = state.volume();
            let volume = amount.applied_to(current).clamp(0.0, 1.5);
            tell(state, format!("Volume: {:.0}%", volume * 100.0));
            vec![AppMsg::Audio(AudioMsg::AdjustVolume(volume - current))]
        }
        Command::Speed(amount) => {
            let current = state.speed();
            let speed = amount.applied_to(current).clamp(0.5, 2.0);
            tell(state, format!("Speed: {speed:.2}x"));
            vec![AppMsg::Audio(AudioMsg::AdjustSpeed(speed - current))]
        }
        Command::Shuffle(on) => {
            if on.is_none_or(|on| on != state.shuffle_active()) {
                vec![AppMsg::Library(LibraryMsg::ToggleShuffle)]
            } else {
                tell(
                    state,
                    format!(
                        "Shuffle is already {}",
                        if state.shuffle_active() { "on" } else { "off" }
                    ),
                );
                vec![]
            }
        }
        Command::Repeat(mode) => {
            let Some(mode) = mode else {
                return vec![AppMsg::Library(LibraryMsg::ToggleRepeatMode)];
            };
            // Stepped round to through the toggle, which also says what it is.
            let mut current = state.repeat_mode().clone();
            let mut msgs = Vec::new();
            while current != mode && msgs.len() < 4 {
                msgs.push(AppMsg::Library(LibraryMsg::ToggleRepeatMode));
                current = current.next();
            }
            if msgs.is_empty() {
                tell(state, "Repeat mode unchanged");
            }
            msgs
        }
        Command::Sort => vec![AppMsg::Library(LibraryMsg::ToggleSort)],
        Command::CollapseTree => vec![AppMsg::Navigation(NavigationMsg::CollapseTree)],
        Command::ClearQueue => vec![AppMsg::Library(LibraryMsg::ClearQueue)],
        Command::ShowLyrics(show) => {
            let show = show.unwrap_or(!state.session.ui.show_lyrics);
            crate::action::playback_action::lyrics_panel_set_by_hand(state, show);
            vec![]
        }
        Command::LyricsZoom { view, zoom } => {
            let view = view.unwrap_or(
                if state.session.ui.focus_mode == FocusMode::LyricsPlayback {
                    LyricsView::Focus
                } else {
                    LyricsView::Panel
                },
            );
            match zoom {
                Some(zoom) => {
                    let (slot, name) = match view {
                        LyricsView::Panel => (&mut state.session.ui.lyrics_zoom, "panel"),
                        LyricsView::Focus => (&mut state.session.ui.lyrics_zoom_focus, "full view"),
                    };
                    *slot = zoom;
                    tell(state, format!("Lyrics zoom ({name}): {zoom}x"));
                }
                None => {
                    let ui = &state.session.ui;
                    let message = format!(
                        "Lyrics zoom: panel {}x, full view {}x",
                        ui.lyrics_zoom, ui.lyrics_zoom_focus
                    );
                    tell(state, message);
                }
            }
            vec![]
        }
        Command::SetEffect { effect, amount } => {
            let value = amount.applied_to(effect.get(&state.session.audio));
            let msg = effect.set(&mut state.session.audio, value);
            tell(
                state,
                format!(
                    "{}: {}",
                    effect.name(),
                    round(effect.get(&state.session.audio))
                ),
            );
            vec![AppMsg::Audio(msg)]
        }
        Command::SetEq { band, amount } => {
            let current = state.eq_band(band);
            let gain = amount.applied_to(current).clamp(-12.0, 12.0);
            tell(state, format!("EQ band {}: {gain:+.1} dB", band + 1));
            vec![AppMsg::Audio(AudioMsg::AdjustEqBand {
                band,
                delta: gain - current,
            })]
        }
        Command::ResetEffects(reset) => match reset {
            Reset::All => {
                // The effects, not the volume or speed.
                let audio = &mut state.session.audio;
                *audio = crate::state::AudioState {
                    volume: audio.volume,
                    speed: audio.speed,
                    muted_from: audio.muted_from,
                    ..Default::default()
                };
                tell(state, "Effects reset");
                crate::action::audio_action::sync_audio_thread(&state.session.audio)
            }
            Reset::Eq => {
                state.session.audio.eq_bands = [0.0; 10];
                tell(state, "EQ reset");
                (0..10)
                    .map(|band| AppMsg::Audio(AudioMsg::DispatchSetEqBand { band, gain: 0.0 }))
                    .collect()
            }
            Reset::Effect(effect) => {
                let msg = effect.set(&mut state.session.audio, effect.neutral());
                tell(state, format!("{} reset", effect.name()));
                vec![AppMsg::Audio(msg)]
            }
        },
        Command::Macro(Macro::SlowedReverb) => {
            crate::action::audio_action::handle_macro_slowed_reverb(state)
        }
        Command::Macro(Macro::BassBoosted) => {
            crate::action::audio_action::handle_macro_bass_boosted(state)
        }
        Command::Macro(Macro::Spatial) => crate::action::audio_action::handle_macro_spatial(state),
        Command::ToggleStudio => handle_toggle_dsp_studio(state),
        Command::ToggleMinimal => handle_toggle_minimal(state),
        Command::SetOutputDevice(device) => {
            tell(
                state,
                match &device {
                    Some(name) => format!("Switching output to {name}"),
                    None => "Following the system's default output".to_string(),
                },
            );
            vec![AppMsg::Audio(AudioMsg::SetOutputDevice(device))]
        }
        Command::ShowOutputDevices => {
            let output = &state.session.output;
            let current = output.current.as_deref().unwrap_or("none");
            let others = output
                .devices
                .iter()
                .filter(|d| d.as_str() != current)
                .count();
            let message = match others {
                0 => format!("Output: {current}"),
                1 => format!("Output: {current} (1 other device)"),
                n => format!("Output: {current} ({n} other devices)"),
            };
            state.session.notification.current =
                Some(Notification::new(NotificationKind::Info, message).with_duration(6));
            vec![]
        }
        Command::TogglePanel(panel) => match panel {
            Panel::Playback => handle_toggle_playback_panel(state),
            Panel::Lyrics => handle_toggle_lyrics(state),
            Panel::Art => vec![AppMsg::Navigation(NavigationMsg::ToggleArt)],
            Panel::Info => vec![AppMsg::Navigation(NavigationMsg::ToggleTrackInfo)],
            Panel::Studio => handle_toggle_dsp_studio(state),
        },
        Command::Focus { mode } => handle_set_focus_mode(state, mode),
        Command::Sidebar { width } => handle_set_sidebar_width(state, width),
        Command::PresetSave { name } => {
            let params = crate::state::PersistedDspParams::from_audio_state(&state.session.audio);
            let preset = crate::state::DspPreset {
                name: name.clone(),
                params,
            };
            if let Err(e) = preset.save() {
                state.session.notification.current = Some(Notification::new(
                    NotificationKind::Error,
                    format!("Failed to save preset '{name}': {e}"),
                ));
            } else {
                state.session.notification.current = Some(Notification::new(
                    NotificationKind::Info,
                    format!("Preset '{name}' saved"),
                ));
            }
            vec![]
        }
        Command::PresetLoad { name } => match crate::state::DspPreset::load(&name) {
            Ok(preset) => {
                preset.params.apply_to_audio_state(&mut state.session.audio);
                state.session.notification.current = Some(Notification::new(
                    NotificationKind::Info,
                    format!("Preset '{name}' loaded"),
                ));
                crate::action::audio_action::sync_audio_thread(&state.session.audio)
            }
            Err(e) => {
                state.session.notification.current = Some(Notification::new(
                    NotificationKind::Error,
                    format!("Failed to load preset '{name}': {e}"),
                ));
                vec![]
            }
        },
        Command::PresetDelete { name } => {
            if let Err(e) = crate::state::DspPreset::delete(&name) {
                state.session.notification.current = Some(Notification::new(
                    NotificationKind::Error,
                    format!("Failed to delete preset '{name}': {e}"),
                ));
            } else {
                state.session.notification.current = Some(Notification::new(
                    NotificationKind::Info,
                    format!("Preset '{name}' deleted"),
                ));
            }
            vec![]
        }
        Command::PresetPicker => handle_enter_preset_picker(state),
    }
}

/// A short note of what a command did.
fn tell(state: &mut AppState, message: impl Into<String>) {
    state.session.notification.current =
        Some(Notification::new(NotificationKind::Info, message).with_duration(2));
}

/// `value` to two decimal places, without trailing zeros.
fn round(value: f32) -> String {
    let text = format!("{value:.2}");
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

pub fn handle_dispatch_set_visualizer(
    _state: &mut AppState,
    _active: Option<SpectrumStyle>,
) -> Vec<AppMsg> {
    vec![]
}

pub fn handle_cycle_focus_mode(state: &mut AppState) -> Vec<AppMsg> {
    if state.session.ui.show_dsp_studio {
        state.session.ui.show_dsp_studio = false;
    }
    let next = state.session.ui.focus_mode.cycle();
    state.session.ui.minimized_from = None;
    state.session.ui.focus_mode = next;
    state.session.notification.current = Some(
        Notification::new(NotificationKind::Info, format!("Focus: {}", next.label()))
            .with_duration(2),
    );
    vec![]
}

/// Minimizes everything down to the now-playing strip — the tree, the
/// visualizer, the lyrics, the mixer and the studio all put away — or, if
/// that is how things are, brings back the layout that was there.
///
/// The strip alone was already one of the layouts F1 goes round, two
/// presses from the full one and three more to get back; this is one key
/// there and the same key back to exactly where it was left.
pub fn handle_toggle_minimal(state: &mut AppState) -> Vec<AppMsg> {
    let ui = &mut state.session.ui;
    let message = if ui.focus_mode == FocusMode::Playback {
        // Back to where it was minimized from; reached by hand instead,
        // there is nothing behind the strip but the full layout.
        let before = ui.minimized_from.take().unwrap_or(FocusMode::Full);
        ui.focus_mode = before;
        format!("Restored: {}", before.label())
    } else {
        ui.minimized_from = Some(ui.focus_mode);
        ui.focus_mode = FocusMode::Playback;
        ui.show_dsp_studio = false;
        "Minimized".to_string()
    };
    state.session.notification.current =
        Some(Notification::new(NotificationKind::Info, message).with_duration(2));
    vec![]
}

pub fn handle_set_focus_mode(state: &mut AppState, mode: FocusMode) -> Vec<AppMsg> {
    if state.session.ui.show_dsp_studio {
        state.session.ui.show_dsp_studio = false;
    }
    // Chosen by hand: no longer "minimized from" anywhere.
    state.session.ui.minimized_from = None;
    state.session.ui.focus_mode = mode;
    state.session.notification.current = Some(
        Notification::new(NotificationKind::Info, format!("Focus: {}", mode.label()))
            .with_duration(2),
    );
    vec![]
}

pub fn handle_set_sidebar_width(state: &mut AppState, width: u16) -> Vec<AppMsg> {
    state.session.ui.sidebar_width = width;
    state.session.notification.current = Some(
        Notification::new(NotificationKind::Info, format!("Sidebar width: {width}"))
            .with_duration(2),
    );
    vec![]
}

pub fn handle_adjust_sidebar_width(state: &mut AppState, delta: i16) -> Vec<AppMsg> {
    let current = state.session.ui.sidebar_width as i16;
    let term_w = state.terminal_size().0 as i16;

    let mut new_width = current + delta;

    if delta < 0 {
        if current > 80 {
            new_width = 80;
        } else if new_width < 28 {
            new_width = 0;
        }
    } else if delta > 0 {
        if current == 0 {
            new_width = 28;
        } else if new_width > 80 {
            new_width = term_w;
        }
    }

    new_width = new_width.clamp(0, term_w.max(80));
    state.session.ui.sidebar_width = new_width as u16;
    vec![]
}

/// Steps through the completions of what was typed before Tab was first
/// pressed, forwards or backwards; one completion is simply taken, ready for
/// the next Tab to complete what follows it.
fn cycle_completions(state: &mut AppState, forwards: bool) -> Vec<AppMsg> {
    let ui = &mut state.session.ui;
    let typed = ui
        .autocomplete_prefix
        .get_or_insert_with(|| ui.command_buffer.value().to_string())
        .clone();
    let suggestions = crate::autocomplete::complete(&typed, &state.completion_names());
    let ui = &mut state.session.ui;
    let count = suggestions.len();
    if count == 0 {
        ui.autocomplete_prefix = None;
        return vec![];
    }
    // `autocomplete_cycle` is the chosen completion plus one, 0 for none yet.
    let chosen = match (ui.autocomplete_cycle, forwards) {
        (0, true) => 0,
        (0, false) => count - 1,
        (cycle, true) => cycle % count,
        (cycle, false) => (cycle - 1 + count - 1) % count,
    };
    let text = suggestions[chosen].text.clone();
    ui.command_buffer = tui_input::Input::new(text.clone()).with_cursor(text.chars().count());
    if count == 1 {
        ui.autocomplete_prefix = None;
        ui.autocomplete_cycle = 0;
    } else {
        ui.autocomplete_cycle = chosen + 1;
    }
    vec![]
}

pub fn handle_autocomplete(state: &mut AppState) -> Vec<AppMsg> {
    cycle_completions(state, true)
}

pub fn handle_autocomplete_reverse(state: &mut AppState) -> Vec<AppMsg> {
    cycle_completions(state, false)
}

pub fn handle_command_history_prev(state: &mut AppState) -> Vec<AppMsg> {
    let entries = state.session.ui.command_history.entries();
    if entries.is_empty() {
        return vec![];
    }

    let mut idx = state.session.ui.history_index.unwrap_or(entries.len());
    if idx > 0 {
        idx -= 1;
        state.session.ui.history_index = Some(idx);
        let cmd = entries[idx].clone();
        state.session.ui.command_buffer = tui_input::Input::new(cmd.clone()).with_cursor(cmd.len());
    }
    vec![]
}

pub fn handle_command_history_next(state: &mut AppState) -> Vec<AppMsg> {
    let entries = state.session.ui.command_history.entries();
    if entries.is_empty() {
        return vec![];
    }

    if let Some(mut idx) = state.session.ui.history_index {
        if idx + 1 < entries.len() {
            idx += 1;
            state.session.ui.history_index = Some(idx);
            let cmd = entries[idx].clone();
            state.session.ui.command_buffer =
                tui_input::Input::new(cmd.clone()).with_cursor(cmd.len());
        } else {
            state.session.ui.history_index = None;
            state.session.ui.command_buffer = tui_input::Input::new(String::new());
        }
    }
    vec![]
}

// ── DSP Studio ──────────────────────────────────────────

pub fn handle_toggle_dsp_studio(state: &mut AppState) -> Vec<AppMsg> {
    // The studio draws its spectrum in bars of its own accord, leaving what
    // the main screen shows as it was chosen.
    state.session.ui.show_dsp_studio = !state.session.ui.show_dsp_studio;
    vec![state.visualizer_dispatch()]
}

/// The mixer's controls as it lays them out, column by column, as the DSP
/// studio numbers them: volume and speed, bass and treble, reverb and echo.
pub const MIXER: [[usize; 2]; 3] = [[10, 11], [12, 13], [17, 18]];

/// Where the selected control is in the mixer, if it is one of its.
fn mixer_coords(control: usize) -> Option<(usize, usize)> {
    MIXER.iter().enumerate().find_map(|(column, rows)| {
        rows.iter()
            .position(|&c| c == control)
            .map(|row| (column, row))
    })
}

/// Moved on to the mixer: what is selected in the DSP studio stays selected
/// if the mixer has it, otherwise the volume is.
pub fn select_in_mixer(state: &mut AppState) {
    if mixer_coords(state.session.ui.dsp_selected_control).is_none() {
        state.session.ui.dsp_selected_control = MIXER[0][0];
    }
}

pub fn handle_mixer_select(state: &mut AppState, columns: i8, rows: i8) -> Vec<AppMsg> {
    let (column, row) = mixer_coords(state.session.ui.dsp_selected_control).unwrap_or((0, 0));
    let column = column
        .saturating_add_signed(columns as isize)
        .min(MIXER.len() - 1);
    let row = row
        .saturating_add_signed(rows as isize)
        .min(MIXER[0].len() - 1);
    state.session.ui.dsp_selected_control = MIXER[column][row];
    vec![]
}

/// Up: move cursor up within current zone (EQ or grid column)
pub fn handle_dsp_select_up(state: &mut AppState) -> Vec<AppMsg> {
    let idx = state.session.ui.dsp_selected_control;
    if idx == 0 {
        // Wrap: top of EQ → bottom of grid
        state.session.ui.dsp_selected_control = crate::state::audio::DSP_CONTROL_COUNT - 1;
    } else if idx <= 9 {
        // Within EQ
        state.session.ui.dsp_selected_control = idx - 1;
    } else {
        // Within grid: find column and move up
        let (col, row) = grid_coords(idx);
        if row == 0 {
            // Top of grid column → bottom of EQ
            state.session.ui.dsp_selected_control = 9;
        } else {
            state.session.ui.dsp_selected_control = grid_index(col, row - 1);
        }
    }
    vec![]
}

/// Down: move cursor down within current zone
pub fn handle_dsp_select_down(state: &mut AppState) -> Vec<AppMsg> {
    let idx = state.session.ui.dsp_selected_control;
    if idx < 9 {
        // Within EQ
        state.session.ui.dsp_selected_control = idx + 1;
    } else if idx == 9 {
        // Bottom of EQ → top of grid (first column, row 0)
        state.session.ui.dsp_selected_control = 10;
    } else {
        // Within grid
        let (col, row) = grid_coords(idx);
        let col_len = grid_col_len(col);
        if row + 1 >= col_len {
            // Bottom of grid column → wrap to top of EQ
            state.session.ui.dsp_selected_control = 0;
        } else {
            state.session.ui.dsp_selected_control = grid_index(col, row + 1);
        }
    }
    vec![]
}

/// Left: hop to adjacent column in the grid (no-op in EQ zone)
pub fn handle_dsp_select_left(state: &mut AppState) -> Vec<AppMsg> {
    let idx = state.session.ui.dsp_selected_control;
    if idx <= 9 {
        return vec![]; // EQ zone: Left does nothing
    }
    let (col, row) = grid_coords(idx);
    if col > 0 {
        let new_col = col - 1;
        let clamped_row = row.min(grid_col_len(new_col) - 1);
        state.session.ui.dsp_selected_control = grid_index(new_col, clamped_row);
    }
    vec![]
}

/// Right: hop to adjacent column in the grid (no-op in EQ zone)
pub fn handle_dsp_select_right(state: &mut AppState) -> Vec<AppMsg> {
    let idx = state.session.ui.dsp_selected_control;
    if idx <= 9 {
        return vec![]; // EQ zone: Right does nothing
    }
    let (col, row) = grid_coords(idx);
    if col < 2 {
        let new_col = col + 1;
        let clamped_row = row.min(grid_col_len(new_col) - 1);
        state.session.ui.dsp_selected_control = grid_index(new_col, clamped_row);
    }
    vec![]
}

pub fn handle_dsp_adjust_up(state: &mut AppState) -> Vec<AppMsg> {
    use crate::action::audio_action;
    let idx = state.session.ui.dsp_selected_control;
    match idx {
        0..=9 => audio_action::handle_adjust_eq_band(state, idx, 1.0),
        10 => audio_action::handle_adjust_volume(state, 0.05),
        11 => audio_action::handle_adjust_speed(state, 0.1),
        12 => audio_action::handle_adjust_effect(state, Effect::Bass, 0.1),
        13 => audio_action::handle_adjust_effect(state, Effect::Treble, 0.1),
        14 => audio_action::handle_adjust_effect(state, Effect::Pan, 0.1),
        15 => audio_action::handle_adjust_effect(state, Effect::AutoPanRate, 0.05),
        16 => audio_action::handle_adjust_effect(state, Effect::AutoPanDepth, 0.1),
        17 => audio_action::handle_adjust_effect(state, Effect::Reverb, 0.05),
        18 => audio_action::handle_adjust_effect(state, Effect::Echo, 0.05),
        19 => audio_action::handle_adjust_effect(state, Effect::Lowpass, 500.0),
        20 => audio_action::handle_adjust_effect(state, Effect::Highpass, 50.0),
        21 => audio_action::handle_adjust_effect(state, Effect::Exciter, 0.2),
        22 => audio_action::handle_adjust_effect(state, Effect::Bitcrush, 0.05),
        23 => audio_action::handle_adjust_effect(state, Effect::Width, 0.1),
        24 => audio_action::handle_adjust_effect(state, Effect::Karaoke, 0.05),
        25 => audio_action::handle_adjust_effect(state, Effect::Wobble, 0.05),
        26 => audio_action::handle_adjust_effect(state, Effect::PingPong, 0.05),
        27 => audio_action::handle_adjust_effect(state, Effect::Phaser, 0.05),
        _ => vec![],
    }
}

pub fn handle_dsp_adjust_down(state: &mut AppState) -> Vec<AppMsg> {
    use crate::action::audio_action;
    let idx = state.session.ui.dsp_selected_control;
    match idx {
        0..=9 => audio_action::handle_adjust_eq_band(state, idx, -1.0),
        10 => audio_action::handle_adjust_volume(state, -0.05),
        11 => audio_action::handle_adjust_speed(state, -0.1),
        12 => audio_action::handle_adjust_effect(state, Effect::Bass, -0.1),
        13 => audio_action::handle_adjust_effect(state, Effect::Treble, -0.1),
        14 => audio_action::handle_adjust_effect(state, Effect::Pan, -0.1),
        15 => audio_action::handle_adjust_effect(state, Effect::AutoPanRate, -0.05),
        16 => audio_action::handle_adjust_effect(state, Effect::AutoPanDepth, -0.1),
        17 => audio_action::handle_adjust_effect(state, Effect::Reverb, -0.05),
        18 => audio_action::handle_adjust_effect(state, Effect::Echo, -0.05),
        19 => audio_action::handle_adjust_effect(state, Effect::Lowpass, -500.0),
        20 => audio_action::handle_adjust_effect(state, Effect::Highpass, -50.0),
        21 => audio_action::handle_adjust_effect(state, Effect::Exciter, -0.2),
        22 => audio_action::handle_adjust_effect(state, Effect::Bitcrush, -0.05),
        23 => audio_action::handle_adjust_effect(state, Effect::Width, -0.1),
        24 => audio_action::handle_adjust_effect(state, Effect::Karaoke, -0.05),
        25 => audio_action::handle_adjust_effect(state, Effect::Wobble, -0.05),
        26 => audio_action::handle_adjust_effect(state, Effect::PingPong, -0.05),
        27 => audio_action::handle_adjust_effect(state, Effect::Phaser, -0.05),
        _ => vec![],
    }
}

pub fn handle_dsp_reset_control(state: &mut AppState) -> Vec<AppMsg> {
    use crate::message::audio::AudioMsg;
    let idx = state.session.ui.dsp_selected_control;
    match idx {
        0..=9 => {
            state.session.audio.eq_bands[idx] = 0.0;
            vec![AppMsg::Audio(AudioMsg::DispatchSetEqBand {
                band: idx,
                gain: 0.0,
            })]
        }
        10 => {
            state.session.audio.muted_from = None;
            state.session.audio.volume = 1.0;
            vec![AppMsg::Audio(AudioMsg::DispatchSetVolume(1.0))]
        }
        11 => {
            state.session.audio.speed = 1.0;
            vec![AppMsg::Audio(AudioMsg::DispatchSetSpeed(1.0))]
        }
        12 => {
            state.session.audio.bass = 1.0;
            vec![AppMsg::Audio(AudioMsg::DispatchSet(Effect::Bass, 1.0))]
        }
        13 => {
            state.session.audio.treble = 1.0;
            vec![AppMsg::Audio(AudioMsg::DispatchSet(Effect::Treble, 1.0))]
        }
        14 => {
            state.session.audio.pan = 0.0;
            vec![AppMsg::Audio(AudioMsg::DispatchSet(Effect::Pan, 0.0))]
        }
        15 => {
            state.session.audio.auto_pan_rate = 0.0;
            vec![AppMsg::Audio(AudioMsg::DispatchSet(
                Effect::AutoPanRate,
                0.0,
            ))]
        }
        16 => {
            state.session.audio.auto_pan_depth = 0.0;
            vec![AppMsg::Audio(AudioMsg::DispatchSet(
                Effect::AutoPanDepth,
                0.0,
            ))]
        }
        17 => {
            state.session.audio.reverb = 0.0;
            vec![AppMsg::Audio(AudioMsg::DispatchSet(Effect::Reverb, 0.0))]
        }
        18 => {
            state.session.audio.echo = 0.0;
            vec![AppMsg::Audio(AudioMsg::DispatchSet(Effect::Echo, 0.0))]
        }
        19 => {
            state.session.audio.lowpass = 20000.0;
            vec![AppMsg::Audio(AudioMsg::DispatchSet(
                Effect::Lowpass,
                20000.0,
            ))]
        }
        20 => {
            state.session.audio.highpass = 20.0;
            vec![AppMsg::Audio(AudioMsg::DispatchSet(Effect::Highpass, 20.0))]
        }
        21 => {
            state.session.audio.exciter = 0.0;
            vec![AppMsg::Audio(AudioMsg::DispatchSet(Effect::Exciter, 0.0))]
        }
        22 => {
            state.session.audio.bitcrush = 0.0;
            vec![AppMsg::Audio(AudioMsg::DispatchSet(Effect::Bitcrush, 0.0))]
        }
        23 => {
            state.session.audio.width = 1.0;
            vec![AppMsg::Audio(AudioMsg::DispatchSet(Effect::Width, 1.0))]
        }
        24 => {
            state.session.audio.karaoke = 0.0;
            vec![AppMsg::Audio(AudioMsg::DispatchSet(Effect::Karaoke, 0.0))]
        }
        25 => {
            state.session.audio.wobble = 0.0;
            vec![AppMsg::Audio(AudioMsg::DispatchSet(Effect::Wobble, 0.0))]
        }
        26 => {
            state.session.audio.ping_pong = 0.0;
            vec![AppMsg::Audio(AudioMsg::DispatchSet(Effect::PingPong, 0.0))]
        }
        27 => {
            state.session.audio.phaser = 0.0;
            vec![AppMsg::Audio(AudioMsg::DispatchSet(Effect::Phaser, 0.0))]
        }
        _ => vec![],
    }
}

// ── Grid navigation helpers ─────────────────────────────

/// Returns (column_index, row_within_column) for a control index in the grid (10-20).
fn grid_coords(idx: usize) -> (usize, usize) {
    use crate::state::audio::*;
    for (col, items) in [
        GRID_COL_SOUND.as_slice(),
        GRID_COL_SPATIAL.as_slice(),
        GRID_COL_EFFECTS.as_slice(),
    ]
    .iter()
    .enumerate()
    {
        if let Some(row) = items.iter().position(|&i| i == idx) {
            return (col, row);
        }
    }
    (0, 0) // fallback
}

/// Returns the control index for a (column, row) in the grid.
fn grid_index(col: usize, row: usize) -> usize {
    use crate::state::audio::*;
    let cols: [&[usize]; 3] = [&GRID_COL_SOUND, &GRID_COL_SPATIAL, &GRID_COL_EFFECTS];
    let items = cols[col.min(2)];
    items[row.min(items.len() - 1)]
}

/// Returns the number of items in a grid column.
fn grid_col_len(col: usize) -> usize {
    match col {
        0 => crate::state::audio::GRID_COL_SOUND.len(),
        1 => crate::state::audio::GRID_COL_SPATIAL.len(),
        2 => crate::state::audio::GRID_COL_EFFECTS.len(),
        _ => 0,
    }
}

pub fn handle_enter_preset_picker(state: &mut AppState) -> Vec<AppMsg> {
    let presets = crate::state::DspPreset::list().unwrap_or_default();
    state.session.ui.mode = UIMode::PresetPicker;
    state.session.ui.preset_picker = PresetPickerState {
        query: String::new(),
        selection: 0,
        scroll_offset: 0,
        presets,
    };
    vec![]
}

pub fn handle_exit_preset_picker(state: &mut AppState) -> Vec<AppMsg> {
    state.session.ui.mode = UIMode::Normal;
    state.session.ui.preset_picker = Default::default();
    vec![]
}

fn preset_picker_filtered(state: &AppState) -> Vec<String> {
    let query = state.session.ui.preset_picker.query.trim().to_lowercase();
    state
        .session
        .ui
        .preset_picker
        .presets
        .iter()
        .filter(|p| p.to_lowercase().contains(&query))
        .cloned()
        .collect()
}

pub fn handle_preset_picker_move_up(state: &mut AppState) -> Vec<AppMsg> {
    let picker = &mut state.session.ui.preset_picker;
    picker.selection = picker.selection.saturating_sub(1);
    if picker.selection < picker.scroll_offset {
        picker.scroll_offset = picker.selection;
    }
    vec![]
}

pub fn handle_preset_picker_move_down(state: &mut AppState) -> Vec<AppMsg> {
    let filtered_len = preset_picker_filtered(state).len();
    let total_items = if state.session.ui.preset_picker.query.trim().is_empty() {
        filtered_len
    } else {
        filtered_len + 1
    };
    let max_idx = total_items.saturating_sub(1);
    let picker = &mut state.session.ui.preset_picker;
    if picker.selection < max_idx {
        picker.selection += 1;
    }
    let viewport = 10;
    if picker.selection >= picker.scroll_offset + viewport {
        picker.scroll_offset = picker.selection + 1 - viewport;
    }
    vec![]
}

pub fn handle_preset_picker_update_query(state: &mut AppState, c: char) -> Vec<AppMsg> {
    state.session.ui.preset_picker.query.push(c);
    state.session.ui.preset_picker.selection = 0;
    state.session.ui.preset_picker.scroll_offset = 0;
    vec![]
}

pub fn handle_preset_picker_backspace(state: &mut AppState) -> Vec<AppMsg> {
    state.session.ui.preset_picker.query.pop();
    state.session.ui.preset_picker.selection = 0;
    state.session.ui.preset_picker.scroll_offset = 0;
    vec![]
}

pub fn handle_submit_preset_picker(state: &mut AppState) -> Vec<AppMsg> {
    let filtered = preset_picker_filtered(state);
    let selection = state.session.ui.preset_picker.selection;
    let query = state.session.ui.preset_picker.query.trim().to_string();

    let mut msgs = vec![];
    if selection < filtered.len() {
        let name = &filtered[selection];
        match crate::state::DspPreset::load(name) {
            Ok(preset) => {
                preset.params.apply_to_audio_state(&mut state.session.audio);
                state.session.notification.current = Some(Notification::new(
                    NotificationKind::Info,
                    format!("Preset '{name}' loaded"),
                ));
                msgs.extend(crate::action::audio_action::sync_audio_thread(
                    &state.session.audio,
                ));
            }
            Err(e) => {
                state.session.notification.current = Some(Notification::new(
                    NotificationKind::Error,
                    format!("Failed to load preset '{name}': {e}"),
                ));
            }
        }
    } else if !query.is_empty() {
        let params = crate::state::PersistedDspParams::from_audio_state(&state.session.audio);
        let preset = crate::state::DspPreset {
            name: query.clone(),
            params,
        };
        if let Err(e) = preset.save() {
            state.session.notification.current = Some(Notification::new(
                NotificationKind::Error,
                format!("Failed to save preset '{query}': {e}"),
            ));
        } else {
            state.session.notification.current = Some(Notification::new(
                NotificationKind::Info,
                format!("Preset '{query}' saved"),
            ));
        }
    }

    state.session.ui.mode = UIMode::Normal;
    state.session.ui.preset_picker = Default::default();
    msgs
}

#[cfg(test)]
mod tests {

    #[test]
    fn minimizing_puts_everything_away_and_the_same_key_brings_it_back() {
        let library = crate::library::Library::new(vec![], vec![], Default::default());
        let mut state = AppState::new(library, &crate::config::AppConfig::default());
        let mode = |state: &AppState| state.focus_mode();

        // From a layout chosen, with the studio open over it.
        handle_set_focus_mode(&mut state, FocusMode::LyricsPlayback);
        state.session.ui.show_dsp_studio = true;
        handle_toggle_minimal(&mut state);
        assert_eq!(mode(&state), FocusMode::Playback);
        assert!(!state.ui_show_dsp_studio(), "the studio stayed up");
        handle_toggle_minimal(&mut state);
        assert_eq!(mode(&state), FocusMode::LyricsPlayback, "not where it was");

        // Minimized, then moved on by hand: the next press minimizes again
        // rather than going back to somewhere long left.
        handle_toggle_minimal(&mut state);
        handle_cycle_focus_mode(&mut state);
        let moved_to = mode(&state);
        assert_ne!(moved_to, FocusMode::Playback);
        handle_toggle_minimal(&mut state);
        assert_eq!(mode(&state), FocusMode::Playback);
        handle_toggle_minimal(&mut state);
        assert_eq!(mode(&state), moved_to);

        // Reached by hand rather than by this key: back to the full layout.
        handle_set_focus_mode(&mut state, FocusMode::Playback);
        handle_toggle_minimal(&mut state);
        assert_eq!(mode(&state), FocusMode::Full);
        assert_eq!(
            "mini".parse::<crate::command::Command>(),
            Ok(crate::command::Command::ToggleMinimal)
        );
    }

    #[test]
    fn the_search_key_opens_the_command_bar_with_a_search_begun() {
        let library = crate::library::Library::new(vec![], vec![], Default::default());
        let mut state = AppState::new(library, &crate::config::AppConfig::default());
        handle_enter_search(&mut state);
        assert!(matches!(state.session.ui.mode, UIMode::Command));
        assert_eq!(state.session.ui.command_buffer.value(), "find ");
        // Typed on from there, it is the search it says it is.
        let parsed = "find way back".parse::<crate::command::Command>();
        assert!(
            matches!(
                parsed,
                Ok(crate::command::Command::Search { field: crate::command::SearchField::Any, ref query }) if query == "way back"
            ),
            "{parsed:?}"
        );
    }
    use super::*;
    use crate::library::snapshot::Library;
    use std::collections::HashMap;

    fn test_state() -> AppState {
        let root = std::path::PathBuf::from("/tmp");
        let library = Library::new(vec![root], vec![], HashMap::new());
        AppState::new(library, &crate::config::AppConfig::default())
    }

    #[test]
    fn in_the_mixer_the_arrows_pick_a_control_and_plus_minus_adjust_it() {
        let mut state = test_state();
        // An EQ band selected in the DSP studio: the mixer starts at the volume.
        state.session.ui.dsp_selected_control = 3;
        select_in_mixer(&mut state);
        assert_eq!(state.session.ui.dsp_selected_control, 10);

        // Right to bass, down to treble; no further than the edges.
        handle_mixer_select(&mut state, 1, 0);
        handle_mixer_select(&mut state, 0, 1);
        assert_eq!(state.session.ui.dsp_selected_control, 13);
        handle_mixer_select(&mut state, 0, 1);
        handle_mixer_select(&mut state, 5, 0);
        assert_eq!(state.session.ui.dsp_selected_control, 18, "echo");
        handle_mixer_select(&mut state, -9, -9);
        assert_eq!(state.session.ui.dsp_selected_control, 10, "volume");

        handle_mixer_select(&mut state, 1, 0);
        let treble = state.treble();
        handle_dsp_adjust_up(&mut state);
        assert!((state.bass() - 1.1).abs() < 1e-5);
        assert_eq!(state.treble(), treble);
        assert!(
            state.session.notification.current.is_none(),
            "the mixer shows it"
        );
        handle_dsp_reset_control(&mut state);
        assert_eq!(state.bass(), 1.0);

        // Reverb, the mixer's own, stays selected.
        handle_mixer_select(&mut state, 1, 0);
        select_in_mixer(&mut state);
        assert_eq!(state.session.ui.dsp_selected_control, 17);
    }

    #[test]
    fn resetting_the_volume_unmutes() {
        let mut state = test_state();
        crate::action::audio_action::handle_toggle_mute(&mut state);
        state.session.ui.dsp_selected_control = 10;
        handle_dsp_reset_control(&mut state);
        assert_eq!(state.volume(), 1.0);
        assert!(!state.is_muted());
    }

    #[test]
    fn a_playlist_deleted_by_command_is_asked_about_first() {
        let mut state = test_state();
        state.library.add_playlist(PlaylistId(1), "Mix".into());

        // Asked under the playlist's own name, however it was typed.
        assert!(handle_submit_command(&mut state, "pl del mix".into()).is_empty());
        assert_eq!(state.session.ui.mode, UIMode::Confirm);
        assert_eq!(
            state.confirm_dialog().unwrap().message,
            "Delete playlist \"Mix\"?"
        );
        assert!(handle_confirm_no(&mut state).is_empty());

        handle_submit_command(&mut state, "pl del Mix".into());
        assert!(matches!(
            handle_confirm_yes(&mut state).as_slice(),
            [AppMsg::Library(LibraryMsg::RequestDeletePlaylist(name))] if name == "Mix"
        ));

        // One that is not there is said so, with nothing to ask.
        assert!(handle_submit_command(&mut state, "pl del Other".into()).is_empty());
        assert_eq!(state.session.ui.mode, UIMode::Normal);
        assert!(state.confirm_dialog().is_none());
    }

    #[test]
    fn test_handle_open_help() {
        let mut state = test_state();
        assert!(!state.session.ui.show_help);

        let effects = handle_open_help(&mut state);
        assert!(state.session.ui.show_help);
        assert!(effects.is_empty());
    }

    #[test]
    fn test_handle_command_mode() {
        let mut state = test_state();
        assert_eq!(state.session.ui.mode, UIMode::Normal);

        let effects = handle_enter_command_mode(&mut state);
        assert_eq!(state.session.ui.mode, UIMode::Command);
        // The output devices are asked for, to complete `:device` with.
        assert!(matches!(
            effects.as_slice(),
            [AppMsg::Audio(AudioMsg::RequestOutputDevices)]
        ));

        let effects = handle_exit_command_mode(&mut state);
        assert_eq!(state.session.ui.mode, UIMode::Normal);
        assert!(effects.is_empty());
    }

    #[test]
    fn test_handle_submit_command_quit() {
        let mut state = test_state();
        state.session.ui.mode = UIMode::Command;

        let effects = handle_submit_command(&mut state, "quit".to_string());

        assert_eq!(
            state.session.ui.mode,
            UIMode::Normal,
            "Should return to normal mode"
        );
        assert_eq!(effects.len(), 1);
        assert!(matches!(effects[0], AppMsg::RequestQuit));
    }

    #[test]
    fn test_handle_submit_command_unknown() {
        let mut state = test_state();
        state.session.ui.mode = UIMode::Command;

        let effects = handle_submit_command(&mut state, "invalidcmd".to_string());

        assert_eq!(state.session.ui.mode, UIMode::Normal);
        assert!(effects.is_empty());
        assert!(matches!(
            state.current_notification().unwrap().kind,
            NotificationKind::Error
        ));
    }

    /// Runs `:input`, then every message it leads to, as the app would.
    fn run(state: &mut AppState, input: &str) -> Vec<AppMsg> {
        let mut pending = handle_submit_command(state, input.to_string());
        let mut seen = Vec::new();
        while let Some(msg) = pending.pop() {
            pending.extend(crate::reducer::reduce(state, msg.clone()));
            seen.push(msg);
        }
        seen
    }

    #[test]
    fn lyrics_zoom_goes_to_the_view_on_screen_unless_one_is_named() {
        let mut state = test_state();
        run(&mut state, "lyrics zoom 2.5");
        assert_eq!(state.lyrics_zoom(), 2.5);
        state.session.ui.focus_mode = FocusMode::LyricsPlayback;
        run(&mut state, "lyrics zoom 4");
        assert_eq!((state.lyrics_zoom(), state.lyrics_zoom_focus()), (2.5, 4.0));
        run(&mut state, "lyrics zoom panel 1");
        assert_eq!(state.lyrics_zoom(), 1.0);
        // The defaults, from the config.
        let fresh = test_state();
        assert_eq!((fresh.lyrics_zoom(), fresh.lyrics_zoom_focus()), (2.0, 3.0));
    }

    #[test]
    fn effects_are_set_within_their_range_and_sent_to_the_audio_thread() {
        let mut state = test_state();
        let msgs = run(&mut state, "fx bass 9");
        assert_eq!(state.session.audio.bass, 5.0);
        assert!(msgs.iter().any(
            |m| matches!(m, AppMsg::Audio(AudioMsg::DispatchSet(Effect::Bass, v)) if *v == 5.0)
        ));
        run(&mut state, "fx bass -1.5");
        assert_eq!(state.session.audio.bass, 3.5);
        run(&mut state, "fx eq 2 +20");
        assert_eq!(state.session.audio.eq_bands[1], 12.0);
        run(&mut state, "fx reset bass");
        assert_eq!(state.session.audio.bass, 1.0);
        run(&mut state, "fx echo 0.5");
        run(&mut state, "vol 50");
        run(&mut state, "fx reset");
        assert_eq!(state.session.audio.echo, 0.0);
        assert_eq!(state.session.audio.eq_bands, [0.0; 10]);
        assert_eq!(state.volume(), 0.5, "resetting the effects kept the volume");
    }

    #[test]
    fn volume_and_speed() {
        let mut state = test_state();
        run(&mut state, "vol 80");
        assert!((state.volume() - 0.8).abs() < 1e-6);
        run(&mut state, "vol +100");
        assert_eq!(state.volume(), 1.5, "held at its maximum");
        run(&mut state, "speed 1.25");
        assert_eq!(state.speed(), 1.25);
    }

    #[test]
    fn repeat_and_shuffle_can_be_set_and_not_only_toggled() {
        let mut state = test_state();
        run(&mut state, "repeat playlist");
        assert_eq!(
            *state.repeat_mode(),
            crate::playback::state::RepeatMode::Playlist
        );
        run(&mut state, "repeat playlist");
        assert_eq!(
            *state.repeat_mode(),
            crate::playback::state::RepeatMode::Playlist
        );
        run(&mut state, "repeat");
        assert_eq!(
            *state.repeat_mode(),
            crate::playback::state::RepeatMode::Off
        );
        run(&mut state, "shuffle on");
        run(&mut state, "shuffle on");
        assert!(state.shuffle_active());
        run(&mut state, "shuffle");
        assert!(!state.shuffle_active());
    }

    #[test]
    fn an_invalid_command_says_why() {
        let mut state = test_state();
        run(&mut state, "fx bass loud");
        let message = &state.session.notification.current.as_ref().unwrap().message;
        assert_eq!(message, "Fx bass needs a number: <0.1-5>");
    }

    #[test]
    fn output_devices_are_listed_chosen_and_reported_when_they_change() {
        let mut state = test_state();
        // The device opened at start is not news.
        crate::reducer::reduce(
            &mut state,
            AppMsg::Audio(AudioMsg::OutputOpened("Built-in Speakers".into())),
        );
        assert!(state.session.notification.current.is_none());
        crate::reducer::reduce(
            &mut state,
            AppMsg::Audio(AudioMsg::OutputDevicesListed(vec![
                "Built-in Speakers".into(),
                "USB Audio DAC".into(),
            ])),
        );
        run(&mut state, "device");
        let message = state.session.notification.current.clone().unwrap().message;
        assert_eq!(message, "Output: Built-in Speakers (1 other device)");

        let msgs = run(&mut state, "device usb");
        assert!(msgs.iter().any(|m| matches!(
            m,
            AppMsg::Audio(AudioMsg::SetOutputDevice(Some(d))) if d == "usb"
        )));
        assert_eq!(state.session.output.wanted.as_deref(), Some("usb"));

        // A replacement — the DAC opened, or the default after it went — is.
        crate::reducer::reduce(
            &mut state,
            AppMsg::Audio(AudioMsg::OutputOpened("USB Audio DAC".into())),
        );
        let message = state.session.notification.current.clone().unwrap().message;
        assert_eq!(message, "Audio output: USB Audio DAC");

        run(&mut state, "device default");
        assert_eq!(state.session.output.wanted, None);
    }

    #[test]
    fn play_and_pause_are_safe_to_repeat() {
        use crate::playback::state::PlaybackStatus;
        let mut state = test_state();
        state.session.playback.current = Some(crate::domain::TrackId(1));
        state.session.playback.status = PlaybackStatus::Playing;

        // Play while playing — a headset's button, a desktop widget — is
        // nothing, where the toggle it used to be paused the music.
        assert!(
            crate::reducer::reduce(&mut state, AppMsg::Playback(PlaybackMsg::RequestPlay))
                .is_empty()
        );
        assert!(state.is_playing());

        crate::reducer::reduce(&mut state, AppMsg::Playback(PlaybackMsg::RequestPause));
        assert!(state.is_paused());
        assert!(
            crate::reducer::reduce(&mut state, AppMsg::Playback(PlaybackMsg::RequestPause))
                .is_empty()
        );
        assert!(state.is_paused());

        crate::reducer::reduce(&mut state, AppMsg::Playback(PlaybackMsg::RequestPlay));
        assert!(state.is_playing());
    }

    #[test]
    fn tab_cycles_through_completions_both_ways() {
        let mut state = test_state();
        let value = |state: &AppState| state.session.ui.command_buffer.value().to_string();

        // "p": play, pause, prev, pl, preset — in the command table's order.
        state.session.ui.command_buffer = tui_input::Input::new("p".to_string());
        handle_autocomplete(&mut state);
        assert_eq!(value(&state), "play");
        assert_eq!(state.session.ui.autocomplete_prefix.as_deref(), Some("p"));
        handle_autocomplete(&mut state);
        assert_eq!(value(&state), "pause");
        handle_autocomplete_reverse(&mut state);
        assert_eq!(value(&state), "play");
        handle_autocomplete_reverse(&mut state);
        assert_eq!(
            value(&state),
            "preset ",
            "backwards from the first wraps to the last"
        );
        handle_autocomplete(&mut state);
        assert_eq!(
            value(&state),
            "play",
            "forwards from the last wraps to the first"
        );

        // Typing starts afresh.
        use tui_input::InputRequest;
        handle_command_input(&mut state, InputRequest::InsertChar('x'));
        assert_eq!(state.session.ui.autocomplete_cycle, 0);
        assert_eq!(state.session.ui.autocomplete_prefix, None);
    }

    #[test]
    fn a_single_completion_is_taken_and_the_next_tab_completes_what_follows() {
        let mut state = test_state();
        let value = |state: &AppState| state.session.ui.command_buffer.value().to_string();
        state.session.ui.command_buffer = tui_input::Input::new("lyr".to_string());
        handle_autocomplete(&mut state);
        assert_eq!(value(&state), "lyrics ");
        assert_eq!(state.session.ui.autocomplete_prefix, None);
        handle_autocomplete(&mut state);
        assert_eq!(value(&state), "lyrics show");
        handle_autocomplete(&mut state);
        assert_eq!(value(&state), "lyrics hide");
    }

    #[test]
    fn test_handle_command_history_integration() {
        let mut state = test_state();
        state.session.ui.command_history = crate::history::CommandHistory::default();

        handle_submit_command(&mut state, "pl create A".into());
        handle_submit_command(&mut state, "pl create B".into());

        assert_eq!(state.session.ui.history_index, None);

        handle_command_history_prev(&mut state);
        assert_eq!(state.session.ui.history_index, Some(1));
        assert_eq!(state.session.ui.command_buffer.value(), "pl create B");

        handle_command_history_prev(&mut state);
        assert_eq!(state.session.ui.history_index, Some(0));
        assert_eq!(state.session.ui.command_buffer.value(), "pl create A");

        handle_command_history_next(&mut state);
        assert_eq!(state.session.ui.history_index, Some(1));
        assert_eq!(state.session.ui.command_buffer.value(), "pl create B");

        handle_command_history_next(&mut state);
        assert_eq!(state.session.ui.history_index, None);
        assert_eq!(state.session.ui.command_buffer.value(), "");
    }

    #[test]
    fn test_handle_dsp_studio_toggle_and_nav() {
        let mut state = test_state();
        assert!(!state.session.ui.show_dsp_studio);

        // The art on the main screen and particles chosen for it.
        state.session.visualizer_mode = crate::state::VisualizerMode::AlbumArt;
        state.session.spectrum_style = crate::state::SpectrumStyle::Particle;
        let msgs = handle_toggle_dsp_studio(&mut state);
        assert!(state.session.ui.show_dsp_studio);
        // The studio draws bars, and the audio side is told so.
        assert!(state.should_draw_spectrum());
        assert_eq!(*state.spectrum_style(), crate::state::SpectrumStyle::Bar);
        assert!(matches!(
            msgs.as_slice(),
            [AppMsg::Playback(PlaybackMsg::DispatchSetVisualizer {
                spectrum_style: Some(crate::state::SpectrumStyle::Bar)
            })]
        ));
        // In it, the style is changed for the studio alone: it was fixed at
        // bars, the change going unseen to the main screen.
        let msgs = crate::action::playback_action::handle_cycle_visualizer_style(&mut state);
        assert_eq!(*state.spectrum_style(), SpectrumStyle::Particle);
        assert!(matches!(
            msgs.as_slice(),
            [AppMsg::Playback(PlaybackMsg::DispatchSetVisualizer {
                spectrum_style: Some(SpectrumStyle::Particle)
            })]
        ));
        crate::reducer::reduce(
            &mut state,
            AppMsg::UI(UIMsg::SubmitCommand("visualizer default".into())),
        );
        assert_eq!(*state.spectrum_style(), SpectrumStyle::Default);
        assert_eq!(state.session.spectrum_style, SpectrumStyle::Particle);

        // Out of it, the main screen is as it was chosen: the art, and
        // particles for when the visualizer is shown. It came back as bars
        // instead of the art.
        handle_toggle_dsp_studio(&mut state);
        assert_eq!(
            state.session.visualizer_mode,
            crate::state::VisualizerMode::AlbumArt
        );
        assert_eq!(*state.spectrum_style(), SpectrumStyle::Particle);
        assert!(!state.should_draw_spectrum());

        // Back in, the studio's own again.
        handle_toggle_dsp_studio(&mut state);
        assert_eq!(*state.spectrum_style(), SpectrumStyle::Default);

        // Default control index is 0
        assert_eq!(state.session.ui.dsp_selected_control, 0);

        // Move down through EQ (0 -> 1 -> ... -> 9 -> 10)
        handle_dsp_select_down(&mut state);
        assert_eq!(state.session.ui.dsp_selected_control, 1);

        state.session.ui.dsp_selected_control = 9;
        handle_dsp_select_down(&mut state);
        assert_eq!(state.session.ui.dsp_selected_control, 10); // grid top (col 0)

        // Move right across grid columns (10 -> 14 -> 17)
        handle_dsp_select_right(&mut state);
        assert_eq!(state.session.ui.dsp_selected_control, 14);
        handle_dsp_select_right(&mut state);
        assert_eq!(state.session.ui.dsp_selected_control, 17);

        // Move left back (17 -> 14)
        handle_dsp_select_left(&mut state);
        assert_eq!(state.session.ui.dsp_selected_control, 14);

        // Move up from grid top (14 -> 9)
        handle_dsp_select_up(&mut state);
        assert_eq!(state.session.ui.dsp_selected_control, 9);
    }

    #[test]
    fn the_help_scrolls_within_its_length_and_opens_at_the_top() {
        let mut state = test_state();
        handle_open_help(&mut state);
        handle_scroll_help(&mut state, 5, 30);
        assert_eq!(state.session.ui.help_scroll, 5);
        handle_scroll_help(&mut state, i32::MAX, 30);
        assert_eq!(state.session.ui.help_scroll, 30, "no further than its end");
        handle_scroll_help(&mut state, -1, 30);
        assert_eq!(state.session.ui.help_scroll, 29, "and back at once");
        handle_scroll_help(&mut state, i32::MIN, 30);
        assert_eq!(state.session.ui.help_scroll, 0);
        handle_scroll_help(&mut state, 9, 30);
        handle_open_help(&mut state);
        assert_eq!(state.session.ui.help_scroll, 0);
    }

    #[test]
    fn a_theme_is_switched_to_by_name_and_one_that_is_not_there_is_said_so() {
        use crate::{message::ui::UIMsg, reducer::reduce};
        let mut state = crate::AppState::new(
            crate::library::snapshot::Library::new(
                vec![],
                vec![],
                std::collections::HashMap::new(),
            ),
            &crate::config::AppConfig::default(),
        );
        let before = state.theme().generation;
        reduce(
            &mut state,
            AppMsg::UI(UIMsg::SubmitCommand("theme tokyo_night".into())),
        );
        assert_eq!(state.theme().name, "tokyo_night");
        assert_eq!(state.theme().generation, before + 1, "to be drawn again");
        assert_eq!(
            state.session.notification.current.as_ref().unwrap().message,
            "Theme: tokyo_night"
        );

        reduce(
            &mut state,
            AppMsg::UI(UIMsg::SubmitCommand("theme no_such_theme_at_all".into())),
        );
        assert_eq!(state.theme().name, "tokyo_night", "kept as it was");
        let said = state.session.notification.current.as_ref().unwrap();
        assert_eq!(said.kind, NotificationKind::Error);
        assert!(
            said.message
                .starts_with("No theme called `no_such_theme_at_all`"),
            "{}",
            said.message
        );

        // With no name, which it is and which there are.
        reduce(&mut state, AppMsg::UI(UIMsg::SubmitCommand("theme".into())));
        let said = &state.session.notification.current.as_ref().unwrap().message;
        assert!(
            said.starts_with("Theme: tokyo_night. Tab after :theme lists all "),
            "{said}"
        );
    }
}
