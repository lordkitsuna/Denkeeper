//! Lidarr's music search and feed URLs (D177), with the cases of its
//! `NewznabRequestGeneratorFixture` and `AlbumSearchDefinitionFixture`.

use denkeeper_indexers::{
    AlbumQuery, Capabilities, Flavor, MusicSearchCriteria, NewznabSettings, RequestChain,
    music_query_title, music_recent_requests, music_search_requests, parse_capabilities,
};
use denkeeper_profiles::Library;
use serde_json::json;

fn settings(categories: &[i32]) -> NewznabSettings {
    let stored = json!({
        "baseUrl": "http://127.0.0.1:1234/",
        "categories": categories,
        "apiKey": "abcd",
    });
    NewznabSettings::from_stored_for(
        Flavor::Newznab,
        Library::Music,
        stored.as_object().expect("an object"),
    )
    .expect("settings")
}

fn album(artist: &str, title: &str, year: i32) -> MusicSearchCriteria {
    MusicSearchCriteria {
        aliases: Vec::new(),
        artist_name: artist.to_owned(),
        album: Some(AlbumQuery {
            title: title.to_owned(),
            disambiguation: String::new(),
            year,
        }),
    }
}

fn audio(params: &[&str]) -> Capabilities {
    Capabilities {
        audio_search_parameters: Some(params.iter().map(|param| (*param).to_owned()).collect()),
        ..Capabilities::default()
    }
}

fn first_urls(chain: &RequestChain) -> Vec<String> {
    chain
        .tiers
        .iter()
        .filter_map(|tier| tier.first())
        .map(|request| request.urls()[0].clone())
        .collect()
}

// AlbumSearchDefinitionFixture.

#[test]
fn artist_queries_replace_special_characters() {
    for (artist, expected) in [("Mötley Crüe", "Motley+Crue"), ("방탄소년단", "방탄소년단")]
    {
        let criteria = MusicSearchCriteria {
            aliases: Vec::new(),
            artist_name: artist.to_owned(),
            album: None,
        };
        assert_eq!(criteria.clean_artist_query(), expected, "{artist}");
    }
}

#[test]
fn album_queries_replace_special_characters() {
    for (title, expected) in [
        ("…and Justice for All", "and+Justice+for+All"),
        ("American III: Solitary Man", "American+III+Solitary+Man"),
        ("Sad Clowns & Hillbillies", "Sad+Clowns+Hillbillies"),
        ("¿Quién sabe?", "Quien+sabe"),
        ("Seal the Deal & Let’s Boogie", "Seal+the+Deal+Let's+Boogie"),
        ("Section.80", "Section+80"),
        ("Anthology: Hey Ho, Let’s Go!", "Anthology+Hey+Ho+Let's+Go"),
        (
            "Vankelsteg - Mot Okända Hembygder",
            "Vankelsteg+Mot+Okanda+Hembygder",
        ),
        (
            "The Beach Boys - The Beach Boys' Christmas Album",
            "Beach+Boys+The+Beach+Boys'+Christmas+Album",
        ),
        ("+", "+"),
    ] {
        let criteria = album("Artist", title, 0);
        assert_eq!(
            criteria.clean_album_query().as_deref(),
            Some(expected),
            "{title}"
        );
    }
}

#[test]
fn various_artists_are_searched_as_va() {
    assert_eq!(music_query_title("Various Artists"), "VA");
    let criteria = MusicSearchCriteria {
        aliases: Vec::new(),
        artist_name: "Alien Ant Farm".to_owned(),
        album: Some(AlbumQuery {
            title: "ANThology".to_owned(),
            disambiguation: "deluxe".to_owned(),
            year: 2001,
        }),
    };
    assert_eq!(criteria.album_query().as_deref(), Some("ANThology+deluxe"));
}

// NewznabRequestGeneratorFixture.

#[test]
fn the_feed_uses_all_categories() {
    let chain = music_recent_requests(&settings(&[1, 2]), &Capabilities::default(), 100);
    assert_eq!(chain.tiers.len(), 1);
    assert_eq!(
        first_urls(&chain),
        ["http://127.0.0.1:1234/api?t=music&cat=1,2&extended=1&apikey=abcd&offset=0&limit=100"]
    );
    let plain = Capabilities {
        audio_search_parameters: None,
        ..Capabilities::default()
    };
    assert!(
        first_urls(&music_recent_requests(&settings(&[1, 2]), &plain, 100))[0]
            .contains("?t=search&"),
        "an indexer without audio search reads the feed through a plain search"
    );
}

