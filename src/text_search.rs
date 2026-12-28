const MINIMUM_WORD_COLUMNS: usize = 12;
const WORD_GAP_LIMIT_IN_LINE_HEIGHTS: f32 = 1.2;
const UNREAD_MARK_GAP_LIMIT_IN_LINE_HEIGHTS: f32 = 1.4;

const SIMILAR_TARGET_CHARACTERS: usize = 8;
const SIMILARITY_NEEDED: f32 = 0.8;
const CLOSEST_SHOWN: usize = 5;
const SPAN_WORDS_BEYOND_TARGET: usize = 2;
const LONGEST_RUN_OF_MISREAD_CHARACTERS: usize = 1;
const MOST_OF_A_WORD_IN_TENTHS: usize = 6;

#[derive(Clone, Debug, PartialEq)]
pub struct TextMatch {
    pub text: String,
    pub confidence: f32,
    pub left: u32,
    pub top: u32,
    pub width: u32,
    pub height: u32,
    pub center_x: u32,
    pub center_y: u32,
    pub similarity: f32,
}

struct RecognisedWord {
    text: String,
    left: f32,
    top: f32,
    width: f32,
    height: f32,
    confidence: f32,
}

impl RecognisedWord {
    fn right(&self) -> f32 {
        self.left + self.width
    }

    fn bottom(&self) -> f32 {
        self.top + self.height
    }

    fn is_only_punctuation(&self) -> bool {
        !self.text.chars().any(char::is_alphanumeric)
    }

    fn is_a_mark_within_the_line_of(&self, word: &RecognisedWord) -> bool {
        self.is_only_punctuation() && self.top >= word.top && self.bottom() <= word.bottom()
    }

    fn shares_a_line_with(&self, other: &RecognisedWord) -> bool {
        (self.top - other.top).abs() <= self.height.max(other.height) / 2.0
            || self.is_a_mark_within_the_line_of(other)
            || other.is_a_mark_within_the_line_of(self)
    }

    fn gap_in_line_heights_after(&self, previous: &RecognisedWord) -> f32 {
        (self.left - previous.right()) / self.height.max(previous.height).max(f32::EPSILON)
    }

    fn may_continue_phrase_of(&self, previous: &RecognisedWord) -> bool {
        let gap = self.gap_in_line_heights_after(previous);
        self.shares_a_line_with(previous)
            && (-1.0..=UNREAD_MARK_GAP_LIMIT_IN_LINE_HEIGHTS).contains(&gap)
    }

    fn continues_only_past_an_unread_mark(&self, previous: &RecognisedWord) -> bool {
        self.gap_in_line_heights_after(previous) > WORD_GAP_LIMIT_IN_LINE_HEIGHTS
    }
}

fn recognised_words(tsv: &str, upscaled_by: f32) -> Vec<RecognisedWord> {
    tsv.lines()
        .skip(1)
        .filter_map(|line| {
            let columns: Vec<&str> = line.split('\t').collect();
            if columns.len() < MINIMUM_WORD_COLUMNS {
                return None;
            }
            let text = columns[11].trim();
            let number = |index: usize| columns[index].parse::<f32>().unwrap_or(-1.0);
            let confidence = number(10);
            if text.is_empty() || confidence < 0.0 {
                return None;
            }
            let in_capture_pixels = |index: usize| number(index) / upscaled_by.max(f32::EPSILON);
            Some(RecognisedWord {
                text: text.to_owned(),
                left: in_capture_pixels(6),
                top: in_capture_pixels(7),
                width: in_capture_pixels(8),
                height: in_capture_pixels(9),
                confidence,
            })
        })
        .collect()
}

