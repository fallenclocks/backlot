//! Read only the identity-bearing fields of the private converter's RSC8 profiles.
//! Virtual offsets index bounded slices. No resource pointer becomes a host pointer.
//! This is a cold import check, not a general mesh decoder or a registration signal.
use super::package::Texture;
use serde_json::Value;
use zlib_rs::{Inflate, InflateFlush, Status};

fn unpack(stream: &[u8], size: usize) -> Option<Vec<u8>> {
    // size comes from the allowed slot profile, never the file or report.
    let mut raw = vec![0; size + 1];
    let mut decoder = Inflate::new(false, 15);
    let status = decoder
        .decompress(stream, &mut raw, InflateFlush::Finish)
        .ok()?;
    if status != Status::StreamEnd
        || decoder.total_in() != stream.len() as u64
        || decoder.total_out() != size as u64
    {
        return None;
    }
    raw.truncate(size);
    Some(raw)
}

struct System<'a>(&'a [u8]);

impl System<'_> {
    fn word(&self, at: usize) -> Option<u32> {
        Some(u32::from_le_bytes(self.0.get(at..at + 4)?.try_into().ok()?))
    }

    fn wide(&self, at: usize) -> Option<u64> {
        Some(u64::from_le_bytes(self.0.get(at..at + 8)?.try_into().ok()?))
    }

    fn ptr(&self, at: usize, len: usize, align: usize) -> Option<usize> {
        let start = usize::try_from(self.wide(at)?.checked_sub(0x5000_0000)?).ok()?;
        (start >= 64 && start.is_multiple_of(align) && start <= self.0.len().checked_sub(len)?)
            .then_some(start)
    }

    fn array(&self, at: usize, count: usize, stride: usize) -> Option<usize> {
        (self.word(at + 8)? == (count as u32) * 0x10001).then_some(())?;
        self.ptr(at, count * stride, stride)
    }

    fn name(&self, at: usize, expected: &str) -> Option<()> {
        let start = self.ptr(at, expected.len() + 1, 1)?;
        let end = start + expected.len();
        (&self.0[start..end] == expected.as_bytes() && self.0[end] == 0).then_some(())
    }

    fn shader(&self, at: usize, diffuse: &str) -> Option<()> {
        let sh = self.ptr(at, 64, 8)?;
        let textures = self.ptr(sh + 16, 88, 8)?;
        let header = self.ptr(sh + 32, 8 + 61 * 8, 8)?;
        (self.word(header)? == 0x0c000b02 && self.word(header + 4)? == 61).then_some(())?;
        let mut slots = 0u16;
        for i in 0..61 {
            let field = header + 8 + i * 8;
            let info = self.word(field + 4)?;
            if info & 3 != 0 {
                continue;
            }
            let slot = (info >> 2) & 255;
            (slot < 11 && slots & (1 << slot) == 0).then_some(())?;
            slots |= 1 << slot;
            if slot == 0 {
                (self.word(field)? == 0xc8e8c282).then_some(())?;
                self.name(self.ptr(textures, 48, 8)? + 40, diffuse)?;
            }
        }
        (slots == 0x7ff).then_some(())
    }

    fn drawable(&self, key: &str, id: u32, details: &Value) -> Option<()> {
        (self.word(self.array(32, 1, 4)?)? == id).then_some(())?;
        let draw = self.ptr(self.array(48, 1, 8)?, 176, 8)?;
        self.name(draw + 168, &format!("{key}.#dd"))?;
        (self.wide(draw + 24)? == 0 && self.wide(draw + 104)? == 0).then_some(())?;
        let group = self.ptr(draw + 16, 32, 8)?;
        let shaders = self.array(group + 16, 2, 8)?;
        let diffuse = format!("{key}_ab");
        self.shader(shaders, &diffuse)?;
        self.shader(shaders + 8, &diffuse)?;
        for (i, offset) in [80, 88, 96].into_iter().enumerate() {
            let lod = &details["lods"][i];
            let list = self.ptr(draw + offset, 16, 8)?;
            let model = self.ptr(self.array(list, 1, 8)?, 56, 8)?;
            let index = self.ptr(model + 32, 2, 2)?;
            let shader = u16::from_le_bytes(self.0[index..index + 2].try_into().ok()?);
            (shader < 2 && lod["shader"] == shader).then_some(())?;
            let geom = self.ptr(self.array(model + 8, 1, 8)?, 48, 8)?;
            for (at, stride, field) in [(8, 60, "vertices"), (16, 2, "indices")] {
                let buffer = self.ptr(geom + at, 64, 8)?;
                let count = self.word(buffer + 8)?;
                (lod[field] == count && self.word(buffer + 12)? & 0xffff == stride).then_some(())?;
                self.ptr(
                    buffer + 24,
                    (count as usize).checked_mul(stride as usize)?,
                    4,
                )?;
            }
        }
        Some(())
    }

    fn texture(&self, key: &str, id: u32, dxgi: u32) -> Option<()> {
        for (at, expected) in [
            (8, 0x500000f0),
            (0x18, 1),
            (0x20, 0x50000140),
            (0x28, 0x10001),
            (0x30, 0x50000130),
            (0x38, 0x10001),
            (0x68, 0x50000110),
            (0x70, 0x500000a8),
            (0x78, 0x60000000),
            (0xf8, 0x101),
            (0x130, 0x50000040),
            (0x140, u64::from(id)),
        ] {
            (self.wide(at)? == expected).then_some(())?;
        }
        self.name(0x68, key)?;
        (self.word(0x58)? == 0x02000200
            && self.word(0x5c)? == (dxgi << 24 | 0x10001)
            && self.word(0x60)? == 0x8000d
            && self.word(0x64)? == 0x10000)
            .then_some(())
    }
}

