//! Colour management: embedded ICC profile extraction and
//! matrix/TRC conversion to sRGB for display.
//!
//! Profiles are read from PNG `iCCP`, JPEG APP2 `ICC_PROFILE`
//! (multi-segment reassembly), WebP `ICCP`, and TIFF tag 34675.
//! Display conversion covers the common monitor-profile shape:
//! RGB input, r/g/bXYZ primaries (D50 PCS) and r/g/bTRC tone
//! curves (curveType or parametricType). Conversion is
//! device -> TRC linear -> XYZ (D50) -> Bradford-adapted XYZ
//! (D65) -> linear sRGB -> sRGB gamma. LUT-based profiles
//! (A2B0), non-RGB profiles and malformed profiles are reported
//! by name and left unconverted — never silently misrendered as
//! if they had been converted. sRGB profiles are recognised and
//! passed through untouched.

use render::Image;

#[derive(Clone, Debug, PartialEq)]
pub struct ColorInfo {
    /// Profile description ("Display P3", "sRGB IEC61966-2.1", ...).
    pub name: String,
    /// Container the profile came from ("PNG iCCP", ...).
    pub source: &'static str,
    /// What display conversion did.
    pub conversion: Conversion,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Conversion {
    /// Already sRGB; pixels untouched.
    SrgbPassthrough,
    /// Matrix/TRC profile converted to sRGB.
    ConvertedToSrgb,
    /// Named profile present but not convertible here (LUT/non-RGB).
    NotConverted,
}

impl ColorInfo {
    pub fn summary(&self) -> String {
        let what = match self.conversion {
            Conversion::SrgbPassthrough => "sRGB, shown as-is",
            Conversion::ConvertedToSrgb => "converted to sRGB for display",
            Conversion::NotConverted => "not converted (LUT/non-RGB profile)",
        };
        format!("{} ({}) · {}", self.name, self.source, what)
    }
}

const MAX_PROFILE: usize = 4 * 1024 * 1024;

/// Extract the embedded ICC profile bytes + source label.
pub fn extract_icc(data: &[u8]) -> Option<(Vec<u8>, &'static str)> {
    if data.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]) {
        png_iccp(data).map(|p| (p, "PNG iCCP"))
    } else if data.starts_with(&[0xFF, 0xD8]) {
        jpeg_icc(data).map(|p| (p, "JPEG APP2"))
    } else if data.len() >= 12 && &data[0..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        webp_iccp(data).map(|p| (p, "WebP ICCP"))
    } else if data.starts_with(b"II*\0") || data.starts_with(b"MM\0*") {
        tiff_icc(data).map(|p| (p, "TIFF 34675"))
    } else {
        None
    }
}

fn png_iccp(data: &[u8]) -> Option<Vec<u8>> {
    let mut pos = 8usize;
    while pos + 8 <= data.len() {
        let len = u32::from_be_bytes(data[pos..pos + 4].try_into().ok()?) as usize;
        let kind = &data[pos + 4..pos + 8];
        let body = data.get(pos + 8..pos + 8 + len)?;
        if kind == b"iCCP" {
            let nul = body.iter().position(|&b| b == 0)?;
            // name, compression byte (0 = zlib), compressed profile
            if body.get(nul + 1) != Some(&0) {
                return None;
            }
            let raw = render::image::inflate_zlib_limited(&body[nul + 2..], MAX_PROFILE).ok()?;
            return (raw.len() <= MAX_PROFILE).then_some(raw);
        }
        if kind == b"IDAT" || kind == b"IEND" {
            return None;
        }
        pos += 12 + len;
    }
    None
}

