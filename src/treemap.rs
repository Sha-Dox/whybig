use ratatui::layout::Rect;

/// Terminal cells are about twice as tall as they are wide.
const CELL: f64 = 2.0;

struct Space {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

/// Squarified treemap (Bruls, Huizing, van Wijk). `sizes` must be sorted,
/// biggest first. Boxes too small to draw come back empty.
pub fn layout(area: Rect, sizes: &[u64]) -> Vec<Rect> {
    let mut out = Vec::with_capacity(sizes.len());
    let total: u64 = sizes.iter().sum();
    let mut left = Space { x: 0.0, y: 0.0, w: area.width as f64, h: area.height as f64 * CELL };
    let scale = left.w * left.h / total.max(1) as f64;

    let mut rest = sizes;
    while !rest.is_empty() {
        let side = left.w.min(left.h);
        if side < 0.5 || rest[0] == 0 {
            out.resize(sizes.len(), Rect::default());
            break;
        }
        // Add boxes to this strip for as long as that makes them squarer.
        let (mut n, mut sum) = (1, rest[0] as f64 * scale);
        let worst = |sum: f64, max: f64, min: f64| {
            let s = side * side;
            (s * max / (sum * sum)).max(sum * sum / (s * min))
        };
        let max = sum;
        let mut ratio = worst(sum, max, max);
        while let Some(&next) = rest.get(n).filter(|&&s| s > 0) {
            let next = next as f64 * scale;
            let new = worst(sum + next, max, next);
            if new > ratio {
                break;
            }
            (n, sum, ratio) = (n + 1, sum + next, new);
        }

        let depth = sum / side;
        let mut along = 0.0;
        for &size in &rest[..n] {
            let len = size as f64 * scale / depth;
            let (x, y, w, h) = if left.w >= left.h {
                (left.x, left.y + along, depth, len)
            } else {
                (left.x + along, left.y, len, depth)
            };
            along += len;
            // Rounding edges, not widths, keeps neighbours touching.
            let (x0, x1) = (x.round() as u16, ((x + w).round() as u16).min(area.width));
            let (y0, y1) = ((y / CELL).round() as u16, (((y + h) / CELL).round() as u16).min(area.height));
            out.push(Rect::new(area.x + x0, area.y + y0, x1.saturating_sub(x0), y1.saturating_sub(y0)));
        }
        if left.w >= left.h {
            left.x += depth;
            left.w -= depth;
        } else {
            left.y += depth;
            left.h -= depth;
        }
        rest = &rest[n..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_the_area_without_overlap() {
        let area = Rect::new(3, 2, 80, 24);
        let sizes = [500, 300, 120, 60, 30, 10, 4, 1, 0, 0];
        let boxes = layout(area, &sizes);
        assert_eq!(boxes.len(), sizes.len());
        let covered: u32 = boxes.iter().map(|r| r.area()).sum();
        assert!(covered.abs_diff(area.area()) < 30, "{covered}");
        for (i, a) in boxes.iter().enumerate() {
            assert!(a.is_empty() || area.union(*a) == area);
            for b in &boxes[i + 1..] {
                assert!(a.is_empty() || b.is_empty() || !a.intersects(*b));
            }
        }
    }

    #[test]
    fn survives_odd_input() {
        assert!(layout(Rect::new(0, 0, 10, 10), &[]).is_empty());
        assert_eq!(layout(Rect::new(0, 0, 0, 0), &[5, 4]).len(), 2);
        assert_eq!(layout(Rect::new(0, 0, 10, 10), &[0, 0]).len(), 2);
    }
}
