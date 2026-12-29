//! Where on the disk a file's data shares blocks with another file's, read
//! through Linux's FIEMAP (D221), so Cleanup can tell a download from the
//! reflink a tool outside Denkeeper made of it.
//!
//! FIEMAP has no safe wrapper in rustix: this module is the workspace's one
//! `unsafe` code, two expressions behind [`shared_spans`].
#![expect(unsafe_code, reason = "D221: FIEMAP has no safe wrapper")]

use std::collections::HashMap;
use std::fs::File;
use std::io;
use std::path::Path;

use rustix::ioctl::{self, Opcode, Updater, opcode};

/// Extents asked for in one call. A sample, not the whole file: a large
/// file can have hundreds of thousands.
const SAMPLED_U32: u32 = 8;
const SAMPLED: usize = SAMPLED_U32 as usize;

/// `FIEMAP_EXTENT_SHARED`: the extent's blocks belong to more than one file
/// (or did: bcachefs keeps the flag after the other file goes).
const EXTENT_SHARED: u32 = 0x2000;
/// `FIEMAP_EXTENT_UNKNOWN`, `_DELALLOC`, `_DATA_INLINE` and `_DATA_TAIL`:
/// the extent's physical address means nothing.
const NO_ADDRESS: u32 = 0x2 | 0x4 | 0x200 | 0x400;

/// `struct fiemap` without its trailing extents, as `<linux/fiemap.h>`.
#[repr(C)]
#[derive(Debug, Default)]
struct Header {
    start: u64,
    length: u64,
    flags: u32,
    mapped_extents: u32,
    extent_count: u32,
    reserved: u32,
}

/// `struct fiemap_extent`, as `<linux/fiemap.h>`.
#[repr(C)]
#[derive(Debug, Default, Clone, Copy)]
struct RawExtent {
    logical: u64,
    physical: u64,
    length: u64,
    reserved64: [u64; 2],
    flags: u32,
    reserved: [u32; 3],
}

/// A `struct fiemap` with room for [`SAMPLED`] extents, which its header's
/// `extent_count` says.
#[repr(C)]
#[derive(Debug)]
struct Request {
    header: Header,
    extents: [RawExtent; SAMPLED],
}

/// `FS_IOC_FIEMAP`: `_IOWR('f', 11, struct fiemap)`, sized by the header.
const FS_IOC_FIEMAP: Opcode = opcode::read_write::<Header>(b'f', 11);

/// A range of physical bytes, start inclusive, end exclusive.
pub(crate) type Span = (u64, u64);

/// The shared extents among the first [`SAMPLED`] of `file`'s that hold
/// bytes from `from` on, with physical addresses. Empty where nothing in the
/// sample is shared; an error where the filesystem has no FIEMAP (tmpfs,
/// ZFS, network filesystems).
pub(crate) fn shared_spans(file: &File, from: u64) -> io::Result<Vec<Span>> {
    let mut request = Request {
        header: Header {
            start: from,
            // The kernel trims it to the file's largest possible size.
            length: u64::MAX,
            extent_count: SAMPLED_U32,
            ..Header::default()
        },
        extents: [RawExtent::default(); SAMPLED],
    };
    // SAFETY: FS_IOC_FIEMAP reads and writes a `struct fiemap` followed by
    // `extent_count` extents. `Request` is that layout (`#[repr(C)]`, the
    // sizes pinned by the tests), and `extent_count` is the room its array
    // has, so the kernel writes nothing outside it.
    let call = unsafe { Updater::<FS_IOC_FIEMAP, Request>::new(&mut request) };
    // SAFETY: as above; the call borrows `request` for its length only.
    unsafe { ioctl::ioctl(file, call) }.map_err(io::Error::from)?;
    let mapped = usize::try_from(request.header.mapped_extents)
        .unwrap_or(SAMPLED)
        .min(SAMPLED);
    Ok(request.extents[..mapped]
        .iter()
        .filter(|extent| {
            extent.flags & EXTENT_SHARED != 0 && extent.flags & NO_ADDRESS == 0 && extent.length > 0
        })
        .map(|extent| {
            (
                extent.physical,
                extent.physical.saturating_add(extent.length),
            )
        })
        .collect())
}

