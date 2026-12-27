//! Picks the cpuminer-opt build that matches this CPU.
//!
//! cpuminer-opt chooses its SHA-256 code path at compile time, so the image
//! ships one binary per instruction set and the fastest one this CPU can run
//! is selected at startup. Picking a build the CPU cannot run would crash the
//! miner with an illegal instruction, so every required flag is checked.

use std::collections::HashSet;

const BIN_DIR: &str = "/usr/local/bin";

// The avx2 builds are compiled with -march=x86-64-v3 -maes and the avx512
// builds with -march=x86-64-v4 -maes (see Dockerfile). These are the
// /proc/cpuinfo names of every instruction set those flags allow the compiler
// to emit. AES is there because cpuminer-opt's vector code does not compile
// without it.
const X86_V3: [&str; 10] = [
    "avx", "avx2", "bmi1", "bmi2", "f16c", "fma", "abm", "movbe", "xsave", "aes",
];
const X86_V4: [&str; 5] = ["avx512f", "avx512bw", "avx512cd", "avx512dq", "avx512vl"];
// -march=armv8-a+crypto
const ARM_CRYPTO: [&str; 4] = ["aes", "pmull", "sha1", "sha2"];

/// CPU feature names from the first `flags` (x86) or `Features` (ARM) line.
pub fn parse_flags(cpuinfo: &str) -> HashSet<&str> {
    cpuinfo
        .lines()
        .find(|line| line.starts_with("flags") || line.starts_with("Features"))
        .and_then(|line| line.split_once(':'))
        .map(|(_, flags)| flags.split_whitespace().collect())
        .unwrap_or_default()
}

/// Name of the fastest build this CPU can run. `baseline` runs on every CPU
/// of the architecture, so it is the answer whenever anything is uncertain.
pub fn variant(arch: &str, flags: &HashSet<&str>) -> &'static str {
    let has = |required: &[&str]| required.iter().all(|flag| flags.contains(flag));
    match arch {
        "x86_64" if has(&X86_V3) => match (has(&X86_V4), flags.contains("sha_ni")) {
            (true, true) => "avx512-sha",
            (true, false) => "avx512",
            (false, true) => "avx2-sha",
            (false, false) => "avx2",
        },
        "aarch64" if has(&ARM_CRYPTO) => "sha2",
        _ => "baseline",
    }
}

pub fn miner_bin_for(variant: &str) -> String {
    format!("{BIN_DIR}/cpuminer-{variant}")
}

/// The build for the CPU this process runs on.
pub fn detect_miner_bin() -> String {
    let cpuinfo = std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    miner_bin_for(variant(std::env::consts::ARCH, &parse_flags(&cpuinfo)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ZEN3: &str = "processor\t: 0\nmodel name\t: AMD Ryzen 7 5800X\n\
        flags\t\t: fpu sse sse2 ssse3 fma movbe popcnt aes xsave avx f16c abm bmi1 avx2 bmi2 sha_ni\n";
    const HASWELL: &str = "flags\t\t: fpu sse sse2 aes fma movbe xsave avx f16c abm bmi1 avx2 bmi2\n";
    const ICELAKE: &str = "flags\t\t: fpu sse2 aes fma movbe xsave avx f16c abm bmi1 avx2 bmi2 \
        avx512f avx512dq avx512cd avx512bw avx512vl sha_ni\n";
    const SKYLAKE_X: &str = "flags\t\t: fpu sse2 aes fma movbe xsave avx f16c abm bmi1 avx2 bmi2 \
        avx512f avx512dq avx512cd avx512bw avx512vl\n";
    const CORE2: &str = "flags\t\t: fpu sse sse2 ssse3\n";
    const ARM_CRYPTO: &str = "processor\t: 0\nFeatures\t: fp asimd evtstrm aes pmull sha1 sha2 crc32\n";
    const ARM_PLAIN: &str = "Features\t: fp asimd evtstrm crc32 cpuid\n";

    fn pick(arch: &str, cpuinfo: &str) -> &'static str {
        variant(arch, &parse_flags(cpuinfo))
    }

    #[test]
    fn x86_prefers_hardware_sha_on_top_of_the_widest_vectors() {
        assert_eq!(pick("x86_64", ZEN3), "avx2-sha");
        assert_eq!(pick("x86_64", ICELAKE), "avx512-sha");
    }

    #[test]
    fn x86_without_sha_extension_uses_plain_vector_builds() {
        assert_eq!(pick("x86_64", HASWELL), "avx2");
        assert_eq!(pick("x86_64", SKYLAKE_X), "avx512");
    }

    #[test]
    fn x86_falls_back_to_baseline_when_any_required_flag_is_missing() {
        assert_eq!(pick("x86_64", CORE2), "baseline");
        // AVX2 alone is not enough: the avx2 build also uses BMI2, FMA, MOVBE...
        assert_eq!(pick("x86_64", "flags\t: sse2 avx avx2 sha_ni\n"), "baseline");
        // One AVX-512 subset missing: stay on the AVX2 build
        let partial = "flags\t: sse2 aes fma movbe xsave avx f16c abm bmi1 avx2 bmi2 avx512f avx512cd\n";
        assert_eq!(pick("x86_64", partial), "avx2");
    }

    #[test]
    fn x86_vector_builds_need_aes_because_they_are_compiled_with_it() {
        let no_aes = "flags\t: sse2 fma movbe xsave avx f16c abm bmi1 avx2 bmi2 sha_ni\n";
        assert_eq!(pick("x86_64", no_aes), "baseline");
    }

    #[test]
    fn arm_uses_the_sha2_build_only_with_the_full_crypto_extension() {
        assert_eq!(pick("aarch64", ARM_CRYPTO), "sha2");
        assert_eq!(pick("aarch64", ARM_PLAIN), "baseline");
        assert_eq!(pick("aarch64", "Features\t: fp asimd sha2\n"), "baseline");
    }

    #[test]
    fn unknown_cpu_or_unreadable_cpuinfo_is_baseline() {
        assert_eq!(pick("x86_64", ""), "baseline");
        assert_eq!(pick("riscv64", ZEN3), "baseline");
    }

    #[test]
    fn flag_names_must_match_whole_words() {
        // "sha_ni" must not be found inside another flag, nor "sha2" inside "sha256"
        assert_eq!(pick("x86_64", "flags\t: sse2 aes fma movbe xsave avx f16c abm bmi1 avx2 bmi2 xsha_nix\n"), "avx2");
    }

    #[test]
    fn miner_bin_path_carries_the_variant() {
        assert_eq!(miner_bin_for("avx2-sha"), "/usr/local/bin/cpuminer-avx2-sha");
    }
}
