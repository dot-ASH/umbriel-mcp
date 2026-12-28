use crate::placement::OnScreen;
use crate::window_capture::NativeCapture;
use anyhow::{Context, Result, anyhow};
use image::DynamicImage;
use image::ImageEncoder;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use std::io::{Cursor, Write};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

pub const DEFAULT_MAX_WIDTH: u32 = 1024;
const JPEG_QUALITY: u8 = 80;
const FINGERPRINT_WIDTH: u32 = 256;
const PIXEL_DIFFERENCE_THAT_COUNTS: u8 = 24;
const CHANGED_PIXEL_SHARE: f64 = 0.0005;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Region {
    pub x: i64,
    pub y: i64,
    pub width: u32,
    pub height: u32,
}

impl Region {
    fn geometry(&self) -> String {
        format!("{},{} {}x{}", self.x, self.y, self.width, self.height)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Area {
    WholeScreen,
    Output(String),
    Window(String),
    Region(Region),
}

impl Area {
    pub fn from_choice(
        output: Option<String>,
        window_id: Option<String>,
        region: Option<Region>,
    ) -> Result<Self> {
        match (output, window_id, region) {
            (None, None, None) => Ok(Area::WholeScreen),
            (Some(name), None, None) => Ok(Area::Output(name)),
            (None, Some(id), None) => Ok(Area::Window(id)),
            (None, None, Some(region)) if region.width == 0 || region.height == 0 => {
                Err(anyhow!("a region needs a width and height above 0"))
            }
            (None, None, Some(region)) => Ok(Area::Region(region)),
            _ => Err(anyhow!(
                "give only one of output, window_id or region; they each choose what to capture"
            )),
        }
    }

    pub fn key(&self) -> String {
        match self {
            Area::WholeScreen => "screen".to_owned(),
            Area::Output(name) => format!("output {name}"),
            Area::Window(id) => format!("window {id}"),
            Area::Region(region) => format!("region {}", region.geometry()),
        }
    }

    pub fn describe(&self) -> String {
        match self {
            Area::WholeScreen => "the whole screen".to_owned(),
            Area::Output(name) => format!("monitor {name}"),
            Area::Window(id) => format!("window {id}"),
            Area::Region(region) => format!("the region {}", region.geometry()),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Fingerprint {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

impl Fingerprint {
    fn of(image: &DynamicImage) -> Self {
        let height = ((image.height() as f64 * FINGERPRINT_WIDTH as f64)
            / image.width().max(1) as f64)
            .round()
            .max(1.0) as u32;
        let small = image.thumbnail_exact(FINGERPRINT_WIDTH, height).to_luma8();
        Self {
            width: small.width(),
            height: small.height(),
            pixels: small.into_raw(),
        }
    }

    pub fn differs_from(&self, other: &Fingerprint) -> bool {
        if (self.width, self.height) != (other.width, other.height) {
            return true;
        }
        let changed = self
            .pixels
            .iter()
            .zip(&other.pixels)
            .filter(|(a, b)| a.abs_diff(**b) >= PIXEL_DIFFERENCE_THAT_COUNTS)
            .count();
        changed as f64 / self.pixels.len().max(1) as f64 > CHANGED_PIXEL_SHARE
    }
}

pub fn clock_time(moment: SystemTime) -> String {
    let since_epoch = moment.duration_since(UNIX_EPOCH).unwrap_or_default();
    let seconds_today = since_epoch.as_secs() % 86_400;
    format!(
        "{:02}:{:02}:{:02}.{:03} UTC",
        seconds_today / 3600,
        seconds_today / 60 % 60,
        seconds_today % 60,
        since_epoch.subsec_millis()
    )
}

pub struct Capture {
    decoded: DynamicImage,
    pub native_png: Vec<u8>,
    pub native_width: u32,
    pub native_height: u32,
    pub encoded_width: u32,
    pub encoded_height: u32,
    pub origin_x: i64,
    pub origin_y: i64,
    pub shown_on_screen: bool,
    pub captured_at: SystemTime,
    pub window_title: Option<String>,
    pub fingerprint: Fingerprint,
    pub notes: Vec<String>,
    pub captured_by: &'static str,
    pub screen_width: u32,
    pub screen_height: u32,
}

impl Capture {
    pub fn from_png(png: &[u8], origin: (i64, i64), max_width: u32) -> Result<Self> {
        let decoded = image::load_from_memory(png).context("could not decode the screenshot")?;
        let native_width = decoded.width();
        let native_height = decoded.height();
        let fingerprint = Fingerprint::of(&decoded);
        let (encoded_width, encoded_height) = if native_width > max_width && max_width > 0 {
            let height =
                (native_height as f64 * max_width as f64 / native_width as f64).round() as u32;
            (max_width, height.max(1))
        } else {
            (native_width, native_height)
        };

        Ok(Self {
            decoded,
            native_png: png.to_vec(),
            native_width,
            native_height,
            encoded_width,
            encoded_height,
            origin_x: origin.0,
            origin_y: origin.1,
            shown_on_screen: true,
            captured_at: SystemTime::now(),
            window_title: None,
            fingerprint,
            notes: Vec::new(),
            captured_by: "grim",
            screen_width: native_width,
            screen_height: native_height,
        })
    }

    pub fn jpeg(&self) -> Result<Vec<u8>> {
        let scaled = if (self.encoded_width, self.encoded_height)
            == (self.native_width, self.native_height)
        {
            self.decoded.clone()
        } else {
            self.decoded.resize_exact(
                self.encoded_width,
                self.encoded_height,
                FilterType::Lanczos3,
            )
        };
        let mut jpeg = Vec::new();
        JpegEncoder::new_with_quality(&mut Cursor::new(&mut jpeg), JPEG_QUALITY)
            .encode_image(&scaled)?;
        Ok(jpeg)
    }

    pub fn coordinate_note(&self) -> String {
        let factor_x = self.screen_width as f64 / self.encoded_width.max(1) as f64;
        let factor_y = self.screen_height as f64 / self.encoded_height.max(1) as f64;
        let density =
            if (self.native_width, self.native_height) == (self.screen_width, self.screen_height) {
                String::new()
            } else {
                format!(
                    " It was captured at {}x{} pixels because the monitor is scaled.",
                    self.native_width, self.native_height
                )
            };
        let visibility: String = self.notes.iter().map(|note| format!(" {note}")).collect();
        format!(
            "Image is {}x{} covering a {}x{} screen area whose top-left is absolute ({}, {}). \
             To convert: screen_x = image_x * {:.4} + {}, screen_y = image_y * {:.4} + {}. \
             Captured at {}.{density}{visibility}",
            self.encoded_width,
            self.encoded_height,
            self.screen_width,
            self.screen_height,
            self.origin_x,
            self.origin_y,
            factor_x,
            self.origin_x,
            factor_y,
            self.origin_y,
            clock_time(self.captured_at)
        )
    }

    pub fn covering_screen_area(mut self, width: i64, height: i64) -> Self {
        if width > 0 && height > 0 {
            self.screen_width = width as u32;
            self.screen_height = height as u32;
        }
        self
    }

    pub fn screen_point(&self, native_x: u32, native_y: u32) -> (i64, i64) {
        let scale = |value: u32, screen: u32, native: u32| {
            (value as f64 * screen as f64 / native.max(1) as f64).round() as i64
        };
        (
            scale(native_x, self.screen_width, self.native_width) + self.origin_x,
            scale(native_y, self.screen_height, self.native_height) + self.origin_y,
        )
    }
}

fn grim(extra_args: &[String]) -> Result<Vec<u8>> {
    let mut args: Vec<String> = vec!["-t".into(), "png".into(), "-l".into(), "0".into()];
    args.extend_from_slice(extra_args);
    args.push("-".into());

    let result = Command::new("grim")
        .args(&args)
        .output()
        .map_err(|cause| anyhow!("cannot run grim: {cause}"))?;
    if !result.status.success() {
        return Err(anyhow!(
            "grim failed: {}",
            String::from_utf8_lossy(&result.stderr).trim()
        ));
    }
    if result.stdout.is_empty() {
        return Err(anyhow!("grim produced no image data"));
    }
    Ok(result.stdout)
}

fn whole_screen_area() -> Option<crate::placement::Rect> {
    crate::desktop::Desktop::fresh().extent().ok()
}

fn output_area(output_name: &str) -> Option<crate::placement::Rect> {
    crate::desktop::Desktop::fresh()
        .output(output_name)
        .ok()
        .flatten()
        .and_then(|output| output.area)
}

pub fn grim_supports_toplevel_capture() -> bool {
    static SUPPORTED: OnceLock<bool> = OnceLock::new();
    *SUPPORTED.get_or_init(|| {
        Command::new("grim")
            .arg("-h")
            .output()
            .map(|output| {
                let help = [output.stdout, output.stderr].concat();
                String::from_utf8_lossy(&help).contains("-T <")
            })
            .unwrap_or(false)
    })
}

fn visibility_note(window_id: &str, on_screen: OnScreen) -> Option<String> {
    match on_screen {
        OnScreen::FullyInView => None,
        OnScreen::Hidden => Some(
            "The window is not currently shown (its workspace is hidden or it is minimized), so \
             these screen coordinates only apply after switching to its workspace."
                .to_owned(),
        ),
        OnScreen::PartlyInView | OnScreen::ScrolledOutOfView => Some(format!(
            "The window is partly or entirely scrolled out of view, so some of these screen \
             coordinates are off screen; call focus_window with {window_id} to bring it into \
             view before clicking."
        )),
    }
}

const OLDER_GRIM: &str = "capturing a window by itself needs grim 1.5 or newer (`grim -T`); \
                          this grim can only capture what is displayed";

fn capture_from_screen(
    window_id: &str,
    placement: &crate::placement::WindowPlacement,
) -> Result<(Vec<u8>, Vec<String>)> {
    match placement.on_screen {
        OnScreen::Hidden => {
            return Err(anyhow!(
                "window {window_id} is not currently shown, and {OLDER_GRIM}. Switch to its \
                 workspace first, or upgrade grim."
            ));
        }
        OnScreen::PartlyInView | OnScreen::ScrolledOutOfView => {
            return Err(anyhow!(
                "window {window_id} is partly or entirely scrolled out of view, and \
                 {OLDER_GRIM}. Call focus_window to bring it into view first, or upgrade grim."
            ));
        }
        OnScreen::FullyInView => {}
    }
    if let Some(cover) = placement
        .drawn_over
        .iter()
        .find(|cover| cover.hides_most_of_it)
    {
        return Err(anyhow!(
            "window {window_id} is covered by {}, and {OLDER_GRIM}, so the picture would show \
             that instead of the window. Close it first, or upgrade grim.",
            cover.description
        ));
    }
    let mut notes = vec![
        "This grim (older than 1.5) cannot capture a window by itself, so this is the screen \
         area the window occupies: anything drawn on top of it is included."
            .to_owned(),
    ];
    if !placement.drawn_over.is_empty() {
        let overlapping: Vec<&str> = placement
            .drawn_over
            .iter()
            .map(|cover| cover.description.as_str())
            .collect();
        notes.push(format!("Partly covered by {}.", overlapping.join(", ")));
    }
    Ok((grim(&["-g".into(), placement.geometry()])?, notes))
}

struct WindowPicture {
    png: Vec<u8>,
    placement: crate::placement::WindowPlacement,
    notes: Vec<String>,
    captured_by: &'static str,
}

fn capture_window(window_id: &str) -> Result<WindowPicture> {
    let placement =
        crate::placement::window_placement(&crate::desktop::Desktop::fresh(), window_id)?;
    let visibility = || {
        visibility_note(window_id, placement.on_screen)
            .into_iter()
            .collect()
    };
    match crate::window_capture::capture(window_id) {
        NativeCapture::Captured(png) => {
            let notes = visibility();
            return Ok(WindowPicture {
                png,
                placement,
                notes,
                captured_by: "umbriel",
            });
        }
        NativeCapture::NoSuchWindow => {
            return Err(anyhow!("no window with id {window_id} can be captured"));
        }
        NativeCapture::Unavailable(reason) => {
            if !grim_supports_toplevel_capture() {
                let (png, notes) = capture_from_screen(window_id, &placement).map_err(|error| {
                    anyhow!(
                        "{error:#} (umbriel-mcp could not capture the window itself either: \
                         {reason})"
                    )
                })?;
                return Ok(WindowPicture {
                    png,
                    placement,
                    notes,
                    captured_by: "screen area (grim)",
                });
            }
        }
    }
    let png = grim(&["-T".into(), window_id.to_owned()]).map_err(|error| {
        if error.to_string().contains("cannot find toplevel") {
            anyhow!("no window with id {window_id} can be captured")
        } else {
            error
        }
    })?;
    let notes = visibility();
    Ok(WindowPicture {
        png,
        placement,
        notes,
        captured_by: "grim -T",
    })
}

pub fn capture(area: &Area, max_width: u32) -> Result<Capture> {
    match area {
        Area::Window(id) => {
            let picture = capture_window(id)?;
            let area = picture.placement.area;
            let (width, height) = (area.width, area.height);
            let mut capture = Capture::from_png(&picture.png, (area.x, area.y), max_width)?
                .covering_screen_area(width, height);
            capture.shown_on_screen = picture.placement.shown_on_screen;
            capture.window_title = picture.placement.title;
            capture.notes = picture.notes;
            capture.captured_by = picture.captured_by;
            Ok(capture)
        }
        Area::Output(name) => {
            let png = grim(&["-o".into(), name.to_string()])?;
            match output_area(name) {
                Some(area) => Ok(Capture::from_png(&png, (area.x, area.y), max_width)?
                    .covering_screen_area(area.width, area.height)),
                None => Capture::from_png(&png, (0, 0), max_width),
            }
        }
        Area::Region(region) => {
            let png = grim(&["-g".into(), region.geometry()])?;
            Ok(Capture::from_png(&png, (region.x, region.y), max_width)?
                .covering_screen_area(i64::from(region.width), i64::from(region.height)))
        }
        Area::WholeScreen => {
            let png = grim(&[])?;
            match whole_screen_area() {
                Some(area) => Ok(Capture::from_png(&png, (area.x, area.y), max_width)?
                    .covering_screen_area(area.width, area.height)),
                None => Capture::from_png(&png, (0, 0), max_width),
            }
        }
    }
}

const TESSERACT_INSTALL_ADVICE: &str = "run `umbriel-mcp doctor` to see what to install";

const UPSCALE_FOR_SMALL_TEXT: u32 = 2;
const LARGEST_CAPTURE_TO_UPSCALE: u64 = 4_200_000;
const MEDIAN_OF_A_DARK_THEME: u8 = 128;

struct PreparedForOcr {
    png: Vec<u8>,
    upscaled_by: u32,
}

fn with_stretched_contrast(gray: &mut image::GrayImage) {
    let (darkest, lightest) = gray
        .pixels()
        .fold((u8::MAX, u8::MIN), |(darkest, lightest), pixel| {
            (darkest.min(pixel[0]), lightest.max(pixel[0]))
        });
    if lightest > darkest {
        let range = f32::from(lightest - darkest);
        for pixel in gray.pixels_mut() {
            pixel[0] = ((f32::from(pixel[0] - darkest) / range) * 255.0).round() as u8;
        }
    }
}

fn median_shade(gray: &image::GrayImage) -> u8 {
    let mut counts = [0u64; 256];
    for pixel in gray.pixels() {
        counts[usize::from(pixel[0])] += 1;
    }
    let half = (u64::from(gray.width()) * u64::from(gray.height())).div_ceil(2);
    let mut seen = 0;
    for (shade, count) in counts.iter().enumerate() {
        seen += count;
        if seen >= half {
            return shade as u8;
        }
    }
    u8::MAX
}

const CATMULL_ROM_AT_A_QUARTER: [i32; 4] = [-9, 111, 29, -3];

fn interpolated(taps: [u8; 4], weights: [i32; 4]) -> u8 {
    let sum: i32 = taps
        .iter()
        .zip(weights)
        .map(|(&tap, weight)| i32::from(tap) * weight)
        .sum();
    ((sum + 64) >> 7).clamp(0, 255) as u8
}

fn doubled_along(source: &[u8], tap: impl Fn(&[u8], isize) -> u8, into: &mut Vec<u8>) {
    let [far, near, next, beyond] = CATMULL_ROM_AT_A_QUARTER;
    for index in 0..source.len() as isize {
        let at = |offset: isize| tap(source, index + offset);
        into.push(interpolated(
            [at(-2), at(-1), at(0), at(1)],
            [beyond, next, near, far],
        ));
        into.push(interpolated(
            [at(-1), at(0), at(1), at(2)],
            [far, near, next, beyond],
        ));
    }
}

fn clamped_tap(source: &[u8], index: isize) -> u8 {
    source[index.clamp(0, source.len() as isize - 1) as usize]
}

fn doubled(gray: &image::GrayImage) -> image::GrayImage {
    let width = gray.width() as usize;
    let mut wide = Vec::with_capacity(gray.as_raw().len() * 2);
    for row in gray.as_raw().chunks_exact(width.max(1)) {
        doubled_along(row, clamped_tap, &mut wide);
    }
    let wide_rows: Vec<&[u8]> = wide.chunks_exact((width * 2).max(1)).collect();
    let last_row = wide_rows.len() as isize - 1;
    let row_at = |index: isize| wide_rows[index.clamp(0, last_row) as usize];
    let [far, near, next, beyond] = CATMULL_ROM_AT_A_QUARTER;
    let mut pixels = Vec::with_capacity(wide.len() * 2);
    for index in 0..wide_rows.len() as isize {
        for (taps, weights) in [
            (
                [
                    row_at(index - 2),
                    row_at(index - 1),
                    row_at(index),
                    row_at(index + 1),
                ],
                [beyond, next, near, far],
            ),
            (
                [
                    row_at(index - 1),
                    row_at(index),
                    row_at(index + 1),
                    row_at(index + 2),
                ],
                [far, near, next, beyond],
            ),
        ] {
            pixels.extend(
                (0..width * 2).map(|x| {
                    interpolated([taps[0][x], taps[1][x], taps[2][x], taps[3][x]], weights)
                }),
            );
        }
    }
    image::GrayImage::from_raw(gray.width() * 2, gray.height() * 2, pixels)
        .expect("a doubled image has twice the width and height")
}

fn prepared_for_ocr(image_bytes: &[u8]) -> Result<PreparedForOcr> {
    let mut gray = image::load_from_memory(image_bytes)
        .context("could not decode the image for text recognition")?
        .to_luma8();
    with_stretched_contrast(&mut gray);
    if median_shade(&gray) < MEDIAN_OF_A_DARK_THEME {
        image::imageops::invert(&mut gray);
    }
    let paper = median_shade(&gray);
    crate::box_outlines::erase_outlines_around_text(&mut gray, paper);
    let pixels = u64::from(gray.width()) * u64::from(gray.height());
    let upscaled_by = if pixels <= LARGEST_CAPTURE_TO_UPSCALE {
        UPSCALE_FOR_SMALL_TEXT
    } else {
        1
    };
    if upscaled_by > 1 {
        gray = doubled(&gray);
    }
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new_with_quality(
        &mut png,
        image::codecs::png::CompressionType::Fast,
        image::codecs::png::FilterType::NoFilter,
    )
    .write_image(
        gray.as_raw(),
        gray.width(),
        gray.height(),
        image::ExtendedColorType::L8,
    )?;
    Ok(PreparedForOcr { png, upscaled_by })
}

fn explain_tesseract_failure(stderr: &str) -> anyhow::Error {
    let detail = stderr.trim();
    if detail.contains("traineddata") || detail.contains("tessdata") {
        anyhow!(
            "tesseract has no English language data ({detail}); install tesseract-data-eng (Arch), tesseract-ocr-eng (Debian/Ubuntu) or tesseract-langpack-eng (Fedora)"
        )
    } else {
        anyhow!("tesseract failed: {detail}")
    }
}

fn tesseract(image: Vec<u8>, extra: &[&str]) -> Result<String> {
    let mut child = Command::new("tesseract")
        .args(["stdin", "stdout"])
        .args(extra)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|cause| anyhow!("cannot run tesseract ({cause}); {TESSERACT_INSTALL_ADVICE}"))?;
    let mut stdin = child.stdin.take().context("tesseract has no stdin")?;
    let writer = std::thread::spawn(move || stdin.write_all(&image));
    let output = child
        .wait_with_output()
        .context("could not wait for tesseract")?;
    let _ = writer.join();
    if !output.status.success() {
        return Err(explain_tesseract_failure(&String::from_utf8_lossy(
            &output.stderr,
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

pub fn read_text(image_bytes: &[u8]) -> Result<String> {
    let prepared = prepared_for_ocr(image_bytes)?;
    Ok(tesseract(prepared.png, &[])?.trim().to_string())
}

pub fn search_text(image_bytes: &[u8], needle: &str) -> Result<crate::text_search::Search> {
    let prepared = prepared_for_ocr(image_bytes)?;
    let tsv = tesseract(prepared.png, &["--psm", "11", "tsv"])?;
    Ok(crate::text_search::search_tsv(
        &tsv,
        needle,
        prepared.upscaled_by as f32,
    ))
}

#[cfg(test)]
mod tests {
    use super::{Area, Capture, Fingerprint, Region, clock_time, read_text, search_text};
    use image::{DynamicImage, ImageFormat};
    use std::io::Cursor;

    const WIDE_UI_FIXTURE: &[u8] = include_bytes!("../tests/fixtures/ocr-ui-wide.png");

    fn find_text(
        image_bytes: &[u8],
        needle: &str,
    ) -> anyhow::Result<Vec<crate::text_search::TextMatch>> {
        search_text(image_bytes, needle).map(|found| found.matches)
    }
    const UNSAVED_CHANGES_DIALOG: &[u8] =
        include_bytes!("../tests/fixtures/ocr-unsaved-changes-dialog.png");
    const SMALL_SETTINGS_LABELS: &[u8] =
        include_bytes!("../tests/fixtures/ocr-small-settings-labels.png");

    const BORDERED_BUTTONS: &[u8] = include_bytes!("../tests/fixtures/ocr-bordered-buttons.png");

    fn assert_near(actual: (u32, u32), expected: (u32, u32)) {
        let close = |a: u32, b: u32| a.abs_diff(b) <= 8;
        assert!(
            close(actual.0, expected.0) && close(actual.1, expected.1),
            "expected near {expected:?}, got {actual:?}"
        );
    }

    #[test]
    fn reading_a_full_width_capture_finds_every_line_including_button_labels() {
        let text =
            read_text(WIDE_UI_FIXTURE).expect("tesseract with English data must be installed");

        for expected in [
            "Umbriel OCR Probe",
            "Settings",
            "Save",
            "Cancel",
            "quick brown fox 12345",
            "Open File",
        ] {
            assert!(
                text.contains(expected),
                "missing {expected:?} in OCR text:\n{text}"
            );
        }
    }

    #[test]
    fn a_button_label_is_found_at_its_native_pixel_position() {
        let found = find_text(WIDE_UI_FIXTURE, "cancel").expect("ocr");

        assert_eq!(
            found.len(),
            1,
            "{:?}",
            found.iter().map(|m| &m.text).collect::<Vec<_>>()
        );
        assert_near((found[0].center_x, found[0].center_y), (319, 174));
        assert!(found[0].confidence > 50.0);
    }

    #[test]
    fn labels_inside_thinly_bordered_buttons_are_read_and_told_apart() {
        let save = find_text(BORDERED_BUTTONS, "Save").expect("ocr");
        let dont_save = find_text(BORDERED_BUTTONS, "Don't Save").expect("ocr");

        assert_near((save[0].center_x, save[0].center_y), (106, 99));
        assert_eq!(dont_save.len(), 1);
        assert_near((dont_save[0].center_x, dont_save[0].center_y), (43, 99));
        assert_eq!(
            find_text(BORDERED_BUTTONS, "Launch options...")
                .expect("ocr")
                .len(),
            1
        );
    }

    #[test]
    fn a_multi_word_phrase_is_found_as_one_match_centered_on_the_phrase() {
        let found = find_text(WIDE_UI_FIXTURE, "Open File").expect("ocr");

        assert_eq!(found.len(), 1);
        assert_near((found[0].center_x, found[0].center_y), (96, 352));
        assert_eq!(found[0].text, "Open File");
    }

    #[test]
    fn neighbouring_buttons_are_not_glued_into_one_phrase() {
        assert!(
            find_text(WIDE_UI_FIXTURE, "Settings Save")
                .expect("ocr")
                .is_empty()
        );
        assert!(
            find_text(WIDE_UI_FIXTURE, "no such label")
                .expect("ocr")
                .is_empty()
        );
    }

    #[test]
    fn a_target_matches_inside_a_longer_word_and_ignores_case() {
        let found = find_text(WIDE_UI_FIXTURE, "SETTING").expect("ocr");

        assert_eq!(found.len(), 1);
        assert_eq!(found[0].text, "Settings");
    }

    #[test]
    fn a_capture_keeps_the_native_image_for_text_recognition_and_downscales_only_the_preview() {
        let mut png = Vec::new();
        DynamicImage::new_rgb8(3840, 1080)
            .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
            .unwrap();

        let capture = Capture::from_png(&png, (1920, 0), 1024).unwrap();

        assert_eq!((capture.native_width, capture.native_height), (3840, 1080));
        assert_eq!((capture.encoded_width, capture.encoded_height), (1024, 288));
        assert_eq!((capture.origin_x, capture.origin_y), (1920, 0));
        let native = image::load_from_memory(&capture.native_png).unwrap();
        assert_eq!((native.width(), native.height()), (3840, 1080));
        let preview = image::load_from_memory(&capture.jpeg().unwrap()).unwrap();
        assert_eq!(preview.width(), 1024);
    }

    fn region(width: u32, height: u32) -> Region {
        Region {
            x: 10,
            y: 20,
            width,
            height,
        }
    }

    #[test]
    fn a_capture_area_is_chosen_by_at_most_one_target() {
        assert_eq!(
            Area::from_choice(None, None, None).unwrap(),
            Area::WholeScreen
        );
        assert_eq!(
            Area::from_choice(None, None, Some(region(5, 6))).unwrap(),
            Area::Region(region(5, 6))
        );
        let both = Area::from_choice(Some("DP-1".into()), Some("w".into()), None);
        assert!(both.unwrap_err().to_string().contains("only one"));
        assert!(Area::from_choice(None, None, Some(region(0, 6))).is_err());
    }

    fn fingerprint_of(image: image::GrayImage) -> Fingerprint {
        Fingerprint::of(&DynamicImage::ImageLuma8(image))
    }

    #[test]
    fn a_blinking_caret_is_not_a_change_but_a_new_panel_is() {
        let page = image::GrayImage::from_pixel(1920, 1080, image::Luma([240]));
        let mut with_caret = page.clone();
        for y in 500..518 {
            with_caret.put_pixel(900, y, image::Luma([0]));
        }
        let mut with_panel = page.clone();
        for x in 0..400 {
            for y in 0..300 {
                with_panel.put_pixel(x, y, image::Luma([40]));
            }
        }
        let page = fingerprint_of(page);
        assert!(!fingerprint_of(with_caret).differs_from(&page));
        assert!(fingerprint_of(with_panel).differs_from(&page));
    }

    #[test]
    fn capture_times_are_shown_to_the_millisecond() {
        let moment =
            std::time::UNIX_EPOCH + std::time::Duration::from_millis(86_400_000 + 3_723_045);
        assert_eq!(clock_time(moment), "01:02:03.045 UTC");
    }

    fn blank_png(width: u32, height: u32) -> Vec<u8> {
        let mut png = Vec::new();
        DynamicImage::new_rgb8(width, height)
            .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
            .unwrap();
        png
    }

    #[test]
    fn a_capture_from_a_scaled_monitor_maps_its_pixels_onto_the_logical_screen() {
        let capture = Capture::from_png(&blank_png(3840, 2160), (1920, 0), 1024)
            .unwrap()
            .covering_screen_area(1920, 1080);

        assert_eq!(capture.screen_point(200, 100), (2020, 50));
        let note = capture.coordinate_note();
        assert!(note.contains("covering a 1920x1080 screen area"), "{note}");
        assert!(note.contains("image_x * 1.8750 + 1920"), "{note}");
        assert!(note.contains("captured at 3840x2160 pixels"), "{note}");
    }

    #[test]
    fn an_unscaled_capture_maps_pixels_one_to_one() {
        let capture = Capture::from_png(&blank_png(900, 500), (12, 46), 1024)
            .unwrap()
            .covering_screen_area(900, 500);

        assert_eq!(capture.screen_point(10, 20), (22, 66));
        assert!(!capture.coordinate_note().contains("scaled"));
    }

    #[test]
    fn labels_with_curly_apostrophes_ellipses_and_long_file_names_are_found_on_a_dark_dialog() {
        for (target, expected_center) in [
            ("Don't Save", (74, 220)),
            ("Launch options...", (96, 91)),
            (
                "Quarterly Report v2.3 \u{2013} final.backup.docx",
                (175, 311),
            ),
        ] {
            let found = search_text(UNSAVED_CHANGES_DIALOG, target).expect("ocr");
            assert!(!found.matches.is_empty(), "{target}: {:?}", found.closest);
            assert_near(
                (found.matches[0].center_x, found.matches[0].center_y),
                expected_center,
            );
        }
        let save = search_text(UNSAVED_CHANGES_DIALOG, "Save").expect("ocr");
        assert_eq!(save.matches[0].text, "Save");
    }

    #[test]
    fn small_grey_settings_labels_are_read_correctly() {
        let text = read_text(SMALL_SETTINGS_LABELS).expect("ocr");
        for label in [
            "Keyboard shortcuts",
            "Show hidden files",
            "Sort folders before files",
            "Restore defaults",
        ] {
            assert!(text.contains(label), "missing {label:?} in:\n{text}");
        }
        let found = search_text(SMALL_SETTINGS_LABELS, "Sort folders before files").expect("ocr");
        assert_eq!(found.matches.len(), 1, "{:?}", found.closest);
    }

    #[test]
    fn a_label_that_is_not_there_returns_the_closest_text_with_boxes() {
        let found = search_text(UNSAVED_CHANGES_DIALOG, "Discard changes").expect("ocr");

        assert!(found.matches.is_empty());
        assert!(!found.closest.is_empty() && found.closest.len() <= 5);
        assert!(found.closest.iter().all(|candidate| candidate.width > 0));
    }

    fn png_of(gray: image::GrayImage) -> Vec<u8> {
        let mut png = Vec::new();
        DynamicImage::ImageLuma8(gray)
            .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
            .unwrap();
        png
    }

    fn full_window_of_dialogs(light_theme: bool) -> Vec<u8> {
        let dialog = image::load_from_memory(UNSAVED_CHANGES_DIALOG)
            .unwrap()
            .to_luma8();
        let mut window = image::GrayImage::from_pixel(1906, 1038, image::Luma([36]));
        for row in 0..3 {
            for column in 0..2 {
                image::imageops::replace(
                    &mut window,
                    &dialog,
                    i64::from(column * 953),
                    i64::from(row * 346),
                );
            }
        }
        if light_theme {
            image::imageops::invert(&mut window);
        }
        png_of(window)
    }

    fn quickest_of_two(mut run: impl FnMut()) -> std::time::Duration {
        (0..2)
            .map(|_| {
                let started = std::time::Instant::now();
                run();
                started.elapsed()
            })
            .min()
            .unwrap()
    }

    #[test]
    #[ignore = "measures OCR time on a full window; run with --ignored --nocapture on a quiet machine"]
    fn reading_a_full_window_takes_at_most_twice_as_long_as_before() {
        for light_theme in [false, true] {
            let window = full_window_of_dialogs(light_theme);
            let before = quickest_of_two(|| {
                let grayscale_as_before =
                    png_of(image::load_from_memory(&window).unwrap().to_luma8());
                super::tesseract(grayscale_as_before, &["--psm", "11", "tsv"]).unwrap();
            });
            let now = quickest_of_two(|| {
                search_text(&window, "Don't Save").unwrap();
            });
            let theme = if light_theme { "light" } else { "dark" };
            println!("{theme} full window: before {before:.2?}, now {now:.2?}");
            assert!(
                now <= before * 2,
                "{theme}: {now:.2?} is over twice {before:.2?}"
            );
        }
    }
}