fn jpeg_icc(data: &[u8]) -> Option<Vec<u8>> {
    let mut chunks: Vec<(u8, &[u8])> = Vec::new();
    let mut total = 0u8;
    let mut pos = 2usize;
    loop {
        if data.get(pos) != Some(&0xFF) {
            break;
        }
        let marker = *data.get(pos + 1)?;
        if marker == 0xDA || marker == 0xD9 {
            break;
        }
        if (0xD0..=0xD7).contains(&marker) || marker == 0x01 {
            pos += 2;
            continue;
        }
        let len = u16::from_be_bytes([*data.get(pos + 2)?, *data.get(pos + 3)?]) as usize;
        if len < 2 {
            return None;
        }
        let segment = data.get(pos + 4..pos + 2 + len)?;
        if marker == 0xE2 && segment.starts_with(b"ICC_PROFILE\0") && segment.len() >= 14 {
            total = segment[13];
            chunks.push((segment[12], &segment[14..]));
        }
        pos += 2 + len;
    }
    if chunks.is_empty() || total == 0 || chunks.len() != total as usize {
        return None;
    }
    chunks.sort_by_key(|(seq, _)| *seq);
    if chunks
        .iter()
        .enumerate()
        .any(|(i, (seq, _))| *seq as usize != i + 1)
    {
        return None;
    }
    let mut out = Vec::new();
    for (_, c) in chunks {
        out.extend_from_slice(c);
        if out.len() > MAX_PROFILE {
            return None;
        }
    }
    Some(out)
}

fn webp_iccp(data: &[u8]) -> Option<Vec<u8>> {
    let mut pos = 12usize;
    while pos + 8 <= data.len() {
        let kind = &data[pos..pos + 4];
        let len = u32::from_le_bytes(data[pos + 4..pos + 8].try_into().ok()?) as usize;
        let body = data.get(pos + 8..pos + 8 + len)?;
        if kind == b"ICCP" {
            return (len <= MAX_PROFILE).then(|| body.to_vec());
        }
        pos += 8 + len + (len & 1);
    }
    None
}

fn tiff_icc(data: &[u8]) -> Option<Vec<u8>> {
    let le = data.starts_with(b"II");
    let u16v = |b: &[u8]| -> Option<u16> {
        let a: [u8; 2] = b.get(..2)?.try_into().ok()?;
        Some(if le {
            u16::from_le_bytes(a)
        } else {
            u16::from_be_bytes(a)
        })
    };
    let u32v = |b: &[u8]| -> Option<u32> {
        let a: [u8; 4] = b.get(..4)?.try_into().ok()?;
        Some(if le {
            u32::from_le_bytes(a)
        } else {
            u32::from_be_bytes(a)
        })
    };
    let ifd = u32v(&data[4..8])? as usize;
    let count = u16v(data.get(ifd..)?)? as usize;
    for i in 0..count {
        let e = data.get(ifd + 2 + i * 12..ifd + 14 + i * 12)?;
        if u16v(e)? == 34675 {
            let n = u32v(&e[4..8])? as usize;
            if n > MAX_PROFILE {
                return None;
            }
            if n <= 4 {
                return Some(e[8..8 + n].to_vec());
            }
            let off = u32v(&e[8..12])? as usize;
            return data.get(off..off + n).map(|s| s.to_vec());
        }
    }
    None
}

// ------------------------------------------------------------- profile

struct Profile {
    name: String,
    space: [u8; 4],
    primaries: Option<[[f64; 3]; 3]>, // rXYZ, gXYZ, bXYZ columns
    trc: Option<[Trc; 3]>,
}

#[derive(Clone)]
enum Trc {
    Gamma(f64),
    Table(Vec<f64>),
    /// parametricType: function type + params (ICC.1 Table 64).
    Parametric(u16, Vec<f64>),
}

impl Trc {
    /// Device value (0..1) -> linear.
    fn linearize(&self, v: f64) -> f64 {
        match self {
            Trc::Gamma(g) => v.powf(*g),
            Trc::Table(t) => {
                if t.is_empty() {
                    return v;
                }
                let x = v.clamp(0.0, 1.0) * (t.len() - 1) as f64;
                let i = x.floor() as usize;
                let f = x - i as f64;
                let a = t[i];
                let b = t[(i + 1).min(t.len() - 1)];
                a + (b - a) * f
            }
            Trc::Parametric(kind, p) => {
                // ICC parametric curves map device -> linear via
                // Y = (aX+b)^g + e etc. (types 0..4).
                let get = |i: usize, d: f64| p.get(i).copied().unwrap_or(d);
                match kind {
                    0 => v.powf(get(0, 1.0)),
                    1 => {
                        if v >= -get(2, 0.0) / get(1, 1.0).max(1e-9) {
                            (get(1, 1.0) * v + get(2, 0.0)).powf(get(0, 1.0))
                        } else {
                            0.0
                        }
                    }
                    2 => {
                        if v >= -get(2, 0.0) / get(1, 1.0).max(1e-9) {
                            (get(1, 1.0) * v + get(2, 0.0)).powf(get(0, 1.0)) + get(3, 0.0)
                        } else {
                            get(3, 0.0)
                        }
                    }
                    3 => {
                        if v >= get(4, 0.0) {
                            (get(1, 1.0) * v + get(2, 0.0)).powf(get(0, 1.0))
                        } else {
                            get(3, 0.0) * v
                        }
                    }
                    _ => {
                        if v >= get(6, 0.0) {
                            (get(1, 1.0) * v + get(2, 0.0)).powf(get(0, 1.0)) + get(4, 0.0)
                        } else {
                            get(3, 0.0) * v + get(5, 0.0)
                        }
                    }
                }
            }
        }
    }
}

