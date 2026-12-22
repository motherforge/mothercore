//! What the upscaler was given and what it made of it, for a few dispatches in
//! a row (`MOTHERCORE_GBUFFER_DUMP_FRAMES`, with `MOTHERCORE_GBUFFER_DUMP`).
//!
//! The one-shot dump beside this shows one frame's inputs. A trail is made
//! over frames, so this keeps consecutive ones, each in a folder of its own
//! (`frames/00`, `frames/01`, ...): the inputs (colour, depth, motion vectors
//! and, where the title gives them, exposure and the reactive and transparency
//! masks), the output before the layer sharpens it, and `frame.json` with the
//! jitter, the resets and the other numbers of the dispatch. Taken for DLSS,
//! DLSS Ray Reconstruction and FSR alike.

use super::*;

/// Frames kept where `MOTHERCORE_GBUFFER_DUMP_FRAMES` does not say.
const FRAMES: u32 = 4;
/// The most frames kept: at a 4K output one is over 80 MB of memory and disk.
const MOST_FRAMES: u32 = 16;

/// Upscale dispatches seen while frames are still wanted.
static SEEN: AtomicU64 = AtomicU64::new(0);
/// Frames taken.
static TAKEN: AtomicU32 = AtomicU32::new(0);

fn parse_frames(val: Option<&str>) -> u32 {
    val.and_then(|v| v.trim().parse().ok()).unwrap_or(FRAMES).min(MOST_FRAMES)
}

fn frames_wanted() -> u32 {
    static WANTED: OnceLock<u32> = OnceLock::new();
    *WANTED.get_or_init(|| parse_frames(std::env::var("MOTHERCORE_GBUFFER_DUMP_FRAMES").ok().as_deref()))
}

/// The frame dispatch number `seen` (from 1) is kept as, once `after` were seen.
fn frame_of(seen: u64, after: u64, wanted: u32) -> Option<u32> {
    let index = seen.checked_sub(after.max(1))?;
    (index < u64::from(wanted)).then_some(index as u32)
}

/// The numbers of a dispatch, as the upscaler is given them.
#[derive(Clone, Debug)]
pub(crate) struct Numbers {
    /// The upscaler context's flags (`FfxApiCreateContextUpscaleFlags`).
    pub context_flags: u32,
    pub render: [u32; 2],
    pub upscale: [u32; 2],
    pub jitter: [f32; 2],
    pub vectors_scale: [f32; 2],
    pub pre_exposure: f32,
    pub frame_ms: f32,
    pub planes: [f32; 2],
    pub fov: f32,
    /// The title asked for the history to be dropped.
    pub reset_asked: bool,
}

/// The title's resources of a dispatch; null where it gives none.
pub(crate) struct Inputs {
    pub color: This,
    pub depth: This,
    pub vectors: This,
    pub exposure: This,
    pub reactive: This,
    pub transparency: This,
}

/// A frame whose inputs are copied and whose output is not made yet. Dropped
/// without [`Frame::finish`] (the upscaler failed), it is left out.
pub(crate) struct Frame {
    index: u32,
    numbers: Numbers,
    given: Vec<(&'static str, bool)>,
    entries: Vec<ReadbackEntry>,
}

/// Before the upscaler runs, with its inputs resolved on `list`: their copies,
/// if this dispatch is one to keep. Without `MOTHERCORE_GBUFFER_DUMP` one load.
pub(crate) fn begin(list: &HostList, inputs: &Inputs, numbers: Numbers) -> Option<Frame> {
    dump_dir()?;
    let wanted = frames_wanted();
    if TAKEN.load(Ordering::Relaxed) >= wanted {
        return None;
    }
    let seen = SEEN.fetch_add(1, Ordering::Relaxed) + 1;
    let index = frame_of(seen, min_dispatches(), wanted)?;
    TAKEN.fetch_add(1, Ordering::Relaxed);
    let mut frame = Frame { index, numbers, given: Vec::new(), entries: Vec::new() };
    for (name, resource) in [
        ("color", inputs.color),
        ("depth", inputs.depth),
        ("vectors", inputs.vectors),
        ("exposure", inputs.exposure),
        ("reactive", inputs.reactive),
        ("transparency", inputs.transparency),
    ] {
        frame.given.push((name, !resource.is_null()));
        frame.copy(list, name, resource, None);
    }
    Some(frame)
}

impl Frame {
    fn copy(&mut self, list: &HostList, name: &'static str, resource: This, assumed: Option<u32>) {
        if resource.is_null() {
            return;
        }
        let entry = crate::host::host().and_then(|host| {
            let copy = crate::resource::host_copy(resource)?;
            copy_host_texture_from(&host.device, list, &copy, 0, name.to_owned(), name, resource as usize, assumed)
        });
        match entry {
            Some(entry) => self.entries.push(entry),
            None => tracing::warn!(name, frame = self.index, "gbuffer: a texture of the upscaler's frame was not copied"),
        }
    }

