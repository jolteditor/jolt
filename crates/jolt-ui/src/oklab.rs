// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from
// platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/skeleton/rendering/EditorSkeletonOklab.kt.

//! Colors in Oklab, where the same change looks about as large to the eye in every color.

use jolt_theme::Color;

type Matrix = [[f64; 3]; 3];

const XYZ_TO_LMS: Matrix = [
    [0.8190224379967030, 0.3619062600528904, -0.1288737815209879],
    [0.0329836539323885, 0.9292868615863434, 0.0361446663506424],
    [0.0481771893596242, 0.2642395317527308, 0.6335478284694309],
];
const LMS_TO_OKLAB: Matrix = [
    [0.2104542683093140, 0.7936177747023054, -0.0040720430116193],
    [1.9779985324311684, -2.4285922420485799, 0.4505937096174110],
    [0.0259040424655478, 0.7827717124575296, -0.8086757549230774],
];
const LMS_TO_XYZ: Matrix = [
    [1.2268798758459243, -0.5578149944602171, 0.2813910456659647],
    [-0.0405757452148008, 1.1122868032803170, -0.0717110580655164],
    [-0.0763729366746601, -0.4214933324022432, 1.5869240198367816],
];
const OKLAB_TO_LMS: Matrix = [
    [1., 0.3963377773761749, 0.2158037573099136],
    [1., -0.1055613458156586, -0.0638541728258133],
    [1., -0.0894841775298119, -1.2914855480194092],
];
const LINEAR_RGB_TO_XYZ: Matrix = [
    [506752. / 1228815., 87881. / 245763., 12673. / 70218.],
    [87098. / 409605., 175762. / 245763., 12673. / 175545.],
    [7918. / 409605., 87881. / 737289., 1001167. / 1053270.],
];
const XYZ_TO_LINEAR_RGB: Matrix = [
    [12831. / 3959., -329. / 214., -1974. / 3959.],
    [-851781. / 878810., 1648619. / 878810., 36519. / 878810.],
    [705. / 12673., -2585. / 12673., 705. / 667.],
];

fn multiply(matrix: &Matrix, [x, y, z]: [f64; 3]) -> [f64; 3] {
    matrix.map(|row| row[0] * x + row[1] * y + row[2] * z)
}

/// Its lightness, green to red and blue to yellow.
fn from_color(color: Color) -> [f64; 3] {
    let linear = [color.r, color.g, color.b].map(|channel| {
        let value = f64::from(channel) / 255.;
        if value <= 0.04045 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
    });
    let lms = multiply(&XYZ_TO_LMS, multiply(&LINEAR_RGB_TO_XYZ, linear));
    multiply(&LMS_TO_OKLAB, lms.map(f64::cbrt))
}

/// What RGB can't show is cut off.
fn to_color(lab: [f64; 3], alpha: u8) -> Color {
    let lms = multiply(&OKLAB_TO_LMS, lab).map(|value| value.powi(3));
    let [r, g, b] = multiply(&XYZ_TO_LINEAR_RGB, multiply(&LMS_TO_XYZ, lms)).map(|value| {
        let value = if value <= 0.0031308 { 12.92 * value } else { 1.055 * value.powf(1. / 2.4) - 0.055 };
        (value.clamp(0., 1.) * 255.).round() as u8
    });
    Color::rgba(r, g, b, alpha)
}

/// The color with `delta` more lightness, of which there is from 0 to 1.
pub fn shift_lightness(color: Color, delta: f64) -> Color {
    let [lightness, a, b] = from_color(color);
    to_color([(lightness + delta).clamp(0., 1.), a, b], color.a)
}

/// The color `fraction` of the way from `first` to `second` (`Ramp.colorAt`).
pub fn between(first: Color, second: Color, fraction: f64) -> Color {
    if fraction <= 0. {
        return first;
    }
    if fraction >= 1. {
        return second;
    }
    let (from, to) = (from_color(first), from_color(second));
    let part = |from: f64, to: f64| from + fraction * (to - from);
    let alpha = part(f64::from(first.a), f64::from(second.a)).round() as u8;
    to_color([part(from[0], to[0]), part(from[1], to[1]), part(from[2], to[2])], alpha)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_colors_and_shifts_them() {
        for color in [Color::rgb(0x19, 0x1A, 0x1C), Color::rgb(255, 255, 255), Color::rgb(0x35, 0x74, 0xF0)] {
            assert_eq!(shift_lightness(color, 0.), color);
        }
        // As the reference computes them.
        assert_eq!(shift_lightness(Color::rgb(255, 255, 255), -0.13), Color::rgb(0xD4, 0xD4, 0xD4));
        assert_eq!(shift_lightness(Color::rgb(0x19, 0x1A, 0x1C), 0.13), Color::rgb(0x39, 0x3A, 0x3C));
    }
}
