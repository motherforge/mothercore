//! Samplers as the host describes them, from the console's sampler
//! description (`CreateSamplerX`), which names the hardware's sampler
//! fields. (Immediate samplers in shader code come decoded with the
//! translation.)

use windows::Win32::Graphics::Direct3D12::*;

/// The fields both forms share.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Fields {
    /// Point 0, bilinear 1, anisotropic point 2, anisotropic bilinear 3.
    mag: u32,
    min: u32,
    /// None 0, point 1, linear 2.
    mip: u32,
    /// Plain 0, minimum 1, maximum 2.
    mode: u32,
    /// Host address modes.
    address: [u32; 3],
    anisotropy: u32,
    /// Host comparison function.
    compare: u32,
    min_lod: f32,
    max_lod: f32,
    bias: f32,
    border: [f32; 4],
}

impl Fields {
    fn host(&self) -> D3D12_SAMPLER_DESC {
        let linear = |f: u32| u32::from(f == 1 || f == 3);
        let aniso = self.mag >= 2 || self.min >= 2;
        // The console compares when the instruction says so, with the
        // sampler's function; the host needs a comparison sampler for that.
        // A sampler given a real test (less ... greater-or-equal) is one;
        // never, always and none are plain samplers.
        const LESS: u32 = 2;
        const GREATER_EQUAL: u32 = 7;
        let compares = (LESS..=GREATER_EQUAL).contains(&self.compare);
        let reduction = match self.mode {
            1 => 2,
            2 => 3,
            _ => u32::from(compares),
        };
        let filter = if aniso {
            0x55
        } else {
            linear(self.min) << 4 | linear(self.mag) << 2 | u32::from(self.mip == 2)
        };
        D3D12_SAMPLER_DESC {
            Filter: D3D12_FILTER((reduction << 7 | filter) as i32),
            AddressU: D3D12_TEXTURE_ADDRESS_MODE(self.address[0] as i32),
            AddressV: D3D12_TEXTURE_ADDRESS_MODE(self.address[1] as i32),
            AddressW: D3D12_TEXTURE_ADDRESS_MODE(self.address[2] as i32),
            MipLODBias: self.bias,
            MaxAnisotropy: if aniso {
                self.anisotropy.clamp(1, 16)
            } else {
                1
            },
            ComparisonFunc: D3D12_COMPARISON_FUNC(self.compare.max(1) as i32),
            BorderColor: self.border,
            MinLOD: self.min_lod,
            // Without a mip filter the console samples mip 0 only.
            MaxLOD: if self.mip == 0 {
                self.min_lod
            } else {
                self.max_lod
            },
        }
    }
}

// The title's upscaler LOD bias.
// Ported from JIANGCHE (https://git.gtahub.st/error_890/JIANGCHE), commit
// `4e0514678fa4803de2931100ca6ba6734fe3c1b1`,
// `engine/crates/larp-gpu/src/sampler.rs`, GPL-3.0-or-later. By ilovetoscam
// (VODKA #1099), the softer choice by PowerGame2002 (VODKA #3853).

/// What becomes of the bias the title sets for its upscaler: the second LOD
/// bias word of its samplers (word 12).
///
/// The title leaves the first (word 11) at 0 and writes
/// `log2(render / output) - 1` into word 12 of its material samplers, for
/// every upscaler, its own included. Without it, materials are sampled for the
/// render size and look blurry once upscaled. The title makes these samplers
/// again when the render scale changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UpscalerBias {
    /// Word 12 as the title gives it.
    Sharp,
    /// One level softer and never above 0: fine repeating textures shimmer
    /// less.
    Soft,
    /// Word 12 ignored.
    Off,
}

impl UpscalerBias {
    /// The mode a value names, `None` for one that names none.
    fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "sharp" | "1" | "on" | "true" | "yes" => Some(Self::Sharp),
            "soft" => Some(Self::Soft),
            "off" | "0" | "false" | "no" => Some(Self::Off),
            _ => None,
        }
    }

    /// What this mode makes of word 12, within the console field's signed 1.4
    /// range. Only a negative value is the upscaler's; a positive one is a
    /// sampler's own blur.
    fn of(self, secondary: f32) -> f32 {
        let given = if secondary.is_finite() { secondary } else { 0.0 };
        let taken = match self {
            Self::Off => return 0.0,
            // Before the clamp, so that a third of the output gives log2(1/3).
            Self::Soft if given < 0.0 => (given + 1.0).min(0.0),
            Self::Sharp | Self::Soft => given,
        };
        taken.clamp(-2.0, 31.0 / 16.0)
    }
}

