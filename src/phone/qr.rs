//! The pairing QR code as an SVG document, drawn on the server (no JavaScript, no network).

use qrcode::render::svg;
use qrcode::{EcLevel, QrCode};

/// An SVG QR code of `text`, black on white with the standard quiet zone.
pub fn svg(text: &str) -> Result<String, String> {
    let code = QrCode::with_error_correction_level(text.as_bytes(), EcLevel::M)
        .map_err(|e| format!("cannot draw the QR code: {e}"))?;
    Ok(code
        .render::<svg::Color>()
        .min_dimensions(240, 240)
        .dark_color(svg::Color("#000000"))
        .light_color(svg::Color("#ffffff"))
        .quiet_zone(true)
        .build())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pairing_url_draws_an_svg() {
        let url = format!("http://192.168.1.20:7777/pair?token={}", "a".repeat(64));
        let out = svg(&url).unwrap();
        assert!(out.starts_with("<?xml"), "{}", &out[..40]);
        assert!(out.contains("<svg"));
        assert!(out.contains("#000000"));
        // The token is in the picture, never in the markup as text.
        assert!(!out.contains(&"a".repeat(64)));
    }

    #[test]
    fn text_too_long_for_a_qr_code_is_an_error() {
        let err = svg(&"x".repeat(5000)).unwrap_err();
        assert!(err.starts_with("cannot draw the QR code"), "{err}");
    }
}
