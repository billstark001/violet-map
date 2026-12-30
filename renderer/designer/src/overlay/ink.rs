//! Small integer-only raster helpers. Drawing and label placement are clipped
//! to one panel, even when the other camera view shares the output buffer.
pub(super) const DIFF: [u8; 3] = [255, 83, 68];
const BLACK: [u8; 3] = [10, 17, 25];
const WHITE: [u8; 3] = [255, 255, 255];
const DIGITS: [[u8; 5]; 10] = [
    [7, 5, 5, 5, 7],
    [2, 6, 2, 2, 7],
    [7, 1, 7, 4, 7],
    [7, 1, 7, 1, 7],
    [5, 5, 7, 1, 1],
    [7, 4, 7, 1, 7],
    [7, 4, 7, 5, 7],
    [7, 1, 2, 2, 2],
    [7, 5, 7, 5, 7],
    [7, 5, 7, 1, 7],
];

pub(super) fn color(id: u16) -> [u8; 3] {
    const PALETTE: [[u8; 3]; 8] = [
        [55, 242, 255],
        [255, 215, 65],
        [255, 114, 201],
        [126, 255, 121],
        [171, 154, 255],
        [255, 159, 71],
        [100, 190, 255],
        [203, 255, 61],
    ];
    PALETTE[(id as usize - 1) % PALETTE.len()]
}

pub(super) struct Panel<'a> {
    pixels: &'a mut [u8],
    stride: u32,
    origin: u32,
    left: u32,
    top: u32,
    zoom: u32,
    width: i32,
    height: i32,
    labels: Vec<[i32; 4]>,
}

impl<'a> Panel<'a> {
    pub fn new(
        pixels: &'a mut [u8],
        stride: u32,
        origin: u32,
        [left, top, w, h]: [u32; 4],
        zoom: u32,
    ) -> Self {
        Self {
            pixels,
            stride,
            origin,
            left,
            top,
            zoom,
            width: (w * zoom) as i32,
            height: (h * zoom) as i32,
            labels: vec![],
        }
    }

    pub fn copy(&mut self, x: u32, y: u32, rgba: &[u8], diff: bool) {
        let mut pixel = [rgba[0], rgba[1], rgba[2], rgba[3]];
        if diff {
            for (c, d) in pixel.iter_mut().zip(DIFF) {
                *c = ((u16::from(*c) * 2 + u16::from(d)) / 3) as u8;
            }
        }
        for row in y * self.zoom..(y + 1) * self.zoom {
            let start = ((row * self.stride + self.origin + x * self.zoom) * 4) as usize;
            self.pixels[start..start + 4 * self.zoom as usize]
                .as_chunks_mut::<4>()
                .0
                .fill(pixel);
        }
    }

    fn plot(&mut self, x: i32, y: i32, c: [u8; 3]) {
        if !(0..self.width).contains(&x) || !(0..self.height).contains(&y) {
            return;
        }
        let i = ((y as u32 * self.stride + self.origin + x as u32) * 4) as usize;
        self.pixels[i..i + 4].copy_from_slice(&[c[0], c[1], c[2], 255]);
    }

    fn map(&self, [x, y]: [u32; 2]) -> [i32; 2] {
        [
            ((x - self.left) * self.zoom + self.zoom / 2) as i32,
            ((y - self.top) * self.zoom + self.zoom / 2) as i32,
        ]
    }

    pub fn outline(&mut self, x: u32, y: u32, c: [u8; 3], sides: [bool; 4]) {
        let (x, y, z) = (
            (x * self.zoom) as i32,
            (y * self.zoom) as i32,
            self.zoom as i32,
        );
        for n in 0..z {
            if sides[0] {
                self.plot(x, y + n, c)
            }
            if sides[1] {
                self.plot(x + n, y, c)
            }
            if sides[2] {
                self.plot(x + z - 1, y + n, c)
            }
            if sides[3] {
                self.plot(x + n, y + z - 1, c)
            }
        }
    }

    pub fn crosshair(&mut self, center: [u32; 2]) {
        let [x, y] = self.map(center);
        for sign in [-1, 1] {
            for i in 3..=12 {
                for j in -1..=1 {
                    let c = if j == 0 && (4..12).contains(&i) {
                        WHITE
                    } else {
                        BLACK
                    };
                    self.plot(x + i * sign, y + j, c);
                    self.plot(x + j, y + i * sign, c);
                }
            }
        }
    }