pub(super) fn check(
    stream: &[u8],
    slot: usize,
    key: &str,
    id: u32,
    details: &Value,
    source: Option<&Texture>,
) -> Option<()> {
    const SYSTEM: usize = 0x150;
    const PIXELS: usize = 349_520;
    let size = match slot {
        0 => 0x70000,
        2 => 0x40000,
        1 | 3 => SYSTEM + 0x60000,
        _ => return None,
    };
    let raw = unpack(stream, size)?;
    if slot.is_multiple_of(2) {
        return System(&raw).drawable(key, id, details);
    }
    // The converter uses the eight consecutive 512..4 BC7 mips from the body DDS.
    // Compare with the authenticated package, even if the report was rehashed.
    let src = source?;
    (src.width == src.height
        && src.width.is_power_of_two()
        && (512..=2048).contains(&src.width)
        && matches!(src.dxgi, 98 | 99)
        && details["dxgi"] == src.dxgi)
        .then_some(())?;
    System(&raw[..SYSTEM]).texture(key, id, src.dxgi)?;
    let skip = (src.width / 512).ilog2();
    (src.levels >= skip + 8).then_some(())?;
    let offset = (0..skip)
        .map(|i| ((src.width >> i) as usize).pow(2))
        .sum::<usize>();
    let pixels = &raw[SYSTEM..SYSTEM + PIXELS];
    (pixels == src.bytes.get(offset..offset + PIXELS)?
        && pixels.iter().step_by(16).all(|&v| v != 0)
        && raw[SYSTEM + PIXELS..].iter().all(|&v| v == 0))
    .then_some(())
}

#[cfg(test)]
mod tests {
    use super::super::{checked_file, package, Resource};
    use super::*;
    use zlib_rs::{Deflate, DeflateFlush};

    fn compressed(raw: &[u8]) -> Vec<u8> {
        let mut out = vec![0; raw.len() + 1024];
        let mut encoder = Deflate::new(1, false, 15);
        assert_eq!(
            encoder.compress(raw, &mut out, DeflateFlush::Finish),
            Ok(Status::StreamEnd)
        );
        out.truncate(encoder.total_out() as usize);
        out
    }

    #[test]
    fn stream_has_one_exact_bounded_extent() {
        let mut data = compressed(&[1; 4096]);
        assert_eq!(unpack(&data, 4096).unwrap(), [1; 4096]);
        assert!(unpack(&data, 4097).is_none());
        assert!(unpack(&data, 4095).is_none());
        assert!(unpack(&data[..data.len() - 1], 4096).is_none());
        data.push(0);
        assert!(unpack(&data, 4096).is_none());
    }

