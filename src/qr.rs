//! Reading QR codes out of a screenshot.

/// Every QR code found in BGRA `pixels`, as decoded text without duplicates. Dark-on-light and
/// light-on-dark codes are both tried, and a small picture is enlarged first.
pub fn scan(pixels: &[u8], width: usize, height: usize) -> Vec<String> {
    if width < 21 || height < 21 || pixels.len() < width * height * 4 {
        return Vec::new();
    }
    let gray: Vec<u8> = pixels[..width * height * 4]
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| ((u32::from(p[2]) * 77 + u32::from(p[1]) * 150 + u32::from(p[0]) * 29) >> 8) as u8)
        .collect();
    let mut found = decode(&gray, width, height);
    if found.is_empty() {
        let inverted: Vec<u8> = gray.iter().map(|&v| 255 - v).collect();
        found = decode(&inverted, width, height);
    }
    if found.is_empty() && width.max(height) < 400 {
        // Codes cut out of a small picture have modules only a pixel or two wide.
        let (big_w, big_h) = (width * 2, height * 2);
        let big: Vec<u8> = (0..big_h)
            .flat_map(|y| (0..big_w).map(move |x| (x, y)))
            .map(|(x, y)| gray[(y / 2) * width + x / 2])
            .collect();
        found = decode(&big, big_w, big_h);
        if found.is_empty() {
            let inverted: Vec<u8> = big.iter().map(|&v| 255 - v).collect();
            found = decode(&inverted, big_w, big_h);
        }
    }
    let mut unique = Vec::new();
    for text in found {
        if !unique.contains(&text) {
            unique.push(text);
        }
    }
    unique
}

fn decode(gray: &[u8], width: usize, height: usize) -> Vec<String> {
    let mut image =
        rqrr::PreparedImage::prepare_from_greyscale(width, height, |x, y| gray[y * width + x]);
    image
        .detect_grids()
        .into_iter()
        .filter_map(|grid| grid.decode().ok())
        .map(|(_, text)| text)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use qrcode::{Color, QrCode};

    /// A QR code drawn with `module` pixels per module and a four-module quiet zone, as BGRA with
    /// the given dark and light gray levels.
    fn picture(text: &str, module: usize, dark: u8, light: u8) -> (Vec<u8>, usize) {
        let code = QrCode::new(text.as_bytes()).unwrap();
        let side = code.width();
        let size = (side + 8) * module;
        let mut pixels = Vec::with_capacity(size * size * 4);
        for y in 0..size {
            for x in 0..size {
                let (mx, my) = (x / module, y / module);
                let inside = (4..side + 4).contains(&mx) && (4..side + 4).contains(&my);
                let value = if inside && code.to_colors()[(my - 4) * side + (mx - 4)] == Color::Dark
                {
                    dark
                } else {
                    light
                };
                pixels.extend_from_slice(&[value, value, value, 255]);
            }
        }
        (pixels, size)
    }

    #[test]
    fn a_dark_on_light_code_is_read() {
        let (pixels, size) = picture("https://example.com/路径?a=1&b=2", 6, 0, 255);
        assert_eq!(
            scan(&pixels, size, size),
            ["https://example.com/路径?a=1&b=2"]
        );
    }

    #[test]
    fn a_light_on_dark_code_is_read() {
        let (pixels, size) = picture("WIFI:T:WPA;S:home;P:secret;;", 6, 255, 0);
        assert_eq!(scan(&pixels, size, size), ["WIFI:T:WPA;S:home;P:secret;;"]);
    }

    #[test]
    fn a_small_code_with_thin_modules_is_enlarged_and_read() {
        let (pixels, size) = picture("hello", 2, 20, 235);
        assert_eq!(scan(&pixels, size, size), ["hello"]);
    }

    #[test]
    fn pictures_without_a_code_or_too_small_give_nothing() {
        assert!(scan(&vec![200; 100 * 100 * 4], 100, 100).is_empty());
        assert!(scan(&[0; 16], 2, 2).is_empty());
    }
}