fn s15(b: &[u8]) -> Option<f64> {
    let v = i32::from_be_bytes(b.get(..4)?.try_into().ok()?);
    Some(v as f64 / 65536.0)
}

fn parse_profile(p: &[u8]) -> Option<Profile> {
    if p.len() < 132 || &p[36..40] != b"acsp" {
        return None;
    }
    let declared = u32::from_be_bytes(p[0..4].try_into().ok()?) as usize;
    if declared > p.len() + 4 || declared < 132 {
        return None;
    }
    let space: [u8; 4] = p[16..20].try_into().ok()?;
    let count = u32::from_be_bytes(p[128..132].try_into().ok()?) as usize;
    if count > 256 {
        return None;
    }
    let tag = |sig: &[u8; 4]| -> Option<&[u8]> {
        for i in 0..count {
            let e = p.get(132 + i * 12..144 + i * 12)?;
            if &e[0..4] == sig {
                let off = u32::from_be_bytes(e[4..8].try_into().ok()?) as usize;
                let size = u32::from_be_bytes(e[8..12].try_into().ok()?) as usize;
                return p.get(off..off + size);
            }
        }
        None
    };
    let name = tag(b"desc")
        .and_then(parse_desc)
        .unwrap_or_else(|| "ICC profile".into());
    let xyz = |sig: &[u8; 4]| -> Option<[f64; 3]> {
        let t = tag(sig)?;
        if t.len() < 20 || t.get(..4) != Some(b"XYZ ".as_slice()) {
            return None;
        }
        Some([s15(&t[8..])?, s15(&t[12..])?, s15(&t[16..])?])
    };
    let primaries = match (xyz(b"rXYZ"), xyz(b"gXYZ"), xyz(b"bXYZ")) {
        (Some(r), Some(g), Some(b)) => Some([r, g, b]),
        _ => None,
    };
    let trc = match (tag(b"rTRC"), tag(b"gTRC"), tag(b"bTRC")) {
        (Some(r), Some(g), Some(b)) => match (parse_trc(r), parse_trc(g), parse_trc(b)) {
            (Some(r), Some(g), Some(b)) => Some([r, g, b]),
            _ => None,
        },
        _ => None,
    };
    Some(Profile {
        name,
        space,
        primaries,
        trc,
    })
}

fn parse_desc(t: &[u8]) -> Option<String> {
    match t.get(..4)? {
        b"desc" => {
            // textDescriptionType: ASCII count at 8, then string.
            let n = u32::from_be_bytes(t.get(8..12)?.try_into().ok()?) as usize;
            let s = t.get(12..12 + n.saturating_sub(1))?;
            let s = String::from_utf8_lossy(s)
                .trim()
                .trim_matches('\0')
                .trim()
                .to_string();
            (!s.is_empty()).then_some(s)
        }
        b"mluc" => {
            // First record: language/country, length, offset.
            let len = u32::from_be_bytes(t.get(24..28)?.try_into().ok()?) as usize;
            let off = u32::from_be_bytes(t.get(28..32)?.try_into().ok()?) as usize;
            let raw = t.get(off..off + len)?;
            let units: Vec<u16> = raw
                .chunks_exact(2)
                .map(|c| u16::from_be_bytes([c[0], c[1]]))
                .collect();
            let s = String::from_utf16_lossy(&units)
                .trim()
                .trim_matches('\0')
                .trim()
                .to_string();
            (!s.is_empty()).then_some(s)
        }
        _ => None,
    }
}

