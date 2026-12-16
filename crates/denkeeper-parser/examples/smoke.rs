//! Prints what the parser reads from each argument (a debugging aid).
fn main() {
    for title in std::env::args().skip(1) {
        match denkeeper_parser::title_parser::parse_title(&title) {
            Some(parsed) => println!(
                "{title}\n  -> {parsed}\n     seasons {:?} episodes {:?} absolute {:?} full {} part {} group {:?} langs {:?} hash {:?} tokens {:?}",
                parsed.season_numbers,
                parsed.episode_numbers,
                parsed.absolute_episode_numbers,
                parsed.full_season,
                parsed.season_part,
                parsed.release_group,
                parsed.languages.iter().map(|l| l.name).collect::<Vec<_>>(),
                parsed.release_hash,
                parsed.release_tokens
            ),
            None => println!("{title}\n  -> (no parse)"),
        }
    }
}
