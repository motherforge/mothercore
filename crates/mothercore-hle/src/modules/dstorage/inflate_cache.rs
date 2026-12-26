//! Short-lived working set for ordinary zlib requests. Changing the camera can
//! repeatedly request the same compressed blocks, even when the file data is
//! already in the OS cache. BCPack uses the separate persistent store.
use super::{HRESULT, MEMORY_SOURCE, Request, SourceBytes, ZLIB};
use std::collections::{HashMap, VecDeque};
use std::io;
use std::os::windows::fs::FileExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};

const SHARDS: usize = 16;
const MIB: usize = 1 << 20;
const MAX_ENTRIES: usize = 4096;
/// The largest output the cache admits.
const MAX_RECORD_BYTES: usize = 4 * MIB;
/// The largest input or output a failed read is retried for. Records beyond
/// the cache's limit do fail (one of 5.7 MiB did), so this is the default
/// staging buffer instead: the compressed bytes a title plans to have in
/// flight at once. It still bounds the retry's scratch buffers.
const MAX_RETRY_BYTES: usize = super::STAGING as usize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Source {
    File {
        generation: u64,
        offset: u64,
        bytes: u32,
    },
    Memory([u8; 32]),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Key {
    source: Source,
    size: u32,
}

#[derive(Default)]
struct Shard {
    used: usize,
    order: VecDeque<Key>,
    data: HashMap<Key, (Arc<Vec<u8>>, bool)>,
}

impl Shard {
    fn get(&mut self, key: &Key) -> Option<Arc<Vec<u8>>> {
        let (value, used) = self.data.get_mut(key)?;
        *used = true;
        Some(value.clone())
    }

    // Second chance for frequently zoomed assets. A scan of unrelated world
    // data should evict cold entries first. One order entry per live key.
    fn insert(&mut self, key: Key, value: Arc<Vec<u8>>, budget: usize) {
        let cost = value.capacity();
        if cost > budget || self.data.contains_key(&key) {
            return;
        }
        while self.used + cost > budget || self.order.len() >= MAX_ENTRIES {
            let Some(old) = self.order.pop_front() else {
                return;
            };
            if let Some((_, referenced)) = self.data.get_mut(&old)
                && std::mem::take(referenced)
            {
                self.order.push_back(old);
                continue;
            }
            if let Some((old, _)) = self.data.remove(&old) {
                self.used -= old.capacity();
            }
        }
        self.order.push_back(key);
        self.used += cost;
        self.data.insert(key, (value, false));
    }
}

fn budget_mb(ram: Option<u64>) -> usize {
    match ram {
        Some(48..) => 768,
        Some(24..) => 512,
        Some(15..) => 192,
        _ => 0,
    }
}

fn budget() -> usize {
    #[cfg(test)]
    if let Some(limit) = tests::LIMIT.get() {
        return limit;
    }
    static BYTES: OnceLock<usize> = OnceLock::new();
    *BYTES.get_or_init(|| {
        let mb = std::env::var("MOTHERCORE_INFLATE_CACHE_MB")
            .ok()
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or_else(|| budget_mb(super::total_ram_gib()))
            .min(2048);
        tracing::info!(mb, "dstorage: decoded zlib working set");
        mb * MIB / SHARDS
    })
}

static CACHE: OnceLock<[Mutex<Shard>; SHARDS]> = OnceLock::new();

/// Lets every decoded block go and returns the bytes they took. A block still
/// being copied to the title lives until that copy ends.
///
/// Ported from Beer (369235953275e4ca2d8cfc7c4b67c37031d09c15, GPL-3.0-or-later):
/// crates/beer-hle/src/modules/dstorage/inflate_cache.rs
pub(super) fn purge() -> usize {
    CACHE.get().map_or(0, |shards| purge_shards(shards))
}

fn purge_shards(shards: &[Mutex<Shard>]) -> usize {
    shards.iter().map(|shard| std::mem::take(&mut *shard.lock().unwrap_or_else(|e| e.into_inner())).used).sum()
}

fn shard(key: &Key) -> &'static Mutex<Shard> {
    let shards = CACHE.get_or_init(|| std::array::from_fn(|_| Mutex::default()));
    let seed = match key.source {
        Source::File {
            generation, offset, ..
        } => offset ^ generation.wrapping_mul(0x9e3779b97f4a7c15),
        Source::Memory(bytes) => u64::from_le_bytes(bytes[..8].try_into().unwrap()),
    };
    &shards[(seed.wrapping_mul(0x9e3779b97f4a7c15) >> 60) as usize]
}

