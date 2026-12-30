use std::env;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn git_cmd(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    if out.status.success() {
        let s = String::from_utf8(out.stdout).ok()?.trim().to_string();
        if !s.is_empty() {
            return Some(s);
        }
    }
    None
}

/// Emit `cargo:rerun-if-changed` for the real workspace `.git/HEAD` and its active ref,
/// avoiding nonexistent relative paths that previously forced a full LTO relink on every build.
fn emit_git_rerun_hints(manifest_dir: &Path) {
    let Some(repo_root) = manifest_dir.parent().and_then(Path::parent) else {
        return;
    };
    let git_dir = repo_root.join(".git");
    if !git_dir.is_dir() {
        return;
    }
    let head = git_dir.join("HEAD");
    if head.is_file() {
        println!("cargo:rerun-if-changed={}", head.display());
        if let Ok(contents) = fs::read_to_string(&head) {
            if let Some(ref_rel) = contents.trim().strip_prefix("ref: ") {
                let ref_path = git_dir.join(ref_rel.trim());
                if ref_path.is_file() {
                    println!("cargo:rerun-if-changed={}", ref_path.display());
                }
            }
        }
    }
    let packed_refs = git_dir.join("packed-refs");
    if packed_refs.is_file() {
        println!("cargo:rerun-if-changed={}", packed_refs.display());
    }
}

fn format_utc(epoch_secs: u64) -> (String, String, String) {
    let days = (epoch_secs / 86400) as i64;
    let time_of_day = (epoch_secs % 86400) as u32;
    let hours = time_of_day / 3600;
    let mins = (time_of_day % 3600) / 60;
    let secs_rem = time_of_day % 60;

    let z = days + 719468;
    let era = (if z >= 0 { z } else { z - 146096 }) / 146097;
    let doe = (z - era * 146097) as u32;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };

    let date_str = format!("{:04}-{:02}-{:02}", y, m, d);
    let time_str = format!("{:02}:{:02}:{:02}", hours, mins, secs_rem);
    let stamp = format!("{} {}", date_str, time_str);
    (date_str, time_str, stamp)
}

fn main() {
    let manifest_dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let is_k10pro = env::var_os("CARGO_FEATURE_TARGET_K10PRO").is_some();

    let (default_origin, default_len, default_ram, default_label) = if is_k10pro {
        ("0x08002000", "120K", "16K", "UV-K10 Pro / PY32")
    } else {
        // 118 KB minus top 512 B reserved for on-die A/B Monotonic Security Vault
        ("0x08002800", "120320", "16K", "UV-K1 / PY32")
    };

    let flash_origin = env::var("FARAD_BOARD_FLASH_ORIGIN")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| default_origin.to_string());
    let flash_len = env::var("FARAD_BOARD_FLASH_LEN")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| default_len.to_string());
    let ram_len = env::var("FARAD_BOARD_RAM_LEN")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| default_ram.to_string());
    let target_label = env::var("FARAD_BOARD_LABEL")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| default_label.to_string());

    let memory_x = format!(
        "MEMORY\n{{\n  FLASH (rx) : ORIGIN = {}, LENGTH = {}\n  RAM (rwx)  : ORIGIN = 0x20000000, LENGTH = {}\n}}\n",
        flash_origin, flash_len, ram_len
    );

    // Put `memory.x` in our output directory and ensure it's on the linker search path.
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    File::create(out.join("memory.x"))
        .unwrap()
        .write_all(memory_x.as_bytes())
        .unwrap();
    println!("cargo:rustc-link-search={}", out.display());
    println!("cargo:rerun-if-env-changed=CARGO_FEATURE_TARGET_K10PRO");
    println!("cargo:rerun-if-env-changed=FARAD_BOARD_FLASH_ORIGIN");
    println!("cargo:rerun-if-env-changed=FARAD_BOARD_FLASH_LEN");
    println!("cargo:rerun-if-env-changed=FARAD_BOARD_RAM_LEN");
    println!("cargo:rerun-if-env-changed=FARAD_BOARD_LABEL");
    println!("cargo:rerun-if-env-changed=SOURCE_DATE_EPOCH");
    println!("cargo:rerun-if-changed=memory.x");
    println!("cargo:rerun-if-changed=build.rs");
    emit_git_rerun_hints(&manifest_dir);

    // Capture Git commit hash & branch
    let git_hash =
        git_cmd(&["rev-parse", "--short=7", "HEAD"]).unwrap_or_else(|| "release".to_string());
    let git_branch =
        git_cmd(&["rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_else(|| "head".to_string());
    let git_dirty = Command::new("git")
        .args(["status", "--porcelain"])
        .output()
        .ok()
        .map(|out| !out.stdout.is_empty())
        .unwrap_or(false);

    let full_hash = if git_dirty {
        format!("{}-mod", git_hash)
    } else {
        git_hash
    };

    const MAX_REF_LEN: usize = 21;
    let suffix_len = 1 + full_hash.len();
    let branch_max = MAX_REF_LEN.saturating_sub(suffix_len);
    let git_ref = if branch_max > 0 {
        let b_trunc: String = git_branch.chars().take(branch_max).collect();
        format!("{}-{}", b_trunc, full_hash)
    } else {
        full_hash.chars().take(MAX_REF_LEN).collect()
    };

    // Honor SOURCE_DATE_EPOCH for reproducible builds (reproducible-builds.org)
    let epoch_secs = env::var("SOURCE_DATE_EPOCH")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or_else(|| {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0)
        });

    let (date_str, time_str, stamp_display) = format_utc(epoch_secs);

    println!("cargo:rustc-env=KERN_GIT_HASH={}", full_hash);
    println!("cargo:rustc-env=KERN_GIT_REF={}", git_ref);
    println!("cargo:rustc-env=KERN_BUILD_EPOCH={}", epoch_secs);
    println!("cargo:rustc-env=KERN_BUILD_DATE={}", date_str);
    println!("cargo:rustc-env=KERN_BUILD_TIME={}", time_str);
    println!("cargo:rustc-env=KERN_BUILD_STAMP={}", stamp_display);
    println!(
        "cargo:rustc-env=FARAD_ABOUT_TEXT=Farad\nBuild: {}\nGit: {}\nTarget: {}",
        date_str, full_hash, target_label
    );
}
