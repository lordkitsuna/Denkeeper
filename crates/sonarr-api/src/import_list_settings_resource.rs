//! [`ImportListSettingsResource`]: upstream's v5 import list settings, the
//! clean library level and its tag (D47).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ImportListSettingsResource {
    pub id: i32,
    /// Upstream's `ListSyncLevelType`: `disabled`, `logOnly`,
    /// `keepAndUnmonitor` or `keepAndTag`. Kept as text; the route checks it.
    pub list_sync_level: String,
    /// 0 for none, as upstream stores it.
    pub list_sync_tag: i32,
}