fn parse_trc(t: &[u8]) -> Option<Trc> {
    match t.get(..4)? {
        b"curv" => {
            let n = u32::from_be_bytes(t.get(8..12)?.try_into().ok()?) as usize;
            if n == 0 {
                Some(Trc::Gamma(1.0))
            } else if n == 1 {
                // u8Fixed8 gamma.
                let v = u16::from_be_bytes(t.get(12..14)?.try_into().ok()?);
                Some(Trc::Gamma(v as f64 / 256.0))
            } else {
                if n > 65536 {
                    return None;
                }
                let mut table = Vec::with_capacity(n);
                for i in 0..n {
                    let v = u16::from_be_bytes(t.get(12 + i * 2..14 + i * 2)?.try_into().ok()?);
                    table.push(v as f64 / 65535.0);
                }
                Some(Trc::Table(table))
            }
        }
        b"para" => {
            let kind = u16::from_be_bytes(t.get(8..10)?.try_into().ok()?);
            let nparams = [1usize, 3, 4, 5, 7].get(kind as usize).copied()?;
            let mut params = Vec::new();
            for i in 0..nparams {
                params.push(s15(t.get(12 + i * 4..)?)?);
            }
            Some(Trc::Parametric(kind, params))
        }
        _ => None,
    }
}

/// sRGB primaries in D50 XYZ (ICC profile values), for recognising
/// an sRGB profile even when its description is terse.
const SRGB_PRIMARIES: [[f64; 3]; 3] = [
    [0.4360657, 0.2224885, 0.0139160],
    [0.3851471, 0.7168732, 0.0970764],
    [0.1430664, 0.0606079, 0.7140961],
];

fn is_srgb(profile: &Profile) -> bool {
    if profile.name.to_ascii_lowercase().contains("srgb") {
        return true;
    }
    match &profile.primaries {
        Some(p) => p
            .iter()
            .zip(SRGB_PRIMARIES.iter())
            .all(|(a, b)| a.iter().zip(b.iter()).all(|(x, y)| (x - y).abs() < 0.01)),
        None => false,
    }
}

/// Inspect the embedded profile (if any) without touching pixels.
/// Conversion reported is what `apply_color_profile` would do.
pub fn color_info(data: &[u8]) -> Option<ColorInfo> {
    if data.starts_with(b"qoif") {
        // QOI colorspace byte: 0 = sRGB, 1 = linear.
        return match data.get(13) {
            Some(1) => Some(ColorInfo {
                name: "QOI linear".into(),
                source: "QOI header",
                conversion: Conversion::ConvertedToSrgb,
            }),
            _ => None,
        };
    }
    let (bytes, source) = extract_icc(data)?;
    let profile = parse_profile(&bytes)?;
    let conversion = if is_srgb(&profile) {
        Conversion::SrgbPassthrough
    } else if profile.space == *b"RGB " && profile.primaries.is_some() && profile.trc.is_some() {
        Conversion::ConvertedToSrgb
    } else {
        Conversion::NotConverted
    };
    Some(ColorInfo {
        name: profile.name,
        source,
        conversion,
    })
}

/// Convert display pixels to sRGB when an embedded matrix/TRC
/// profile (or QOI-linear) says they are not already sRGB.
/// Returns the (possibly unchanged) image and profile info.
pub fn apply_color_profile(data: &[u8], mut img: Image) -> (Image, Option<ColorInfo>) {
    let Some(info) = color_info(data) else {
        return (img, None);
    };
    match info.conversion {
        Conversion::ConvertedToSrgb if info.source == "QOI header" => {
            for p in &mut img.pixels {
                let enc = |c: u32| -> u32 {
                    let l = c as f64 / 255.0;
                    let s = if l <= 0.0031308 {
                        12.92 * l
                    } else {
                        1.055 * l.powf(1.0 / 2.4) - 0.055
                    };
                    (s.clamp(0.0, 1.0) * 255.0).round() as u32
                };
                *p = (*p & 0xFF00_0000)
                    | (enc((*p >> 16) & 0xFF) << 16)
                    | (enc((*p >> 8) & 0xFF) << 8)
                    | enc(*p & 0xFF);
            }
        }
        Conversion::ConvertedToSrgb => {
            if let Some((bytes, _)) = extract_icc(data) {
                if let Some(profile) = parse_profile(&bytes) {
                    if let (Some(prim), Some(trc)) = (profile.primaries, profile.trc) {
                        convert_matrix(&mut img, &prim, &trc);
                    }
                }
            }
        }
        _ => {}
    }
    (img, Some(info))
}