fn count(hit: bool, size: usize, memory: bool) {
    static REPORT: OnceLock<bool> = OnceLock::new();
    if !*REPORT.get_or_init(|| std::env::var("MOTHERCORE_INFLATE_STATS").as_deref() == Ok("1")) {
        return;
    }
    static REQUESTS: AtomicU64 = AtomicU64::new(0);
    static MEMORY: AtomicU64 = AtomicU64::new(0);
    static HITS: AtomicU64 = AtomicU64::new(0);
    static BYTES: AtomicU64 = AtomicU64::new(0);
    if hit {
        HITS.fetch_add(1, Relaxed);
        BYTES.fetch_add(size as u64, Relaxed);
    }
    if memory {
        MEMORY.fetch_add(1, Relaxed);
    }
    let requests = REQUESTS.fetch_add(1, Relaxed) + 1;
    if requests % 1024 == 0 {
        tracing::info!(
            requests,
            memory = MEMORY.load(Relaxed),
            hits = HITS.load(Relaxed),
            reused_mb = BYTES.load(Relaxed) >> 20,
            "dstorage: zlib reuse"
        );
    }
}

// Scratch-backed `SourceBytes` replay ported from CoinTosser
// (3d31dabeb2aaff032fe1d8b49998526d51326f27, GPL-3.0):
// crates/larp-hle/src/modules/dstorage/inflate_cache.rs
pub(super) enum Entry<'a> {
    Decoded(Arc<Vec<u8>>),
    Replay(SourceBytes<'a>),
}

impl Entry<'_> {
    pub(super) fn fill(self, request: &Request, out: &mut [u8]) -> Result<usize, HRESULT> {
        match self {
            Self::Decoded(bytes) => {
                out[..bytes.len()].copy_from_slice(&bytes);
                Ok(bytes.len())
            }
            Self::Replay(source) => super::unpack(request, 0, None, &source, out),
        }
    }
}

/// File reads are stable for the life of the open, read-only, FILE_SHARE_READ
/// handle. A new open always receives a fresh generation, even at the same
/// path and object address. Memory sources can be overwritten between reads.
pub(super) fn serve(request: &Request) -> Option<Result<Entry<'_>, HRESULT>> {
    serve_with_limit(request, budget())
}

fn serve_with_limit(request: &Request, limit: usize) -> Option<Result<Entry<'_>, HRESULT>> {
    if request.options != ZLIB && request.options != (ZLIB | MEMORY_SOURCE) {
        return None;
    }
    let size = request.destination_size;
    if !(4096..=MAX_RECORD_BYTES).contains(&(size as usize))
        || size as usize > limit
        || request.source_size == 0
        || request.source.is_null()
    {
        return None;
    }
    let memory = request.options & MEMORY_SOURCE != 0;
    let source = if memory {
        // SAFETY: request validation and lifetime are the same as read_source.
        let bytes = unsafe {
            std::slice::from_raw_parts(request.source.cast::<u8>(), request.source_size as usize)
        };
        Source::Memory(*blake3::hash(bytes).as_bytes())
    } else {
        // SAFETY: file reference is held by this worker until completion.
        let file = unsafe { &*request.source.cast::<super::Instance<super::File>>() };
        Source::File {
            generation: file.state.generation,
            offset: request.offset,
            bytes: request.source_size,
        }
    };
    let key = Key { source, size };
    let bucket = shard(&key);
    let hit = bucket.lock().unwrap_or_else(|e| e.into_inner()).get(&key);
    count(hit.is_some(), size as usize, memory);
    if let Some(data) = hit {
        return Some(Ok(Entry::Decoded(data)));
    }
    // No lock held during I/O, decoding or copying to the title. Cache only
    // successful results, and never remember uninitialised destination tails.
    Some((|| {
        let compressed = super::unpacked_source(request, 0)?;
        let mut data = vec![0; size as usize];
        // #820/#827: a decoder may have written part of a block when it
        // fails, with no reliable byte count. Replay the *same* source in
        // into_destination so the title sees those writes and the GPU is
        // notified. Only that path retries the archive and reports failures.
        let Ok(n) = super::inflate(&compressed, &mut data) else {
            return Ok(Entry::Replay(compressed));
        };
        data.truncate(n);

        let decoded = Arc::new(data);
        bucket
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key, decoded.clone(), limit);
        Ok(Entry::Decoded(decoded))
    })())
}

/// How a retry read its bytes, as its log line says it.
const UNBUFFERED: &str = "unbuffered";
const BUFFERED: &str = "buffered";

/// A second handle to an archive, opened without system caching.
///
/// A bad page in the Windows file cache gives every ordinary read the same
/// bad bytes. Reads through this handle ask for the file's bytes without that
/// cache. The flag says nothing about the drive's own cache, and it leaves
/// the bad page in place for other handles.
struct Unbuffered {
    file: std::fs::File,
    /// Offsets, lengths and the buffer's address are multiples of this.
    align: usize,
    /// [`Self::CHUNK`] aligned bytes start at `skew`.
    scratch: Vec<u8>,
    skew: usize,
}

impl Unbuffered {
    /// Read at a time, so a large record needs no second buffer of its size.
    const CHUNK: usize = MIB;

