//! The movie library (D98, D99): movies, their tags and alternative titles.

mod movie;

pub use movie::{
    MovieMetadata, MovieRow, NewMovie, alternative_titles, delete_movie, insert_movie, movie,
    movie_by_tmdb_id, movies, set_movie_status, update_movie_metadata,
};