    fn word(raw: &mut [u8], at: usize, v: u32) {
        raw[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }

    #[test]
    fn diffuse_must_match_package_mips_and_dictionary_entry() {
        let mut raw = vec![0; 0x60150];
        for (at, v) in [
            (8, 0x500000f0),
            (0x18, 1),
            (0x20, 0x50000140),
            (0x28, 0x10001),
            (0x30, 0x50000130),
            (0x38, 0x10001),
            (0x68, 0x50000110),
            (0x70, 0x500000a8),
            (0x78, 0x60000000),
            (0xf8, 0x101),
            (0x130, 0x50000040),
            (0x140, 47),
            (0x58, 0x02000200),
            (0x5c, 0x62010001),
            (0x60, 0x8000d),
            (0x64, 0x10000),
        ] {
            word(&mut raw, at, v);
        }
        raw[0x110..0x114].copy_from_slice(b"test");
        raw[336..336 + 349520].fill(4);
        let mut source = Texture {
            width: 1024,
            height: 1024,
            levels: 9,
            dxgi: 98,
            bytes: vec![4; 1024 * 1024 + 349520],
        };
        source.bytes[..1024 * 1024].fill(7);
        let ok = |raw: &[u8], src: &Texture| {
            check(
                &compressed(raw),
                1,
                "test",
                47,
                &serde_json::json!({"dxgi":98}),
                Some(src),
            )
            .is_some()
        };
        assert!(ok(&raw, &source));
        for at in [0x58, 0x110, 0x140, 336 + 1, 336 + 349519, 336 + 349520] {
            raw[at] ^= 1;
            assert!(!ok(&raw, &source));
            raw[at] ^= 1;
        }
        source.bytes.pop();
        assert!(!ok(&raw, &source));
    }

    #[test]
    fn drawable_checks_the_inner_key_both_shaders_and_lod_buffers() {
        // Minimal synthetic graph with shared model and shader metadata.
        let mut raw = vec![0; 0x40000];
        for (at, target) in [
            (32, 64),
            (48, 72),
            (72, 80),
            (248, 256),
            (96, 288),
            (304, 320),
            (320, 336),
            (328, 400),
            (352, 464),
            (416, 552),
            (368, 640),
            (432, 640),
            (464, 1144),
            (552, 1192),
            (1184, 1240),
            (1232, 1256),
            (160, 1280),
            (168, 1280),
            (176, 1280),
            (1280, 1296),
            (1296, 1304),
            (1312, 1360),
            (1336, 1368),
            (1360, 1376),
            (1384, 1424),
            (1392, 1488),
            (1448, 1552),
            (1512, 1740),
        ] {
            word(&mut raw, at, 0x50000000 + target);
        }
        for at in [40, 56, 1288, 1320] {
            word(&mut raw, at, 0x10001);
        }
        for (at, v) in [
            (64, 47),
            (312, 0x20002),
            (640, 0x0c000b02),
            (644, 61),
            (648, 0xc8e8c282),
            (1432, 3),
            (1436, 60),
            (1496, 3),
            (1500, 2),
        ] {
            word(&mut raw, at, v);
        }
        for i in 0..61 {
            word(&mut raw, 652 + 8 * i, if i < 11 { 4 * i as u32 } else { 1 });
        }
        raw[256..264].copy_from_slice(b"test.#dd");
        for start in [1240, 1256] {
            raw[start..start + 7].copy_from_slice(b"test_ab");
        }
        let lod = serde_json::json!({"shader":0,"vertices":3,"indices":3,"diffuse":"test_ab"});
        let details = serde_json::json!({"lods":[lod,lod,lod],"name":"test.#dd","key":47,
            "shaders":["test_ab","test_ab"]});
        let ok = |raw: &[u8]| {
            let mut data = [0x38435352u32, 162, 0x4000a, 2]
                .map(u32::to_le_bytes)
                .as_flattened()
                .to_vec();
            data.extend(compressed(raw));
            let mut record = Resource {
                bytes: data.len(),
                sha256: package::digest(&data),
                joaat: "0000002f".into(),
                details: details.clone(),
            };
            let valid = checked_file(&data, &record, 2, "test", 47, None);
            if valid {
                assert!(!checked_file(&data, &record, 0, "test", 47, None));
                record.sha256.clear();
                assert!(!checked_file(&data, &record, 2, "test", 47, None));
            }
            valid
        };
        assert!(ok(&raw));
        for at in [40, 64, 256, 648, 1240, 1256, 176, 1368, 1432, 1500, 1519] {
            raw[at] ^= 1;
            assert!(!ok(&raw), "offset {at}");
            raw[at] ^= 1;
        }
    }
}
