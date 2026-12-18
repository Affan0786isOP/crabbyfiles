//! CSS Transforms (2D) for the own engine: `transform` lists,
//! `transform-origin`, and the individual `translate` /
//! `rotate` / `scale` properties, resolved to one affine
//! matrix per element and applied to the paint / hit-test
//! slice the element emitted (see `engine` layout).
//!
//! What is real: `matrix()`, `translate()`/`translateX()`/
//! `translateY()`, `scale()`/`scaleX()`/`scaleY()`, `rotate()`,
//! `skew()`/`skewX()`/`skewY()` with length-percentage
//! arguments (percentages against the border box, `calc()`
//! included via the engine length parser), angle units
//! (`deg`/`rad`/`grad`/`turn`), `transform-origin` keywords
//! and length-percentages, and the individual properties
//! composed in spec order (translate, then rotate, then
//! scale, then the `transform` list). A transformed element
//! is a stacking context and a containing block for abspos
//! and fixed descendants (wired in `engine`).
//!
//! Honest limits (labeled, not silent): this is a 2D engine.
//! The 3D functions parse and project -- `translate3d` drops
//! z, `scale3d` drops z, `rotateX`/`rotateY` foreshorten by
//! cos(angle) on the affected axis, `rotateZ` is `rotate`,
//! `matrix3d` keeps its 2D part -- but there is no perspective
//! (`perspective` / `perspective()` parse and have no effect),
//! no `transform-style: preserve-3d` scene, and no backface
//! culling. Paint has no quad primitive: axis-aligned results
//! (translate/scale/flip) transform rects, radii, text size
//! and hit rects exactly; rotated/skewed fills and borders
//! are scanline-decomposed into horizontal strips of the
//! transformed quad (corner radii are dropped on that path),
//! while text glyphs, images and form controls keep their
//! axis-aligned raster at the transformed position/size
//! (images/controls stretch to the transformed bounding box).
//! Hit rects for links/controls/scroll boxes are the
//! transformed axis-aligned bounding box. Transforms on
//! plain inline boxes and internal table boxes do not apply
//! (block-level, flex/grid item, abspos, float and
//! inline-block boxes do); there are no transitions or
//! animations yet, so a transform is its final value.

/// Cap on authored transform functions in one list; past it
/// the declaration is invalid rather than truncated.
pub const MAX_TRANSFORM_FUNCTIONS: usize = 64;
/// Cap on scanline strips one rotated fill/border decomposes
/// into (taller quads use taller strips).
pub const MAX_QUAD_STRIPS: usize = 256;

/// 2D affine matrix in CSS `matrix(a, b, c, d, e, f)` order:
/// `x' = a*x + c*y + e`, `y' = b*x + d*y + f`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Matrix2d {
    pub a: f32,
    pub b: f32,
    pub c: f32,
    pub d: f32,
    pub e: f32,
    pub f: f32,
}

impl Matrix2d {
    pub const IDENTITY: Matrix2d = Matrix2d {
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 1.0,
        e: 0.0,
        f: 0.0,
    };

    pub fn translation(x: f32, y: f32) -> Matrix2d {
        Matrix2d {
            e: x,
            f: y,
            ..Matrix2d::IDENTITY
        }
    }

    pub fn scaling(x: f32, y: f32) -> Matrix2d {
        Matrix2d {
            a: x,
            d: y,
            ..Matrix2d::IDENTITY
        }
    }

    /// Clockwise rotation (CSS positive angles, y down).
    pub fn rotation(radians: f32) -> Matrix2d {
        let (sin, cos) = radians.sin_cos();
        Matrix2d {
            a: cos,
            b: sin,
            c: -sin,
            d: cos,
            e: 0.0,
            f: 0.0,
        }
    }

    pub fn skew(x_radians: f32, y_radians: f32) -> Matrix2d {
        Matrix2d {
            a: 1.0,
            b: y_radians.tan(),
            c: x_radians.tan(),
            d: 1.0,
            e: 0.0,
            f: 0.0,
        }
    }

    /// `self * other`: applying the result to a point applies
    /// `other` first, then `self` (CSS list order: the leftmost
    /// function is the outermost).
    pub fn multiply(self, other: Matrix2d) -> Matrix2d {
        Matrix2d {
            a: self.a * other.a + self.c * other.b,
            b: self.b * other.a + self.d * other.b,
            c: self.a * other.c + self.c * other.d,
            d: self.b * other.c + self.d * other.d,
            e: self.a * other.e + self.c * other.f + self.e,
            f: self.b * other.e + self.d * other.f + self.f,
        }
    }

    pub fn apply(self, x: f32, y: f32) -> (f32, f32) {
        (
            self.a * x + self.c * y + self.e,
            self.b * x + self.d * y + self.f,
        )
    }

    pub fn determinant(self) -> f32 {
        self.a * self.d - self.b * self.c
    }

    /// Inverse, or `None` for a singular (zero-area) matrix.
    pub fn inverse(self) -> Option<Matrix2d> {
        let det = self.determinant();
        if !det.is_finite() || det.abs() < 1e-12 {
            return None;
        }
        let inv = Matrix2d {
            a: self.d / det,
            b: -self.b / det,
            c: -self.c / det,
            d: self.a / det,
            e: 0.0,
            f: 0.0,
        };
        let (e, f) = inv.apply(-self.e, -self.f);
        Some(Matrix2d { e, f, ..inv })
    }