fn rows_top_to_bottom(mut words: Vec<RecognisedWord>) -> Vec<Vec<RecognisedWord>> {
    words.sort_by(|a, b| a.top.total_cmp(&b.top));
    let mut rows: Vec<Vec<RecognisedWord>> = Vec::new();
    for word in words {
        let joins_current_row = rows
            .last()
            .and_then(|row| row.first())
            .is_some_and(|first| word.shares_a_line_with(first));
        match rows.last_mut() {
            Some(row) if joins_current_row => row.push(word),
            _ => rows.push(vec![word]),
        }
    }
    for row in &mut rows {
        row.sort_by(|a, b| a.left.total_cmp(&b.left));
    }
    rows
}

fn phrases_in_reading_order(words: Vec<RecognisedWord>) -> Vec<Vec<RecognisedWord>> {
    let mut phrases: Vec<Vec<RecognisedWord>> = Vec::new();
    for word in rows_top_to_bottom(words).into_iter().flatten() {
        match phrases.last_mut() {
            Some(phrase)
                if phrase
                    .last()
                    .is_some_and(|last| word.may_continue_phrase_of(last)) =>
            {
                phrase.push(word)
            }
            _ => phrases.push(vec![word]),
        }
    }
    phrases
}

#[derive(Clone, Copy)]
enum Comparison {
    LettersAndDigits,
    AsWritten,
}

impl Comparison {
    fn for_target(needle: &str) -> Comparison {
        if Comparison::LettersAndDigits.form(needle).is_empty() {
            Comparison::AsWritten
        } else {
            Comparison::LettersAndDigits
        }
    }

    fn form(self, text: &str) -> String {
        let characters: Vec<char> = text.chars().flat_map(char::to_lowercase).collect();
        match self {
            Comparison::LettersAndDigits => characters
                .iter()
                .enumerate()
                .filter(|(index, character)| {
                    character.is_alphanumeric() || separates_digits(&characters, *index)
                })
                .map(|(_, character)| *character)
                .collect(),
            Comparison::AsWritten => characters
                .iter()
                .filter(|character| !character.is_whitespace())
                .map(|character| match character {
                    '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}' | '\u{2032}' => '\'',
                    '\u{201c}' | '\u{201d}' | '\u{201e}' | '\u{2033}' => '"',
                    '\u{2013}' | '\u{2014}' | '\u{2212}' => '-',
                    other => *other,
                })
                .collect::<String>()
                .replace('\u{2026}', "..."),
        }
    }
}

fn separates_digits(characters: &[char], index: usize) -> bool {
    matches!(characters[index], '.' | ',' | ':')
        && index > 0
        && characters[index - 1].is_ascii_digit()
        && characters.get(index + 1).is_some_and(char::is_ascii_digit)
}

fn digits(text: &str) -> String {
    text.chars().filter(char::is_ascii_digit).collect()
}

struct Alignment {
    edits: usize,
    longest_run_of_edits: usize,
}

fn aligned(read: &[char], wanted: &[char]) -> Alignment {
    let columns = wanted.len() + 1;
    let mut cost = vec![0usize; (read.len() + 1) * columns];
    for row in 0..=read.len() {
        for column in 0..=wanted.len() {
            cost[row * columns + column] = match (row, column) {
                (0, _) => column,
                (_, 0) => row,
                _ => {
                    let substitution = cost[(row - 1) * columns + column - 1]
                        + usize::from(read[row - 1] != wanted[column - 1]);
                    substitution
                        .min(cost[(row - 1) * columns + column] + 1)
                        .min(cost[row * columns + column - 1] + 1)
                }
            };
        }
    }
    let (mut row, mut column) = (read.len(), wanted.len());
    let (mut run, mut longest_run_of_edits) = (0, 0);
    while row > 0 || column > 0 {
        let here = cost[row * columns + column];
        let unchanged = row > 0
            && column > 0
            && read[row - 1] == wanted[column - 1]
            && here == cost[(row - 1) * columns + column - 1];
        if unchanged {
            run = 0;
            row -= 1;
            column -= 1;
            continue;
        }
        run += 1;
        longest_run_of_edits = longest_run_of_edits.max(run);
        if row > 0 && column > 0 && here == cost[(row - 1) * columns + column - 1] + 1 {
            row -= 1;
            column -= 1;
        } else if row > 0 && here == cost[(row - 1) * columns + column] + 1 {
            row -= 1;
        } else {
            column -= 1;
        }
    }
    Alignment {
        edits: cost[read.len() * columns + wanted.len()],
        longest_run_of_edits,
    }
}

