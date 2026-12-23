//! The release check's manifest (`emit::key`): its text, and the host settings it names
//! profiles by.
//!
//! Here, not in `src/`: `emit/key.rs` is among the translator's sources, and a test added to
//! it would make every manifest stale.

use mothercore_shader::emit::key::{self, Manifest, Profile};

fn sample() -> Manifest {
    Manifest {
        sources: "aa11".into(),
        baseline: "bb22".into(),
        epoch: 3,
        profiles: vec![
            Profile { name: "amd".into(), signature: "s1".into(), settings: "wave=64 amd=1".into() },
            Profile { name: "nvidia".into(), signature: "s2".into(), settings: "wave=32 nvidia=1 X=\"a b\"".into() },
        ],
        programs: vec![(0x0000_0000_0000_0001, 0), (0x00ff_0000_0000_0000, 3), (0xffff_ffff_ffff_ffff, 1)],
    }
}

#[test]
fn a_manifest_reads_back_what_it_wrote() {
    let m = sample();
    let text = m.render();
    assert_eq!(Manifest::parse(&text), m);
    // A program at epoch 0 is listed without one.
    assert!(text.lines().any(|l| l == "0000000000000001"));
    assert!(text.lines().any(|l| l == "00ff000000000000 3"));
    // CRLF line ends read the same.
    assert_eq!(Manifest::parse(&text.replace('\n', "\r\n")), m);
}

#[test]
fn a_damaged_manifest_verifies_nothing() {
    let text = sample().render();
    for damaged in [
        text.replace("format 1", "format 2"),
        text.replace("format 1\n", ""),
        text.replace("00ff000000000000 3", "00ff000000000000 three"),
        text.replace("00ff000000000000 3", "00ff00000000000 3"),
        text.replace("epoch 3", "epoch x"),
        format!("{text}something else\n"),
        // Out of order.
        text.replace("0000000000000001\n", "") + "0000000000000001\n",
    ] {
        assert_eq!(Manifest::parse(&damaged), Manifest::default(), "{damaged}");
    }
}

#[test]
fn lookups_and_counts() {
    let m = sample();
    assert_eq!(m.epoch_of(1), Some(0));
    assert_eq!(m.epoch_of(0x00ff_0000_0000_0000), Some(3));
    assert_eq!(m.epoch_of(2), None);
    assert_eq!(m.changed(), vec![(1, 1), (3, 1)]);
    assert!(m.holds_for("aa11", "s2"));
    assert!(!m.holds_for("aa12", "s2"));
    assert!(!m.holds_for("aa11", "s3"));
    assert!(!Manifest::default().holds_for("", ""));
}

#[test]
fn the_manifest_in_the_tree_parses() {
    let m = Manifest::parse(key::MANIFEST);
    for p in &m.profiles {
        assert!(!p.name.is_empty() && p.signature.len() == 32, "{p:?}");
        // Each profile's signature is the one of its settings.
        assert_eq!(key::signature_of(&p.settings), p.signature, "{p:?}");
    }
    let names: std::collections::HashSet<_> = m.profiles.iter().map(|p| &p.name).collect();
    assert_eq!(names.len(), m.profiles.len(), "a profile named twice");
}

#[test]
fn the_host_settings_name_every_switch_and_follow_the_host() {
    let settings = key::host_settings();
    for name in mothercore_shader::SWITCHES {
        assert!(settings.contains(&format!(" {name}=")), "{name} missing from {settings}");
    }
    // The later switches, unset, leave the settings as they were.
    for name in mothercore_shader::LATER_SWITCHES {
        if std::env::var_os(name).is_none() {
            assert!(!settings.contains(&format!(" {name}=")), "{name} in {settings}");
        }
    }
    let before = key::host_signature();
    mothercore_shader::emit::set_host_nvidia(true);
    let nvidia = key::host_signature();
    mothercore_shader::emit::set_host_nvidia(false);
    assert_ne!(before, nvidia);
    assert_eq!(key::host_signature(), before);
}

/// Variables the crate reads that are in [`key::host_settings`] by what they come out as.
const KEYED_BY_VALUE: &[&str] =
    &["MOTHERCORE_HOST_FLOAT", "MOTHERCORE_NO_LIVE_QUADS", "MOTHERCORE_RT_OMM", "MOTHERCORE_RT_OMM_REPLACE"];
/// Variables the crate reads that change no translation: logs, tests, the validator and the
/// micromap bake.
const NOT_TRANSLATION: &[&str] = &[
    "MOTHERCORE_D3D12_DEBUG",
    "MOTHERCORE_DXIL",
    "MOTHERCORE_HW_RT_WHY",
    "MOTHERCORE_RT_OMM_FORMAT",
    "MOTHERCORE_RT_OMM_LEVEL",
    "MOTHERCORE_TEST_GBV",
    "MOTHERCORE_WARP",
];

/// Every variable a source of the crate reads is in the cache's key, or listed above as one
/// that needs no place there.
#[test]
fn every_variable_the_translator_reads_is_keyed() {
    use mothercore_shader::{LATER_SWITCHES, SWITCHES, aux_sources, scoped_sources, sources};
    let known = [SWITCHES, LATER_SWITCHES, KEYED_BY_VALUE, NOT_TRANSLATION].concat();
    let mut read = std::collections::BTreeSet::new();
    for source in [sources(), scoped_sources(), aux_sources()].concat() {
        for line in source.lines().filter(|l| l.contains("env::var") || l.contains("windows_switch(")) {
            read.extend(line.split('"').filter(|w| w.starts_with("MOTHERCORE_")));
        }
    }
    assert!(read.contains("MOTHERCORE_HW_RT") && read.contains("MOTHERCORE_HW_RT_LIFT"), "{read:?}");
    let missing: Vec<_> = read.iter().filter(|v| !known.contains(v)).collect();
    assert!(missing.is_empty(), "read by the translator, not in its key: {missing:?}");
}

#[test]
fn the_program_hash_is_the_one_the_logs_name() {
    let bytes = b"DXBC and the rest";
    let hex = blake3::hash(bytes).to_hex();
    assert_eq!(format!("{:016x}", key::program_hash(bytes)), &hex[..16]);
}