    fn open(file: &std::fs::File) -> io::Result<Self> {
        Self::with_sector(file, sector_size(file).unwrap_or(0))
    }

    /// At least 4096 also covers drives that report 512-byte sectors over
    /// 4 KiB ones, and buffers that must be page aligned. If the size is
    /// unknown and larger, the host refuses the read and the caller falls
    /// back.
    fn with_sector(file: &std::fs::File, sector: usize) -> io::Result<Self> {
        use windows_sys::Win32::Foundation::{GENERIC_READ, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_NO_BUFFERING, FILE_SHARE_READ, ReOpenFile,
        };
        let align = sector.max(4096);
        if !align.is_power_of_two() || align > Self::CHUNK {
            return Err(io::ErrorKind::Unsupported.into());
        }
        let scratch = zeroed(Self::CHUNK + align).map_err(|_| io::ErrorKind::OutOfMemory)?;
        let skew = scratch.as_ptr().align_offset(align);
        if skew >= align {
            return Err(io::ErrorKind::Unsupported.into());
        }
        // SAFETY: `file` is an open handle; the new one is ours alone.
        let handle = unsafe {
            ReOpenFile(file.as_raw_handle(), GENERIC_READ, FILE_SHARE_READ, FILE_FLAG_NO_BUFFERING)
        };
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a handle we just opened and nobody else owns.
        let file = unsafe { std::fs::File::from_raw_handle(handle) };
        Ok(Self { file, align, scratch, skew })
    }

    /// Fills `out` from the aligned spans that cover it.
    fn read_exact_at(&mut self, out: &mut [u8], offset: u64) -> io::Result<()> {
        // Offsets past `i64::MAX` are not positions: some have a meaning of
        // their own to the host.
        if offset.checked_add(out.len() as u64).is_none_or(|end| end > i64::MAX as u64) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let scratch = &mut self.scratch[self.skew..][..Self::CHUNK];
        let mut done = 0;
        while done < out.len() {
            let at = offset + done as u64;
            let skip = (at % self.align as u64) as usize;
            let left = out.len() - done;
            let span = (skip + left).next_multiple_of(self.align).min(Self::CHUNK);
            // The read that reaches the end of the file returns short. That
            // is an error only if the bytes asked for are missing.
            let read = self.file.seek_read(&mut scratch[..span], at - skip as u64)?;
            let n = read.saturating_sub(skip).min(left);
            if n == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            out[done..done + n].copy_from_slice(&scratch[skip..skip + n]);
            done += n;
        }
        Ok(())
    }
}

/// The logical sector size of the volume `file` is on, if the host says.
fn sector_size(file: &std::fs::File) -> Option<usize> {
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_STORAGE_INFO, FileStorageInfo, GetFileInformationByHandleEx,
    };
    let mut info = FILE_STORAGE_INFO::default();
    // SAFETY: an open handle, and a buffer of the size passed.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileStorageInfo,
            (&raw mut info).cast(),
            size_of_val(&info) as u32,
        )
    };
    (ok != 0).then_some(info.LogicalBytesPerSector as usize)
}

/// Reads an archive again: unbuffered, or through the original handle where
/// the host refuses that (a network drive, say).
struct Reread<'a> {
    file: &'a std::fs::File,
    direct: Option<Unbuffered>,
}

impl<'a> Reread<'a> {
    fn new(file: &'a std::fs::File) -> Self {
        let direct = Unbuffered::open(file)
            .inspect_err(|error| tracing::warn!(%error, "dstorage: no unbuffered handle for a retry"))
            .ok();
        Self { file, direct }
    }

    /// Fills `out` and says which kind of read did.
    fn read(&mut self, out: &mut [u8], offset: u64) -> Result<&'static str, (usize, HRESULT)> {
        if let Some(direct) = &mut self.direct {
            match direct.read_exact_at(out, offset) {
                Ok(()) => return Ok(UNBUFFERED),
                Err(error) => {
                    tracing::warn!(offset, %error, "dstorage: unbuffered retry read failed");
                    self.direct = None;
                }
            }
        }
        super::read_exact_at(self.file, out, offset).map(|()| BUFFERED)
    }
}

fn zeroed(len: usize) -> Result<Vec<u8>, &'static str> {
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(len).map_err(|_| "no memory for retry")?;
    bytes.resize(len, 0);
    Ok(bytes)
}

/// Failed plain file reads only. Read the file again past the system cache,
/// independently of the decoded cache. Never extend a borrowed memory span.
#[cold]
pub(super) fn recover(request: &Request, source: &[u8], out: &mut [u8]) -> Result<usize, &'static str> {
    if request.options != ZLIB {
        return Err("no archive retry for a memory source");
    }
    let file = request.file_source().ok_or("no file for archive retry")?;
    // SAFETY: queued file requests keep the original file alive until completion.
    let entry = unsafe { &(*file).state };
    let mut reread = Reread::new(&entry.file);
    retry_archive(
        source,
        out,
        entry.id.as_ref().and_then(super::store::FileId::basename),
        request.offset,
        entry.file.metadata().ok().map(|m| m.len()),
        |buf, at| reread.read(buf, at),
    )
}

