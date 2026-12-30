//! Rebuilds the crate when a migration is added (G5): `sqlx::migrate!`
//! embeds the folder at compile time and cargo doesn't watch it, so a
//! build after `git pull` kept the old migrations. sqlx's own advice.

fn main() {
    println!("cargo:rerun-if-changed=migrations");
}
