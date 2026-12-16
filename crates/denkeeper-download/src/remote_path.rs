//! Remote path mappings (upstream's `RemotePathMappingService`; D41): a
//! client on another machine (or in a container) reports paths as it sees
//! them; a mapping for its host turns them into the paths here.

use crate::os_path;

/// One mapping: paths under `remote_path` on `host` are under
/// `local_path` here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemotePathMapping {
    pub host: String,
    pub remote_path: String,
    pub local_path: String,
}

/// Upstream's `RemapRemoteToLocal`: the first mapping for `host` (any
/// case) whose remote path holds `path` replaces that prefix with its
/// local path; anything else comes back as it was.
#[must_use]
pub fn remap_remote_to_local(mappings: &[RemotePathMapping], host: &str, path: &str) -> String {
    if path.trim().is_empty() {
        return path.to_owned();
    }
    for mapping in mappings {
        if mapping.host.eq_ignore_ascii_case(host) && os_path::contains(&mapping.remote_path, path)
        {
            let skip = os_path::components(&mapping.remote_path).len();
            let rest: Vec<&str> = os_path::components(path).into_iter().skip(skip).collect();
            let mut local = mapping.local_path.trim_end_matches(['/', '\\']).to_owned();
            if local.is_empty() {
                local = mapping.local_path.clone();
            }
            for part in rest {
                local = os_path::join(&local, part);
            }
            return local;
        }
    }
    path.to_owned()
}

/// Upstream's `OsPath.AsDirectory().FullPath`: one trailing separator, the
/// one the path uses (`\` for a Windows path).
#[must_use]
pub fn as_directory(path: &str) -> String {
    let trimmed = path.trim_end_matches(['/', '\\']);
    let separator = if path.contains('\\') && !path.contains('/') {
        '\\'
    } else {
        '/'
    };
    format!("{trimmed}{separator}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mapping(host: &str, remote: &str, local: &str) -> RemotePathMapping {
        RemotePathMapping {
            host: host.to_owned(),
            remote_path: remote.to_owned(),
            local_path: local.to_owned(),
        }
    }

    #[test]
    fn remote_paths_under_a_mapping_become_local() {
        let all = [
            mapping("seedbox", "/downloads/", "/mnt/seedbox/"),
            mapping("windows", r"D:\Downloads\", "/mnt/windows/"),
        ];
        assert_eq!(
            remap_remote_to_local(&all, "SeedBox", "/downloads/tv/Show.S01E01"),
            "/mnt/seedbox/tv/Show.S01E01"
        );
        assert_eq!(
            remap_remote_to_local(&all, "seedbox", "/downloads"),
            "/mnt/seedbox"
        );
        assert_eq!(
            remap_remote_to_local(&all, "windows", r"D:\Downloads\tv\Show"),
            "/mnt/windows/tv/Show"
        );
        assert_eq!(
            remap_remote_to_local(&all, "other", "/downloads/tv"),
            "/downloads/tv",
            "another host"
        );
        assert_eq!(
            remap_remote_to_local(&all, "seedbox", "/downloads-other/x"),
            "/downloads-other/x",
            "a sibling"
        );
        assert_eq!(remap_remote_to_local(&all, "seedbox", ""), "");
    }

    #[test]
    fn directories_end_with_their_separator() {
        assert_eq!(as_directory("/downloads"), "/downloads/");
        assert_eq!(as_directory("/downloads//"), "/downloads/");
        assert_eq!(as_directory(r"D:\Downloads"), r"D:\Downloads\");
    }
}
