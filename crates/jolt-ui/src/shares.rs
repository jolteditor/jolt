//! How the parts of a row share it when it is narrower than they want, as the rows do that IntelliJ lays out with `MigLayout`.

/// A part of a row: how wide it wants to be, and is at least.
#[derive(Clone, Copy, Debug)]
pub struct Part {
    pub preferred: f32,
    pub least: f32,
}

impl Part {
    pub const fn new(preferred: f32, least: f32) -> Self {
        Self { preferred, least }
    }

    /// One that keeps its width.
    pub const fn fixed(width: f32) -> Self {
        Self::new(width, width)
    }
}

/// The widths of `parts` in a row `room` wide. All give up the same, but none more than it can. The widths are whole: a part ends where
/// the sum up to it is rounded to. Which way a half goes there depends on sums of 32-bit numbers, so the steps matter.
pub fn shares(parts: &[Part], room: f32) -> Vec<f32> {
    let mut widths: Vec<f32> = parts.iter().map(|part| part.preferred.max(part.least)).collect();
    let mut used: f32 = widths.iter().sum();
    let mut shrinking: Vec<usize> = (0..parts.len()).collect();
    while used > room && !shrinking.is_empty() {
        let share = (room - used) * 100. / (100. * shrinking.len() as f32);
        let count = shrinking.len();
        shrinking.retain(|&index| {
            let least = parts[index].least;
            let shrinks = widths[index] + share > least;
            let change = if shrinks { share } else { least - widths[index] };
            widths[index] = if shrinks { widths[index] + share } else { least };
            used += change;
            shrinks
        });
        if shrinking.len() == count {
            break;
        }
    }
    let mut end = 0_f32;
    let whole = |end: f32| (end + 0.5).floor();
    widths
        .into_iter()
        .map(|width| {
            let start = whole(end);
            end += width;
            whole(end) - start
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The log's toolbar in a build of the original: the text filter, the filters and the corner.
    #[test]
    fn parts_of_a_narrow_row_are_whole() {
        let parts = [Part::new(225., 174.), Part::new(284., 30.), Part::fixed(118.)];
        let measured = [
            (751., 225., 284.),
            (627., 225., 284.),
            (626., 224., 284.),
            (625., 224., 283.),
            (624., 224., 282.),
            (622., 223., 281.),
            (621., 222., 281.),
            (620., 221., 281.),
            (605., 214., 273.),
            (575., 199., 258.),
            (522., 174., 230.),
            (517., 174., 225.),
            (446., 174., 154.),
        ];
        for (room, field, filters) in measured {
            assert_eq!(shares(&parts, room), [field, filters, 118.], "{room} wide");
        }
        // Too narrow for them all.
        assert_eq!(shares(&parts, 200.), [174., 30., 118.]);
        assert!(shares(&[], 100.).is_empty());
    }
}