    pub fn is_identity(self) -> bool {
        const EPS: f32 = 1e-6;
        (self.a - 1.0).abs() < EPS
            && self.b.abs() < EPS
            && self.c.abs() < EPS
            && (self.d - 1.0).abs() < EPS
            && self.e.abs() < EPS
            && self.f.abs() < EPS
    }

    /// No rotation/skew: rects stay rects (translate, scale,
    /// flips). Paint on this path is exact.
    pub fn is_axis_aligned(self) -> bool {
        self.b.abs() < 1e-6 && self.c.abs() < 1e-6
    }

    pub fn is_finite(self) -> bool {
        [self.a, self.b, self.c, self.d, self.e, self.f]
            .iter()
            .all(|v| v.is_finite())
    }

    /// The four transformed corners of a rect, in TL/TR/BR/BL
    /// order of the source rect.
    pub fn transform_corners(self, x: f32, y: f32, w: f32, h: f32) -> [(f32, f32); 4] {
        [
            self.apply(x, y),
            self.apply(x + w, y),
            self.apply(x + w, y + h),
            self.apply(x, y + h),
        ]
    }

    /// Axis-aligned bounding box of a transformed rect.
    pub fn transform_rect_aabb(self, x: f32, y: f32, w: f32, h: f32) -> (f32, f32, f32, f32) {
        let corners = self.transform_corners(x, y, w, h);
        let min_x = corners.iter().map(|c| c.0).fold(f32::INFINITY, f32::min);
        let max_x = corners
            .iter()
            .map(|c| c.0)
            .fold(f32::NEG_INFINITY, f32::max);
        let min_y = corners.iter().map(|c| c.1).fold(f32::INFINITY, f32::min);
        let max_y = corners
            .iter()
            .map(|c| c.1)
            .fold(f32::NEG_INFINITY, f32::max);
        (
            min_x,
            min_y,
            (max_x - min_x).max(0.0),
            (max_y - min_y).max(0.0),
        )
    }

    /// This matrix conjugated by a translation to `(ox, oy)`:
    /// `T(origin) * self * T(-origin)` -- the transform-origin
    /// application.
    pub fn about_origin(self, ox: f32, oy: f32) -> Matrix2d {
        Matrix2d::translation(ox, oy)
            .multiply(self)
            .multiply(Matrix2d::translation(-ox, -oy))
    }

    /// CSS serialization, `matrix(a, b, c, d, e, f)`.
    pub fn to_css(self) -> String {
        fn num(v: f32) -> String {
            let v = if v == 0.0 { 0.0 } else { v };
            let s = format!("{v:.6}");
            s.trim_end_matches('0').trim_end_matches('.').to_string()
        }
        format!(
            "matrix({}, {}, {}, {}, {}, {})",
            num(self.a),
            num(self.b),
            num(self.c),
            num(self.d),
            num(self.e),
            num(self.f)
        )
    }
}

/// A length-percentage component pair (`px` + `pct` of the
/// reference box axis), as the engine length parser returns.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LenPct {
    pub px: f32,
    pub pct: f32,
}

impl LenPct {
    pub fn resolve(self, basis: f32) -> f32 {
        self.px + self.pct / 100.0 * basis
    }
    pub fn is_zero(self) -> bool {
        self.px == 0.0 && self.pct == 0.0
    }
}

/// One authored transform function, percentages not yet
/// resolved against the element's border box.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TransformFn {
    Matrix(Matrix2d),
    Translate(LenPct, LenPct),
    Scale(f32, f32),
    /// Radians, clockwise.
    Rotate(f32),
    /// Radians (x, y).
    Skew(f32, f32),
}

impl TransformFn {
    fn resolve(self, box_w: f32, box_h: f32) -> Matrix2d {
        match self {
            TransformFn::Matrix(m) => m,
            TransformFn::Translate(x, y) => {
                Matrix2d::translation(x.resolve(box_w), y.resolve(box_h))
            }
            TransformFn::Scale(x, y) => Matrix2d::scaling(x, y),
            TransformFn::Rotate(rad) => Matrix2d::rotation(rad),
            TransformFn::Skew(x, y) => Matrix2d::skew(x, y),
        }
    }
}

/// An authored `transform` list (never empty; `none` is
/// represented as no list on the style).
#[derive(Clone, Debug, PartialEq)]
pub struct TransformList(pub Vec<TransformFn>);

impl TransformList {
    /// Resolve against the border box: functions compose
    /// left-outermost, per CSS.
    pub fn resolve(&self, box_w: f32, box_h: f32) -> Matrix2d {
        let mut acc = Matrix2d::IDENTITY;
        for f in &self.0 {
            acc = acc.multiply(f.resolve(box_w, box_h));
        }
        acc
    }
}

/// `transform-origin`: offsets from the border box's top-left
/// (percentages of width/height respectively).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TransformOrigin {
    pub x: LenPct,
    pub y: LenPct,
}

impl Default for TransformOrigin {
    /// Initial value `50% 50%`.
    fn default() -> Self {
        TransformOrigin {
            x: LenPct { px: 0.0, pct: 50.0 },
            y: LenPct { px: 0.0, pct: 50.0 },
        }
    }
}