fn convert_matrix(img: &mut Image, prim: &[[f64; 3]; 3], trc: &[Trc; 3]) {
    // Bradford D50 -> D65, then XYZ -> linear sRGB (IEC 61966-2-1).
    const ADAPT: [[f64; 3]; 3] = [
        [0.9555766, -0.0230393, 0.0631636],
        [-0.0282895, 1.0099416, 0.0210077],
        [0.0122982, -0.0204830, 1.3299098],
    ];
    const XYZ_TO_SRGB: [[f64; 3]; 3] = [
        [3.2404542, -1.5371385, -0.4985314],
        [-0.9692660, 1.8760108, 0.0415560],
        [0.0556434, -0.2040259, 1.0572252],
    ];
    let mul = |m: &[[f64; 3]; 3], v: [f64; 3]| -> [f64; 3] {
        [
            m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
            m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
            m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
        ]
    };
    // LUT per channel for the TRC so big photos stay fast.
    let luts: [Vec<f64>; 3] = std::array::from_fn(|c| {
        (0..256)
            .map(|i| trc[c].linearize(i as f64 / 255.0))
            .collect()
    });
    for p in &mut img.pixels {
        let lin = [
            luts[0][((*p >> 16) & 0xFF) as usize],
            luts[1][((*p >> 8) & 0xFF) as usize],
            luts[2][(*p & 0xFF) as usize],
        ];
        let xyz50 = [
            prim[0][0] * lin[0] + prim[1][0] * lin[1] + prim[2][0] * lin[2],
            prim[0][1] * lin[0] + prim[1][1] * lin[1] + prim[2][1] * lin[2],
            prim[0][2] * lin[0] + prim[1][2] * lin[1] + prim[2][2] * lin[2],
        ];
        let lin_srgb = mul(&XYZ_TO_SRGB, mul(&ADAPT, xyz50));
        let enc = |l: f64| -> u32 {
            let l = l.clamp(0.0, 1.0);
            let s = if l <= 0.0031308 {
                12.92 * l
            } else {
                1.055 * l.powf(1.0 / 2.4) - 0.055
            };
            (s.clamp(0.0, 1.0) * 255.0).round() as u32
        };
        *p = (*p & 0xFF00_0000)
            | (enc(lin_srgb[0]) << 16)
            | (enc(lin_srgb[1]) << 8)
            | enc(lin_srgb[2]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a minimal matrix/TRC ICC profile with the given
    /// description and primaries, gamma 2.2 TRCs.
    fn make_profile(name: &str, prim: [[f64; 3]; 3]) -> Vec<u8> {
        let mut tags: Vec<(&[u8; 4], Vec<u8>)> = Vec::new();
        let mut desc = b"desc".to_vec();
        desc.extend([0; 4]);
        desc.extend(((name.len() + 1) as u32).to_be_bytes());
        desc.extend(name.bytes());
        desc.push(0);
        tags.push((b"desc", desc));
        for (sig, col) in [(b"rXYZ", prim[0]), (b"gXYZ", prim[1]), (b"bXYZ", prim[2])] {
            let mut t = b"XYZ ".to_vec();
            t.extend([0; 4]);
            for v in col {
                t.extend(((v * 65536.0) as i32).to_be_bytes());
            }
            tags.push((sig, t));
        }
        for sig in [b"rTRC", b"gTRC", b"bTRC"] {
            let mut t = b"curv".to_vec();
            t.extend([0; 4]);
            t.extend(1u32.to_be_bytes());
            t.extend((0x0233u16).to_be_bytes()); // 2.199 gamma u8Fixed8
            tags.push((sig, t));
        }
        let header = 128usize;
        let table = 4 + tags.len() * 12;
        let mut out = vec![0u8; header + table];
        out[12..16].copy_from_slice(b"mntr");
        out[16..20].copy_from_slice(b"RGB ");
        out[20..24].copy_from_slice(b"XYZ ");
        out[36..40].copy_from_slice(b"acsp");
        out[128..132].copy_from_slice(&(tags.len() as u32).to_be_bytes());
        let mut off = header + table;
        for (i, (sig, body)) in tags.iter().enumerate() {
            let e = 132 + i * 12;
            out[e..e + 4].copy_from_slice(*sig);
            out[e + 4..e + 8].copy_from_slice(&(off as u32).to_be_bytes());
            out[e + 8..e + 12].copy_from_slice(&(body.len() as u32).to_be_bytes());
            out.extend_from_slice(body);
            off += body.len();
            while out.len() % 4 != 0 {
                out.push(0);
                off += 1;
            }
        }
        let size = out.len() as u32;
        out[0..4].copy_from_slice(&size.to_be_bytes());
        out
    }

    fn jpeg_with_icc(profile: &[u8]) -> Vec<u8> {
        let mut d = vec![0xFF, 0xD8];
        let seg_len = 2 + 12 + 2 + profile.len();
        d.extend([0xFF, 0xE2]);
        d.extend((seg_len as u16).to_be_bytes());
        d.extend(b"ICC_PROFILE\0");
        d.extend([1, 1]);
        d.extend(profile);
        d.extend([0xFF, 0xD9]);
        d
    }

    #[test]
    fn srgb_profile_passthrough_and_p3_converts() {
        let srgb = jpeg_with_icc(&make_profile("sRGB IEC61966-2.1", SRGB_PRIMARIES));
        let info = color_info(&srgb).unwrap();
        assert_eq!(info.conversion, Conversion::SrgbPassthrough);
        let img = Image::new(1, 1, vec![0xFF80_4020]);
        let (out, _) = apply_color_profile(&srgb, img.clone());
        assert_eq!(out.pixels, img.pixels);

        // Display P3 primaries (D50): saturated red maps inside
        // sRGB gamut (clamped), white stays white, gray stays gray.
        let p3 = [
            [0.5151, 0.2412, -0.0011],
            [0.2919, 0.6922, 0.0419],
            [0.1572, 0.0666, 0.7841],
        ];
        let data = jpeg_with_icc(&make_profile("Display P3", p3));
        let info = color_info(&data).unwrap();
        assert_eq!(info.name, "Display P3");
        assert_eq!(info.conversion, Conversion::ConvertedToSrgb);
        let img = Image::new(3, 1, vec![0xFFFF_FFFF, 0xFF80_8080, 0xFFFF_0000]);
        let (out, _) = apply_color_profile(&data, img);
        let ch = |p: u32, s: u32| ((p >> s) & 0xFF) as i32;
        assert!((ch(out.pixels[0], 16) - 255).abs() <= 2);
        assert!((ch(out.pixels[1], 16) - ch(out.pixels[1], 8)).abs() <= 2);
        assert!((ch(out.pixels[1], 8) - ch(out.pixels[1], 0)).abs() <= 2);
        assert!(ch(out.pixels[2], 16) > 240 && ch(out.pixels[2], 8) < 80);
    }

    #[test]
    fn extraction_containers_and_hostile() {
        let profile = make_profile("Test RGB", SRGB_PRIMARIES);
        // WebP ICCP.
        let mut webp = b"RIFF".to_vec();
        webp.extend(0u32.to_le_bytes());
        webp.extend(b"WEBP");
        webp.extend(b"ICCP");
        webp.extend((profile.len() as u32).to_le_bytes());
        webp.extend(&profile);
        assert_eq!(extract_icc(&webp).unwrap().0, profile);
        // No profile / garbage: None, never panic.
        assert!(color_info(b"plain bytes").is_none());
        assert!(color_info(&[0xFF, 0xD8, 0xFF, 0xE2, 0, 3, 1]).is_none());
        let mut bad = jpeg_with_icc(&profile);
        bad.truncate(bad.len() / 2);
        assert!(color_info(&bad).is_none());
        // Hostile short tags: named None, never a slicing panic.
        assert!(parse_desc(&[1, 2]).is_none());
        assert!(parse_trc(&[1]).is_none());
        assert!(parse_trc(b"curv").is_none());
        // QOI linear reported + converted (mid linear -> brighter sRGB).
        let mut qoi = b"qoif".to_vec();
        qoi.extend([0, 0, 0, 1, 0, 0, 0, 1, 3, 1]);
        let info = color_info(&qoi).unwrap();
        assert_eq!(info.conversion, Conversion::ConvertedToSrgb);
        let (out, _) = apply_color_profile(&qoi, Image::new(1, 1, vec![0xFF80_8080]));
        assert!(((out.pixels[0] >> 16) & 0xFF) > 0x80);
    }
}
