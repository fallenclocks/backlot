//! Minimal synthetic AMD64 PE for offline-only qualification tests.
pub fn image() -> [u8; 256] {
    let mut bytes = [0u8; 256];
    bytes[..2].copy_from_slice(b"MZ");
    bytes[60] = 64;
    bytes[64..70].copy_from_slice(b"PE\0\0\x64\x86");
    bytes[88..90].copy_from_slice(b"\x0b\x02");
    bytes
}