impl TransformOrigin {
    pub fn resolve(self, box_w: f32, box_h: f32) -> (f32, f32) {
        (self.x.resolve(box_w), self.y.resolve(box_h))
    }
}

/// The individual transform properties (`translate`, `rotate`,
/// `scale`), each `none` unless authored.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct IndividualTransform {
    pub translate: Option<(LenPct, LenPct)>,
    /// Radians, clockwise (axis forms project like the
    /// matching 3D functions).
    pub rotate: Option<Matrix2d>,
    pub scale: Option<(f32, f32)>,
}

impl IndividualTransform {
    pub fn is_none(&self) -> bool {
        self.translate.is_none() && self.rotate.is_none() && self.scale.is_none()
    }

    fn resolve(&self, box_w: f32, box_h: f32) -> Matrix2d {
        let mut acc = Matrix2d::IDENTITY;
        if let Some((x, y)) = self.translate {
            acc = acc.multiply(Matrix2d::translation(x.resolve(box_w), y.resolve(box_h)));
        }
        if let Some(rotate) = self.rotate {
            acc = acc.multiply(rotate);
        }
        if let Some((x, y)) = self.scale {
            acc = acc.multiply(Matrix2d::scaling(x, y));
        }
        acc
    }
}

/// The element's used transform matrix in border-box-local
/// coordinates (origin applied), or `None` when there is no
/// transform or it resolves to the identity. Individual
/// properties apply before (outside) the `transform` list.
pub fn used_transform_matrix(
    list: Option<&TransformList>,
    individual: &IndividualTransform,
    origin: TransformOrigin,
    box_w: f32,
    box_h: f32,
) -> Option<Matrix2d> {
    if list.is_none() && individual.is_none() {
        return None;
    }
    let mut acc = individual.resolve(box_w, box_h);
    if let Some(list) = list {
        acc = acc.multiply(list.resolve(box_w, box_h));
    }
    if !acc.is_finite() || acc.is_identity() {
        return None;
    }
    let (ox, oy) = origin.resolve(box_w, box_h);
    Some(acc.about_origin(ox, oy))
}

// ------------------------------------------------------------------ parsing

fn parse_number(token: &str) -> Option<f32> {
    let t = token.trim();
    // calc() numbers: the engine calc evaluator handles
    // arithmetic; a length result is not a number here.
    if t.contains('(') {
        return crate::engine::eval_calc_number(t);
    }
    let v: f32 = t.parse().ok()?;
    v.is_finite().then_some(v)
}

/// A scale factor: number or percentage (`scale(50%)`).
fn parse_scale_factor(token: &str) -> Option<f32> {
    let t = token.trim();
    if let Some(pct) = t.strip_suffix('%') {
        let v: f32 = pct.trim().parse().ok()?;
        return v.is_finite().then_some(v / 100.0);
    }
    parse_number(t)
}

/// Angle to radians. A unit is required except for zero.
pub fn parse_angle(token: &str) -> Option<f32> {
    let t = token.trim().to_ascii_lowercase();
    for (suffix, factor) in [
        ("deg", std::f32::consts::PI / 180.0),
        ("grad", std::f32::consts::PI / 200.0),
        ("turn", std::f32::consts::TAU),
        ("rad", 1.0),
    ] {
        if let Some(num) = t.strip_suffix(suffix) {
            let v = parse_number(num)?;
            let rad = v * factor;
            return rad.is_finite().then_some(rad);
        }
    }
    // calc() angles are not evaluated (no angle type in the
    // engine calc); unitless zero is the only bare angle.
    match t.parse::<f32>() {
        Ok(v) if v == 0.0 => Some(0.0),
        _ => None,
    }
}

fn parse_len_pct(token: &str, font_size: f32) -> Option<LenPct> {
    let (px, pct) = crate::engine::parse_length_pct(token.trim(), font_size)?;
    Some(LenPct { px, pct })
}

/// Split a function's argument list on top-level commas, or
/// on whitespace when the modern space syntax is used
/// (`translate(10px 20px)`). Commas inside `calc()` do not
/// split.
fn split_args(args: &str) -> Vec<String> {
    let mut parts: Vec<String> = Vec::new();
    let mut depth = 0i32;
    let mut current = String::new();
    let has_comma = {
        let mut d = 0i32;
        let mut found = false;
        for ch in args.chars() {
            match ch {
                '(' => d += 1,
                ')' => d -= 1,
                ',' if d == 0 => found = true,
                _ => {}
            }
        }
        found
    };
    for ch in args.chars() {
        match ch {
            '(' => {
                depth += 1;
                current.push(ch);
            }
            ')' => {
                depth -= 1;
                current.push(ch);
            }
            ',' if depth == 0 && has_comma => {
                parts.push(std::mem::take(&mut current));
            }
            c if c.is_whitespace() && depth == 0 && !has_comma => {
                if !current.trim().is_empty() {
                    parts.push(std::mem::take(&mut current));
                } else {
                    current.clear();
                }
            }
            _ => current.push(ch),
        }
    }
    if !current.trim().is_empty() || has_comma {
        parts.push(current);
    }
    parts.into_iter().map(|p| p.trim().to_string()).collect()
}

