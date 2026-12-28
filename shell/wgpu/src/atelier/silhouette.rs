//! Integer sprite brushes, independent of the GPU. They operate only on the
//! current workshop canvas and spend the same effort budget as row and stamp.
use super::{Rgba, RgbaImage, Scene, color, draw};

const PATH_HINT: &str =
    "shape(填色,\"x,y x,y x,y ...\",可选描边色) 需要 3 到 48 个整数点，用空格分隔。";
type Point = (i32, i32);

fn path(text: &str) -> Result<Vec<Point>, String> {
    if text.len() > 640 || !text.is_ascii() {
        return Err(PATH_HINT.into());
    }
    let mut points = Vec::new();
    for word in text.split_ascii_whitespace() {
        let (x, y) = word.split_once(',').ok_or(PATH_HINT)?;
        let parse = |s: &str| {
            s.parse::<i32>()
                .ok()
                .filter(|n| n.unsigned_abs() <= 256)
                .ok_or(PATH_HINT)
        };
        if points.len() == 48 {
            return Err(PATH_HINT.into());
        }
        points.push((parse(x)?, parse(y)?));
    }
    if points.len() < 3 {
        return Err(PATH_HINT.into());
    }
    Ok(points)
}

fn edges(points: &[Point]) -> impl Iterator<Item = (Point, Point)> + '_ {
    points
        .iter()
        .copied()
        .zip(points.iter().copied().cycle().skip(1))
}

fn segment(image: &mut RgbaImage, (x, y): Point, (u, v): Point, ink: Rgba<u8>) {
    let n = (u - x).abs().max((v - y).abs()).max(1);
    for t in 0..=n {
        draw(
            image,
            x + ((u - x) * t + n / 2).div_euclid(n),
            y + ((v - y) * t + n / 2).div_euclid(n),
            ink,
        );
    }
}

