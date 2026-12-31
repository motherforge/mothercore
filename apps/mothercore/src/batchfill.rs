//! The title's fill of its batch lists with plain stores
//! (`MOTHERCORE_BATCH_FILL`: on unless `0` or `off`).
//!
//! For each batch of instances the card culls, the title writes one 32-bit
//! number N times, once for each 64 instances. Its compiler made one loop of
//! that which stores eight numbers a turn through a mask, and works the mask
//! out again every turn, also where all eight are written. A masked store is
//! slow on AMD's processors, and the list lies in memory the card reads.
//!
//! The loop here writes the same number to the same places: eight at a time
//! while eight are left, then one at a time, nothing at or past N. It stands
//! in the bytes of the title's own loop, so no call and nothing of ours is
//! on the way. Everything the title's loop leaves in a register is written
//! again before it is read: RAX by the instruction after the loop, RDX, R8
//! and the vector registers by the next batch's set-up; RCX (N) and R14 (the
//! place) stay as they were.
//!
//! The whole stretch, set-up and way out with it, is compared with the
//! build's before anything is written.

/// The build whose places these are, by the start of its hash.
const BUILD_1_0_2_1: &str = "b99f876b74d4a77f";

/// The stretch compared: from the set-up to the instruction both arms (N = 0
/// too) go on at.
const STRETCH: usize = 0x025D_8888;
const STRETCH_LEN: usize = 157;
/// Its FNV-1a checksum.
const STRETCH_SUM: u64 = 0x5CCE_7079_50D7_7DB5;
/// The title's loop, entered here only: from the set-up before it and by its
/// own last branch, which goes with it.
const LOOP: usize = 0x025D_88CD;
/// What is written: whole instructions of the title's loop.
const WRITTEN: usize = 50;

/// At the loop: the number eight times in YMM0, N in RCX (1 or more,
/// zero-extended), the place in R14, 0 in RAX.
const PLAIN: [u8; 42] = [
    0x89, 0xCA, // mov edx, ecx
    // eight:
    0x48, 0x83, 0xEA, 0x08, // sub rdx, 8
    0x72, 0x0C, // jb rest
    0xC4, 0xC1, 0x7E, 0x7F, 0x04, 0x86, // vmovdqu [r14+rax*4], ymm0
    0x48, 0x83, 0xC0, 0x08, // add rax, 8
    0xEB, 0xEE, // jmp eight
    // rest:
    0x48, 0x83, 0xC2, 0x08, // add rdx, 8
    0x74, 0x0E, // je out
    // one:
    0xC4, 0xC1, 0x79, 0x7E, 0x04, 0x86, // vmovd [r14+rax*4], xmm0
    0x48, 0xFF, 0xC0, // inc rax
    0x48, 0xFF, 0xCA, // dec rdx
    0x75, 0xF2, // jne one
    // out:
    0xEB, 0x2E, // jmp to the end of the stretch
];

/// The bytes over the start of the title's loop: ours, then `int3`.
fn plain() -> [u8; WRITTEN] {
    let mut new = [0xCC; WRITTEN];
    new[..PLAIN.len()].copy_from_slice(&PLAIN);
    new
}

fn sum(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xCBF2_9CE4_8422_2325, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01B3))
}

fn asked(value: Option<&str>) -> bool {
    value.map(str::trim).is_none_or(|v| v != "0" && !v.eq_ignore_ascii_case("off"))
}

/// Writes the loop, on the build it is for. Call before the title runs.
pub fn install(blake3_hex: &str, base: usize) {
    if !asked(std::env::var("MOTHERCORE_BATCH_FILL").ok().as_deref()) {
        tracing::info!("batch lists: the title's own fill (MOTHERCORE_BATCH_FILL=0)");
        return;
    }
    if !blake3_hex.to_ascii_lowercase().starts_with(BUILD_1_0_2_1) {
        return;
    }
    // SAFETY: the image of the build the places are of, mapped whole at `base`.
    let stretch = unsafe { std::slice::from_raw_parts((base + STRETCH) as *const u8, STRETCH_LEN) };
    if sum(stretch) != STRETCH_SUM {
        tracing::warn!("batch lists: title+{STRETCH:#x} is not the build's code; the title's own fill");
        return;
    }
    let old = stretch[LOOP - STRETCH..][..WRITTEN].to_vec();
    // SAFETY: whole instructions just compared, entered at their first only,
    // and no title thread runs yet.
    match unsafe { mothercore_loader::patch(base + LOOP, &old, &plain()) } {
        Ok(()) => tracing::info!("batch lists: filled with plain stores (MOTHERCORE_BATCH_FILL=0: the title's own fill)"),
        Err(error) => tracing::warn!(%error, "batch lists: the title's own fill"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc};

    /// `body` as a function `(place, count, number)`: the registers set up as
    /// at the title's loop, R14 kept, and a return at the stretch's end.
    fn callable(body: &[u8]) -> extern "system" fn(*mut u32, u32, u32) {
        let mut code: Vec<u8> = vec![
            0x41, 0x56, // push r14
            0x49, 0x89, 0xCE, // mov r14, rcx
            0x89, 0xD1, // mov ecx, edx
            0xC4, 0xC1, 0x79, 0x6E, 0xC0, // vmovd xmm0, r8d
            0xC4, 0xE2, 0x7D, 0x58, 0xC0, // vpbroadcastd ymm0, xmm0
            0x31, 0xC0, // xor eax, eax
        ];
        code.extend_from_slice(body);
        // The loop leaves to `LOOP + 88`, the end of the stretch.
        code.resize(code.len() - body.len() + (STRETCH + STRETCH_LEN - LOOP), 0xCC);
        code.extend_from_slice(&[0xC5, 0xF8, 0x77, 0x41, 0x5E, 0xC3]); // vzeroupper; pop r14; ret
        // SAFETY: a page of our own, large enough, filled before it is run.
        unsafe {
            let page = VirtualAlloc(std::ptr::null(), 4096, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE).cast::<u8>();
            assert!(!page.is_null() && code.len() < 4096);
            std::ptr::copy_nonoverlapping(code.as_ptr(), page, code.len());
            std::mem::transmute::<*mut u8, extern "system" fn(*mut u32, u32, u32)>(page)
        }
    }

    #[test]
    fn every_count_is_written_whole_and_nothing_beside_it() {
        if !std::arch::is_x86_feature_detected!("avx2") {
            return;
        }
        let fill = callable(&plain());
        for count in 1..=200u32 {
            let mut list = vec![0xDEAD_BEEFu32; 256];
            fill(list[20..].as_mut_ptr(), count, 0x1234_5678 + count);
            let end = 20 + count as usize;
            assert!(list[20..end].iter().all(|&n| n == 0x1234_5678 + count), "{count}");
            assert!(list[..20].iter().chain(&list[end..]).all(|&n| n == 0xDEAD_BEEF), "{count}: beside the list");
        }
    }

    #[test]
    fn the_way_out_is_the_stretch_s_end() {
        let from = PLAIN.len();
        let far = usize::from(PLAIN[from - 1]);
        assert_eq!(LOOP + from + far, STRETCH + STRETCH_LEN);
        assert!(PLAIN.len() <= WRITTEN);
    }

    #[test]
    fn the_switch_is_on_unless_told() {
        assert!(asked(None) && asked(Some("1")));
        assert!(!asked(Some("0")) && !asked(Some(" off ")));
    }
}
