//! Encoder for Brother's XL2HB raster language.
//!
//! The format and the edit-selection strategy are taken from brlaser (src/line.cc, src/block.h,
//! src/job.cc), Copyright 2013 Peter De Wachter, GPL-2.0-or-later. Rewritten here in Rust with
//! word-wise comparison, no per-line allocation, and compressed band starts.

use bp_types::{PaperSize, PrintQuality};
use std::io::Write;

/// The printer decodes each band on its own; the first line of a band never refers to the
/// line before it, so bands can be produced independently.
pub const LINES_PER_BAND: usize = 64;
const MAX_BLOCK_BYTES: usize = 16350;
const MAX_EDITS: usize = 254;
const BLANK_LINE: u8 = 0xFF;

pub const PAGE_START: &[u8] = b"\x1b*b1030m";
pub const PAGE_END: &[u8] = b"1030M\x0c";

pub fn job_start(title: &str) -> Vec<u8> {
    let mut out = vec![0u8; 128];
    let _ = write!(out, "\x1b%-12345X@PJL\n@PJL JOB NAME=\"{}\"\n", clean(title));
    out
}

pub fn job_end(title: &str) -> Vec<u8> {
    format!("\x1b%-12345X@PJL\n@PJL EOJ NAME=\"{}\"\n\x1b%-12345X\n", clean(title)).into_bytes()
}

/// Settings for the pages that follow. `copies` repeats each page (uncollated).
pub fn page_setup(paper: PaperSize, quality: PrintQuality, copies: u16) -> Vec<u8> {
    let paper = match paper {
        PaperSize::A4 => "A4",
        PaperSize::A5 => "A5",
        PaperSize::A6 => "A6",
        PaperSize::B5 => "B5",
        PaperSize::Letter => "LETTER",
        PaperSize::Legal => "LEGAL",
    };
    let hq1200 = if quality == PrintQuality::Fine { "TRUE" } else { "FALSE" };
    let economy = if quality == PrintQuality::Draft { "ON" } else { "OFF" };
    format!(
        "\x1b%-12345X@PJL\n\
         @PJL SET RAS1200MODE = {hq1200}\n\
         @PJL SET RESOLUTION = 600\n\
         @PJL SET ECONOMODE = {economy}\n\
         @PJL SET SOURCETRAY = AUTO\n\
         @PJL SET MEDIATYPE = PLAIN\n\
         @PJL SET PAPER = {paper}\n\
         @PJL SET PAGEPROTECT = AUTO\n\
         @PJL SET ORIENTATION = PORTRAIT\n\
         @PJL ENTER LANGUAGE = PCL\n\
         \x1bE\x1b&l{}X",
        copies.max(1)
    )
    .into_bytes()
}

fn clean(title: &str) -> String {
    let ok = |c: char| (' '..='~').contains(&c) && c != '"' && c != '\\';
    let name: String = title.chars().map(|c| if ok(c) { c } else { ' ' }).take(79).collect();
    let name = name.trim();
    if name.is_empty() {
        "SwiftPrint".into()
    } else {
        name.into()
    }
}

/// Append one band (up to `LINES_PER_BAND` lines of `stride` bytes, 1 = black, MSB first).
pub fn encode_band(bits: &[u8], stride: usize, out: &mut Vec<u8>, scratch: &mut Vec<u8>) {
    debug_assert!(stride > 0 && bits.len().is_multiple_of(stride) && bits.len() / stride <= LINES_PER_BAND);
    let mut block = Vec::with_capacity(MAX_BLOCK_BYTES);
    let mut count = 0u8;
    let mut reference: Option<&[u8]> = None;
    for line in bits.chunks_exact(stride) {
        scratch.clear();
        encode_line(line, reference, scratch);
        if block.len() + scratch.len() >= MAX_BLOCK_BYTES {
            flush(&mut block, &mut count, out);
            scratch.clear();
            encode_line(line, None, scratch);
        }
        block.extend_from_slice(scratch);
        count += 1;
        reference = Some(line);
    }
    flush(&mut block, &mut count, out);
}

fn flush(block: &mut Vec<u8>, count: &mut u8, out: &mut Vec<u8>) {
    if *count > 0 {
        let _ = write!(out, "{}w", block.len() + 2);
        out.extend_from_slice(&[0, *count]);
        out.extend_from_slice(block);
        block.clear();
        *count = 0;
    }
}

/// With a reference only the differences are written. Without one, edits cover every byte with
/// no gaps, so the result does not depend on what the decoder holds from earlier.
fn encode_line(line: &[u8], reference: Option<&[u8]>, out: &mut Vec<u8>) {
    if line.iter().all(|b| *b == 0) {
        out.push(BLANK_LINE);
        return;
    }
    let count_at = out.len();
    out.push(0);
    let end = match reference {
        Some(r) => line.len() - common_suffix(line, r),
        None => line.len(),
    };
    let (mut at, mut edits) = (0, 0);
    while at < end {
        let gap = reference.map_or(0, |r| common_prefix(&line[at..end], &r[at..end]));
        at += gap;
        if at == end {
            break;
        }
        edits += 1;
        if edits == MAX_EDITS {
            write_substitute(gap, &line[at..end], out);
            break;
        }
        let rest = &line[at..end];
        let n = substitute_length(rest, reference.map(|r| &r[at..end]));
        if n > 0 {
            write_substitute(gap, &rest[..n], out);
            at += n;
        } else {
            let n = run_length(rest);
            write_repeat(gap, n, rest[0], out);
            at += n;
        }
    }
    out[count_at] = edits as u8;
}