    fn digits(&mut self, [x, y, w, h]: [i32; 4], text: &str, scale: i32, c: [u8; 3]) {
        for j in 0..h {
            for i in 0..w {
                self.plot(x + i, y + j, BLACK)
            }
        }
        for (n, digit) in text.bytes().enumerate() {
            let x = x + (w - (4 * text.len() as i32 - 1) * scale) / 2 + n as i32 * 4 * scale;
            let y = y + (h - 5 * scale) / 2;
            for i in 0..3 * scale {
                for j in 0..5 * scale {
                    if DIGITS[(digit - b'0') as usize][(j / scale) as usize] & (4 >> (i / scale))
                        != 0
                    {
                        self.plot(x + i, y + j, c);
                    }
                }
            }
        }
    }

    /// Mark multiples of the requested step in original PNG coordinates.
    pub fn grid(&mut self, step: u32) {
        let scale = if self.width.min(self.height) >= 240 {
            2
        } else {
            1
        };
        let (w, h) = (11 * scale + 4, 5 * scale + 4);
        let mut ticks = vec![];
        for vertical in [true, false] {
            let (start, span, len) = if vertical {
                (self.left, self.width, self.height)
            } else {
                (self.top, self.height, self.width)
            };
            let mut next_label = w + w / 2 + 2;
            for v in start..start + span as u32 / self.zoom {
                if !v.is_multiple_of(step) {
                    continue;
                }
                let a = ((v - start) * self.zoom + self.zoom / 2) as i32;
                for b in (0..len).step_by(5) {
                    let (x, y) = if vertical { (a, b) } else { (b, a) };
                    self.plot(x, y, WHITE);
                    self.plot(x + i32::from(!vertical), y + i32::from(vertical), BLACK);
                }
                if a >= next_label && a + w / 2 + 1 < span && len >= 20 {
                    let rect = if vertical {
                        [a - w / 2, 1, w, h]
                    } else {
                        [1, a - h / 2, w, h]
                    };
                    ticks.push((rect, v));
                    next_label = a + w + 8;
                }
            }
        }
        for (rect, v) in ticks {
            self.digits(rect, &v.to_string(), scale, WHITE);
            self.labels.push(rect);
        }
    }

    pub fn reserve(&mut self, pixel: [u32; 2], radius: i32) {
        let [x, y] = self.map(pixel);
        self.labels
            .push([x - radius, y - radius, 2 * radius + 1, 2 * radius + 1]);
    }

    /// Keep the sampled pixel visible. Move labels into adjacent free space
    /// and return their output coordinates for machine-readable overlays.
    pub fn marker(&mut self, id: u16, pixel: [u32; 2]) -> ([i32; 2], Option<[i32; 4]>) {
        let [x, y] = self.map(pixel);
        let anchor = [self.origin as i32 + x, y];
        let text = id.to_string();
        let scale = if self.width.min(self.height) >= 120 {
            2
        } else {
            1
        };
        let (w, h) = ((4 * text.len() as i32 - 1) * scale + 6, 5 * scale + 6);
        let c = color(id);
        for d in [11, 24, 42] {
            for (dx, dy) in [
                (d, -h - d),
                (-w - d, -h - d),
                (d, d),
                (-w - d, d),
                (d, -h / 2),
                (-w - d, -h / 2),
                (-w / 2, -h - d),
                (-w / 2, d),
            ] {
                let (a, b) = (x + dx, y + dy);
                if a < 0
                    || b < 0
                    || a + w > self.width
                    || b + h > self.height
                    || self
                        .labels
                        .iter()
                        .any(|&[l, t, r, s]| a + w >= l && a <= l + r && b + h >= t && b <= t + s)
                {
                    continue;
                }
                let tx = x.clamp(a, a + w - 1) - x;
                let ty = y.clamp(b, b + h - 1) - y;
                let steps = tx.abs().max(ty.abs());
                for n in 1..=steps {
                    let (xx, yy) = (x + tx * n / steps, y + ty * n / steps);
                    self.plot(xx + 1, yy + 1, BLACK);
                    self.plot(xx, yy, c);
                }
                self.digits([a, b, w, h], &text, scale, c);
                self.labels.push([a, b, w, h]);
                return (anchor, Some([a + self.origin as i32, b, w, h]));
            }
        }
        // Very tight crops may only have space for a small reticle.
        for i in -2..=2 {
            self.plot(x + i, y - 2, c);
            self.plot(x + i, y + 2, c);
            self.plot(x - 2, y + i, c);
            self.plot(x + 2, y + i, c);
        }
        (anchor, None)
    }
}
