// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/color-picker/src/com/intellij/ui/colorpicker/ColorPickerBuilder.kt
// - platform/platform-impl/color-picker/src/com/intellij/ui/colorpicker/ColorAdjustPanel.kt
// - platform/platform-impl/color-picker/src/com/intellij/ui/colorpicker/ColorValuePanel.kt
// - platform/platform-impl/color-picker/src/com/intellij/ui/colorpicker/RecentColorsPalette.kt

//! Where the parts of a color picker are, which its panels lay out as `BoxLayout`, `GridBagLayout` and `GridLayout` do.

/// `PICKER_PREFERRED_WIDTH`, `HORIZONTAL_MARGIN_TO_PICKER_BORDER` and `PICKER_BORDER`'s bottom.
const PREFERRED_WIDTH: i32 = 300;
const MARGIN: i32 = 14;
const BOTTOM: i32 = 10;
/// The heights the square may take, the least and the preferred (`SaturationBrightnessComponent`).
const SQUARE: (i32, i32) = (140, 150);
/// `PANEL_PREFERRED_SIZE` and `PANEL_BORDER`'s top of the panel to adjust the color with, `COLOR_INDICATOR_SIZE`, and the
/// height of a slider with the border of the panel around it when it is alone.
const ADJUST: i32 = 80;
const ADJUST_TOP: i32 = 4;
const INDICATOR: i32 = 45;
const SLIDER: i32 = 22;
const SLIDER_WIDTH: i32 = 100;
const SLIDER_BORDER: i32 = 9;
/// `PREFERRED_PANEL_SIZE` of the panel with the fields.
const VALUES: i32 = 50;
/// The recent colors' rows and columns, a button's size and the border around them.
pub const RECENT_ROWS: i32 = 2;
pub const RECENT_COLUMNS: i32 = 10;
const RECENT: i32 = 28;
const RECENT_TOP: i32 = 5;
const RECENT_BOTTOM: i32 = 10;
/// A `ColorButton`'s border.
pub const BUTTON_BORDER: i32 = 6;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Place {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// What the parts' sizes depend on.
pub struct Sizes {
    /// The fields' width, for three characters and for the hexadecimal digits, their least one and their height.
    pub field: i32,
    pub hex: i32,
    pub least_field: i32,
    pub field_height: i32,
    pub label_height: i32,
    /// A button's least height without its border.
    pub button: i32,
    pub opacity: bool,
    pub recent: bool,
}

#[derive(Debug, Default)]
pub struct Places {
    pub width: i32,
    pub height: i32,
    pub square: Place,
    pub pipette: Place,
    pub indicator: Place,
    pub hue: Place,
    pub opacity: Option<Place>,
    /// The labels above the first three fields, and above the opacity's.
    pub format: Place,
    pub opacity_label: Option<Place>,
    pub hex_label: Place,
    pub fields: [Place; 3],
    pub opacity_field: Option<Place>,
    pub hex: Place,
    pub recent: Vec<Place>,
}

/// `BoxLayout`: the heights of parts below each other, each of a least and a preferred one, in less room than they prefer.
fn stacked<const N: usize>(parts: [(i32, i32); N], room: i32) -> [i32; N] {
    let least: i32 = parts.iter().map(|part| part.0).sum();
    let preferred: i32 = parts.iter().map(|part| part.1).sum();
    let play = (preferred - room).min(preferred - least).max(0);
    let factor = if preferred == least { 0. } else { play as f32 / (preferred - least) as f32 };
    parts.map(|(least, preferred)| (preferred as f32 - factor * (preferred - least) as f32) as i32)
}

/// `GridBagLayout`: what each of a row's cells, of a width and a weight, gets of the room, and where the first starts.
fn shared<const N: usize>(cells: [(i32, f64); N], room: i32) -> (i32, [i32; N]) {
    let extra = f64::from(room - cells.iter().map(|cell| cell.0).sum::<i32>());
    let weight: f64 = cells.iter().map(|cell| cell.1).sum();
    let widths = cells.map(|(width, share)| if weight > 0. { width + (extra * share / weight) as i32 } else { width });
    ((room - widths.iter().sum::<i32>()) / 2, widths)
}

impl Places {
    pub fn new(sizes: &Sizes) -> Self {
        let recent_width = RECENT_COLUMNS * RECENT + 2 * MARGIN;
        let width = if sizes.recent { PREFERRED_WIDTH.max(recent_width) } else { PREFERRED_WIDTH };
        let recent = RECENT_ROWS * RECENT + RECENT_TOP + RECENT_BOTTOM;
        let height = SQUARE.1 + ADJUST + VALUES + if sizes.recent { recent } else { 0 };
        // The panel is as high as the parts would like to be, and its border takes some of that.
        let sliders = if sizes.opacity { 2 * SLIDER } else { SLIDER + 2 * SLIDER_BORDER };
        let values = sizes.label_height + sizes.field_height;
        let least_recent = RECENT_ROWS * (sizes.button + 2 * BUTTON_BORDER) + RECENT_TOP + RECENT_BOTTOM;
        let parts = [SQUARE, (ADJUST_TOP + sliders, ADJUST), (values, VALUES), if sizes.recent { (least_recent, recent) } else { (0, 0) }];
        let [square, adjust, values_height, recent] = stacked(parts, height - BOTTOM);
        let mut places = Self { width, height, square: Place { x: 0, y: 0, width, height: square }, ..Self::default() };
        places.adjust(square, adjust, sizes.opacity);
        places.values(square + adjust, values_height, sizes);
        if sizes.recent {
            let top = square + adjust + values_height + RECENT_TOP;
            let (column, row) = ((width - 2 * MARGIN) / RECENT_COLUMNS, (recent - RECENT_TOP - RECENT_BOTTOM) / RECENT_ROWS);
            let at = |index| Place {
                x: MARGIN + index % RECENT_COLUMNS * column,
                y: top + index / RECENT_COLUMNS * row,
                width: column,
                height: row,
            };
            places.recent = (0..RECENT_ROWS * RECENT_COLUMNS).map(at).collect();
        }
        places
    }

    fn adjust(&mut self, top: i32, height: i32, opacity: bool) {
        let cells = [(INDICATOR, 0.12), (INDICATOR, 0.12), (SLIDER_WIDTH, 0.76)];
        let (start, [first, second, third]) = shared(cells, self.width - 2 * MARGIN);
        let x = MARGIN + start;
        let y = top + ADJUST_TOP + (height - ADJUST_TOP - INDICATOR) / 2;
        let centered = |x: i32, cell: i32| Place { x: x + (cell - INDICATOR) / 2, y, width: INDICATOR, height: INDICATOR };
        self.pipette = centered(x, first);
        self.indicator = centered(x + first, second);
        let slider = |y: i32, height: i32| Place { x: x + first + second, y, width: third, height };
        if opacity {
            self.hue = slider(y, SLIDER);
            self.opacity = Some(slider(y + SLIDER, SLIDER));
        } else {
            self.hue = slider(y + SLIDER_BORDER, INDICATOR - 2 * SLIDER_BORDER);
        }
    }

    fn values(&mut self, top: i32, height: i32, sizes: &Sizes) {
        let room = self.width - 2 * MARGIN;
        let rows = sizes.label_height + sizes.field_height;
        let preferred = sizes.field * if sizes.opacity { 4 } else { 3 } + sizes.hex;
        // The cells take their least sizes where the preferred ones don't fit in both directions.
        let (field, hex) =
            if rows <= height && preferred <= room { (sizes.field, sizes.hex) } else { (sizes.least_field, sizes.least_field) };
        let opacity = if sizes.opacity { (field, 0.12) } else { (0, 0.) };
        let (start, widths) = shared([(field, 0.12), (field, 0.12), (field, 0.12), opacity, (hex, 0.51)], room);
        let label_y = top + (height - rows) / 2;
        let field_y = label_y + sizes.label_height;
        let mut x = MARGIN + start;
        let cells = widths.map(|width| {
            let at = x;
            x += width;
            (at, width)
        });
        let field = |(x, width): (i32, i32)| Place { x, y: field_y, width, height: sizes.field_height };
        let label = |(x, width): (i32, i32)| Place { x, y: label_y, width, height: sizes.label_height };
        self.format = label((cells[0].0, cells[0].1 + cells[1].1 + cells[2].1));
        self.fields = [field(cells[0]), field(cells[1]), field(cells[2])];
        self.opacity_label = sizes.opacity.then(|| label(cells[3]));
        self.opacity_field = sizes.opacity.then(|| field(cells[3]));
        self.hex_label = label(cells[4]);
        self.hex = field(cells[4]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sizes(opacity: bool, recent: bool) -> Sizes {
        let hex = if opacity { 94 } else { 72 };
        Sizes { field: 39, hex, least_field: 49, field_height: 34, label_height: 17, button: 28, opacity, recent }
    }

    fn place(x: i32, y: i32, width: i32, height: i32) -> Place {
        Place { x, y, width, height }
    }

    /// The bounds IntelliJ's picker reports for its components.
    #[test]
    fn lays_out_the_parts() {
        let places = Places::new(&sizes(false, false));
        assert_eq!((places.width, places.height), (300, 280));
        assert_eq!(places.square, place(0, 0, 300, 147));
        assert_eq!(places.pipette, place(19, 162, 45, 45));
        assert_eq!(places.indicator, place(73, 162, 45, 45));
        assert_eq!(places.hue, place(123, 171, 162, 27));
        assert_eq!(places.format, place(15, 219, 177, 17));
        assert_eq!(places.fields[2], place(133, 236, 59, 34));
        assert_eq!(places.hex, place(192, 236, 93, 34));
    }

    #[test]
    fn makes_room_for_the_recent_colors() {
        let places = Places::new(&sizes(false, true));
        assert_eq!((places.width, places.height), (308, 351));
        assert_eq!(places.square, place(0, 0, 308, 145));
        assert_eq!(places.pipette, place(20, 155, 45, 45));
        assert_eq!(places.hue, place(125, 164, 168, 27));
        assert_eq!(places.hex, place(195, 224, 98, 34));
        assert_eq!(places.recent[0], place(14, 262, 28, 33));
        assert_eq!(places.recent[11], place(42, 295, 28, 33));
    }

    #[test]
    fn makes_room_for_the_opacity() {
        let places = Places::new(&sizes(true, true));
        assert_eq!(places.square, place(0, 0, 308, 144));
        assert_eq!(places.pipette, place(20, 154, 45, 45));
        assert_eq!((places.hue, places.opacity), (place(125, 154, 168, 22), Some(place(125, 176, 168, 22))));
        assert_eq!(places.format, place(14, 205, 159, 17));
        assert_eq!(places.opacity_field, Some(place(173, 222, 53, 34)));
        assert_eq!(places.hex, place(226, 222, 67, 34));
        assert_eq!(places.recent[0], place(14, 260, 28, 35));
    }
}
