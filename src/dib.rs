//! Decoding of a clipboard DIB (the contents of `CF_DIB` / `CF_DIBV5`) into BGRA pixels.
//!
//! Only uncompressed 24- and 32-bit bitmaps are understood, which is what screenshots and
//! "copy image" produce. Transparency is flattened onto white, because the result is shown in an
//! opaque window.

/// A decoded bitmap: top-down BGRA rows with every alpha byte 255.
pub struct Decoded {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u8>,
}

/// The largest side accepted, in pixels.
const MAX_SIDE: usize = 16_384;

fn read_u32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn read_u16(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

/// One color channel of `pixel`, scaled to 0..=255; a missing mask reads as fully on.
fn channel(pixel: u32, mask: u32) -> u8 {
    if mask == 0 {
        return 255;
    }
    let shift = mask.trailing_zeros();
    let bits = (mask >> shift).count_ones();
    let value = (pixel & mask) >> shift;
    if bits >= 8 {
        (value >> (bits - 8)) as u8
    } else {
        (value * 255 / ((1 << bits) - 1)) as u8
    }
}

pub fn decode(bytes: &[u8]) -> Option<Decoded> {
    const BI_RGB: u32 = 0;
    const BI_BITFIELDS: u32 = 3;
    const BI_ALPHABITFIELDS: u32 = 6;
    let header = read_u32(bytes, 0)? as usize;
    if header < 40 {
        return None;
    }
    let width = read_u32(bytes, 4)? as i32;
    let raw_height = read_u32(bytes, 8)? as i32;
    let bits = usize::from(read_u16(bytes, 14)?);
    let compression = read_u32(bytes, 16)?;
    let colors_used = read_u32(bytes, 32)? as usize;
    if width <= 0 || raw_height == 0 || !matches!(bits, 24 | 32) {
        return None;
    }
    let (width, height) = (width as usize, raw_height.unsigned_abs() as usize);
    if width > MAX_SIDE || height > MAX_SIDE {
        return None;
    }
    // Default layout: B, G, R and an unused or alpha byte.
    let (mut red, mut green, mut blue, mut alpha) = (0x00FF_0000, 0x0000_FF00, 0x0000_00FF, 0);
    let mut offset = header;
    match compression {
        BI_RGB => {}
        BI_BITFIELDS | BI_ALPHABITFIELDS => {
            if header >= 52 {
                // V3 and later headers carry the masks themselves.
                (red, green, blue) = (
                    read_u32(bytes, 40)?,
                    read_u32(bytes, 44)?,
                    read_u32(bytes, 48)?,
                );
                if header >= 56 {
                    alpha = read_u32(bytes, 52)?;
                }
            } else {
                (red, green, blue) = (
                    read_u32(bytes, header)?,
                    read_u32(bytes, header + 4)?,
                    read_u32(bytes, header + 8)?,
                );
                offset += 12;
                if compression == BI_ALPHABITFIELDS {
                    alpha = read_u32(bytes, header + 12)?;
                    offset += 4;
                }
            }
        }
        _ => return None,
    }
    offset += colors_used * 4;
    let stride = (width * bits).div_ceil(32) * 4;
    let rows = bytes.get(offset..offset.checked_add(stride.checked_mul(height)?)?)?;
    let top_down = raw_height < 0;
    let flatten = |color: u8, opacity: u32| {
        ((u32::from(color) * opacity + 255 * (255 - opacity) + 127) / 255) as u8
    };
    let mut pixels = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        let source = if top_down { y } else { height - 1 - y };
        let row = &rows[source * stride..(source + 1) * stride];
        for x in 0..width {
            let (b, g, r, a) = if bits == 24 {
                (row[x * 3], row[x * 3 + 1], row[x * 3 + 2], 255)
            } else {
                let pixel = u32::from_le_bytes(row[x * 4..x * 4 + 4].try_into().ok()?);
                (
                    channel(pixel, blue),
                    channel(pixel, green),
                    channel(pixel, red),
                    channel(pixel, alpha),
                )
            };
            let opacity = u32::from(a);
            pixels.extend_from_slice(&[
                flatten(b, opacity),
                flatten(g, opacity),
                flatten(r, opacity),
                255,
            ]);
        }
    }
    Some(Decoded {
        width,
        height,
        pixels,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(width: i32, height: i32, bits: u16, compression: u32, size: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&size.to_le_bytes());
        bytes.extend_from_slice(&width.to_le_bytes());
        bytes.extend_from_slice(&height.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&bits.to_le_bytes());
        bytes.extend_from_slice(&compression.to_le_bytes());
        bytes.resize(size as usize, 0);
        bytes
    }

    #[test]
    fn a_bottom_up_32_bit_bitmap_is_flipped_and_made_opaque() {
        let mut bytes = header(2, 2, 32, 0, 40);
        // Bottom row first: blue then green; then the top row: red, white.
        bytes.extend_from_slice(&[255, 0, 0, 0, 0, 255, 0, 0, 0, 0, 255, 0, 255, 255, 255, 0]);
        let image = decode(&bytes).unwrap();
        assert_eq!((image.width, image.height), (2, 2));
        assert_eq!(
            image.pixels,
            [0, 0, 255, 255, 255, 255, 255, 255, 255, 0, 0, 255, 0, 255, 0, 255]
        );
    }

    #[test]
    fn a_top_down_24_bit_bitmap_skips_the_row_padding() {
        let mut bytes = header(1, -2, 24, 0, 40);
        // Each 3-byte row is padded to 4 bytes.
        bytes.extend_from_slice(&[1, 2, 3, 0, 4, 5, 6, 0]);
        let image = decode(&bytes).unwrap();
        assert_eq!(image.pixels, [1, 2, 3, 255, 4, 5, 6, 255]);
    }

    #[test]
    fn transparency_is_flattened_onto_white() {
        let mut bytes = header(2, -1, 32, 3, 124);
        // V5 masks: R, G, B, A.
        for (at, mask) in [
            (40, 0x00FF_0000u32),
            (44, 0x0000_FF00),
            (48, 0x0000_00FF),
            (52, 0xFF00_0000),
        ] {
            bytes[at..at + 4].copy_from_slice(&mask.to_le_bytes());
        }
        // Opaque black, fully transparent black.
        bytes.extend_from_slice(&[0, 0, 0, 255, 0, 0, 0, 0]);
        let image = decode(&bytes).unwrap();
        assert_eq!(image.pixels, [0, 0, 0, 255, 255, 255, 255, 255]);
    }

    #[test]
    fn masks_after_a_plain_header_are_honored() {
        let mut bytes = header(1, -1, 32, 3, 40);
        // RGB masks follow the 40-byte header: red is the low byte here, so B and R trade places.
        for mask in [0x0000_00FFu32, 0x0000_FF00, 0x00FF_0000] {
            bytes.extend_from_slice(&mask.to_le_bytes());
        }
        bytes.extend_from_slice(&[10, 20, 30, 0]);
        let image = decode(&bytes).unwrap();
        assert_eq!(image.pixels, [30, 20, 10, 255]);
    }

    #[test]
    fn truncated_unsupported_or_absurd_bitmaps_are_rejected() {
        let mut short = header(4, 4, 32, 0, 40);
        short.extend_from_slice(&[0; 8]);
        assert!(decode(&short).is_none());
        assert!(decode(&header(2, 2, 8, 0, 40)).is_none());
        assert!(decode(&header(2, 2, 32, 1, 40)).is_none());
        assert!(decode(&header(100_000, 2, 32, 0, 40)).is_none());
        assert!(decode(&[1, 2, 3]).is_none());
    }
}