fn finish_record(source: &mut Vec<u8>, out: &mut [u8], tail: &[u8]) -> Result<usize, &'static str> {
    let tail = &tail[..tail.len().min(4)];
    if source.len() > MAX_RETRY_BYTES - tail.len() {
        return Err("record size outside archive retry limits");
    }
    // A normal Vec growth here can double the buffer for just four bytes.
    source.try_reserve_exact(tail.len()).map_err(|_| "no memory for retry")?;
    source.extend_from_slice(tail);
    let n = super::inflate_zlib(source, out)?;
    if n != out.len() {
        return Err("completed record did not fill destination");
    }
    Ok(n)
}

// #820: distinguish transient reads from a reproducibly invalid stream.
// Bypass the pool of reopened handles. Only a complete, checksum-verified
// zlib stream can turn a failed request into a successful one.
#[cold]
fn retry_archive(
    source: &[u8],
    output: &mut [u8],
    archive: Option<&str>,
    offset: u64,
    length: Option<u64>,
    mut read: impl FnMut(&mut [u8], u64) -> Result<&'static str, (usize, HRESULT)>,
) -> Result<usize, &'static str> {
    // Uncached requests can have much larger destinations. Bound both
    // scratch buffers before rereading, even for a tiny compressed record.
    if source.is_empty() || source.len() > MAX_RETRY_BYTES || output.len() > MAX_RETRY_BYTES {
        return Err("record size outside archive retry limits");
    }
    let mut fresh = zeroed(source.len())?;
    // An I/O error can itself be ERROR_INVALID_DATA. Never interpret it as
    // a decoder failure or try adding a trailer to a partially read buffer.
    let mut read_part = |buf: &mut [u8], at, part| {
        read(buf, at).map_err(|(done, hr)| {
            tracing::warn!(
                archive, offset, part, at, requested = buf.len(), read = done,
                retry_hr = format_args!("{:#010x}", hr as u32),
                "dstorage: archive retry read failed"
            );
            "archive retry read failed"
        })
    };
    let via = read_part(&mut fresh, offset, "record")?;
    let read_len = fresh.len();
    let digest = blake3::hash(&fresh);
    let changed = source != fresh;
    // Leave the first decoder's partial writes intact if either retry fails.
    let mut decoded = zeroed(output.len())?;
    let mut trailer_read = 0;
    let mut trailer_via = None;
    let result = super::inflate_zlib(&fresh, &mut decoded).or_else(|why| {
        // #827: some 64 KiB RPF records omit the end of the four-byte
        // Adler-32 trailer from source_size. Never read beyond EOF.
        if output.len() != 65536 || !archive.is_some_and(|name| name.ends_with(".rpf")) {
            return Err(why);
        }
        let at = offset.checked_add(source.len() as u64).ok_or("record offset overflow")?;
        let available = length.ok_or("archive length unknown")?.saturating_sub(at);
        let tail = available.min(4) as usize;
        if tail == 0 {
            return Err(why);
        }
        let mut extra = [0; 4];
        trailer_via = Some(read_part(&mut extra[..tail], at, "trailer")?);
        trailer_read = tail;
        finish_record(&mut fresh, &mut decoded, &extra[..tail])
    });
    tracing::warn!(
        archive, offset, requested = source.len(), read = read_len, via, trailer_read, trailer_via,
        digest = %digest, changed, written = result.as_ref().ok().copied(),
        recovered = result.is_ok(), reason = result.as_ref().err().copied(),
        "dstorage: retried archive read with zlib-rs"
    );
    let n = result?;
    output[..n].copy_from_slice(&decoded[..n]);
    Ok(n)
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::{
        Destination, FILE_VTABLE, File, INVALID_DATA, Instance, Object, execute, store,
    };
    use super::*;
    use std::cell::Cell;

    thread_local! {
        pub(in super::super) static NOTIFIED: Cell<Option<(usize, usize)>> = const { Cell::new(None) };
        pub(super) static LIMIT: Cell<Option<usize>> = const { Cell::new(None) };
    }

    fn compressed(len: usize) -> Vec<u8> {
        let mut output = vec![0; zlib_rs::compress_bound(len)];
        let (stream, code) =
            zlib_rs::compress_slice(&mut output, &vec![0x33; len], Default::default());
        assert_eq!(code, zlib_rs::ReturnCode::Ok);
        stream.to_vec()
    }

    // Compare the actual request dispatcher with the cache disabled, on a
    // miss, and on a second request. Observe the post-fill GPU notification
    // on this worker, including when the decoder reports an error.
    fn compare(
        request: Request,
        key: Key,
        expected: Result<(), HRESULT>,
        cacheable: bool,
    ) -> Vec<u8> {
        let mut baseline = Vec::new();
        let size = request.destination_size as usize;
        for limit in [0, MIB, MIB] {
            let mut out = vec![0xa5; size];
            let request = Request {
                destination: out.as_mut_ptr().cast(),
                ..request
            };
            NOTIFIED.set(None);
            LIMIT.set(Some(limit));
            let result = execute(&request, Some(&Destination::Title)).map(drop);
            LIMIT.set(None);
            assert_eq!(result, expected, "{key:?} limit={limit}");
            assert_eq!(NOTIFIED.take(), Some((request.destination as usize, size)));
            if limit == 0 {
                baseline = out;
            } else {
                assert!(out == baseline, "cached output differed from direct output");
                assert_eq!(
                    shard(&key).lock().unwrap().data.contains_key(&key),
                    cacheable
                );
            }
        }
        baseline
    }

    fn memory_request(source: &[u8], size: usize) -> (Request, Key) {
        let request = Request {
            options: ZLIB | MEMORY_SOURCE,
            source: source.as_ptr().cast(),
            offset: 0,
            source_size: source.len() as u32,
            destination_size: size as u32,
            intermediate_size: 0,
            destination: std::ptr::null_mut(),
            _page_offset: 0,
            tag: 0,
            name: std::ptr::null(),
        };
        let key = Key {
            source: Source::Memory(*blake3::hash(source).as_bytes()),
            size: size as u32,
        };
        (request, key)
    }

    fn archive(
        source: &[u8],
        missing: usize,
        size: usize,
        expected: Result<(), HRESULT>,
    ) -> Vec<u8> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Relaxed);
        let path = std::env::temp_dir().join(format!("mothercore-zlib-{}-{id}.rpf", std::process::id()));
        std::fs::write(&path, source).unwrap();
        let handle = std::fs::File::open(&path).unwrap();
        let id = store::FileId::of(path.to_str().unwrap(), &handle);
        let file = Instance {
            base: Object::new("dstorage file", &FILE_VTABLE),
            refs: std::sync::atomic::AtomicU32::new(1),
            state: File::new(handle, None, id),
        };
        let (mut request, mut key) = memory_request(source, size);
        request.source = std::ptr::from_ref(&file).cast();
        request.options = ZLIB;
        request.source_size -= missing as u32;
        key.source = Source::File {
            generation: file.state.generation,
            offset: 0,
            bytes: request.source_size,
        };
        let out = compare(request, key, expected, expected.is_ok() && missing == 0);
        drop(file);
        std::fs::remove_file(path).unwrap();
        out
    }

    #[test]
    fn damaged_streams_preserve_partial_writes_error_and_untouched_tail() {
        for (size, payload) in [(65536, 65536), (393216, 393216), (393216, 393216 - 4096)] {
            let mut source = compressed(payload);
            *source.last_mut().unwrap() ^= 1;
            let out = archive(&source, 0, size, Err(INVALID_DATA));
            assert!(out[..payload].iter().all(|&b| b == 0x33));
            assert!(out[payload..].iter().rev().take(64).all(|&b| b == 0xa5));
            let (request, key) = memory_request(&source, size);
            let out = compare(request, key, Err(INVALID_DATA), false);
            assert!(out[..payload].iter().all(|&b| b == 0x33));
        }
        let (request, key) = memory_request(b"not a zlib stream", 65536);
        assert!(
            compare(request, key, Err(INVALID_DATA), false)
                .iter()
                .all(|&b| b == 0xa5)
        );
    }

    #[test]
    fn complete_short_and_truncated_records_use_the_same_destination_contract() {
        let full = compressed(65536);
        for missing in 0..=4 {
            let out = archive(&full, missing, 65536, Ok(()));
            assert!(out.iter().all(|&b| b == 0x33));
        }
        archive(&full, 5, 65536, Err(INVALID_DATA));
        archive(&full, 1, 131072, Err(INVALID_DATA));
        let (request, key) = memory_request(&full[..full.len() - 1], 65536);
        compare(request, key, Err(INVALID_DATA), false);
        // Uncacheable output sizes must continue through the ordinary path.
        let (request, key) = memory_request(&full, 4 * MIB + 1);
        let out = compare(request, key, Ok(()), false);
        assert_eq!(out[65536], 0xa5);
        let short = compressed(61440);
        let out = archive(&short, 0, 65536, Ok(()));
        assert!(out[..61440].iter().all(|&b| b == 0x33));
        assert!(out[61440..].iter().all(|&b| b == 0xa5));
    }

    fn key(i: u64) -> Key {
        Key {
            source: Source::File {
                generation: i,
                offset: 0,
                bytes: 4,
            },
            size: 8,
        }
    }
    #[test]
    fn clock_keeps_hot_entries_and_active_copies_survive_eviction() {
        let mut cache = Shard::default();
        for i in 0..2 {
            cache.insert(key(i), Arc::new(vec![i as u8; 8]), 16);
        }
        let hold = cache.get(&key(0)).unwrap();
        cache.insert(key(2), Arc::new(vec![2; 8]), 16);
        assert!(cache.get(&key(1)).is_none());
        assert!(cache.get(&key(0)).is_some());
        for i in 3..9 {
            cache.insert(key(i), Arc::new(vec![i as u8; 8]), 16);
        }
        assert_eq!(hold.as_slice(), &[0; 8]);
        assert_eq!(cache.used, 16);
    }
    #[test]
    fn a_purge_empties_every_shard_and_says_what_it_freed() {
        let shards = [Mutex::new(Shard::default()), Mutex::new(Shard::default())];
        let copied = Arc::new(vec![7; 16]);
        shards[0].lock().unwrap().insert(key(1), copied.clone(), 64);
        shards[1].lock().unwrap().insert(key(2), Arc::new(vec![8; 24]), 64);
        assert_eq!(purge_shards(&shards), 40);
        assert_eq!(purge_shards(&shards), 0);
        assert!(shards[0].lock().unwrap().get(&key(1)).is_none());
        assert_eq!(*copied, [7; 16]);
    }

    #[test]
    fn concurrent_misses_cannot_double_charge_or_override_a_value() {
        let mut cache = Shard::default();
        for _ in 0..4 {
            cache.insert(key(1), Arc::new(vec![3; 8]), 8);
        }
        assert_eq!((cache.used, cache.order.len()), (8, 1));
        assert!(cache.get(&key(2)).is_none());
        assert!(cache.get(&Key { size: 7, ..key(1) }).is_none());
        cache.insert(key(3), Arc::new(vec![0; 9]), 8);
        assert!(cache.get(&key(1)).is_some());
        assert_eq!(budget_mb(Some(8)), 0);
    }

    #[test]
    fn short_archive_trailer_requires_checksum_and_exact_length() {
        // zlib-compressed 4096 x 'A'.
        let data = [
            120, 156, 237, 193, 1, 13, 0, 0, 0, 194, 160, 108, 239, 95, 202, 30, 14, 40, 0, 0, 0,
            160, 115, 3, 255, 173, 16, 61,
        ];
        for missing in 1..=5 {
            let (head, tail) = data.split_at(data.len() - missing);
            let mut out = vec![0; 4096];
            let result = finish_record(&mut head.to_vec(), &mut out, tail);
            if missing == 5 {
                assert!(result.is_err());
            } else {
                assert_eq!(result.unwrap(), 4096);
                assert!(out.iter().all(|&b| b == b'A'));
            }
            assert!(finish_record(&mut head.to_vec(), &mut out, &[0; 4]).is_err());
            assert!(finish_record(&mut head.to_vec(), &mut [0; 4097], tail).is_err());
        }
    }

    #[test]
    fn oversized_retry_is_skipped_before_rereading_or_writing() {
        let mut oversized = vec![0xa5; MAX_RETRY_BYTES + 1];
        let mut small = [0x33; 16];
        assert_eq!(
            retry_archive(&small, &mut oversized, None, 0, None, |_, _| panic!("unexpected reread")),
            Err("record size outside archive retry limits")
        );
        assert_eq!(
            retry_archive(&oversized, &mut small, None, 0, None, |_, _| panic!("unexpected reread")),
            Err("record size outside archive retry limits")
        );
        assert!(oversized.iter().all(|&b| b == 0xa5));
        assert_eq!(small, [0x33; 16]);

        oversized.truncate(MAX_RETRY_BYTES);
        assert_eq!(
            finish_record(&mut oversized, &mut small, &[0; 4]),
            Err("record size outside archive retry limits")
        );
        assert_eq!(oversized.len(), MAX_RETRY_BYTES);
    }

    /// A file in the temporary folder, removed on drop. Handles to it must
    /// close first, so it is declared before them.
    struct Temp(std::path::PathBuf);

    impl Temp {
        fn new(bytes: &[u8]) -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let id = NEXT.fetch_add(1, Relaxed);
            let name = format!("mothercore-reread-{}-{id}.bin", std::process::id());
            let path = std::env::temp_dir().join(name);
            std::fs::write(&path, bytes).unwrap();
            Self(path)
        }

        fn open(&self) -> std::fs::File {
            std::fs::File::open(&self.0).unwrap()
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    /// Bytes that do not repeat or compress, so a wrong offset shows.
    fn noise(len: usize) -> Vec<u8> {
        let mut bytes = vec![0; len];
        blake3::Hasher::new().finalize_xof().fill(&mut bytes);
        bytes
    }

    #[test]
    fn unbuffered_reads_match_ordinary_ones_at_any_offset_and_length() {
        const CHUNK: usize = Unbuffered::CHUNK;
        let bytes = noise(2 * CHUNK + 5003);
        let len = bytes.len();
        let temp = Temp::new(&bytes);
        let file = temp.open();
        assert!(sector_size(&file).is_some_and(usize::is_power_of_two));
        // The volume's own sector size, then one above the 4096 minimum.
        for sector in [sector_size(&file).unwrap(), 65536] {
            let mut direct = Unbuffered::with_sector(&file, sector).unwrap();
            // Only a handle without system caching refuses an unaligned read.
            assert!(direct.file.seek_read(&mut [0; 3], 1).is_err());
            for (at, n) in [
                (0, 1),
                (1, 3),
                (4095, 2),
                (4096, 4096),
                (5000, 100_000),
                (CHUNK - 7, 9),
                (123, 2 * CHUNK + 11),
                // To the end of the file, inside its last sector.
                (0, len),
                (len - 5003, 5003),
                // The trailer of a record, there and across a sector's end.
                (len - 4, 4),
                (8190, 4),
                (len, 0),
            ] {
                let (mut out, mut ordinary) = (vec![0; n], vec![0; n]);
                direct.read_exact_at(&mut out, at as u64).unwrap();
                super::super::read_exact_at(&file, &mut ordinary, at as u64).unwrap();
                assert!(out == ordinary, "sector={sector} at={at} n={n}");
                assert!(out == bytes[at..at + n], "sector={sector} at={at} n={n}");
            }
            for (at, n) in [(len - 4, 5), (len, 1), (len + CHUNK, 1)] {
                let error = direct.read_exact_at(&mut vec![0; n], at as u64).unwrap_err();
                assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof, "at={at} n={n}");
            }
            for at in [u64::MAX, u64::MAX - 3, i64::MAX as u64 - 2] {
                let error = direct.read_exact_at(&mut [0; 4], at).unwrap_err();
                assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "at={at}");
            }
        }
        for sector in [5000, 2 * CHUNK] {
            assert!(Unbuffered::with_sector(&file, sector).is_err());
        }
    }

    #[test]
    fn a_retry_falls_back_to_the_original_handle_and_says_so() {
        let bytes = noise(20_000);
        let temp = Temp::new(&bytes);
        let cut = Temp::new(&bytes[..9000]);
        let file = temp.open();
        let mut out = [0; 4];
        assert_eq!(Reread::new(&file).read(&mut out, 8190), Ok(UNBUFFERED));
        assert_eq!(out, bytes[8190..8194]);
        // The host refused the handle.
        let mut refused = Reread { file: &file, direct: None };
        assert_eq!(refused.read(&mut out, 12_001), Ok(BUFFERED));
        assert_eq!(out, bytes[12_001..12_005]);
        // The unbuffered read fails part way: every byte comes from the
        // ordinary one, and so do later reads.
        let mut failing = Reread {
            file: &file,
            direct: Some(Unbuffered::open(&cut.open()).unwrap()),
        };
        let mut out = vec![0; 3000];
        assert_eq!(failing.read(&mut out, 7000), Ok(BUFFERED));
        assert_eq!(out, bytes[7000..10_000]);
        assert!(failing.direct.is_none());
        // Missing bytes stay an error, with the ordinary read's code.
        let past = Reread::new(&file).read(&mut out, 19_000);
        assert_eq!(past, Err((1000, super::super::END_OF_FILE)));
    }

    #[test]
    fn a_record_above_the_cache_limit_recovers_from_its_file() {
        // The size of a record seen to fail, incompressible so that input and
        // output both pass the cache's limit, at an unaligned offset.
        let data = noise(5_977_000);
        let mut record = vec![0; zlib_rs::compress_bound(data.len())];
        let (stream, code) = zlib_rs::compress_slice(&mut record, &data, Default::default());
        assert_eq!(code, zlib_rs::ReturnCode::Ok);
        assert!(stream.len() > MAX_RECORD_BYTES && data.len() > MAX_RECORD_BYTES);
        let mut bytes = vec![0xee; 777];
        bytes.extend_from_slice(stream);
        let temp = Temp::new(&bytes);
        let file = Instance {
            base: Object::new("dstorage file", &FILE_VTABLE),
            refs: std::sync::atomic::AtomicU32::new(1),
            state: File::new(temp.open(), None, None),
        };
        // One flipped bit in what the first read returned.
        let mut bad = stream.to_vec();
        bad[3_000_000] ^= 4;
        let (mut request, _) = memory_request(&bad, data.len());
        request.source = std::ptr::from_ref(&file).cast();
        request.options = ZLIB;
        request.offset = 777;
        let mut out = vec![0xa5; data.len()];
        assert!(super::super::inflate(&bad, &mut out).is_err());
        assert_eq!(recover(&request, &bad, &mut out), Ok(data.len()));
        assert!(out == data);

        // The same damage in the file itself stays a failure, and the retry
        // leaves the destination alone.
        std::fs::write(&temp.0, [&bytes[..777], &bad].concat()).unwrap();
        out.fill(0xa5);
        assert!(recover(&request, &bad, &mut out).is_err());
        assert!(out.iter().all(|&b| b == 0xa5));
    }

    #[test]
    fn file_retry_requires_a_complete_valid_stream() {
        let good = [
            120, 156, 237, 193, 1, 13, 0, 0, 0, 194, 160, 108, 239, 95, 202, 30, 14, 40, 0, 0, 0,
            160, 115, 3, 255, 173, 16, 61,
        ];
        let mut bad = good;
        bad[27] ^= 1;
        let mut output = vec![0; 8192];
        assert!(super::super::inflate(&bad, &mut output).is_err());
        let retry = retry_archive(&bad, &mut output, None, 123, None, |buf, _| {
            buf.copy_from_slice(&bad);
            Ok(BUFFERED)
        });
        assert_eq!(retry, Err("incorrect data check"));
        output.fill(0xa5);
        let n = retry_archive(&bad, &mut output, Some("test.rpf"), 123, None, |buf, _| {
            buf.copy_from_slice(&good);
            Ok(BUFFERED)
        })
        .unwrap();
        assert_eq!(n, 4096);
        assert_eq!(&output[..n], &[0x41; 4096]);
        assert!(output[n..].iter().all(|&b| b == 0xa5));
    }

    #[test]
    fn failed_reread_never_uses_a_partial_record_or_replaces_the_first_writes() {
        let mut record = compressed(65536);
        let mut out = vec![0xa5; 65536];
        let mut calls = 0;
        let result = retry_archive(&record, &mut out, Some("test.rpf"), 123, Some(4096), |buf, at| {
            calls += 1;
            assert_eq!(at, 123);
            buf[..8].copy_from_slice(&record[..8]);
            Err((8, INVALID_DATA))
        });
        assert_eq!(result, Err("archive retry read failed"));
        assert_eq!(calls, 1);
        assert!(out.iter().all(|&b| b == 0xa5));

        // A different, damaged reread can itself produce all 64 KiB before
        // failing its checksum. None of those writes should escape.
        *record.last_mut().unwrap() ^= 1;
        let result = retry_archive(
            &vec![0; record.len()],
            &mut out,
            Some("test.rpf"),
            123,
            Some(4096),
            |buf, at| {
                if at == 123 {
                    buf.copy_from_slice(&record);
                } else {
                    assert_eq!(at, 123 + record.len() as u64);
                    buf.fill(0);
                }
                Ok(BUFFERED)
            },
        );
        assert!(result.is_err());
        assert!(out.iter().all(|&b| b == 0xa5));
    }

    #[test]
    fn repeated_decode_matches_bytes_and_never_reuses_a_mutated_memory_source() {
        // Two equal-size compressed streams at the same address, shorter than
        // the destination. A cache hit must not change either written length.
        let mut src: [u8; 28] = [
            120, 156, 237, 193, 1, 13, 0, 0, 0, 194, 160, 108, 239, 95, 202, 30, 14, 40, 0, 0, 0,
            160, 115, 3, 255, 173, 16, 61,
        ];
        let mut req = Request {
            options: ZLIB | MEMORY_SOURCE,
            source: src.as_ptr().cast(),
            offset: 0,
            source_size: src.len() as u32,
            destination_size: 8192,
            intermediate_size: 0,
            destination: std::ptr::null_mut(),
            _page_offset: 0,
            tag: 0,
            name: std::ptr::null(),
        };
        assert!(serve_with_limit(&req, 0).is_none());
        let decoded = |r: &Request| match serve_with_limit(r, MIB).unwrap().unwrap() {
            Entry::Decoded(bytes) => bytes,
            Entry::Replay(_) => panic!("valid stream unexpectedly failed"),
        };
        let first = decoded(&req);
        let again = decoded(&req);
        assert!(Arc::ptr_eq(&first, &again));
        assert_eq!(first.as_slice(), &[0x41; 4096]);
        src.copy_from_slice(&[
            120, 156, 237, 193, 1, 13, 0, 0, 0, 194, 160, 110, 239, 31, 202, 30, 14, 40, 0, 0, 0,
            160, 115, 3, 15, 60, 32, 61,
        ]);
        req.source = src.as_ptr().cast();
        let changed = decoded(&req);
        assert_eq!(changed.as_slice(), &[0x42; 4096]);
        req.options |= super::super::BCPACK;
        assert!(serve_with_limit(&req, MIB).is_none());
    }

    #[test]
    fn source_ranges_and_output_limits_distinguish_entries() {
        let original = key(1);
        let mut other = original;
        if let Source::File { ref mut offset, .. } = other.source {
            *offset = 65536;
        }
        assert_ne!(original, other);
        if let Source::File {
            ref mut offset,
            ref mut bytes,
            ..
        } = other.source
        {
            *offset = 0;
            *bytes += 1;
        }
        assert_ne!(original, other);
        assert_ne!(original, key(2));
    }
}