/// Parse one `name(args)` function. `None` = invalid, which
/// invalidates the whole declaration (CSS error handling).
fn parse_function(name: &str, args: &str, font_size: f32) -> Option<TransformFn> {
    let argv = split_args(args);
    let zero = LenPct::default();
    match name {
        "matrix" => {
            if argv.len() != 6 {
                return None;
            }
            let mut v = [0.0f32; 6];
            for (slot, arg) in v.iter_mut().zip(&argv) {
                *slot = parse_number(arg)?;
            }
            Some(TransformFn::Matrix(Matrix2d {
                a: v[0],
                b: v[1],
                c: v[2],
                d: v[3],
                e: v[4],
                f: v[5],
            }))
        }
        "matrix3d" => {
            // Column-major 4x4; keep the 2D part (a, b, c, d,
            // e, f) = m11, m12, m21, m22, m41, m42.
            if argv.len() != 16 {
                return None;
            }
            let mut v = [0.0f32; 16];
            for (slot, arg) in v.iter_mut().zip(&argv) {
                *slot = parse_number(arg)?;
            }
            Some(TransformFn::Matrix(Matrix2d {
                a: v[0],
                b: v[1],
                c: v[4],
                d: v[5],
                e: v[12],
                f: v[13],
            }))
        }
        "translate" => {
            if argv.is_empty() || argv.len() > 2 {
                return None;
            }
            let x = parse_len_pct(&argv[0], font_size)?;
            let y = if argv.len() == 2 {
                parse_len_pct(&argv[1], font_size)?
            } else {
                zero
            };
            Some(TransformFn::Translate(x, y))
        }
        "translatex" => {
            if argv.len() != 1 {
                return None;
            }
            Some(TransformFn::Translate(
                parse_len_pct(&argv[0], font_size)?,
                zero,
            ))
        }
        "translatey" => {
            if argv.len() != 1 {
                return None;
            }
            Some(TransformFn::Translate(
                zero,
                parse_len_pct(&argv[0], font_size)?,
            ))
        }
        "translate3d" => {
            if argv.len() != 3 {
                return None;
            }
            // z must be a length (percentages invalid there);
            // it projects away.
            let z = parse_len_pct(&argv[2], font_size)?;
            if z.pct != 0.0 {
                return None;
            }
            Some(TransformFn::Translate(
                parse_len_pct(&argv[0], font_size)?,
                parse_len_pct(&argv[1], font_size)?,
            ))
        }
        "translatez" => {
            if argv.len() != 1 {
                return None;
            }
            let z = parse_len_pct(&argv[0], font_size)?;
            (z.pct == 0.0).then_some(TransformFn::Translate(zero, zero))
        }
        "scale" => {
            if argv.is_empty() || argv.len() > 2 {
                return None;
            }
            let x = parse_scale_factor(&argv[0])?;
            let y = if argv.len() == 2 {
                parse_scale_factor(&argv[1])?
            } else {
                x
            };
            Some(TransformFn::Scale(x, y))
        }
        "scalex" => {
            if argv.len() != 1 {
                return None;
            }
            Some(TransformFn::Scale(parse_scale_factor(&argv[0])?, 1.0))
        }
        "scaley" => {
            if argv.len() != 1 {
                return None;
            }
            Some(TransformFn::Scale(1.0, parse_scale_factor(&argv[0])?))
        }
        "scale3d" => {
            if argv.len() != 3 {
                return None;
            }
            parse_scale_factor(&argv[2])?;
            Some(TransformFn::Scale(
                parse_scale_factor(&argv[0])?,
                parse_scale_factor(&argv[1])?,
            ))
        }
        "scalez" => {
            if argv.len() != 1 {
                return None;
            }
            parse_scale_factor(&argv[0])?;
            Some(TransformFn::Scale(1.0, 1.0))
        }
        "rotate" | "rotatez" => {
            if argv.len() != 1 {
                return None;
            }
            Some(TransformFn::Rotate(parse_angle(&argv[0])?))
        }
        "rotatex" => {
            if argv.len() != 1 {
                return None;
            }
            // Projected: vertical foreshortening, no perspective.
            Some(TransformFn::Scale(1.0, parse_angle(&argv[0])?.cos()))
        }
        "rotatey" => {
            if argv.len() != 1 {
                return None;
            }
            Some(TransformFn::Scale(parse_angle(&argv[0])?.cos(), 1.0))
        }
        "rotate3d" => {
            if argv.len() != 4 {
                return None;
            }
            let (x, y, z) = (
                parse_number(&argv[0])?,
                parse_number(&argv[1])?,
                parse_number(&argv[2])?,
            );
            let angle = parse_angle(&argv[3])?;
            let len = (x * x + y * y + z * z).sqrt();
            if len == 0.0 {
                // Zero axis: identity per spec.
                return Some(TransformFn::Matrix(Matrix2d::IDENTITY));
            }
            let (x, y, z) = (x / len, y / len, z / len);
            // 2D projection of the Rodrigues rotation: keep
            // the x/y rows and columns of the 3D matrix.
            let (s, c) = angle.sin_cos();
            let t = 1.0 - c;
            Some(TransformFn::Matrix(Matrix2d {
                a: t * x * x + c,
                b: t * x * y + s * z,
                c: t * x * y - s * z,
                d: t * y * y + c,
                e: 0.0,
                f: 0.0,
            }))
        }
        "skew" => {
            if argv.is_empty() || argv.len() > 2 {
                return None;
            }
            let x = parse_angle(&argv[0])?;
            let y = if argv.len() == 2 {
                parse_angle(&argv[1])?
            } else {
                0.0
            };
            Some(TransformFn::Skew(x, y))
        }
        "skewx" => {
            if argv.len() != 1 {
                return None;
            }
            Some(TransformFn::Skew(parse_angle(&argv[0])?, 0.0))
        }
        "skewy" => {
            if argv.len() != 1 {
                return None;
            }
            Some(TransformFn::Skew(0.0, parse_angle(&argv[0])?))
        }
        "perspective" => {
            // Parses (length, no percentage); no perspective in
            // a 2D projection, labeled in the module docs.
            if argv.len() != 1 {
                return None;
            }
            let d = parse_len_pct(&argv[0], font_size)?;
            (d.pct == 0.0 && d.px > 0.0).then_some(TransformFn::Matrix(Matrix2d::IDENTITY))
        }
        _ => None,
    }
}