    /// After `upscaler` ran on `list`, before anything else writes `output`:
    /// its copy, and all of it written once the card has run the list. `reset`
    /// is what the upscaler was told, the layer's own resets included.
    pub(crate) fn finish(mut self, list: &HostList, output: This, upscaler: &'static str, reset: bool) {
        // The upscaler wrote it as an unordered access view, whether the list knows or not.
        self.copy(list, "output", output, Some(LAYOUT_UNORDERED_ACCESS));
        let Some(out_dir) = dump_dir() else { return };
        let submitted = Arc::new(AtomicBool::new(false));
        {
            let submitted = Arc::clone(&submitted);
            list.defer_host(move || submitted.store(true, Ordering::Release));
        }
        let (index, textures) = (self.index, self.entries.len());
        list.hold(Box::new(Pending {
            submitted,
            dir: out_dir.join("frames").join(format!("{index:02}")),
            about: About {
                index,
                title_frame: crate::frame::current(),
                upscaler,
                reset,
                numbers: self.numbers,
                given: self.given,
            },
            entries: self.entries,
        }));
        tracing::info!(frame = index, of = frames_wanted(), textures, upscaler, "gbuffer: an upscaled frame is copied");
    }
}

/// What `frame.json` says beside the files.
struct About {
    index: u32,
    title_frame: u64,
    upscaler: &'static str,
    reset: bool,
    numbers: Numbers,
    given: Vec<(&'static str, bool)>,
}

/// Held by the list until the card has run it, as [`PendingDump`].
struct Pending {
    submitted: Arc<AtomicBool>,
    dir: PathBuf,
    about: About,
    entries: Vec<ReadbackEntry>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        if !self.submitted.load(Ordering::Acquire) {
            tracing::warn!(frame = self.about.index, "gbuffer: the list of an upscaled frame never ran; the frame is left out");
            return;
        }
        let dir = std::mem::take(&mut self.dir);
        let entries = std::mem::take(&mut self.entries);
        let about = About {
            given: std::mem::take(&mut self.about.given),
            numbers: self.about.numbers.clone(),
            ..self.about
        };
        let write = move || write_frame(&dir, &about, entries);
        if let Err(e) = std::thread::Builder::new().name("gbuffer-frame".into()).spawn(write) {
            tracing::warn!(error = %e, "gbuffer: failed to spawn a frame's writer thread");
        }
    }
}

fn write_frame(dir: &Path, about: &About, entries: Vec<ReadbackEntry>) {
    if let Err(e) = std::fs::create_dir_all(dir) {
        tracing::warn!(error = %e, dir = %dir.display(), "gbuffer: could not create a frame's folder");
        return;
    }
    let (files, written) = write_entries(dir, entries);
    match std::fs::write(dir.join("frame.json"), frame_json(about, &files)) {
        Ok(()) => tracing::info!(dir = %dir.display(), written, of = files.len(), "gbuffer: an upscaled frame is written"),
        Err(e) => tracing::warn!(error = %e, dir = %dir.display(), "gbuffer: failed to write frame.json"),
    }
}

/// A number JSON can hold: `null` for one that is not finite.
fn number(v: f32) -> String {
    if v.is_finite() { v.to_string() } else { "null".to_owned() }
}

fn pair(v: [f32; 2]) -> String {
    format!("[{}, {}]", number(v[0]), number(v[1]))
}

fn frame_json(about: &About, files: &[ManifestFile]) -> String {
    let n = &about.numbers;
    let mut out = String::with_capacity(4096);
    let _ = writeln!(out, "{{");
    let _ = writeln!(out, "  \"index\": {},", about.index);
    let _ = writeln!(out, "  \"title_frame\": {},", about.title_frame);
    let _ = writeln!(out, "  \"upscaler\": {},", json_escape(about.upscaler));
    let _ = writeln!(out, "  \"context_flags\": {},", n.context_flags);
    let _ = writeln!(out, "  \"render\": [{}, {}],", n.render[0], n.render[1]);
    let _ = writeln!(out, "  \"upscale\": [{}, {}],", n.upscale[0], n.upscale[1]);
    let _ = writeln!(out, "  \"jitter\": {},", pair(n.jitter));
    let _ = writeln!(out, "  \"vectors_scale\": {},", pair(n.vectors_scale));
    let _ = writeln!(out, "  \"pre_exposure\": {},", number(n.pre_exposure));
    let _ = writeln!(out, "  \"frame_ms\": {},", number(n.frame_ms));
    let _ = writeln!(out, "  \"planes\": {},", pair(n.planes));
    let _ = writeln!(out, "  \"fov\": {},", number(n.fov));
    let _ = writeln!(out, "  \"reset_asked\": {},", n.reset_asked);
    let _ = writeln!(out, "  \"reset_given\": {},", about.reset);
    let given: Vec<String> = about.given.iter().map(|(name, given)| format!("{}: {given}", json_escape(name))).collect();
    let _ = writeln!(out, "  \"title_gave\": {{{}}},", given.join(", "));
    format_files_json(&mut out, files);
    let _ = writeln!(out, "}}");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_frame_count_has_a_default_an_off_and_a_most() {
        assert_eq!(parse_frames(None), FRAMES);
        assert_eq!(parse_frames(Some("many")), FRAMES);
        assert_eq!(parse_frames(Some("-1")), FRAMES);
        assert_eq!(parse_frames(Some(" 8 ")), 8);
        assert_eq!(parse_frames(Some("0")), 0);
        assert_eq!(parse_frames(Some("500")), MOST_FRAMES);
    }

    #[test]
    fn the_frames_kept_are_in_a_row_from_the_wait_on() {
        let kept: Vec<_> = (1..=130).filter_map(|seen| Some((seen, frame_of(seen, 120, 4)?))).collect();
        assert_eq!(kept, [(120, 0), (121, 1), (122, 2), (123, 3)]);
        assert_eq!(frame_of(120, 120, 0), None);
    }

    #[test]
    fn the_frame_file_holds_the_dispatch_and_stays_json() {
        let about = About {
            index: 2,
            title_frame: 777,
            upscaler: "DLSS",
            reset: true,
            numbers: Numbers {
                context_flags: 0x29,
                render: [1120, 624],
                upscale: [1920, 1080],
                jitter: [-0.25, 0.125],
                vectors_scale: [1.0, 1.0],
                pre_exposure: 1.0,
                frame_ms: 16.5,
                planes: [f32::INFINITY, 0.1],
                fov: f32::NAN,
                reset_asked: false,
            },
            given: vec![("color", true), ("reactive", false)],
        };
        let json = frame_json(&about, &[]);
        for line in [
            "\"index\": 2,",
            "\"title_frame\": 777,",
            "\"upscaler\": \"DLSS\",",
            "\"context_flags\": 41,",
            "\"jitter\": [-0.25, 0.125],",
            "\"planes\": [null, 0.1],",
            "\"fov\": null,",
            "\"reset_asked\": false,",
            "\"reset_given\": true,",
            "\"title_gave\": {\"color\": true, \"reactive\": false},",
        ] {
            assert!(json.contains(line), "{line} in {json}");
        }
        assert!(json.ends_with("  \"files\": [\n  ]\n}\n"), "{json}");
    }
}