impl Scene {
    fn stroke_bounds(&mut self, x: i32, y: i32, u: i32, v: i32) -> Result<(), String> {
        if self.strict {
            let (w, h) = self.brush()?.dimensions();
            if u < 0 || v < 0 || x >= w as i32 || y >= h as i32 {
                return Err(format!("这笔完全在 {w}×{h} 画布以外，请挪回画布。"));
            }
        }
        Ok(())
    }
    pub(super) fn polygon(&mut self, fill: i32, edge: i32, word: &str) -> Result<(), String> {
        let points = path(word)?;
        let (mut left, mut top) = points[0];
        let (mut right, mut bottom) = points[0];
        for &(x, y) in &points {
            left = left.min(x);
            right = right.max(x);
            top = top.min(y);
            bottom = bottom.max(y);
        }
        self.stroke_bounds(left, top, right, bottom)?;
        let perimeter: usize = edges(&points)
            .map(|((x, y), (u, v))| 1 + x.abs_diff(u).max(y.abs_diff(v)) as usize)
            .sum();
        self.effort(
            (bottom - top + 1) as usize * ((right - left + 1) as usize + points.len()) + perimeter,
        )?;
        let img = self.brush()?;
        let mut cuts = Vec::with_capacity(points.len());
        let paint = color(fill);
        // Even-odd scan conversion. Include the upper endpoint of each
        // non-horizontal edge exactly once, and close the outline afterwards.
        for y in top.max(0)..=bottom.min(img.height() as i32 - 1) {
            cuts.clear();
            for ((x0, y0), (x1, y1)) in edges(&points) {
                if (y0 > y) == (y1 > y) {
                    continue;
                }
                let dy = y1 - y0;
                let dx = (x1 - x0) * (y - y0) * dy.signum();
                cuts.push(x0 + (dx + dy.abs() / 2).div_euclid(dy.abs()));
            }
            cuts.sort_unstable();
            for pair in cuts.chunks_exact(2) {
                for x in pair[0].max(0)..=pair[1].min(img.width() as i32 - 1) {
                    draw(img, x, y, paint);
                }
            }
        }
        let ink = if edge < 0 { paint } else { color(edge) };
        for (a, b) in edges(&points) {
            segment(img, a, b, ink);
        }
        Ok(())
    }
    pub(super) fn oval(&mut self, [cx, cy, rx, ry, fill, edge]: [i32; 6]) -> Result<(), String> {
        if cx.unsigned_abs() > 256
            || cy.unsigned_abs() > 256
            || !(0..=96).contains(&rx)
            || !(0..=96).contains(&ry)
        {
            return Err("oval 中心坐标最多 256，半径为 0 到 96。".into());
        }
        self.stroke_bounds(cx - rx, cy - ry, cx + rx, cy + ry)?;
        self.effort(((2 * rx + 1) * (2 * ry + 1)) as usize)?;
        let img = self.brush()?;
        let inside = |x: i32, y: i32| {
            let a = i64::from(2 * rx + 1).pow(2);
            let b = i64::from(2 * ry + 1).pow(2);
            4 * (i64::from(x).pow(2) * b + i64::from(y).pow(2) * a) <= a * b
        };
        for y in -ry..=ry {
            for x in -rx..=rx {
                if inside(x, y) {
                    let boundary =
                        edge >= 0 && (!inside(x.abs() + 1, y) || !inside(x, y.abs() + 1));
                    draw(
                        img,
                        cx + x,
                        cy + y,
                        color(if boundary { edge } else { fill }),
                    );
                }
            }
        }
        Ok(())
    }
    pub(super) fn outline(&mut self, ink: i32) -> Result<(), String> {
        if ink < 0 {
            return Err("outline 需要不透明的描边色。".into());
        }
        let (w, h) = self.brush()?.dimensions();
        self.effort((w * h) as usize)?;
        let img = self.brush()?;
        let mask = img.clone();
        for (x, y, pixel) in img.enumerate_pixels_mut() {
            if pixel[3] == 0
                && [(0, 1), (0, -1), (1, 0), (-1, 0)].iter().any(|&(dx, dy)| {
                    mask.get_pixel_checked((x as i32 + dx) as u32, (y as i32 + dy) as u32)
                        .is_some_and(|p| p[3] > 0)
                })
            {
                *pixel = color(ink);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn concave_shapes_wind_both_ways_and_do_not_smear() {
        let render = |s: &str| {
            let mut a = Scene::default();
            a.op([10, 256, 12, 10, 0, 0, 0, 0], "").unwrap();
            a.polygon(0xff8811, -1, s).unwrap();
            a.outline(0x221818).unwrap();
            a.brush().unwrap().clone()
        };
        let img = render("2,2 9,2 9,7 7,7 7,4 4,4 4,7 2,7");
        assert_eq!(img, render("2,7 4,7 4,4 7,4 7,7 9,7 9,2 2,2"));
        assert_eq!(*img.get_pixel(2, 2), color(0xff8811));
        assert_eq!(*img.get_pixel(1, 2), color(0x221818));
        assert_eq!(*img.get_pixel(0, 2), color(-1));
        assert_eq!(*img.get_pixel(5, 6), color(0x221818));
        assert_eq!(*img.get_pixel(5, 8), color(-1));
    }
    #[test]
    fn bad_paths_clip_budget_and_ellipse_edges() {
        for s in [
            "",
            "2,3",
            "0,0 1,1 2",
            "-257,0 1,2 0,0",
            "a,2 3,4 0,3",
            "2,3 4,5 1.0,2",
            "9,９ 1,2 1,3",
        ] {
            assert!(path(s).is_err());
        }
        assert!(path(&"0,0 ".repeat(49)).is_err());
        let mut a = Scene {
            strict: true,
            ..Default::default()
        };
        a.op([10, 256, 9, 9, 0, 0, 0, 0], "").unwrap();
        assert!(a.polygon(1, -1, "10,10 10,12 12,10").is_err());
        assert!(a.oval([i32::MIN, 1, 3, 2, 4, 5]).is_err());
        a.oval([4, 4, 3, 2, 0x123456, 0x010203]).unwrap();
        assert_eq!(*a.brush().unwrap().get_pixel(4, 4), color(0x123456));
        assert_eq!(*a.brush().unwrap().get_pixel(7, 4), color(0x010203));
        assert_eq!(*a.brush().unwrap().get_pixel(7, 6), color(-1));
        a.effort = 319999;
        assert!(a.polygon(1, -1, "0,0 3,1 1,5").is_err());
    }
}
