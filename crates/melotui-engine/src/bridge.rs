//! Message translation between AppMsg (core domain) and IpcCommand/IpcEvent (worker protocol).
//!
//! These functions are pure translations — no state mutations, no side effects.
//! The `appmsg_to_ipc` function takes a `&Path` for the library root instead of
//! `&AppState`, keeping this layer decoupled from UI state.

use std::path::PathBuf;

use melotui_bus::{
    command::{AudioCommand, CoverCommand, DatabaseCommand, DownloadCommand, IpcCommand},
    event::IpcEvent,
};
use melotui_core::{
    AppMsg,
    message::{
        audio::AudioMsg, cover::CoverMsg, database::DatabaseMsg, download::DownloadMsg,
        library::LibraryMsg, playback::PlaybackMsg, ui::UIMsg,
    },
    state::NotificationKind,
};

/// Translate an AppMsg into an IpcCommand to dispatch to a worker.
///
/// Returns `None` if the message doesn't map to any worker command.
/// `library_roots` is needed for `RequestScanLibrary` — the caller passes
/// `&state.library.roots` without leaking `&AppState` into this layer.
pub fn appmsg_to_ipc(msg: &AppMsg, library_roots: &[PathBuf]) -> Option<IpcCommand> {
    match msg {
        // --- Cover ---
        AppMsg::Cover(CoverMsg::RequestLoad { id, path, context }) => {
            Some(IpcCommand::Cover(CoverCommand::Load {
                id: *id,
                path: path.clone(),
                context: *context,
            }))
        }

        // --- Download ---
        AppMsg::Download(download_msg) => match download_msg {
            DownloadMsg::DispatchDownload {
                query,
                download_path,
                cookies_from_browser,
            } => Some(IpcCommand::Download(DownloadCommand::Request {
                query: query.clone(),
                download_path: download_path.clone(),
                cookies_from_browser: cookies_from_browser.clone(),
            })),
            DownloadMsg::RequestCancelDownload => {
                Some(IpcCommand::Download(DownloadCommand::Cancel))
            }
            DownloadMsg::RequestFetchLyrics {
                track_name,
                artist_name,
                album_name,
                duration_secs,
                title_alone,
                save_path,
                provider,
                provider_id,
            } => Some(IpcCommand::Download(DownloadCommand::FetchLyrics {
                track_name: track_name.clone(),
                artist_name: artist_name.clone(),
                album_name: album_name.clone(),
                duration_secs: *duration_secs,
                title_alone: *title_alone,
                save_path: save_path.clone(),
                provider: provider.clone(),
                provider_id: provider_id.clone(),
            })),
            DownloadMsg::RequestSearchLyrics { query } => {
                Some(IpcCommand::Download(DownloadCommand::SearchLyrics {
                    query: query.clone(),
                }))
            }
            DownloadMsg::DispatchSearchDownloads {
                id,
                query,
                cookies_from_browser,
            } => Some(IpcCommand::Download(DownloadCommand::Search {
                id: *id,
                query: query.clone(),
                cookies_from_browser: cookies_from_browser.clone(),
            })),
            DownloadMsg::CancelSearchDownloads => {
                Some(IpcCommand::Download(DownloadCommand::CancelSearch))
            }
            _ => None,
        },

        // --- Audio ---
        AppMsg::Playback(playback_msg) => match playback_msg {
            PlaybackMsg::DispatchPlay { path } => {
                Some(IpcCommand::Audio(AudioCommand::Play { path: path.clone() }))
            }
            PlaybackMsg::DispatchPreload { path } => {
                Some(IpcCommand::Audio(AudioCommand::Preload {
                    path: path.clone(),
                }))
            }
            PlaybackMsg::DispatchPause => Some(IpcCommand::Audio(AudioCommand::Pause)),
            PlaybackMsg::DispatchResume => Some(IpcCommand::Audio(AudioCommand::Resume)),
            PlaybackMsg::DispatchStop => Some(IpcCommand::Audio(AudioCommand::Stop)),
            PlaybackMsg::DispatchSeek { position_ms, epoch } => {
                Some(IpcCommand::Audio(AudioCommand::Seek {
                    position_ms: *position_ms,
                    epoch: *epoch,
                }))
            }
            PlaybackMsg::DispatchSetVisualizer { spectrum_style } => {
                Some(IpcCommand::Audio(AudioCommand::SetVisualizer {
                    spectrum_style: spectrum_style.clone(),
                }))
            }
            _ => None,
        },

        // --- Audio Controls ---
        AppMsg::Audio(audio_msg) => match audio_msg {
            AudioMsg::DispatchSetVolume(v) => Some(IpcCommand::Audio(AudioCommand::SetVolume(*v))),
            AudioMsg::DispatchSetSpeed(v) => Some(IpcCommand::Audio(AudioCommand::SetSpeed(*v))),
            AudioMsg::DispatchSet(effect, v) => {
                Some(IpcCommand::Audio(AudioCommand::SetEffect(*effect, *v)))
            }
            AudioMsg::DispatchSetEqBand { band, gain } => {
                Some(IpcCommand::Audio(AudioCommand::SetEqBand {
                    band: *band,
                    gain: *gain,
                }))
            }
            AudioMsg::SetOutputDevice(device) => Some(IpcCommand::Audio(
                AudioCommand::SetOutputDevice(device.clone()),
            )),
            AudioMsg::RequestOutputDevices => {
                Some(IpcCommand::Audio(AudioCommand::ListOutputDevices))
            }
            _ => None,
        },

        // --- Database Controls ---
        AppMsg::Library(LibraryMsg::RequestScanLibrary | LibraryMsg::RequestBackgroundScan) => {
            Some(IpcCommand::Database(DatabaseCommand::ScanLibrary {
                roots: library_roots.to_vec(),
            }))
        }
        AppMsg::Database(DatabaseMsg::DispatchLoadLibrary) => {
            Some(IpcCommand::Database(DatabaseCommand::LoadLibrary {
                roots: library_roots.to_vec(),
            }))
        }
        AppMsg::Database(DatabaseMsg::DispatchSetFavorite { id, favorite }) => {
            Some(IpcCommand::Database(DatabaseCommand::SetFavorite {
                track_id: id.0 as i64,
                favorite: *favorite,
            }))
        }
        AppMsg::Database(DatabaseMsg::DispatchCreatePlaylist(name)) => {
            Some(IpcCommand::Database(DatabaseCommand::CreatePlaylist {
                name: name.clone(),
            }))
        }
        AppMsg::Database(DatabaseMsg::DispatchDeletePlaylist(pid)) => {
            Some(IpcCommand::Database(DatabaseCommand::DeletePlaylist {
                playlist_id: pid.0 as i64,
            }))
        }
        AppMsg::Database(DatabaseMsg::DispatchAddToPlaylist {
            playlist_id,
            track_id,
        }) => Some(IpcCommand::Database(DatabaseCommand::AddTrackToPlaylist {
            playlist_id: playlist_id.0 as i64,
            track_id: track_id.0 as i64,
        })),
        AppMsg::Database(DatabaseMsg::DispatchRemoveFromPlaylist {
            playlist_id,
            track_id,
        }) => Some(IpcCommand::Database(
            DatabaseCommand::RemoveTrackFromPlaylist {
                playlist_id: playlist_id.0 as i64,
                track_id: track_id.0 as i64,
            },
        )),
        AppMsg::Database(DatabaseMsg::DispatchIncrementPlayCount(track_id)) => {
            Some(IpcCommand::Database(DatabaseCommand::IncrementPlayCount {
                track_id: track_id.0 as i64,
            }))
        }

        _ => None,
    }
}

