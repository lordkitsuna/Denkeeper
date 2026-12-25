//! Music > Library Import (D198, step 23; D196 before it): the albums
//! already in a music root folder, found as they are on disk, identified
//! as MusicBrainz releases or kept as local albums, and added once the
//! user has reviewed them. The walk and its groups, what folder names
//! say, which release a group is, and the background commands that
//! identify the groups and add the confirmed albums.

pub mod add_job;
pub mod album_cover;
pub mod album_identity;
pub mod folder_files;
pub mod folder_names;
pub mod folder_walk;
pub mod identify_job;
pub mod local_album;