fn word(b: &[u8]) -> u64 {
    u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
}

fn common_prefix(a: &[u8], b: &[u8]) -> usize {
    let mut n = 0;
    for (x, y) in a.chunks_exact(8).zip(b.chunks_exact(8)) {
        let diff = word(x) ^ word(y);
        if diff != 0 {
            return n + diff.trailing_zeros() as usize / 8;
        }
        n += 8;
    }
    n + a[n..].iter().zip(&b[n..]).take_while(|(x, y)| x == y).count()
}

fn common_suffix(a: &[u8], b: &[u8]) -> usize {
    a.iter().rev().zip(b.iter().rev()).take_while(|(x, y)| x == y).count()
}

fn run_length(s: &[u8]) -> usize {
    let first = u64::from(s[0]) * 0x0101_0101_0101_0101;
    let mut n = 0;
    for x in s.chunks_exact(8) {
        let diff = word(x) ^ first;
        if diff != 0 {
            return n + diff.trailing_zeros() as usize / 8;
        }
        n += 8;
    }
    n + s[n..].iter().take_while(|b| **b == s[0]).count()
}

/// Literal bytes up to where a skip (two bytes equal to the reference) or a run (three equal
/// bytes) becomes cheaper. 0 means that a run of at least two starts right here.
fn substitute_length(s: &[u8], reference: Option<&[u8]>) -> usize {
    let same = |i: usize| reference.is_some_and(|r| s[i] == r[i]);
    let mut prev = 0;
    for i in 0..s.len() - 1 {
        if same(i) && same(i + 1) {
            return i;
        }
        if s[i] == s[i + 1] && s[i] == s[prev] {
            return prev;
        }
        prev = i;
    }
    s.len()
}

fn write_overflow(value: usize, max: usize, out: &mut Vec<u8>) {
    if let Some(mut rest) = value.checked_sub(max) {
        while rest >= 255 {
            out.push(255);
            rest -= 255;
        }
        out.push(rest as u8);
    }
}

fn write_substitute(gap: usize, bytes: &[u8], out: &mut Vec<u8>) {
    let count = bytes.len() - 1;
    out.push((gap.min(15) << 3 | count.min(7)) as u8);
    write_overflow(gap, 15, out);
    write_overflow(count, 7, out);
    out.extend_from_slice(bytes);
}

fn write_repeat(gap: usize, count: usize, value: u8, out: &mut Vec<u8>) {
    debug_assert!(count >= 2);
    let count = count - 2;
    out.push((0x80 | gap.min(3) << 5 | count.min(31)) as u8);
    write_overflow(gap, 3, out);
    write_overflow(count, 31, out);
    out.push(value);
}

#[cfg(test)]
pub mod decode {
    //! Reads a job back into bitmaps. Starts every block with a garbage reference line, so a
    //! block that secretly depends on the previous one shows up as a wrong pixel.
    pub struct Page {
        pub lines: Vec<Vec<u8>>,
    }

    pub fn pages(job: &[u8], stride: usize) -> Vec<Page> {
        let mut pages = Vec::new();
        let mut rest = job;
        while let Some(at) = find(rest, super::PAGE_START) {
            rest = &rest[at + super::PAGE_START.len()..];
            let mut lines = Vec::new();
            while !rest.starts_with(super::PAGE_END) {
                let w = rest.iter().position(|b| *b == b'w').expect("block length");
                let len: usize = std::str::from_utf8(&rest[..w]).unwrap().parse().unwrap();
                assert!(len <= 16352, "block of {len} bytes");
                let block = &rest[w + 1..w + 1 + len];
                rest = &rest[w + 1 + len..];
                let count = usize::from(block[0]) << 8 | usize::from(block[1]);
                assert!((1..=super::LINES_PER_BAND).contains(&count));
                block_lines(&block[2..], count, stride, &mut lines);
            }
            rest = &rest[super::PAGE_END.len()..];
            pages.push(Page { lines });
        }
        pages
    }

    fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
        hay.windows(needle.len()).position(|w| w == needle)
    }

    fn block_lines(mut b: &[u8], count: usize, stride: usize, lines: &mut Vec<Vec<u8>>) {
        let mut line = vec![0xA5u8; stride];
        let mut take = |n: usize| {
            let (head, tail) = b.split_at(n);
            b = tail;
            head.to_vec()
        };
        for _ in 0..count {
            let edits = take(1)[0];
            if edits == 0xFF {
                line.fill(0);
            } else {
                let mut at = 0;
                for _ in 0..edits {
                    let cmd = usize::from(take(1)[0]);
                    let mut more = |v: usize, max: usize| {
                        let mut v = v;
                        if v == max {
                            loop {
                                let x = usize::from(take(1)[0]);
                                v += x;
                                if x != 255 {
                                    break;
                                }
                            }
                        }
                        v
                    };
                    if cmd & 0x80 != 0 {
                        at += more(cmd >> 5 & 3, 3);
                        let n = more(cmd & 31, 31) + 2;
                        let v = take(1)[0];
                        line[at..at + n].fill(v);
                        at += n;
                    } else {
                        at += more(cmd >> 3 & 15, 15);
                        let n = more(cmd & 7, 7) + 1;
                        line[at..at + n].copy_from_slice(&take(n));
                        at += n;
                    }
                }
            }
            lines.push(line.clone());
        }
        assert!(b.is_empty(), "{} stray bytes in block", b.len());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// xorshift: enough randomness, no dependency, reproducible.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
    }

    fn encode_page(bits: &[u8], stride: usize) -> Vec<u8> {
        let mut out = PAGE_START.to_vec();
        let mut scratch = Vec::new();
        for band in bits.chunks(stride * LINES_PER_BAND) {
            encode_band(band, stride, &mut out, &mut scratch);
        }
        out.extend_from_slice(PAGE_END);
        out
    }

    fn round_trip(bits: &[u8], stride: usize) {
        let pages = decode::pages(&encode_page(bits, stride), stride);
        assert_eq!(pages.len(), 1);
        let got: Vec<u8> = pages[0].lines.concat();
        assert!(got == bits, "stride {stride}, {} lines", bits.len() / stride);
    }

    #[test]
    fn random_pages_survive() {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        for round in 0..400 {
            let stride = [1, 2, 3, 7, 8, 9, 63, 604, 1208][rng.below(9)];
            let height = 1 + rng.below(200);
            let mut bits = vec![0u8; stride * height];
            for y in 0..height {
                let (before, line) = bits.split_at_mut(y * stride);
                let line = &mut line[..stride];
                if y > 0 && rng.below(3) > 0 {
                    line.copy_from_slice(&before[(y - 1) * stride..]);
                }
                match round % 4 {
                    0 => line.iter_mut().for_each(|b| *b = rng.next() as u8),
                    1 => (0..rng.below(6)).for_each(|_| line[rng.below(stride)] = rng.next() as u8),
                    2 => {
                        let a = rng.below(stride);
                        let b = a + rng.below(stride - a + 1);
                        line[a..b].fill([0, 0xFF, 0x55][rng.below(3)]);
                    }
                    _ => line.iter_mut().enumerate().for_each(|(i, b)| *b = (i % 3 == 0) as u8 * 0xFF),
                }
            }
            round_trip(&bits, stride);
        }
    }

    #[test]
    fn length_overflow_boundaries() {
        // Runs, literals and gaps whose lengths land on and around the 3/7/15/31/255 limits.
        for n in [1, 2, 3, 4, 5, 6, 7, 8, 9, 15, 16, 17, 32, 33, 34, 35, 261, 262, 263, 270, 271, 287, 288, 289, 541, 542, 543] {
            let stride = 1208;
            let mut bits = vec![0u8; stride * 4];
            bits[..stride].iter_mut().enumerate().for_each(|(i, b)| *b = i as u8 | 1);
            let copy = bits[..stride].to_vec();
            bits[stride..2 * stride].copy_from_slice(&copy);
            bits[stride + n..stride + n + 3].copy_from_slice(&[0; 3]); // gap of n
            bits[2 * stride..2 * stride + n].fill(0xEE); // run of n
            bits[3 * stride..3 * stride + n].iter_mut().enumerate().for_each(|(i, b)| *b = (i * 7) as u8 | 1); // literal of n
            round_trip(&bits, stride);
        }
    }

    #[test]
    fn more_than_254_edits_fall_back_to_one_literal() {
        let stride = 1208;
        let mut bits = vec![0u8; stride * 2];
        bits.iter_mut().step_by(4).for_each(|b| *b = 0x81);
        bits[stride..].iter_mut().skip(1).step_by(4).for_each(|b| *b = 0x18);
        round_trip(&bits, stride);
    }

    #[test]
    fn band_starts_are_compressed() {
        let stride = 604;
        let mut line = vec![0u8; stride];
        line[300] = 1;
        let mut out = Vec::new();
        encode_band(&line, stride, &mut out, &mut Vec::new());
        assert!(out.len() < 20, "{} bytes", out.len());
    }

    #[test]
    fn title_cannot_break_out_of_pjl() {
        let start = String::from_utf8(job_start("evil\"\n@PJL SET X=1\x1b測試")[128..].to_vec()).unwrap();
        assert_eq!(start.matches("@PJL").count(), 3); // UEL line, JOB line, and inert text
        assert_eq!(start.lines().count(), 2);
        assert_eq!(start.matches('\x1b').count(), 1);
        assert!(String::from_utf8(job_end("報告")).unwrap().contains("NAME=\"SwiftPrint\""));
    }
}
