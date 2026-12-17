//! The movie library (D98, D99, D100): movies, their tags and alternative
//! titles, movie quality definitions and profiles.

mod movie;
mod movie_quality;

pub use movie::{
    MovieMetadata, MovieRow, MovieSettings, NewMovie, alternative_titles, delete_movie,
    insert_movie, movie, movie_by_slug, movie_by_tmdb_id, movies, set_movie_status,
    update_movie_metadata, update_movie_settings,
};
pub use movie_quality::{
    DeleteMovieProfileError, MovieQualityDefinitionInput, MovieQualityDefinitionRow,
    MovieQualityProfileInput, MovieQualityProfileRow, delete_movie_quality_profile,
    insert_movie_quality_profile, movie_quality_definitions, movie_quality_profiles,
    update_movie_quality_definitions, update_movie_quality_profile,
};
