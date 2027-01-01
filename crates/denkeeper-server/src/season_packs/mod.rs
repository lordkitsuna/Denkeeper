//! Moving a season onto its season pack (D257): when a season lacks an
//! episode the tracker only has in its season pack, the pack replaces the
//! season's files and the single downloads go once they have seeded.

pub mod fill_settings;
pub mod replacement;
pub mod seed_status;
