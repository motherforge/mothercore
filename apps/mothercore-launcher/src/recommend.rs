//! Hardware-aware setting recommendations, one-click undo snapshots, and 6 GB VRAM mode
//! for the Mothercore Launcher.

use std::collections::BTreeMap;

/// A single recommended setting change with a plain-language reason.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecommendedChange {
    pub key: &'static str,
    pub value: &'static str,
    pub reason: &'static str,
}

/// A full recommendation bundle for a detected GPU.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recommendation {
    pub summary: &'static str,
    pub changes: Vec<RecommendedChange>,
}

/// Captures previous values of only the keys touched by a recommendation or preset so
/// "Put my settings back" restores the user's prior configuration without clobbering
/// unrelated settings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UndoSnapshot {
    prior: BTreeMap<String, Option<String>>,
}

impl UndoSnapshot {
    /// Records the current values of `keys` from `current` before applying new values.
    pub fn capture<'a>(
        current: &BTreeMap<String, String>,
        keys: impl IntoIterator<Item = &'a str>,
    ) -> Self {
        let mut prior = BTreeMap::new();
        for key in keys {
            prior.insert(key.to_owned(), current.get(key).cloned());
        }
        Self { prior }
    }

    /// Restores every captured key into `target` (removing keys that were previously absent).
    pub fn restore(&self, target: &mut BTreeMap<String, String>) {
        for (key, old) in &self.prior {
            match old {
                Some(val) => {
                    target.insert(key.clone(), val.clone());
                }
                None => {
                    target.remove(key);
                }
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.prior.is_empty()
    }
}

/// One-switch bundle for GPUs with 6 GB VRAM or less.
pub fn low_vram_6gb_changes() -> Vec<RecommendedChange> {
    vec![
        RecommendedChange {
            key: "console",
            value: "series-s",
            reason: "Series S memory footprint fits comfortably in 6 GB VRAM.",
        },
        RecommendedChange {
            key: "resolution",
            value: "1280x720",
            reason: "Keeps render targets and G-buffers within 6 GB.",
        },
        RecommendedChange {
            key: "texture_detail",
            value: "2 levels down",
            reason: "Prevents texture-pool thrashing and blurry pop-in.",
        },
        RecommendedChange {
            key: "traffic_density",
            value: "low",
            reason: "Reduces streamed vehicle geometry and shadow casters.",
        },
    ]
}

/// Builds a hardware recommendation for the given GPU VRAM (in GiB) and vendor.
pub fn for_gpu(vram_gb: u32, is_nvidia: bool) -> Recommendation {
    if vram_gb <= 6 {
        return Recommendation {
            summary: "6 GB or less VRAM detected — Series S low-memory profile recommended.",
            changes: low_vram_6gb_changes(),
        };
    }

    let upscaler = if is_nvidia { "dlss quality" } else { "fsr quality" };
    let upscaler_reason = if is_nvidia {
        "DLSS Quality gives the sharpest image on NVIDIA RTX cards."
    } else {
        "FSR Quality balances sharpness and frame time on non-NVIDIA GPUs."
    };

    if vram_gb <= 8 {
        return Recommendation {
            summary: "8 GB VRAM detected — Series S with Quality upscaling recommended.",
            changes: vec![
                RecommendedChange {
                    key: "console",
                    value: "series-s",
                    reason: "Keeps VRAM headroom on 8 GB cards in dense scenes.",
                },
                RecommendedChange {
                    key: "upscaler",
                    value: upscaler,
                    reason: upscaler_reason,
                },
                RecommendedChange {
                    key: "texture_detail",
                    value: "1 level down",
                    reason: "Avoids mid-cutscene VRAM spills on 8 GB cards.",
                },
                RecommendedChange {
                    key: "frame_generation",
                    value: "off",
                    reason: "Frame generation extra buffers can push 8 GB cards over budget.",
                },
            ],
        };
    }

    Recommendation {
        summary: "12 GB+ VRAM detected — Series X with Quality upscaling recommended.",
        changes: vec![
            RecommendedChange {
                key: "console",
                value: "series-x",
                reason: "Full Series X visual fidelity fits comfortably in 12 GB+ VRAM.",
            },
            RecommendedChange {
                key: "upscaler",
                value: upscaler,
                reason: upscaler_reason,
            },
            RecommendedChange {
                key: "texture_detail",
                value: "full",
                reason: "Enough VRAM for full-resolution streamed textures.",
            },
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recommends_by_vram_tier_and_vendor() {
        let low = for_gpu(6, true);
        assert!(low.changes.iter().any(|c| c.key == "console" && c.value == "series-s"));
        assert!(low.changes.iter().any(|c| c.key == "resolution" && c.value == "1280x720"));

        let mid = for_gpu(8, false);
        assert!(mid.changes.iter().any(|c| c.key == "upscaler" && c.value == "fsr quality"));
        assert!(mid.changes.iter().any(|c| c.key == "frame_generation" && c.value == "off"));

        let high = for_gpu(12, true);
        assert!(high.changes.iter().any(|c| c.key == "console" && c.value == "series-x"));
        assert!(high.changes.iter().any(|c| c.key == "upscaler" && c.value == "dlss quality"));
    }

    #[test]
    fn undo_snapshot_restores_only_captured_keys() {
        let mut settings = BTreeMap::from([
            ("console".to_owned(), "series-x".to_owned()),
            ("unrelated".to_owned(), "keep-me".to_owned()),
        ]);
        let rec = for_gpu(6, true);
        let snap = UndoSnapshot::capture(&settings, rec.changes.iter().map(|c| c.key));
        for c in &rec.changes {
            settings.insert(c.key.to_owned(), c.value.to_owned());
        }
        assert_eq!(settings.get("console").map(String::as_str), Some("series-s"));
        assert_eq!(settings.get("resolution").map(String::as_str), Some("1280x720"));

        snap.restore(&mut settings);
        assert_eq!(settings.get("console").map(String::as_str), Some("series-x"));
        assert!(!settings.contains_key("resolution"));
        assert_eq!(settings.get("unrelated").map(String::as_str), Some("keep-me"));
    }
}