/// Parse a `transform` value. Outer `None` = invalid
/// declaration; `Some(None)` = `none`; `Some(Some(list))` =
/// the list. Whitespace between functions is optional.
pub fn parse_transform(value: &str, font_size: f32) -> Option<Option<TransformList>> {
    let v = value.trim();
    if v.eq_ignore_ascii_case("none") {
        return Some(None);
    }
    let bytes = v.as_bytes();
    let mut i = 0usize;
    let mut functions = Vec::new();
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let name_start = i;
        while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'-') {
            i += 1;
        }
        if name_start == i {
            return None;
        }
        let name = v[name_start..i].to_ascii_lowercase();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'(' {
            return None;
        }
        // Matching close paren (calc() nests inside).
        let args_start = i + 1;
        let mut depth = 1i32;
        i += 1;
        while i < bytes.len() && depth > 0 {
            match bytes[i] {
                b'(' => depth += 1,
                b')' => depth -= 1,
                _ => {}
            }
            i += 1;
        }
        if depth != 0 {
            return None;
        }
        let args = &v[args_start..i - 1];
        functions.push(parse_function(&name, args, font_size)?);
        if functions.len() > MAX_TRANSFORM_FUNCTIONS {
            return None;
        }
    }
    if functions.is_empty() {
        return None;
    }
    Some(Some(TransformList(functions)))
}

/// Parse `transform-origin`: one or two of keyword /
/// length-percentage (a third z length parses and is
/// ignored in 2D). Keyword order is flexible (`top left`
/// equals `left top`); a lone keyword centers the other axis.
pub fn parse_transform_origin(value: &str, font_size: f32) -> Option<TransformOrigin> {
    let tokens: Vec<&str> = value.split_whitespace().collect();
    if tokens.is_empty() || tokens.len() > 3 {
        return None;
    }
    if tokens.len() == 3 {
        // z offset: length only, projected away.
        let z = parse_len_pct(tokens[2], font_size)?;
        if z.pct != 0.0 {
            return None;
        }
    }
    let pct = |p: f32| LenPct { px: 0.0, pct: p };
    let mut x: Option<LenPct> = None;
    let mut y: Option<LenPct> = None;
    let mut positional: Vec<LenPct> = Vec::new();
    for token in &tokens[..tokens.len().min(2)] {
        match token.to_ascii_lowercase().as_str() {
            "left" => {
                if x.is_some() {
                    return None;
                }
                x = Some(pct(0.0));
            }
            "right" => {
                if x.is_some() {
                    return None;
                }
                x = Some(pct(100.0));
            }
            "top" => {
                if y.is_some() {
                    return None;
                }
                y = Some(pct(0.0));
            }
            "bottom" => {
                if y.is_some() {
                    return None;
                }
                y = Some(pct(100.0));
            }
            "center" => positional.push(pct(50.0)),
            _ => positional.push(parse_len_pct(token, font_size)?),
        }
    }
    // Positional values fill x then y, skipping axes a keyword
    // already claimed (so `top 10px` is x=10px, y=top).
    for value in positional {
        if x.is_none() {
            x = Some(value);
        } else if y.is_none() {
            y = Some(value);
        } else {
            return None;
        }
    }
    Some(TransformOrigin {
        x: x.unwrap_or_else(|| pct(50.0)),
        y: y.unwrap_or_else(|| pct(50.0)),
    })
}

/// Parse the individual `translate` property: `none` or one
/// to three length-percentages (z length projects away).
/// Outer `None` = invalid.
pub fn parse_translate_property(value: &str, font_size: f32) -> Option<Option<(LenPct, LenPct)>> {
    let v = value.trim();
    if v.eq_ignore_ascii_case("none") {
        return Some(None);
    }
    let tokens: Vec<&str> = v.split_whitespace().collect();
    if tokens.is_empty() || tokens.len() > 3 {
        return None;
    }
    let x = parse_len_pct(tokens[0], font_size)?;
    let y = if tokens.len() >= 2 {
        parse_len_pct(tokens[1], font_size)?
    } else {
        LenPct::default()
    };
    if tokens.len() == 3 {
        let z = parse_len_pct(tokens[2], font_size)?;
        if z.pct != 0.0 {
            return None;
        }
    }
    Some(Some((x, y)))
}