/// Translate an IpcEvent from a worker into an AppMsg for the reducer.
pub fn ipc_to_appmsg(evt: IpcEvent) -> AppMsg {
    match evt {
        IpcEvent::CoverLoaded {
            id,
            cover,
            context,
            cache_path,
        } => AppMsg::Cover(CoverMsg::Loaded {
            id,
            cover,
            context,
            cache_path,
        }),
        IpcEvent::DownloadProgress { percent } => {
            AppMsg::Download(DownloadMsg::DownloadProgress { percent })
        }
        IpcEvent::DownloadItemFinished => AppMsg::Library(LibraryMsg::RequestScanLibrary),
        IpcEvent::DownloadFinished => AppMsg::Download(DownloadMsg::DownloadFinished),
        IpcEvent::DownloadFailed { error } => {
            AppMsg::Download(DownloadMsg::DownloadFailed { error })
        }
        IpcEvent::LyricsFetched { save_path } => {
            AppMsg::Download(DownloadMsg::LyricsFetched { save_path })
        }
        IpcEvent::LyricsFetchFailed { save_path, error } => {
            AppMsg::Download(DownloadMsg::LyricsFetchFailed { save_path, error })
        }
        IpcEvent::DownloadSearchResult { id, candidate } => {
            AppMsg::Download(DownloadMsg::DownloadSearchResult { id, candidate })
        }
        IpcEvent::DownloadSearchFinished { id, error } => {
            AppMsg::Download(DownloadMsg::DownloadSearchFinished { id, error })
        }
        IpcEvent::LyricsSearchResults {
            lrclib_results,
            ovh_results,
        } => AppMsg::Download(DownloadMsg::LyricsSearchResults {
            lrclib_results,
            ovh_results,
        }),
        IpcEvent::PlaybackStarted { path } => AppMsg::Playback(PlaybackMsg::AudioStarted { path }),
        IpcEvent::PlaybackProgress { position_ms, epoch } => {
            AppMsg::Playback(PlaybackMsg::AudioProgress { position_ms, epoch })
        }
        IpcEvent::PlaybackFinished => AppMsg::Playback(PlaybackMsg::AudioFinished),
        IpcEvent::PlaybackAdvanced { path } => {
            AppMsg::Playback(PlaybackMsg::AudioAdvanced { path })
        }
        IpcEvent::PlaybackFailed { path, error } => {
            AppMsg::Playback(PlaybackMsg::AudioError { path, error })
        }
        IpcEvent::PlaybackPaused => AppMsg::Playback(PlaybackMsg::AudioPaused),
        IpcEvent::PlaybackResumed => AppMsg::Playback(PlaybackMsg::AudioResumed),
        IpcEvent::FavoriteToggled {
            track_id,
            is_favorite,
        } => {
            tracing::info!("Favorite toggled for track {:?}: {}", track_id, is_favorite);
            AppMsg::Noop
        }
        // playlist events - state updated optimistically
        IpcEvent::PlaylistCreated { id, name } => {
            tracing::info!("Playlist created: {:?} '{}'", id, name);
            AppMsg::Library(LibraryMsg::PlaylistCreated { id, name })
        }
        IpcEvent::PlaylistDeleted { id } => {
            tracing::info!("Playlist deleted: {:?}", id);
            AppMsg::Noop
        }
        IpcEvent::PlaylistTrackAdded {
            playlist_id,
            track_id,
        } => {
            tracing::info!("Track {:?} added to playlist {:?}", track_id, playlist_id);
            AppMsg::Noop
        }
        IpcEvent::PlaylistTrackRemoved {
            playlist_id,
            track_id,
        } => {
            tracing::info!(
                "Track {:?} removed from playlist {:?}",
                track_id,
                playlist_id
            );
            AppMsg::Noop
        }
        IpcEvent::ScanProgress {
            scanned,
            skipped,
            total,
        } => AppMsg::Library(LibraryMsg::UpdateScanProgress {
            scanned,
            skipped,
            total,
        }),
        // A worker that failed says so, rather than the failure only reaching
        // the log.
        IpcEvent::AudioOutputOpened { name } => AppMsg::Audio(AudioMsg::OutputOpened(name)),
        IpcEvent::AudioOutputKind(kind) => AppMsg::Audio(AudioMsg::OutputKindChanged(kind)),
        IpcEvent::OutputDevices { names } => AppMsg::Audio(AudioMsg::OutputDevicesListed(names)),
        IpcEvent::Error { message } => AppMsg::UI(UIMsg::Notify {
            kind: NotificationKind::Error,
            message,
        }),
        // The library, as the database sends it. The session saved at the
        // last quit is the frontend's to read and add to the first of these.
        IpcEvent::LibraryLoaded { snapshot } => AppMsg::Library(LibraryMsg::Loaded {
            snapshot,
            session: None,
        }),
        IpcEvent::LibraryGrew { snapshot } => AppMsg::Library(LibraryMsg::Grew(snapshot)),
        IpcEvent::LibraryRescanned { changed } => {
            AppMsg::Library(LibraryMsg::Rescanned { changed })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use melotui_core::domain::TrackId;
    use std::path::PathBuf;

    #[test]
    fn a_workers_error_reaches_the_screen() {
        let msg = ipc_to_appmsg(IpcEvent::Error {
            message: "No audio output available".into(),
        });
        match msg {
            AppMsg::UI(UIMsg::Notify { kind, message }) => {
                assert_eq!(kind, NotificationKind::Error);
                assert_eq!(message, "No audio output available");
            }
            other => panic!("dropped: {other:?}"),
        }
    }

    #[test]
    fn a_file_that_could_not_be_played_reaches_playback_not_only_the_screen() {
        let msg = ipc_to_appmsg(IpcEvent::PlaybackFailed {
            path: "/music/broken.mp3".into(),
            error: "Cannot play broken.mp3: bad header".into(),
        });
        assert!(
            matches!(&msg, AppMsg::Playback(PlaybackMsg::AudioError { path, .. }) if path == "/music/broken.mp3"),
            "{msg:?}"
        );
    }

    #[test]
    fn making_a_track_ready_and_its_carrying_on_cross_the_bridge() {
        let msg = AppMsg::Playback(PlaybackMsg::DispatchPreload {
            path: Some(PathBuf::from("/music/next.flac")),
        });
        assert!(matches!(
            appmsg_to_ipc(&msg, &[]),
            Some(IpcCommand::Audio(AudioCommand::Preload { path: Some(path) })) if path.ends_with("next.flac")
        ));
        let msg = ipc_to_appmsg(IpcEvent::PlaybackAdvanced {
            path: "/music/next.flac".into(),
        });
        assert!(matches!(
            msg,
            AppMsg::Playback(PlaybackMsg::AudioAdvanced { path }) if path == "/music/next.flac"
        ));
    }

    #[test]
    fn test_ipc_to_appmsg_translation() {
        // Test playback progress translation
        let evt = IpcEvent::PlaybackProgress {
            position_ms: 1000,
            epoch: 1,
        };
        let msg = ipc_to_appmsg(evt);
        match msg {
            AppMsg::Playback(PlaybackMsg::AudioProgress { position_ms, epoch }) => {
                assert_eq!(position_ms, 1000);
                assert_eq!(epoch, 1);
            }
            _ => panic!("Expected AudioProgress msg"),
        }

        // Test download progress
        let evt = IpcEvent::DownloadProgress { percent: 45 };
        let msg = ipc_to_appmsg(evt);
        match msg {
            AppMsg::Download(DownloadMsg::DownloadProgress { percent }) => {
                assert_eq!(percent, 45);
            }
            _ => panic!("Expected DownloadProgress msg"),
        }
    }

    #[test]
    fn test_appmsg_to_ipc_translation() {
        let roots = vec![PathBuf::from("/music")];

        // Test UI Playback Stop command
        let msg = AppMsg::Playback(PlaybackMsg::DispatchStop);
        let cmd = appmsg_to_ipc(&msg, &roots).unwrap();
        match cmd {
            IpcCommand::Audio(AudioCommand::Stop) => {}
            _ => panic!("Expected Audio Stop command"),
        }

        // Test Database set favorite command
        let msg = AppMsg::Database(
            melotui_core::message::database::DatabaseMsg::DispatchSetFavorite {
                id: TrackId(42),
                favorite: true,
            },
        );
        let cmd = appmsg_to_ipc(&msg, &roots).unwrap();
        match cmd {
            IpcCommand::Database(DatabaseCommand::SetFavorite { track_id, favorite }) => {
                assert_eq!((track_id, favorite), (42, true));
            }
            _ => panic!("Expected Database SetFavorite command"),
        }

        // Test FetchLyrics command translation
        let msg = AppMsg::Download(DownloadMsg::RequestFetchLyrics {
            track_name: "Test Title".to_string(),
            artist_name: "Test Artist".to_string(),
            album_name: Some("Test Album".to_string()),
            duration_secs: Some(200),
            title_alone: true,
            save_path: std::path::PathBuf::from("/path/to/lyrics.lrc"),
            provider: None,
            provider_id: None,
        });
        let cmd = appmsg_to_ipc(&msg, &roots).unwrap();
        match cmd {
            IpcCommand::Download(melotui_bus::command::DownloadCommand::FetchLyrics {
                track_name,
                artist_name,
                album_name,
                duration_secs,
                title_alone,
                save_path,
                provider: _,
                provider_id: _,
            }) => {
                assert_eq!(album_name.as_deref(), Some("Test Album"));
                assert_eq!(duration_secs, Some(200));
                assert!(title_alone);
                assert_eq!(track_name, "Test Title");
                assert_eq!(artist_name, "Test Artist");
                assert_eq!(save_path, std::path::PathBuf::from("/path/to/lyrics.lrc"));
            }
            _ => panic!("Expected FetchLyrics command"),
        }
    }

    #[test]
    fn every_effect_set_reaches_the_audio_thread_as_itself() {
        use melotui_core::state::audio::Effect;
        for effect in Effect::ALL {
            let msg = AppMsg::Audio(AudioMsg::DispatchSet(effect, 0.5));
            match appmsg_to_ipc(&msg, &[]) {
                Some(IpcCommand::Audio(AudioCommand::SetEffect(sent, value))) => {
                    assert_eq!((sent, value), (effect, 0.5));
                }
                other => panic!("{effect:?} was sent as {other:?}"),
            }
        }
    }

    #[test]
    fn test_scan_library_uses_provided_roots() {
        let roots = vec![PathBuf::from("/my/music/library")];
        let msg = AppMsg::Library(LibraryMsg::RequestScanLibrary);
        let cmd = appmsg_to_ipc(&msg, &roots).unwrap();
        match cmd {
            IpcCommand::Database(DatabaseCommand::ScanLibrary { roots: scan_roots }) => {
                assert_eq!(scan_roots, vec![PathBuf::from("/my/music/library")]);
            }
            _ => panic!("Expected Database ScanLibrary command"),
        }
    }
}