fn similarity(read: &str, wanted: &str) -> f32 {
    let read: Vec<char> = read.chars().collect();
    let wanted: Vec<char> = wanted.chars().collect();
    let longest = read.len().max(wanted.len());
    if longest == 0 {
        return 0.0;
    }
    1.0 - aligned(&read, &wanted).edits as f32 / longest as f32
}

fn reads_as_a_slight_misreading_of(read: &str, wanted: &str) -> Option<f32> {
    if wanted.chars().count() < SIMILAR_TARGET_CHARACTERS || digits(read) != digits(wanted) {
        return None;
    }
    let read_characters: Vec<char> = read.chars().collect();
    let wanted_characters: Vec<char> = wanted.chars().collect();
    let alignment = aligned(&read_characters, &wanted_characters);
    let longest = read_characters.len().max(wanted_characters.len());
    let alike = 1.0 - alignment.edits as f32 / longest as f32;
    (alike >= SIMILARITY_NEEDED
        && alignment.longest_run_of_edits <= LONGEST_RUN_OF_MISREAD_CHARACTERS)
        .then_some(alike)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Fit {
    WholePhrase,
    Words,
    StartOfWord,
    Similar,
}

struct SpanAt {
    phrase: usize,
    first: usize,
    last: usize,
    read: String,
    whole_phrase: bool,
}

impl SpanAt {
    fn overlaps(&self, other: &SpanAt) -> bool {
        self.phrase == other.phrase && self.first <= other.last && other.first <= self.last
    }

    fn fit_for(&self, wanted: &str) -> Option<(Fit, f32)> {
        if self.read == wanted {
            let fit = if self.whole_phrase {
                Fit::WholePhrase
            } else {
                Fit::Words
            };
            return Some((fit, 1.0));
        }
        let covers_most_of_its_word = self.first == self.last
            && self.read.starts_with(wanted)
            && wanted.chars().count() * 10 >= self.read.chars().count() * MOST_OF_A_WORD_IN_TENTHS;
        if covers_most_of_its_word {
            return Some((Fit::StartOfWord, similarity(&self.read, wanted)));
        }
        reads_as_a_slight_misreading_of(&self.read, wanted).map(|alike| (Fit::Similar, alike))
    }

    fn found_in(&self, phrases: &[Vec<RecognisedWord>], similarity: f32) -> TextMatch {
        let covered = &phrases[self.phrase][self.first..=self.last];
        let left = covered
            .iter()
            .map(|word| word.left)
            .fold(f32::MAX, f32::min);
        let top = covered.iter().map(|word| word.top).fold(f32::MAX, f32::min);
        let right = covered
            .iter()
            .map(|word| word.right())
            .fold(f32::MIN, f32::max);
        let bottom = covered
            .iter()
            .map(|word| word.bottom())
            .fold(f32::MIN, f32::max);
        let pixel = |value: f32| value.max(0.0).round() as u32;
        TextMatch {
            text: covered
                .iter()
                .map(|word| word.text.as_str())
                .collect::<Vec<_>>()
                .join(" "),
            confidence: covered.iter().map(|word| word.confidence).sum::<f32>()
                / covered.len() as f32,
            left: pixel(left),
            top: pixel(top),
            width: pixel(right - left),
            height: pixel(bottom - top),
            center_x: pixel((left + right) / 2.0),
            center_y: pixel((top + bottom) / 2.0),
            similarity,
        }
    }
}

fn characters_before_each_mark(needle: &str, comparison: Comparison) -> Vec<usize> {
    let words: Vec<&str> = needle.split_whitespace().collect();
    (1..words.len().saturating_sub(1))
        .filter(|&index| !words[index].chars().any(char::is_alphanumeric))
        .map(|index| comparison.form(&words[..index].join(" ")).chars().count())
        .collect()
}

fn spans_of(
    phrases: &[Vec<RecognisedWord>],
    comparison: Comparison,
    longest_span: usize,
    characters_before_marks: &[usize],
) -> Vec<SpanAt> {
    let a_mark_may_follow = |read: &[String]| {
        let characters_read = read.concat().chars().count();
        characters_before_marks
            .iter()
            .any(|before| before.abs_diff(characters_read) <= LONGEST_RUN_OF_MISREAD_CHARACTERS)
    };
    let mut spans = Vec::new();
    for (phrase, words) in phrases.iter().enumerate() {
        let pieces: Vec<String> = words
            .iter()
            .map(|word| comparison.form(&word.text))
            .collect();
        let starts_after_a_wide_gap =
            |index: usize| words[index].continues_only_past_an_unread_mark(&words[index - 1]);
        for first in 0..words.len() {
            for last in first..words.len().min(first + longest_span) {
                if last > first
                    && starts_after_a_wide_gap(last)
                    && !a_mark_may_follow(&pieces[first..last])
                {
                    break;
                }
                if pieces[first].is_empty() || pieces[last].is_empty() {
                    continue;
                }
                spans.push(SpanAt {
                    phrase,
                    first,
                    last,
                    read: pieces[first..=last].concat(),
                    whole_phrase: (first == 0 || starts_after_a_wide_gap(first))
                        && (last + 1 == words.len() || starts_after_a_wide_gap(last + 1)),
                });
            }
        }
    }
    spans
}

fn best_without_overlaps<Rank: Ord>(
    mut ranked: Vec<(Rank, f32, SpanAt)>,
) -> Vec<(Rank, f32, SpanAt)> {
    ranked.sort_by(|(rank, alike, span), (other_rank, other_alike, other)| {
        rank.cmp(other_rank)
            .then(other_alike.total_cmp(alike))
            .then((span.last - span.first).cmp(&(other.last - other.first)))
            .then((span.phrase, span.first).cmp(&(other.phrase, other.first)))
    });
    let mut kept: Vec<(Rank, f32, SpanAt)> = Vec::new();
    for candidate in ranked {
        if !kept
            .iter()
            .any(|(_, _, accepted)| accepted.overlaps(&candidate.2))
        {
            kept.push(candidate);
        }
    }
    kept
}

pub struct Search {
    pub matches: Vec<TextMatch>,
    pub equally_good_count: usize,
    pub closest: Vec<TextMatch>,
}

pub fn search_tsv(tsv: &str, needle: &str, upscaled_by: f32) -> Search {
    let comparison = Comparison::for_target(needle);
    let wanted = comparison.form(needle);
    if wanted.is_empty() {
        return Search {
            matches: Vec::new(),
            equally_good_count: 0,
            closest: Vec::new(),
        };
    }
    let phrases = phrases_in_reading_order(recognised_words(tsv, upscaled_by));
    let longest_span = needle.split_whitespace().count().max(1) + SPAN_WORDS_BEYOND_TARGET;
    let spans = spans_of(
        &phrases,
        comparison,
        longest_span,
        &characters_before_each_mark(needle, comparison),
    );
    let (fitting, unfit): (Vec<_>, Vec<_>) = spans
        .into_iter()
        .map(|span| (span.fit_for(&wanted), span))
        .partition(|(fit, _)| fit.is_some());
    if fitting.is_empty() {
        let closest = unfit
            .into_iter()
            .map(|(_, span)| ((), similarity(&span.read, &wanted), span))
            .collect();
        return Search {
            matches: Vec::new(),
            equally_good_count: 0,
            closest: best_without_overlaps(closest)
                .into_iter()
                .take(CLOSEST_SHOWN)
                .map(|(_, alike, span)| span.found_in(&phrases, alike))
                .collect(),
        };
    }
    let ranked = fitting
        .into_iter()
        .filter_map(|(fit, span)| fit.map(|(fit, alike)| (fit, alike, span)))
        .collect();
    let mut kept = best_without_overlaps(ranked);
    kept.sort_by(|(fit, _, span), (other_fit, _, other)| {
        fit.cmp(other_fit)
            .then((span.phrase, span.first).cmp(&(other.phrase, other.first)))
    });
    let equally_good_count = kept
        .iter()
        .take_while(|(fit, ..)| *fit == kept[0].0)
        .count();
    Search {
        equally_good_count,
        matches: kept
            .into_iter()
            .map(|(_, alike, span)| span.found_in(&phrases, alike))
            .collect(),
        closest: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::search_tsv;

    fn matches_in_tsv(tsv: &str, needle: &str) -> Vec<super::TextMatch> {
        search_tsv(tsv, needle, 1.0).matches
    }

    fn assert_near(actual: (u32, u32), expected: (u32, u32)) {
        let close = |a: u32, b: u32| a.abs_diff(b) <= 8;
        assert!(
            close(actual.0, expected.0) && close(actual.1, expected.1),
            "expected near {expected:?}, got {actual:?}"
        );
    }

    fn tsv(rows: &[String]) -> String {
        let header = "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext";
        std::iter::once(header.to_owned())
            .chain(rows.iter().cloned())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn tsv_row(
        left: u32,
        top: u32,
        width: u32,
        height: u32,
        confidence: i32,
        word: &str,
    ) -> String {
        format!("5\t1\t1\t1\t1\t1\t{left}\t{top}\t{width}\t{height}\t{confidence}\t{word}")
    }

    #[test]
    fn matches_come_from_each_occurrence_in_reading_order() {
        let rows = tsv(&[
            tsv_row(10, 10, 40, 12, 90, "Save"),
            tsv_row(10, 100, 40, 12, 90, "Save"),
        ]);

        let found = matches_in_tsv(&rows, "save");

        assert_eq!(found.len(), 2);
        assert_eq!((found[0].center_x, found[0].center_y), (30, 16));
        assert_eq!((found[1].center_x, found[1].center_y), (30, 106));
    }

    #[test]
    fn adjacent_words_on_one_baseline_form_a_phrase_but_distant_ones_do_not() {
        let rows = tsv(&[
            tsv_row(10, 50, 40, 12, 80, "Open"),
            tsv_row(54, 50, 30, 12, 90, "File"),
            tsv_row(400, 50, 40, 12, 90, "Close"),
        ]);

        assert_eq!(matches_in_tsv(&rows, "open file").len(), 1);
        assert!(matches_in_tsv(&rows, "file close").is_empty());
    }

    #[test]
    fn a_phrase_match_reports_the_average_confidence_of_its_words() {
        let rows = tsv(&[
            tsv_row(10, 50, 40, 12, 80, "Open"),
            tsv_row(54, 50, 30, 12, 90, "File"),
        ]);

        let found = matches_in_tsv(&rows, "Open File");

        assert!((found[0].confidence - 85.0).abs() < 0.01);
    }

    #[test]
    fn unrecognised_rows_and_negative_confidence_are_ignored() {
        let rows = tsv(&[
            "4\t1\t1\t1\t1\t0\t10\t10\t100\t12\t-1\t".to_owned(),
            tsv_row(10, 10, 40, 12, -1, "Save"),
            "short\trow".to_owned(),
            tsv_row(10, 40, 40, 12, 95, ""),
        ]);

        assert!(matches_in_tsv(&rows, "save").is_empty());
    }

    #[test]
    fn a_dense_page_with_slightly_uneven_baselines_is_read_without_panicking() {
        let mut tsv = String::from("header\n");
        for index in 0..400u32 {
            let top = index / 2 + (index % 7);
            let left = (index * 37) % 1800;
            tsv.push_str(&tsv_row(left, top, 30, 10, 90, &format!("w{index}")));
            tsv.push('\n');
        }
        tsv.push_str(&tsv_row(900, 600, 40, 10, 95, "History"));
        tsv.push('\n');

        let found = matches_in_tsv(&tsv, "history");

        assert_eq!(found.len(), 1);
        assert_near((found[0].center_x, found[0].center_y), (920, 605));
    }

    #[test]
    fn words_on_one_line_are_read_left_to_right_despite_uneven_baselines() {
        let tsv = [
            "header".to_owned(),
            tsv_row(200, 102, 40, 12, 90, "File"),
            tsv_row(100, 100, 40, 12, 90, "Open"),
            tsv_row(150, 104, 40, 12, 90, "the"),
        ]
        .join("\n");

        assert_eq!(matches_in_tsv(&tsv, "open the file").len(), 1);
    }
    fn found_texts(tsv: &str, needle: &str) -> Vec<String> {
        search_tsv(tsv, needle, 1.0)
            .matches
            .into_iter()
            .map(|found| found.text)
            .collect()
    }

    #[test]
    fn quotes_apostrophes_and_a_missing_space_do_not_stop_a_match() {
        let merged = tsv(&[tsv_row(10, 10, 90, 14, 90, "Don'tSave")]);
        let curly = tsv(&[
            tsv_row(10, 10, 40, 14, 90, "Don\u{2019}t"),
            tsv_row(54, 10, 36, 14, 90, "Save"),
        ]);

        assert_eq!(found_texts(&merged, "Don't Save"), ["Don'tSave"]);
        assert_eq!(found_texts(&curly, "Don't Save"), ["Don\u{2019}t Save"]);
        assert_eq!(
            found_texts(&curly, "DON\u{2019}T SAVE"),
            ["Don\u{2019}t Save"]
        );
    }

    #[test]
    fn an_ellipsis_matches_however_many_dots_were_read() {
        let rows = tsv(&[
            tsv_row(10, 10, 60, 14, 90, "Launch"),
            tsv_row(74, 10, 70, 14, 88, "options.."),
        ]);

        assert_eq!(
            found_texts(&rows, "Launch options\u{2026}"),
            ["Launch options.."]
        );
        assert_eq!(
            found_texts(&rows, "Launch options..."),
            ["Launch options.."]
        );
    }

    #[test]
    fn a_long_file_name_matches_when_its_words_were_split_or_glued_differently() {
        let rows = tsv(&[
            tsv_row(10, 10, 80, 14, 90, "Quarterly"),
            tsv_row(94, 10, 90, 14, 85, "Reportv2.3"),
            tsv_row(188, 10, 8, 14, 70, "-"),
            tsv_row(200, 10, 40, 14, 80, "final."),
            tsv_row(244, 10, 90, 14, 85, "backup.docx"),
        ]);

        let found = search_tsv(
            &rows,
            "Quarterly Report v2.3 \u{2013} final.backup.docx",
            1.0,
        );

        assert_eq!(found.matches.len(), 1);
        let file_name = &found.matches[0];
        assert_eq!(file_name.text, "Quarterly Reportv2.3 - final. backup.docx");
        assert_eq!(
            (
                file_name.left,
                file_name.top,
                file_name.width,
                file_name.height
            ),
            (10, 10, 324, 14)
        );
    }

    #[test]
    fn a_file_name_with_a_dash_matches_whether_the_dash_sits_low_or_was_not_read() {
        let before_the_dash = [
            tsv_row(41, 44, 38, 11, 95, "Nafees"),
            tsv_row(84, 44, 40, 11, 95, "Ashker"),
            tsv_row(129, 44, 29, 11, 95, "Sakir"),
        ];
        let after_the_dash = [
            tsv_row(172, 44, 52, 11, 95, "Software"),
            tsv_row(230, 44, 50, 14, 95, "Engineer"),
            tsv_row(285, 44, 45, 11, 95, "CV.docx}"),
        ];
        let low_dash = tsv_row(163, 50, 4, 2, 90, "-");
        let with_the_dash = [&before_the_dash[..], &[low_dash], &after_the_dash[..]].concat();
        let without_the_dash = [&before_the_dash[..], &after_the_dash[..]].concat();

        for rows in [with_the_dash, without_the_dash] {
            for wanted in [
                "Nafees Ashker Sakir - Software Engineer CV.docx",
                "Nafees Ashker Sakir - Software Enginexr CV.docx",
            ] {
                let found = matches_in_tsv(&tsv(&rows), wanted);
                assert_eq!(found.len(), 1, "{wanted}");
                assert_eq!((found[0].left, found[0].width), (41, 289), "{wanted}");
            }
        }
    }

    #[test]
    fn buttons_a_little_over_a_word_gap_apart_stay_separate() {
        let rows = tsv(&[
            tsv_row(10, 10, 36, 11, 90, "Don't"),
            tsv_row(50, 10, 26, 11, 90, "Save"),
            tsv_row(90, 10, 26, 11, 90, "Save"),
            tsv_row(130, 10, 40, 11, 90, "Settings"),
        ]);

        let save = matches_in_tsv(&rows, "Save");

        assert_eq!((save[0].left, save[1].left), (90, 50));
        assert_eq!(matches_in_tsv(&rows, "Don't Save").len(), 1);
        assert!(matches_in_tsv(&rows, "Save Settings").is_empty());
        assert!(matches_in_tsv(&rows, "Don't - Save Settings").is_empty());
    }

    #[test]
    fn a_mark_below_a_line_does_not_join_it() {
        let rows = tsv(&[
            tsv_row(10, 10, 40, 12, 90, "Save"),
            tsv_row(55, 30, 6, 2, 90, "-"),
            tsv_row(63, 10, 40, 12, 90, "Cancel"),
        ]);

        let found = matches_in_tsv(&rows, "Save");

        assert_eq!(found[0].text, "Save");
        assert!(matches_in_tsv(&rows, "Save Cancel").len() == 1);
    }

    #[test]
    fn a_long_target_matches_a_slightly_misread_phrase_but_a_short_one_must_be_exact() {
        let rows = tsv(&[
            tsv_row(10, 10, 80, 14, 70, "Single-cick"),
            tsv_row(94, 10, 16, 14, 90, "to"),
            tsv_row(114, 10, 36, 14, 90, "open"),
            tsv_row(154, 10, 40, 14, 90, "items"),
            tsv_row(10, 60, 40, 14, 90, "Sove"),
        ]);

        let long = search_tsv(&rows, "Single-click to open items", 1.0);

        assert_eq!(long.matches.len(), 1);
        assert!(long.matches[0].similarity > 0.9 && long.matches[0].similarity < 1.0);
        assert!(search_tsv(&rows, "Save", 1.0).matches.is_empty());
    }

    #[test]
    fn a_whole_label_ranks_before_the_same_word_inside_a_longer_one() {
        let rows = tsv(&[
            tsv_row(10, 10, 90, 14, 90, "Don'tSave"),
            tsv_row(300, 10, 40, 14, 90, "Cancel"),
            tsv_row(500, 10, 36, 14, 90, "Save"),
        ]);

        let found = search_tsv(&rows, "Save", 1.0).matches;

        assert_eq!(found[0].text, "Save");
        assert_eq!((found[0].center_x, found[0].center_y), (518, 17));
    }

    #[test]
    fn only_matches_that_fit_as_well_as_the_best_count_as_equally_good() {
        let one_button = tsv(&[
            tsv_row(10, 10, 40, 14, 90, "Don't"),
            tsv_row(54, 10, 36, 14, 90, "Save"),
            tsv_row(500, 10, 36, 14, 90, "Save"),
        ]);
        let first_word_unread = tsv(&[
            tsv_row(54, 10, 36, 14, 90, "Save"),
            tsv_row(500, 10, 36, 14, 90, "Save"),
        ]);

        assert_eq!(search_tsv(&one_button, "Save", 1.0).equally_good_count, 1);
        assert_eq!(
            search_tsv(&first_word_unread, "Save", 1.0).equally_good_count,
            2
        );
        assert_eq!(search_tsv(&one_button, "Quit", 1.0).equally_good_count, 0);
    }

    #[test]
    fn a_miss_returns_up_to_five_closest_candidates_with_their_boxes_best_first() {
        let labels = [
            "Keyboard shortcuts",
            "Restore defaults",
            "Settings",
            "Show hidden files",
            "Sort folders",
            "Open Recent",
            "Help",
        ];
        let rows: Vec<String> = labels
            .iter()
            .enumerate()
            .flat_map(|(row, label)| {
                let mut left = 10;
                label
                    .split(' ')
                    .map(|word| {
                        let width = 8 * word.len() as u32;
                        let cell = tsv_row(left, 10 + row as u32 * 40, width, 14, 90, word);
                        left += width + 6;
                        cell
                    })
                    .collect::<Vec<_>>()
            })
            .collect();

        let found = search_tsv(&tsv(&rows), "Export settings", 1.0);

        assert!(found.matches.is_empty());
        assert_eq!(found.closest.len(), 5);
        assert_eq!(found.closest[0].text, "Settings");
        assert_eq!((found.closest[0].left, found.closest[0].top), (10, 90));
        assert!(
            found
                .closest
                .windows(2)
                .all(|pair| pair[0].similarity >= pair[1].similarity)
        );
    }

    #[test]
    fn boxes_read_from_an_upscaled_image_are_given_in_the_captures_own_pixels() {
        let rows = tsv(&[tsv_row(200, 100, 80, 28, 90, "Save")]);

        let found = search_tsv(&rows, "save", 2.0).matches;

        assert_eq!(
            (found[0].left, found[0].top, found[0].width, found[0].height),
            (100, 50, 40, 14)
        );
        assert_eq!((found[0].center_x, found[0].center_y), (120, 57));
    }

    fn one_label(label: &str) -> String {
        tsv(&[tsv_row(10, 10, 8 * label.len() as u32, 14, 90, label)])
    }

    fn phrase(words: &[&str]) -> String {
        let mut left = 10;
        let rows: Vec<String> = words
            .iter()
            .map(|word| {
                let width = 8 * word.len() as u32;
                let cell = tsv_row(left, 10, width, 14, 90, word);
                left += width + 6;
                cell
            })
            .collect();
        tsv(&rows)
    }

    #[test]
    fn a_short_target_matches_inside_a_word_only_as_most_of_its_beginning() {
        assert_eq!(found_texts(&one_label("Settings"), "SETTING"), ["Settings"]);
        for (word, target) in [
            ("Bookmarks", "OK"),
            ("Unsaved", "Save"),
            ("Address", "Add"),
            ("None", "No"),
        ] {
            assert!(
                found_texts(&one_label(word), target).is_empty(),
                "{target} in {word}"
            );
        }
    }

    #[test]
    fn separators_between_digits_count_and_a_punctuation_target_is_compared_as_written() {
        assert!(found_texts(&one_label("15"), "1.5").is_empty());
        assert_eq!(found_texts(&one_label("v2.3"), "v2.3"), ["v2.3"]);
        assert_eq!(found_texts(&one_label("+"), "+"), ["+"]);
        assert!(found_texts(&one_label("C++"), "+").is_empty());
    }

    #[test]
    fn a_similar_match_never_takes_a_sibling_option_or_a_different_number() {
        for (read, target) in [
            (vec!["Disable", "notifications"], "Enable notifications"),
            (vec!["Deselect", "all"], "Select all"),
            (vec!["report-2024.pdf"], "report-2023.pdf"),
        ] {
            assert!(
                search_tsv(&phrase(&read), target, 1.0).matches.is_empty(),
                "{target} matched {read:?}"
            );
        }
        assert_eq!(
            search_tsv(
                &phrase(&["Quarterly", "Repart", "final.docx"]),
                "Quarterly Report final.docx",
                1.0
            )
            .matches
            .len(),
            1
        );
    }
}
