//! Farad Firmware Security Subsystem

pub mod attributes;
pub mod port_lock;
pub mod vault;

pub use attributes::FileSecurityLevel;
pub use port_lock::set_swd_enabled;

/// Lightweight session lock state backed by the on-die MCU Monotonic Security Vault (`SecVault`).
pub struct PasscodeState {
    pub is_locked: bool,
}

impl PasscodeState {
    pub const fn empty() -> Self {
        Self { is_locked: false }
    }

    pub const fn new() -> Self {
        Self { is_locked: false }
    }

    #[inline(always)]
    pub fn lock(&mut self) {
        self.is_locked = true;
        #[cfg(feature = "passcode")]
        port_lock::set_swd_enabled(false);
    }

    #[inline(always)]
    pub fn unlock(&mut self) {
        self.is_locked = false;
        #[cfg(feature = "passcode")]
        port_lock::set_swd_enabled(true);
    }
}

/// Returns `true` when the on-die `SecVault` has an armed boot passcode.
#[inline(always)]
pub fn is_passcode_set() -> bool {
    #[cfg(feature = "passcode")]
    {
        vault::read_active().is_some_and(|(v, _)| v.is_armed())
    }
    #[cfg(not(feature = "passcode"))]
    {
        false
    }
}

/// Effective storage encryption status after reconciling firmware capabilities with on-flash state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageSecurityStatus {
    Plaintext,
    DeviceBoundActive,
    UnlockedByPasscode,
    LockedByPasscode { encrypted_files: usize },
    EncryptedWithoutEngine { encrypted_files: usize },
}

/// Derive a 128-bit domain-separated per-device key rooted in hardware TRNG `/sys/device.key`
/// (when present on KernFS) mixed with the 96-bit `MCU_UID` via `Ascon-128-MAC`.
/// Never falls back to any hardcoded shared secret.
#[inline(never)]
pub fn derive_device_domain_key(
    filesystem: Option<
        &mut kernfs::KernFS<'_, drivers::py25q16::Py25q16FlashDriver<bsp::FlashBus>>,
    >,
    domain: &[u8; 16],
) -> [u8; 16] {
    let uid = bsp::uid::read_mcu_uid();
    let mut key = [0u8; 16];
    key[..12].copy_from_slice(&uid);
    let mut salt = [0u8; 40];
    let salt_len = if let Some(fs) = filesystem {
        fs.read_file("/sys/device.key", &mut salt).unwrap_or(0)
    } else {
        0
    };
    if salt_len >= 36 {
        let base = if salt_len >= 40 { 8 } else { 4 };
        let mut i = 0;
        while i < 16 {
            key[i] ^= salt[base + i] ^ salt[base + 16 + i];
            i += 1;
        }
    }
    crypto::ascon::Ascon128::new(key).compute_mac(domain, &uid, &salt[..salt_len])
}

static mut CACHED_SEAL_KEY: [u8; 16] = [0u8; 16];
static mut CACHED_SEAL_VALID: bool = false;

/// Pre-compute and cache the 16-byte KRX device seal key once during boot handoff so
/// package validation never re-reads `/sys/device.key` or nests `KernFS` under the loader.
pub fn init_device_seal_key(
    filesystem: &mut kernfs::KernFS<'_, drivers::py25q16::Py25q16FlashDriver<bsp::FlashBus>>,
) {
    let key = derive_device_domain_key(Some(filesystem), b"KERN-KRX-DEVSEAL");
    unsafe {
        *core::ptr::addr_of_mut!(CACHED_SEAL_KEY) = key;
        *core::ptr::addr_of_mut!(CACHED_SEAL_VALID) = true;
    }
}

#[inline(always)]
pub fn cached_device_seal_key() -> Option<[u8; 16]> {
    unsafe {
        if *core::ptr::addr_of!(CACHED_SEAL_VALID) {
            Some(*core::ptr::addr_of!(CACHED_SEAL_KEY))
        } else {
            None
        }
    }
}

/// Counts files marked `ATTR_ENCRYPTED` across mounted storage metadata in a single pass.
#[inline(always)]
pub fn count_encrypted_files<D: kernfs::BlockDevice>(
    filesystem: &mut kernfs::KernFS<'_, D>,
) -> usize {
    filesystem.count_encrypted_files()
}

/// Synchronizes `KernFS` session key/lock state with the active security tier.
pub fn sync_filesystem_security(
    filesystem: &mut kernfs::KernFS<'_, drivers::py25q16::Py25q16FlashDriver<bsp::FlashBus>>,
    state: &PasscodeState,
) -> StorageSecurityStatus {
    if state.is_locked {
        filesystem.lock_session();
        return StorageSecurityStatus::LockedByPasscode {
            encrypted_files: count_encrypted_files(filesystem),
        };
    }

    #[cfg(feature = "secure_fs")]
    {
        ensure_keychain(filesystem);
        let mut fs_key = derive_device_domain_key(Some(filesystem), b"KERN-FS-AEAD-KEY");
        filesystem.set_encryption_key(fs_key);
        fs_key.fill(0);
        if is_passcode_set() {
            StorageSecurityStatus::UnlockedByPasscode
        } else {
            StorageSecurityStatus::DeviceBoundActive
        }
    }

    #[cfg(not(feature = "secure_fs"))]
    {
        let encrypted_files = count_encrypted_files(filesystem);
        if encrypted_files > 0 {
            filesystem.lock_session();
            StorageSecurityStatus::EncryptedWithoutEngine { encrypted_files }
        } else {
            filesystem.unlock_session();
            StorageSecurityStatus::Plaintext
        }
    }
}

