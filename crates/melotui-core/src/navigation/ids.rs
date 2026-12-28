use crate::domain::ids::{PlaylistId, TrackId};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

// UI concepts
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CategoryId {
    Folders,
    Artists,
    Albums,
    Genres,
    Years,
    Playlists,
    Favorites,
    RecentlyPlayed,
    MostPlayed,
}

// Universal node selector for the sidebar tree

#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum SidebarNodeId {
    #[default]
    Root,

    // Virtual nodes
    Category(CategoryId),
    Folder(PathBuf),

    // Data nodes
    Playlist(PlaylistId),
    Track {
        id: TrackId,
        parent: Box<SidebarNodeId>,
    },

    // Metadata groupings
    Artist(String),
    Album(String),
    Genre(String),
    Year(u32),
}

impl SidebarNodeId {
    /// Resolves the parent of this node for tree traversal.
    pub fn parent(&self, library_roots: &[PathBuf]) -> Option<Self> {
        match self {
            SidebarNodeId::Root => None,

            // Categories are root children
            SidebarNodeId::Category(_) => Some(SidebarNodeId::Root),

            // Playlists -> playlist category
            SidebarNodeId::Playlist(_) => Some(SidebarNodeId::Category(CategoryId::Playlists)),

            // Tracks -> explicit parent (playlist or folder)
            SidebarNodeId::Track { parent, .. } => Some(*parent.clone()),

            // Music folders -> folder category; those in them -> the folder
            // above, which may be the music folder: it has a row of its own.
            SidebarNodeId::Folder(path) => {
                if library_roots.contains(path) {
                    return Some(SidebarNodeId::Category(CategoryId::Folders));
                }
                let above = path.parent()?;
                library_roots
                    .iter()
                    .any(|root| above.starts_with(root))
                    .then(|| SidebarNodeId::Folder(above.to_path_buf()))
            }

            // Metadata Groupings -> Respective Categories
            SidebarNodeId::Artist(_) => Some(SidebarNodeId::Category(CategoryId::Artists)),
            SidebarNodeId::Album(_) => Some(SidebarNodeId::Category(CategoryId::Albums)),
            SidebarNodeId::Genre(_) => Some(SidebarNodeId::Category(CategoryId::Genres)),
            SidebarNodeId::Year(_) => Some(SidebarNodeId::Category(CategoryId::Years)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_is_in_the_one_above_it_up_to_the_music_folder() {
        let roots = ["/home/me/Music".into(), "/home/me/Music-II".into()];
        let folder = |path: &str| SidebarNodeId::Folder(path.into());
        let mut node = SidebarNodeId::Track {
            id: TrackId(1),
            parent: Box::new(folder("/home/me/Music-II/Pop/Live")),
        };
        let mut above = vec![];
        while let Some(parent) = node.parent(&roots) {
            above.push(parent.clone());
            node = parent;
        }
        assert_eq!(
            above,
            [
                folder("/home/me/Music-II/Pop/Live"),
                folder("/home/me/Music-II/Pop"),
                folder("/home/me/Music-II"),
                SidebarNodeId::Category(CategoryId::Folders),
                SidebarNodeId::Root,
            ]
        );
        // One in no music folder is nowhere in the tree.
        assert_eq!(folder("/home/me/Other/Pop").parent(&roots), None);
    }
}