#[test]
fn albums_are_searched_by_artist_and_album_when_supported() {
    let chain = music_search_requests(
        &settings(&[1, 2]),
        &audio(&["q", "artist", "album"]),
        100,
        &album("Alien Ant Farm", "TruANT", 0),
    );
    assert_eq!(chain.tiers[0].len(), 1);
    assert_eq!(
        first_urls(&chain),
        [
            "http://127.0.0.1:1234/api?t=music&cat=1,2&extended=1&apikey=abcd&offset=0&limit=100&q=&artist=Alien%20Ant%20Farm&album=TruANT",
            "http://127.0.0.1:1234/api?t=search&cat=1,2&extended=1&apikey=abcd&offset=0&limit=100&q=Alien%20Ant%20Farm%20TruANT",
        ]
    );
}

#[test]
fn self_titled_albums_add_the_year() {
    let urls = first_urls(&music_search_requests(
        &settings(&[3000]),
        &audio(&["q", "artist", "album"]),
        100,
        &album("Weezer", "Weezer", 1994),
    ));
    assert!(
        urls[0].ends_with("&q=&artist=Weezer&album=Weezer&year=1994"),
        "{}",
        urls[0]
    );
    assert!(
        urls[1].ends_with("&q=Weezer%20Weezer%201994"),
        "{}",
        urls[1]
    );
}

#[test]
fn artists_are_searched_by_name_and_without_audio_search_by_text() {
    let artist = MusicSearchCriteria {
        aliases: Vec::new(),
        artist_name: "The Beatles".to_owned(),
        album: None,
    };
    let urls = first_urls(&music_search_requests(
        &settings(&[3000]),
        &Capabilities::default(),
        100,
        &artist,
    ));
    assert!(urls[0].ends_with("&q=&artist=Beatles"), "{}", urls[0]);
    assert!(urls[1].ends_with("&q=Beatles"), "{}", urls[1]);
    let without = audio(&["q", "artist"]);
    let urls = first_urls(&music_search_requests(
        &settings(&[3000]),
        &without,
        100,
        &album("The Beatles", "Abbey Road", 1969),
    ));
    assert_eq!(urls.len(), 1);
    assert!(
        urls[0].ends_with("&q=Beatles%20Abbey%20Road"),
        "{}",
        urls[0]
    );
}

#[test]
fn raw_engines_get_the_names_as_they_are() {
    let mut capabilities = audio(&["q", "artist", "album"]);
    capabilities.audio_text_search_engine = "raw".to_owned();
    let urls = first_urls(&music_search_requests(
        &settings(&[3000]),
        &capabilities,
        100,
        &album("The Beatles", "Let It Be", 1970),
    ));
    assert!(
        urls[0].ends_with("&artist=The%20Beatles&album=Let%20It%20Be"),
        "{}",
        urls[0]
    );
    assert!(
        urls[1].ends_with("&q=Beatles%20Let%20It%20Be"),
        "{}",
        urls[1]
    );
}

#[test]
fn caps_say_whether_audio_search_is_there() {
    let caps = parse_capabilities(
        r#"<caps><searching><search available="yes" supportedParams="q"/><audio-search available="yes" supportedParams="q,artist,album,label" searchEngine="raw"/></searching></caps>"#,
    )
    .expect("caps");
    assert_eq!(
        caps.audio_search_parameters.as_deref(),
        Some(&["q", "artist", "album", "label"].map(str::to_owned)[..])
    );
    assert_eq!(caps.audio_text_search_engine, "raw");
    let none = parse_capabilities(
        r#"<caps><searching><search available="yes"/><audio-search available="no"/></searching></caps>"#,
    )
    .expect("caps");
    assert_eq!(none.audio_search_parameters, None);
}

/// The artist's other names, tried in a last tier when the name found
/// nothing (D191): three at most, none that reads as the name or an
/// earlier alias.
#[test]
fn aliases_are_a_last_tier() {
    let mut criteria = album("Possible Band", "First Light", 2020);
    criteria.aliases = vec![
        "possible band".to_owned(),
        "Posible Banda".to_owned(),
        "POSIBLE BANDA".to_owned(),
        "Band, Possible".to_owned(),
        "PB".to_owned(),
        "Fourth".to_owned(),
    ];
    let chain = music_search_requests(&settings(&[3000]), &Capabilities::default(), 100, &criteria);
    assert_eq!(chain.tiers.len(), 3);
    let aliases: Vec<String> = chain.tiers[2]
        .iter()
        .map(|request| request.urls()[0].clone())
        .collect();
    assert_eq!(aliases.len(), 3, "{aliases:?}");
    assert!(
        aliases[0].ends_with("&q=Posible%20Banda%20First%20Light"),
        "{}",
        aliases[0]
    );
    assert!(aliases[1].contains("&q=Band%20Possible"), "{}", aliases[1]);
    assert!(
        aliases[2].ends_with("&q=PB%20First%20Light"),
        "{}",
        aliases[2]
    );
    criteria.aliases.clear();
    let chain = music_search_requests(&settings(&[3000]), &Capabilities::default(), 100, &criteria);
    assert_eq!(chain.tiers.len(), 2, "no empty tier without aliases");
}
