use image::GrayImage;

const SHADE_DIFFERENCE_OF_INK: u8 = 60;
const NARROWEST_BOX: usize = 16;
const SHORTEST_BOX: usize = 12;
const THICKEST_OUTLINE: usize = 4;
const FARTHEST_CLEAN_PIXEL: usize = 8;

struct Canvas {
    width: usize,
    height: usize,
}

impl Canvas {
    fn position(&self, index: usize) -> (usize, usize) {
        (index % self.width, index / self.width)
    }

    fn index(&self, x: usize, y: usize) -> usize {
        y * self.width + x
    }

    fn with_neighbours(&self, index: usize) -> impl Iterator<Item = usize> + use<> {
        let (x, y) = self.position(index);
        let width = self.width;
        let columns = x.saturating_sub(1)..=(x + 1).min(self.width - 1);
        let rows = y.saturating_sub(1)..=(y + 1).min(self.height - 1);
        rows.flat_map(move |row| columns.clone().map(move |column| row * width + column))
    }
}

struct Shape {
    pixels: Vec<usize>,
    left: usize,
    right: usize,
    top: usize,
    bottom: usize,
}

impl Shape {
    fn taken_from(untaken_ink: &mut [bool], canvas: &Canvas, start: usize) -> Shape {
        untaken_ink[start] = false;
        let mut pixels = vec![start];
        let mut next = 0;
        while next < pixels.len() {
            for neighbour in canvas.with_neighbours(pixels[next]) {
                if std::mem::take(&mut untaken_ink[neighbour]) {
                    pixels.push(neighbour);
                }
            }
            next += 1;
        }
        let (x, y) = canvas.position(start);
        let mut shape = Shape {
            pixels: Vec::new(),
            left: x,
            right: x,
            top: y,
            bottom: y,
        };
        for &pixel in &pixels {
            let (x, y) = canvas.position(pixel);
            shape.left = shape.left.min(x);
            shape.right = shape.right.max(x);
            shape.top = shape.top.min(y);
            shape.bottom = shape.bottom.max(y);
        }
        shape.pixels = pixels;
        shape
    }

    fn width(&self) -> usize {
        self.right - self.left + 1
    }

    fn height(&self) -> usize {
        self.bottom - self.top + 1
    }

    fn is_as_thin_as_an_outline(&self) -> bool {
        self.pixels.len() <= 2 * THICKEST_OUTLINE * (self.width() + self.height())
    }

    fn has_a_straight_edge_within(
        &self,
        mut rows: std::ops::Range<usize>,
        ink: &[bool],
        canvas: &Canvas,
    ) -> bool {
        rows.any(|y| {
            let row = &ink[canvas.index(self.left, y)..=canvas.index(self.right, y)];
            let longest_run = row.split(|inked| !inked).map(<[bool]>::len).max();
            longest_run.unwrap_or(0) * 2 > self.width()
        })
    }

    fn surrounds_other_ink(&self, ink: &[bool], canvas: &Canvas) -> bool {
        let ink_in_bounds: usize = (self.top..=self.bottom)
            .map(|y| {
                ink[canvas.index(self.left, y)..=canvas.index(self.right, y)]
                    .iter()
                    .filter(|&&inked| inked)
                    .count()
            })
            .sum();
        ink_in_bounds > self.pixels.len()
    }

    fn is_an_outline_around_other_ink(&self, ink: &[bool], canvas: &Canvas) -> bool {
        self.width() >= NARROWEST_BOX
            && self.height() >= SHORTEST_BOX
            && self.is_as_thin_as_an_outline()
            && self.has_a_straight_edge_within(self.top..self.top + THICKEST_OUTLINE, ink, canvas)
            && self.has_a_straight_edge_within(
                self.bottom + 1 - THICKEST_OUTLINE..self.bottom + 1,
                ink,
                canvas,
            )
            && self.surrounds_other_ink(ink, canvas)
    }
}

fn nearest_clean_shade(
    index: usize,
    shades: &[u8],
    to_erase: &[bool],
    canvas: &Canvas,
    paper: u8,
) -> u8 {
    let (x, y) = canvas.position(index);
    (1..=FARTHEST_CLEAN_PIXEL)
        .find_map(|distance| {
            let columns = [x.checked_sub(distance), Some(x + distance)];
            let rows = [y.checked_sub(distance), Some(y + distance)];
            columns
                .into_iter()
                .flatten()
                .filter(|&column| column < canvas.width)
                .map(|column| canvas.index(column, y))
                .chain(
                    rows.into_iter()
                        .flatten()
                        .filter(|&row| row < canvas.height)
                        .map(|row| canvas.index(x, row)),
                )
                .filter(|&neighbour| !to_erase[neighbour])
                .map(|neighbour| shades[neighbour])
                .min_by_key(|shade| shade.abs_diff(paper))
        })
        .unwrap_or(paper)
}