/// Parse the individual `rotate` property: `none`, an angle,
/// `x|y|z <angle>`, or `<number> <number> <number> <angle>`.
/// Returns the projected matrix. Outer `None` = invalid.
pub fn parse_rotate_property(value: &str) -> Option<Option<Matrix2d>> {
    let v = value.trim();
    if v.eq_ignore_ascii_case("none") {
        return Some(None);
    }
    let tokens: Vec<&str> = v.split_whitespace().collect();
    let matrix = match tokens.len() {
        1 => Matrix2d::rotation(parse_angle(tokens[0])?),
        2 => {
            let angle = parse_angle(tokens[1])?;
            match tokens[0].to_ascii_lowercase().as_str() {
                "x" => Matrix2d::scaling(1.0, angle.cos()),
                "y" => Matrix2d::scaling(angle.cos(), 1.0),
                "z" => Matrix2d::rotation(angle),
                _ => return None,
            }
        }
        4 => {
            // Reuse rotate3d projection.
            match parse_function("rotate3d", &tokens.join(","), 16.0)? {
                TransformFn::Matrix(m) => m,
                _ => return None,
            }
        }
        _ => return None,
    };
    Some(Some(matrix))
}

/// Parse the individual `scale` property: `none` or one to
/// three numbers/percentages (z projects away).
/// Outer `None` = invalid.
pub fn parse_scale_property(value: &str) -> Option<Option<(f32, f32)>> {
    let v = value.trim();
    if v.eq_ignore_ascii_case("none") {
        return Some(None);
    }
    let tokens: Vec<&str> = v.split_whitespace().collect();
    if tokens.is_empty() || tokens.len() > 3 {
        return None;
    }
    let x = parse_scale_factor(tokens[0])?;
    let y = if tokens.len() >= 2 {
        parse_scale_factor(tokens[1])?
    } else {
        x
    };
    if tokens.len() == 3 {
        parse_scale_factor(tokens[2])?;
    }
    Some(Some((x, y)))
}

// ------------------------------------------------------------------ quad strips

/// X span of a convex quad at horizontal line `y`, if the
/// line crosses it.
fn quad_span_at(corners: &[(f32, f32); 4], y: f32) -> Option<(f32, f32)> {
    let mut min_x = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    for i in 0..4 {
        let (x1, y1) = corners[i];
        let (x2, y2) = corners[(i + 1) % 4];
        if (y1 - y) * (y2 - y) > 0.0 {
            continue; // edge strictly on one side
        }
        if (y2 - y1).abs() < 1e-9 {
            if (y1 - y).abs() < 1e-9 {
                min_x = min_x.min(x1.min(x2));
                max_x = max_x.max(x1.max(x2));
            }
            continue;
        }
        let t = ((y - y1) / (y2 - y1)).clamp(0.0, 1.0);
        let x = x1 + t * (x2 - x1);
        min_x = min_x.min(x);
        max_x = max_x.max(x);
    }
    (max_x > min_x).then_some((min_x, max_x))
}

/// Scanline-decompose a transformed rect (convex quad) into
/// horizontal strips `(x, y, w, h)` the axis-aligned paint
/// list can carry. Strip count is capped; each strip spans
/// the quad's width at its center line.
pub fn quad_strips(corners: &[(f32, f32); 4]) -> Vec<(f32, f32, f32, f32)> {
    let min_y = corners.iter().map(|c| c.1).fold(f32::INFINITY, f32::min);
    let max_y = corners
        .iter()
        .map(|c| c.1)
        .fold(f32::NEG_INFINITY, f32::max);
    let height = max_y - min_y;
    if !height.is_finite() || height <= 0.0 {
        return Vec::new();
    }
    let bands = (height.ceil() as usize).clamp(1, MAX_QUAD_STRIPS);
    let band_h = height / bands as f32;
    let mut strips = Vec::with_capacity(bands);
    for band in 0..bands {
        let y = min_y + band as f32 * band_h;
        if let Some((x1, x2)) = quad_span_at(corners, y + band_h / 2.0) {
            strips.push((x1, y, x2 - x1, band_h));
        }
    }
    strips
}

