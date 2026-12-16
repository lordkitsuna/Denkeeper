//! [`RemotePathMappingResource`]: upstream's v5 `RemotePathMappingResource`.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RemotePathMappingResource {
    pub id: i32,
    pub host: Option<String>,
    pub remote_path: Option<String>,
    pub local_path: Option<String>,
}