/// Applies `ATTR_ENCRYPTED` to small confidential files (`FileSecurityLevel::classify_path`)
/// when `secure_fs` is compiled and unlocked.
pub fn write_classified_file<D: kernfs::BlockDevice>(
    filesystem: &mut kernfs::KernFS<'_, D>,
    path: &str,
    data: &[u8],
) -> Result<(), kernfs::FsError> {
    filesystem.write_file(path, data)?;
    #[cfg(feature = "secure_fs")]
    if FileSecurityLevel::classify_path(path).encrypts_at_rest()
        && data.len() <= 512
        && filesystem.is_session_unlocked()
    {
        let perm = filesystem.get_permission(path).unwrap_or(0);
        if (perm & kernfs::ATTR_ENCRYPTED) == 0 {
            let _ = filesystem.set_permission(path, perm | kernfs::ATTR_ENCRYPTED);
            filesystem.write_file(path, data)?;
        }
    }
    Ok(())
}

/// Formats a human-friendly notification describing why storage access is restricted.
pub fn format_storage_alert_message(
    status: StorageSecurityStatus,
    out: &mut utils::format::InlineStr<88>,
) -> Option<&'static str> {
    out.clear();
    let (title, count, tail) = match status {
        StorageSecurityStatus::LockedByPasscode { encrypted_files: 0 } => (
            "Storage Protected",
            0,
            "Passcode set; flash Passcode build to unlock.",
        ),
        StorageSecurityStatus::LockedByPasscode { encrypted_files } => (
            "Storage Protected",
            encrypted_files,
            " encrypted; passcode unlock disabled.",
        ),
        StorageSecurityStatus::EncryptedWithoutEngine { encrypted_files } => (
            "Encrypted Storage",
            encrypted_files,
            " encrypted; Secure Storage disabled.",
        ),
        _ => return None,
    };
    if count > 0 {
        let mut num_buf = [0u8; 12];
        let _ = out.push_str(gfx::text::format_u32(count as u32, &mut num_buf));
    }
    let _ = out.push_str(tail);
    Some(title)
}

/// Ensures `/sys/device.key` (40 B hardware TRNG salt bound to `MCU_UID`) exists on KernFS.
#[cfg(feature = "secure_fs")]
pub fn ensure_keychain<D: kernfs::BlockDevice>(filesystem: &mut kernfs::KernFS<'_, D>) {
    if filesystem.file_size("/sys/device.key") == Ok(40) {
        return;
    }
    let uid = bsp::uid::read_mcu_uid();
    let mut raw = [0u8; 40];
    raw[..4].copy_from_slice(b"DKY1");
    raw[4] = 2;
    crate::services::trng::fill_bytes(&mut raw[8..24]);
    let mut key16 = [0u8; 16];
    key16[..4].copy_from_slice(b"DKY1");
    key16[4..16].copy_from_slice(&uid);
    let mut nonce = [0u8; 16];
    nonce.copy_from_slice(&raw[8..24]);
    let sig = crypto::ascon::Ascon128::new(key16).compute_mac(&nonce, b"DKY1", &uid);
    raw[24..40].copy_from_slice(&sig);
    let _ = filesystem.write_file("/sys/device.key", &raw);
}

#[cfg(not(feature = "secure_fs"))]
#[inline(always)]
pub fn ensure_keychain<D: kernfs::BlockDevice>(_filesystem: &mut kernfs::KernFS<'_, D>) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storage_alert_formatting_covers_singular_plural_and_unlocked() {
        let mut msg = utils::format::InlineStr::<88>::new();
        assert!(format_storage_alert_message(StorageSecurityStatus::Plaintext, &mut msg).is_none());
        assert!(
            format_storage_alert_message(StorageSecurityStatus::DeviceBoundActive, &mut msg)
                .is_none()
        );
        assert!(
            format_storage_alert_message(StorageSecurityStatus::UnlockedByPasscode, &mut msg)
                .is_none()
        );

        let title = format_storage_alert_message(
            StorageSecurityStatus::LockedByPasscode { encrypted_files: 0 },
            &mut msg,
        );
        assert_eq!(title, Some("Storage Protected"));
        assert!(msg.as_str().contains("flash Passcode build"));

        let title = format_storage_alert_message(
            StorageSecurityStatus::LockedByPasscode { encrypted_files: 1 },
            &mut msg,
        );
        assert_eq!(title, Some("Storage Protected"));
        assert!(msg.as_str().contains("1 encrypted;"));

        let title = format_storage_alert_message(
            StorageSecurityStatus::EncryptedWithoutEngine { encrypted_files: 2 },
            &mut msg,
        );
        assert_eq!(title, Some("Encrypted Storage"));
        assert!(msg.as_str().contains("2 encrypted;"));
    }
}