/// Scanline-decompose a border ring: outer quad minus the
/// inner quad (the rect inset by the border width, before
/// transformation). Each strip emits up to two segments.
pub fn quad_ring_strips(
    outer: &[(f32, f32); 4],
    inner: &[(f32, f32); 4],
) -> Vec<(f32, f32, f32, f32)> {
    let min_y = outer.iter().map(|c| c.1).fold(f32::INFINITY, f32::min);
    let max_y = outer.iter().map(|c| c.1).fold(f32::NEG_INFINITY, f32::max);
    let height = max_y - min_y;
    if !height.is_finite() || height <= 0.0 {
        return Vec::new();
    }
    let bands = (height.ceil() as usize).clamp(1, MAX_QUAD_STRIPS);
    let band_h = height / bands as f32;
    let mut strips = Vec::new();
    for band in 0..bands {
        let y = min_y + band as f32 * band_h;
        let center = y + band_h / 2.0;
        let Some((ox1, ox2)) = quad_span_at(outer, center) else {
            continue;
        };
        match quad_span_at(inner, center) {
            Some((ix1, ix2)) if ix2 > ox1 && ix1 < ox2 => {
                if ix1 > ox1 {
                    strips.push((ox1, y, ix1.min(ox2) - ox1, band_h));
                }
                if ix2 < ox2 {
                    let start = ix2.max(ox1);
                    strips.push((start, y, ox2 - start, band_h));
                }
            }
            _ => strips.push((ox1, y, ox2 - ox1, band_h)),
        }
    }
    strips
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-4
    }

    fn resolved(value: &str, w: f32, h: f32) -> Matrix2d {
        parse_transform(value, 16.0)
            .expect("valid")
            .expect("not none")
            .resolve(w, h)
    }

    #[test]
    fn matrix_algebra() {
        let m = Matrix2d::translation(10.0, 20.0).multiply(Matrix2d::scaling(2.0, 3.0));
        assert_eq!(m.apply(1.0, 1.0), (12.0, 23.0));
        let inv = m.inverse().expect("invertible");
        let (x, y) = inv.apply(12.0, 23.0);
        assert!(close(x, 1.0) && close(y, 1.0));
        assert!(Matrix2d::scaling(0.0, 1.0).inverse().is_none());
        assert!(Matrix2d::IDENTITY.is_identity());
        assert!(Matrix2d::scaling(-1.0, 1.0).is_axis_aligned());
        assert!(!Matrix2d::rotation(0.1).is_axis_aligned());
        // Origin conjugation fixes the origin point.
        let about = Matrix2d::scaling(2.0, 2.0).about_origin(50.0, 40.0);
        assert_eq!(about.apply(50.0, 40.0), (50.0, 40.0));
        assert_eq!(about.apply(60.0, 40.0), (70.0, 40.0));
        assert_eq!(
            Matrix2d::translation(1.5, -2.0).to_css(),
            "matrix(1, 0, 0, 1, 1.5, -2)"
        );
    }

    #[test]
    fn parse_lists_and_units() {
        // Percentages against the border box, em against font.
        let m = resolved("translate(50%, 1em)", 200.0, 80.0);
        assert_eq!((m.e, m.f), (100.0, 16.0));
        // Space syntax and calc().
        let m = resolved("translate(10px 20px) scale(calc(1 + 1))", 100.0, 100.0);
        assert_eq!(m.apply(0.0, 0.0), (10.0, 20.0));
        assert_eq!(m.apply(1.0, 1.0), (12.0, 22.0));
        // Angle units agree.
        for value in ["rotate(90deg)", "rotate(0.25turn)", "rotate(100grad)"] {
            let m = resolved(value, 10.0, 10.0);
            let (x, y) = m.apply(1.0, 0.0);
            assert!(close(x, 0.0) && close(y, 1.0), "{value}: {x},{y}");
        }
        let m = resolved("rotate(1.5707963rad)", 10.0, 10.0);
        assert!(close(m.apply(1.0, 0.0).1, 1.0));
        // Composition order: translate outside, scale inside.
        let m = resolved("translate(100px, 0) scale(2)", 10.0, 10.0);
        assert_eq!(m.apply(10.0, 0.0), (120.0, 0.0));
        let m = resolved("scale(2) translate(100px, 0)", 10.0, 10.0);
        assert_eq!(m.apply(10.0, 0.0), (220.0, 0.0));
        // matrix() and skew.
        let m = resolved("matrix(1, 0, 0, 1, 5, 6)", 10.0, 10.0);
        assert_eq!(m.apply(1.0, 1.0), (6.0, 7.0));
        let m = resolved("skewX(45deg)", 10.0, 10.0);
        assert!(close(m.apply(0.0, 10.0).0, 10.0));
        // No whitespace needed between functions.
        assert!(parse_transform("scale(2)rotate(1deg)", 16.0).is_some());
        assert_eq!(parse_transform("none", 16.0), Some(None));
        assert_eq!(parse_transform("NONE", 16.0), Some(None));
    }

    #[test]
    fn parse_3d_projection() {
        let m = resolved("translate3d(10px, 20px, 5px)", 100.0, 100.0);
        assert_eq!((m.e, m.f), (10.0, 20.0));
        let m = resolved("rotateY(60deg)", 100.0, 100.0);
        assert!(close(m.a, 0.5) && close(m.d, 1.0));
        let m = resolved("rotateX(60deg)", 100.0, 100.0);
        assert!(close(m.a, 1.0) && close(m.d, 0.5));
        let m = resolved("rotate3d(0, 0, 1, 90deg)", 100.0, 100.0);
        assert!(close(m.apply(1.0, 0.0).1, 1.0));
        let m = resolved("rotate3d(0, 0, 0, 90deg)", 100.0, 100.0);
        assert!(m.is_identity());
        let m = resolved("matrix3d(1,0,0,0, 0,1,0,0, 0,0,1,0, 7,8,0,1)", 100.0, 100.0);
        assert_eq!((m.e, m.f), (7.0, 8.0));
        assert!(resolved("perspective(500px) scale(2)", 10.0, 10.0).a == 2.0);
    }

    #[test]
    fn parse_rejects_invalid() {
        for bad in [
            "",
            "spin(1turn)",
            "rotate(90)",            // unitless nonzero angle
            "translate(10%) scale(", // unbalanced
            "scale(1, 2, 3)",
            "matrix(1, 2, 3)",
            "translate(10px,)",
            "rotate(1deg) junk",
            "translate3d(0, 0, 10%)", // z percentage invalid
            "perspective(0)",
            "scale(foo)",
        ] {
            assert!(
                parse_transform(bad, 16.0).is_none(),
                "{bad:?} must be invalid"
            );
        }
        let long = "scale(1) ".repeat(MAX_TRANSFORM_FUNCTIONS + 1);
        assert!(parse_transform(&long, 16.0).is_none());
    }

    #[test]
    fn origin_parsing() {
        let o = parse_transform_origin("left top", 16.0).unwrap();
        assert_eq!(o.resolve(200.0, 80.0), (0.0, 0.0));
        let o = parse_transform_origin("top left", 16.0).unwrap();
        assert_eq!(o.resolve(200.0, 80.0), (0.0, 0.0));
        let o = parse_transform_origin("right", 16.0).unwrap();
        assert_eq!(o.resolve(200.0, 80.0), (200.0, 40.0));
        let o = parse_transform_origin("bottom", 16.0).unwrap();
        assert_eq!(o.resolve(200.0, 80.0), (100.0, 80.0));
        let o = parse_transform_origin("25% 10px", 16.0).unwrap();
        assert_eq!(o.resolve(200.0, 80.0), (50.0, 10.0));
        let o = parse_transform_origin("top 10px", 16.0).unwrap();
        assert_eq!(o.resolve(200.0, 80.0), (10.0, 0.0));
        let o = parse_transform_origin("center", 16.0).unwrap();
        assert_eq!(o.resolve(200.0, 80.0), (100.0, 40.0));
        assert!(parse_transform_origin("left right", 16.0).is_none());
        assert!(parse_transform_origin("up", 16.0).is_none());
        assert_eq!(
            TransformOrigin::default().resolve(200.0, 80.0),
            (100.0, 40.0)
        );
    }

    #[test]
    fn individual_properties() {
        let mut ind = IndividualTransform::default();
        ind.translate = parse_translate_property("10px 50%", 16.0).unwrap();
        ind.rotate = parse_rotate_property("90deg").unwrap();
        ind.scale = parse_scale_property("2 50%").unwrap();
        // Spec order: translate, rotate, scale, then list.
        let list = parse_transform("translate(1px, 0)", 16.0).unwrap();
        let m = used_transform_matrix(
            list.as_ref(),
            &ind,
            parse_transform_origin("0 0", 16.0).unwrap(),
            100.0,
            80.0,
        )
        .expect("matrix");
        // Point (0,0): list -> (1,0); scale -> (2,0);
        // rotate 90 -> (0,2); translate -> (10, 42).
        let (x, y) = m.apply(0.0, 0.0);
        assert!(close(x, 10.0) && close(y, 42.0), "{x},{y}");
        assert_eq!(parse_translate_property("none", 16.0), Some(None));
        assert_eq!(parse_rotate_property("none"), Some(None));
        assert_eq!(parse_scale_property("none"), Some(None));
        let flip = parse_rotate_property("y 180deg").unwrap().unwrap();
        assert!(close(flip.a, -1.0));
        assert!(parse_rotate_property("q 1deg").is_none());
        assert!(parse_scale_property("1 2 3 4").is_none());
        // Identity resolves to no transform.
        let list = parse_transform("scale(1) rotate(0deg)", 16.0).unwrap();
        assert!(used_transform_matrix(
            list.as_ref(),
            &IndividualTransform::default(),
            TransformOrigin::default(),
            100.0,
            100.0
        )
        .is_none());
    }

    #[test]
    fn quad_strip_decomposition() {
        // 100x100 square rotated 45deg about its center: a
        // diamond ~141 wide/tall, strips cover its area.
        let m = Matrix2d::rotation(std::f32::consts::FRAC_PI_4).about_origin(50.0, 50.0);
        let corners = m.transform_corners(0.0, 0.0, 100.0, 100.0);
        let strips = quad_strips(&corners);
        assert!(strips.len() > 100 && strips.len() <= MAX_QUAD_STRIPS);
        let area: f32 = strips.iter().map(|s| s.2 * s.3).sum();
        assert!((area - 10_000.0).abs() < 400.0, "area {area}");
        let (x, y, w, h) = m.transform_rect_aabb(0.0, 0.0, 100.0, 100.0);
        assert!(
            (w - 141.42).abs() < 0.01 && (h - 141.42).abs() < 0.01,
            "{x},{y},{w},{h}"
        );
        // Ring: 100x100 with 10px border, rotated; area is the
        // ring's, not the full square's.
        let inner = m.transform_corners(10.0, 10.0, 80.0, 80.0);
        let ring = quad_ring_strips(&corners, &inner);
        let ring_area: f32 = ring.iter().map(|s| s.2 * s.3).sum();
        assert!((ring_area - 3_600.0).abs() < 400.0, "ring area {ring_area}");
        // Degenerate quad paints nothing.
        assert!(quad_strips(&[(0.0, 0.0); 4]).is_empty());
    }
}
