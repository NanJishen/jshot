//! GDI acquisition; bitmap/DC ownership stays in this module.
use ::windows::{
    core::*,
    Win32::{Foundation::*, Graphics::Gdi::*},
};
use std::ffi::c_void;

pub struct Surface {
    pub dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    bits: *mut c_void,
    pub width: i32,
    pub height: i32,
}
impl Surface {
    pub unsafe fn new(width: i32, height: i32) -> Result<Self> {
        if width <= 0 || height <= 0 || (width as u64 * height as u64) > 200_000_000 {
            return Err(Error::new(E_INVALIDARG, "图片尺寸无效或过大"));
        }
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() {
            return Err(Error::from_win32());
        }
        let info = BITMAPINFO {
            bmiHeader: super::clipboard::header(width, height),
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let bitmap = match CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, None, 0) {
            Ok(b) => b,
            Err(e) => {
                let _ = DeleteDC(dc);
                return Err(e);
            }
        };
        let old = SelectObject(dc, bitmap);
        Ok(Self {
            dc,
            bitmap,
            old,
            bits,
            width,
            height,
        })
    }
    /// Set every pixel's alpha to 255 (the image itself is always opaque).
    pub unsafe fn make_opaque(&self) {
        let pixels = std::slice::from_raw_parts_mut(
            self.bits.cast::<u8>(),
            self.width as usize * self.height as usize * 4,
        );
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel[3] = 255;
        }
    }
    pub unsafe fn pixels(&self) -> &[u8] {
        std::slice::from_raw_parts(
            self.bits.cast(),
            self.width as usize * self.height as usize * 4,
        )
    }
    pub unsafe fn pixels_mut(&mut self) -> &mut [u8] {
        std::slice::from_raw_parts_mut(
            self.bits.cast(),
            self.width as usize * self.height as usize * 4,
        )
    }
    pub unsafe fn capture(x: i32, y: i32, width: i32, height: i32) -> Result<Vec<u8>> {
        let surface = Self::new(width, height)?;
        let screen = GetDC(None);
        if screen.is_invalid() {
            return Err(Error::from_win32());
        }
        let result = BitBlt(
            surface.dc,
            0,
            0,
            width,
            height,
            screen,
            x,
            y,
            SRCCOPY | CAPTUREBLT,
        );
        ReleaseDC(None, screen);
        result?;
        // Complete queued GDI writes before reading the DIB memory directly.
        GdiFlush().ok()?;
        let mut pixels = surface.pixels().to_vec();
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel[3] = 255;
        }
        Ok(pixels)
    }
    pub unsafe fn to_image(&self) -> Result<super::clipboard::Image> {
        GdiFlush().ok()?;
        super::clipboard::Image::new(self.width, self.height, self.pixels())
    }
    /// Like [`Self::to_image`], with the corners rounded by `radius` pixels (0 keeps them square).
    pub unsafe fn to_image_rounded(&self, radius: i32) -> Result<super::clipboard::Image> {
        let mut image = self.to_image()?;
        image.round_corners(radius);
        Ok(image)
    }
    /// Like [`Self::to_clipboard`], with the corners rounded by `radius` pixels.
    pub unsafe fn to_clipboard_rounded(
        &self,
        owner: HWND,
        radius: i32,
    ) -> Result<super::clipboard::Publication> {
        super::clipboard::publish(owner, self.to_image_rounded(radius)?)
    }
}
impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bitmap);
            let _ = DeleteDC(self.dc);
        }
    }
}