/// The shared spans sampled from the middle of the file at `path`, `size`
/// bytes long: a tag rewritten at its start or end leaves the middle as it
/// was. `None` when it can't be read.
pub(crate) fn sampled_spans(path: &Path, size: u64) -> Option<Vec<Span>> {
    let file = File::open(path).ok()?;
    shared_spans(&file, size / 2).ok()
}

/// The shared spans of a set of files, by filesystem device, to look up
/// whether another file's overlap them.
#[derive(Debug, Default)]
pub(crate) struct SharedIndex {
    spans: HashMap<u64, Vec<Span>>,
    /// The longest span: every span overlapping one ending at `e` starts
    /// before `e` and after the other's start less this.
    longest: u64,
}

impl SharedIndex {
    /// Adds `spans` of a file on device `dev`.
    pub(crate) fn add(&mut self, dev: u64, spans: &[Span]) {
        for &(start, end) in spans {
            self.longest = self.longest.max(end - start);
        }
        self.spans.entry(dev).or_default().extend_from_slice(spans);
    }

    /// Sorts what was added; [`overlaps`](Self::overlaps) needs it.
    pub(crate) fn finish(&mut self) {
        for spans in self.spans.values_mut() {
            spans.sort_unstable();
        }
    }

    /// Whether any of `spans`, on device `dev`, shares a byte with one
    /// added.
    pub(crate) fn overlaps(&self, dev: u64, spans: &[Span]) -> bool {
        let Some(known) = self.spans.get(&dev) else {
            return false;
        };
        spans.iter().any(|&(start, end)| {
            let before_end = known.partition_point(|&(known_start, _)| known_start < end);
            known[..before_end]
                .iter()
                .rev()
                .take_while(|&&(known_start, _)| known_start >= start.saturating_sub(self.longest))
                .any(|&(_, known_end)| known_end > start)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_layout_is_the_kernels() {
        assert_eq!(size_of::<Header>(), 32, "struct fiemap is 32 bytes");
        assert_eq!(
            size_of::<RawExtent>(),
            56,
            "struct fiemap_extent is 56 bytes"
        );
        assert_eq!(
            size_of::<Request>(),
            32 + 56 * SAMPLED,
            "the extents follow the header, unpadded"
        );
        assert_eq!(
            u64::from(FS_IOC_FIEMAP),
            0xC020_660B,
            "FS_IOC_FIEMAP as <linux/fiemap.h> makes it"
        );
    }

    #[test]
    fn spans_overlap_only_on_their_device() {
        let mut index = SharedIndex::default();
        index.add(1, &[(1000, 2000), (10_000, 50_000)]);
        index.add(2, &[(3000, 4000)]);
        index.finish();
        assert!(index.overlaps(1, &[(1999, 2100)]), "the end of one");
        assert!(index.overlaps(1, &[(20_000, 20_001)]), "inside a long one");
        assert!(index.overlaps(1, &[(500, 60_000)]), "around both");
        assert!(!index.overlaps(1, &[(2000, 3000)]), "between them");
        assert!(!index.overlaps(1, &[(3000, 4000)]), "another device's");
        assert!(index.overlaps(2, &[(3500, 3600)]), "on its own device");
        assert!(!index.overlaps(3, &[(0, u64::MAX)]), "a device unknown");
        assert!(!index.overlaps(1, &[]), "no spans");
    }

    #[test]
    fn a_plain_file_shares_nothing() {
        let folder = tempfile::tempdir().expect("a folder");
        let path = folder.path().join("plain");
        std::fs::write(&path, vec![7_u8; 256 * 1024]).expect("written");
        let file = File::open(&path).expect("opened");
        // A filesystem without FIEMAP answers an error, which callers treat
        // as nothing shared.
        if let Ok(spans) = shared_spans(&file, 0) {
            assert!(spans.is_empty(), "a file of its own: {spans:?}");
        }
    }
}
