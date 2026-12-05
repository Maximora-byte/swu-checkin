//! Pure-Rust QR code matrix encoding, terminal UTF-8 rendering, and RGB8 rasterization.

use std::fmt;

use qrcode::{Color, EcLevel, QrCode};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct QrRenderError;

impl fmt::Display for QrRenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("生成二维码图像数据失败")
    }
}

impl std::error::Error for QrRenderError {}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QrMatrix {
    size: usize,
    modules: Vec<bool>,
}

/// Encode `payload` as a QR matrix using error-correction level `M`.
pub fn encode_qr_matrix(payload: &str) -> Result<QrMatrix, QrRenderError> {
    let code = QrCode::with_error_correction_level(payload.as_bytes(), EcLevel::M)
        .map_err(|_| QrRenderError)?;
    let size = code.width();
    let modules = code
        .into_colors()
        .into_iter()
        .map(|color| color == Color::Dark)
        .collect();
    Ok(QrMatrix { size, modules })
}

fn pixel_lit(is_dark: bool, invert: bool) -> bool {
    if invert { is_dark } else { !is_dark }
}

impl QrMatrix {
    pub fn size(&self) -> usize {
        self.size
    }

    pub fn is_dark(&self, row: usize, col: usize) -> bool {
        if row >= self.size || col >= self.size {
            return false;
        }
        self.modules[row * self.size + col]
    }

    /// Render the QR matrix with a 2-module quiet zone using UTF-8 half-block characters.
    ///
    /// - `invert = false` (default for dark terminals with bright foreground on dark background):
    ///   light modules and the 2-module quiet zone emit lit foreground blocks (`'█'`, `'▀'`, `'▄'`)
    ///   while dark QR modules emit `' '` so scanners see a white quiet zone around dark modules.
    /// - `invert = true` (for light terminals with dark ink on white background):
    ///   dark QR modules emit lit foreground blocks and light modules / quiet zone emit `' '`.
    pub fn render_terminal_utf8(&self, invert: bool) -> String {
        const QUIET: usize = 2;
        let total = self.size + QUIET * 2;
        let mut out = String::with_capacity(total.div_ceil(2) * (total * 3 + 1));

        let cell_lit = |row: usize, col: usize| -> bool {
            if row >= total {
                // Cells past the bottom edge stay background so odd totals keep an exact 2-module bottom quiet zone.
                return false;
            }
            let dark = row >= QUIET
                && col >= QUIET
                && row < QUIET + self.size
                && col < QUIET + self.size
                && self.is_dark(row - QUIET, col - QUIET);
            pixel_lit(dark, invert)
        };

        for r in (0..total).step_by(2) {
            if r > 0 {
                out.push('\n');
            }
            for c in 0..total {
                let top = cell_lit(r, c);
                let bottom = cell_lit(r + 1, c);
                let ch = match (top, bottom) {
                    (true, true) => '█',
                    (true, false) => '▀',
                    (false, true) => '▄',
                    (false, false) => ' ',
                };
                out.push(ch);
            }
        }
        out
    }

    /// Render the QR matrix as packed RGB8 pixels `(width, height, bytes)`.
    ///
    /// Dark modules use `[0, 0, 0]`; light modules and the `quiet_zone` border use `[255, 255, 255]`.
    pub fn render_rgb8_image(&self, scale: usize, quiet_zone: usize) -> (u32, u32, Vec<u8>) {
        let scale = scale.max(1);
        let total_modules = self.size.saturating_add(quiet_zone.saturating_mul(2));
        let dim = total_modules.saturating_mul(scale);
        let dim_u32 = u32::try_from(dim).expect("QR image dimensions exceed u32::MAX");
        let mut bytes = Vec::with_capacity(dim.saturating_mul(dim).saturating_mul(3));

        for py in 0..dim {
            let mod_y = py / scale;
            for px in 0..dim {
                let mod_x = px / scale;
                let dark = mod_y >= quiet_zone
                    && mod_x >= quiet_zone
                    && mod_y < quiet_zone + self.size
                    && mod_x < quiet_zone + self.size
                    && self.is_dark(mod_y - quiet_zone, mod_x - quiet_zone);
                let rgb = if dark { [0u8, 0, 0] } else { [255u8, 255, 255] };
                bytes.extend_from_slice(&rgb);
            }
        }
        (dim_u32, dim_u32, bytes)
    }
}