/// `MOTHERCORE_TEXTURE_SHARPNESS`: `sharp` (the default), `soft` or `off`.
fn upscaler_bias() -> UpscalerBias {
    static MODE: std::sync::OnceLock<UpscalerBias> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| {
        let value = std::env::var("MOTHERCORE_TEXTURE_SHARPNESS").ok().filter(|v| !v.trim().is_empty());
        let mode = value.as_deref().map_or(Some(UpscalerBias::Sharp), UpscalerBias::parse).unwrap_or_else(|| {
            tracing::warn!(?value, "sampler: MOTHERCORE_TEXTURE_SHARPNESS is not sharp, soft or off; sharp is used");
            UpscalerBias::Sharp
        });
        tracing::info!(?mode, "sampler: the title's upscaler LOD bias (MOTHERCORE_TEXTURE_SHARPNESS)");
        mode
    })
}

/// The title's two bias fields as one, in the host's range.
fn level_bias(primary: f32, secondary: f32, mode: UpscalerBias) -> f32 {
    let primary = if primary.is_finite() { primary } else { 0.0 };
    let secondary = mode.of(secondary);
    let sum = if secondary == 0.0 { primary } else { primary + secondary };
    sum.clamp(D3D12_MIP_LOD_BIAS_MIN, D3D12_MIP_LOD_BIAS_MAX)
}

/// The console's sampler description (27 words): flags, magnification,
/// minification, mip and depth filters, filter mode, three address modes,
/// minimum and maximum LOD, LOD bias, secondary bias, anisotropy, its bias
/// and threshold, comparison, border color, then tuning words.
pub(crate) fn console(words: &[u32; 27]) -> D3D12_SAMPLER_DESC {
    console_with(words, upscaler_bias())
}

/// [`console`] with the upscaler bias mode given.
fn console_with(words: &[u32; 27], mode: UpscalerBias) -> D3D12_SAMPLER_DESC {
    let f = |i: usize| f32::from_bits(words[i]);
    Fields {
        mag: words[1],
        min: words[2],
        mip: words[3],
        mode: words[5],
        address: [words[6], words[7], words[8]],
        min_lod: f(9),
        max_lod: f(10),
        bias: level_bias(f(11), f(12), mode),
        anisotropy: words[13],
        compare: words[16],
        border: [f(17), f(18), f(19), f(20)],
    }
    .host()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODES: [UpscalerBias; 3] = [UpscalerBias::Sharp, UpscalerBias::Soft, UpscalerBias::Off];

    #[test]
    fn both_bias_words_make_the_level_bias() {
        let mut words = [0; 27];
        for (primary, secondary, sharp, soft, off) in [
            (0.0f32, -1.5f32, -1.5f32, -0.5f32, 0.0f32),
            (-0.25, -2.0, -2.25, -1.25, -0.25),
            (1.0, 31.0 / 16.0, 2.9375, 2.9375, 1.0),
            (f32::NAN, -4.0, -2.0, -2.0, 0.0),
            (0.5, f32::INFINITY, 0.5, 0.5, 0.5),
            (15.0, 1.0, D3D12_MIP_LOD_BIAS_MAX, D3D12_MIP_LOD_BIAS_MAX, 15.0),
        ] {
            words[11] = primary.to_bits();
            words[12] = secondary.to_bits();
            for (mode, expected) in MODES.into_iter().zip([sharp, soft, off]) {
                assert_eq!(console_with(&words, mode).MipLODBias, expected, "{mode:?} {primary} {secondary}");
            }
        }
    }

    #[test]
    fn each_mode_follows_the_render_scale() {
        for (scale, sharp, soft) in [(1.0f32, -1.0f32, 0.0f32), (2.0 / 3.0, -1.585, -0.585), (0.5, -2.0, -1.0), (1.0 / 3.0, -2.0, -1.585)] {
            for (mode, expected) in MODES.into_iter().zip([sharp, soft, 0.0]) {
                let bias = level_bias(0.0, scale.log2() - 1.0, mode);
                assert!((bias - expected).abs() < 1e-3, "{mode:?} at {scale}: {bias}");
            }
        }
    }

    #[test]
    fn the_switch_names_three_modes() {
        assert_eq!(UpscalerBias::parse(" Sharp "), Some(UpscalerBias::Sharp));
        assert_eq!(UpscalerBias::parse("SOFT"), Some(UpscalerBias::Soft));
        assert_eq!(UpscalerBias::parse("0"), Some(UpscalerBias::Off));
        assert_eq!(UpscalerBias::parse("softer"), None);
    }
}
