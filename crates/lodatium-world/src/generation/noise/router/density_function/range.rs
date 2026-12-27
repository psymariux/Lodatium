//! Value range arithmetic after Java `Interval`. Undefined bounds widen to everything, so a
//! range never claims less than what the function can return.

pub type Range = (f32, f32);

pub const EVERYTHING: Range = (f32::NEG_INFINITY, f32::INFINITY);

#[must_use]
pub const fn new(min: f32, max: f32) -> Range {
    if min.is_nan() || max.is_nan() {
        EVERYTHING
    } else {
        (min, max)
    }
}

#[must_use]
pub const fn union(left: Range, right: Range) -> Range {
    (left.0.min(right.0), left.1.max(right.1))
}

#[must_use]
pub const fn add(left: Range, right: Range) -> Range {
    new(left.0 + right.0, left.1 + right.1)
}

#[must_use]
pub fn mul(left: Range, right: Range) -> Range {
    const fn bound(left: f32, right: f32) -> f32 {
        if left == 0.0 || right == 0.0 {
            0.0
        } else {
            left * right
        }
    }
    let corners = [
        bound(left.0, right.0),
        bound(left.0, right.1),
        bound(left.1, right.0),
        bound(left.1, right.1),
    ];
    new(
        corners.into_iter().fold(f32::INFINITY, f32::min),
        corners.into_iter().fold(f32::NEG_INFINITY, f32::max),
    )
}

#[must_use]
pub const fn reciprocal(input: Range) -> Range {
    if input.0 > 0.0 || input.1 < 0.0 {
        (1.0 / input.1, 1.0 / input.0)
    } else {
        EVERYTHING
    }
}

/// `first + alpha * (second - first)`, whose extremes are at the corners of the inputs.
#[must_use]
pub fn lerp(alpha: Range, first: Range, second: Range) -> Range {
    let between = union(first, second);
    if alpha.0 >= 0.0 && alpha.1 <= 1.0 {
        return between;
    }
    if ![alpha.0, alpha.1, between.0, between.1]
        .iter()
        .all(|bound| bound.is_finite())
    {
        return EVERYTHING;
    }
    let mut result = between;
    for alpha in <[f32; 2]>::from(alpha) {
        for first in <[f32; 2]>::from(first) {
            for second in <[f32; 2]>::from(second) {
                let value = first + alpha * (second - first);
                result = union(result, (value, value));
            }
        }
    }
    result
}