pub fn erase_outlines_around_text(gray: &mut GrayImage, paper: u8) {
    let canvas = Canvas {
        width: gray.width() as usize,
        height: gray.height() as usize,
    };
    let shades = gray.as_raw().clone();
    let ink: Vec<bool> = shades
        .iter()
        .map(|shade| shade.abs_diff(paper) > SHADE_DIFFERENCE_OF_INK)
        .collect();
    let mut untaken_ink = ink.clone();
    let mut to_erase = vec![false; ink.len()];
    for start in 0..ink.len() {
        if !untaken_ink[start] {
            continue;
        }
        let shape = Shape::taken_from(&mut untaken_ink, &canvas, start);
        if shape.is_an_outline_around_other_ink(&ink, &canvas) {
            for &pixel in &shape.pixels {
                for neighbour in canvas.with_neighbours(pixel) {
                    to_erase[neighbour] = true;
                }
            }
        }
    }
    let pixels: &mut [u8] = gray;
    for (index, pixel) in pixels.iter_mut().enumerate() {
        if to_erase[index] {
            *pixel = nearest_clean_shade(index, &shades, &to_erase, &canvas, paper);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::erase_outlines_around_text;
    use image::{GrayImage, Luma};

    const PAPER: u8 = 250;
    const INK: u8 = 20;

    fn blank() -> GrayImage {
        GrayImage::from_pixel(120, 60, Luma([PAPER]))
    }

    fn fill(picture: &mut GrayImage, columns: std::ops::Range<u32>, rows: std::ops::Range<u32>) {
        for y in rows {
            for x in columns.clone() {
                picture.put_pixel(x, y, Luma([INK]));
            }
        }
    }

    fn outline(picture: &mut GrayImage) {
        fill(picture, 10..90, 10..11);
        fill(picture, 10..90, 39..40);
        fill(picture, 10..11, 10..40);
        fill(picture, 89..90, 10..40);
    }

    #[test]
    fn a_thin_outline_goes_and_the_text_inside_it_stays() {
        let mut text_alone = blank();
        fill(&mut text_alone, 30..34, 18..30);
        let mut button = text_alone.clone();
        outline(&mut button);

        erase_outlines_around_text(&mut button, PAPER);

        assert_eq!(button, text_alone);
    }

    #[test]
    fn a_shape_with_nothing_inside_is_left_alone() {
        let mut large_letter = blank();
        outline(&mut large_letter);
        let before = large_letter.clone();

        erase_outlines_around_text(&mut large_letter, PAPER);

        assert_eq!(large_letter, before);
    }

    #[test]
    fn underlined_text_and_solid_blocks_are_left_alone() {
        let mut underlined = blank();
        fill(&mut underlined, 10..14, 10..40);
        fill(&mut underlined, 10..90, 39..40);
        fill(&mut underlined, 30..34, 18..30);
        let mut solid = blank();
        fill(&mut solid, 10..90, 10..40);
        for picture in [&mut underlined, &mut solid] {
            let before = picture.clone();

            erase_outlines_around_text(picture, PAPER);

            assert_eq!(*picture, before);
        }
    }

    #[test]
    fn a_thick_frame_and_a_small_box_are_left_alone() {
        let mut thick_frame = blank();
        fill(&mut thick_frame, 10..90, 5..20);
        fill(&mut thick_frame, 10..90, 40..55);
        fill(&mut thick_frame, 10..25, 5..55);
        fill(&mut thick_frame, 75..90, 5..55);
        fill(&mut thick_frame, 50..52, 28..32);
        let mut small_box = blank();
        fill(&mut small_box, 10..20, 10..11);
        fill(&mut small_box, 10..20, 19..20);
        fill(&mut small_box, 10..11, 10..20);
        fill(&mut small_box, 19..20, 10..20);
        fill(&mut small_box, 14..16, 14..16);
        for picture in [&mut thick_frame, &mut small_box] {
            let before = picture.clone();

            erase_outlines_around_text(picture, PAPER);

            assert_eq!(*picture, before);
        }
    }

    #[test]
    fn an_empty_picture_is_accepted() {
        let mut nothing = GrayImage::new(0, 0);

        erase_outlines_around_text(&mut nothing, PAPER);

        assert_eq!(nothing.dimensions(), (0, 0));
    }
}
