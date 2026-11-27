//! A tiny PDF writer: A4 pages, Helvetica / Helvetica-Bold (built into every
//! PDF reader, so no fonts to embed), text, lines and filled rectangles.

use std::fmt::Write;

pub const A4_W: f64 = 595.28;
pub const A4_H: f64 = 841.89;

#[derive(Clone, Copy)]
pub struct Rgb(pub f64, pub f64, pub f64);

impl Rgb {
    pub const fn hex(h: u32) -> Rgb {
        Rgb(((h >> 16) & 255) as f64 / 255.0, ((h >> 8) & 255) as f64 / 255.0, (h & 255) as f64 / 255.0)
    }
}

pub const INK: Rgb = Rgb::hex(0x1c1c1e);
pub const INK2: Rgb = Rgb::hex(0x5f6168);
pub const INK3: Rgb = Rgb::hex(0x8e9097);
pub const RULE: Rgb = Rgb::hex(0xe4e4e7);
pub const ROW: Rgb = Rgb::hex(0xf4f4f6);
pub const OK: Rgb = Rgb::hex(0x2f8f46);
pub const WARN: Rgb = Rgb::hex(0xb97c00);
pub const BAD: Rgb = Rgb::hex(0xcf3a2b);
pub const GAP: Rgb = Rgb::hex(0xc4c5ca);
pub const ACCENT: Rgb = Rgb::hex(0x0a66d8);

/// One page; coordinates are top-left based (y grows downwards) for convenience.
#[derive(Default)]
pub struct Page {
    ops: String,
    links: Vec<(f64, f64, f64, f64, String)>,
}

impl Page {
    fn y(&self, y: f64) -> f64 {
        A4_H - y
    }

    pub fn text(&mut self, x: f64, y: f64, size: f64, bold: bool, color: Rgb, s: &str) {
        let font = if bold { "F2" } else { "F1" };
        let _ = writeln!(
            self.ops,
            "BT /{font} {size:.2} Tf {:.3} {:.3} {:.3} rg {x:.2} {:.2} Td ({}) Tj ET",
            color.0,
            color.1,
            color.2,
            self.y(y),
            escape(s)
        );
    }

    pub fn text_right(&mut self, x_right: f64, y: f64, size: f64, bold: bool, color: Rgb, s: &str) {
        let w = text_width(s, size, bold);
        self.text(x_right - w, y, size, bold, color, s);
    }

    pub fn text_center(&mut self, cx: f64, y: f64, size: f64, bold: bool, color: Rgb, s: &str) {
        let w = text_width(s, size, bold);
        self.text(cx - w / 2.0, y, size, bold, color, s);
    }

    /// Wrapped paragraph; returns the y below the last line.
    pub fn para(&mut self, x: f64, y: f64, width: f64, size: f64, bold: bool, color: Rgb, s: &str) -> f64 {
        let lh = size * 1.4;
        let mut yy = y;
        for line in wrap(s, width, size, bold) {
            self.text(x, yy, size, bold, color, &line);
            yy += lh;
        }
        yy
    }

    pub fn line(&mut self, x1: f64, y1: f64, x2: f64, y2: f64, w: f64, color: Rgb) {
        let _ = writeln!(
            self.ops,
            "{:.3} {:.3} {:.3} RG {w:.2} w [] 0 d {x1:.2} {:.2} m {x2:.2} {:.2} l S",
            color.0,
            color.1,
            color.2,
            self.y(y1),
            self.y(y2)
        );
    }

    pub fn dashed(&mut self, x1: f64, y1: f64, x2: f64, y2: f64, w: f64, color: Rgb) {
        let _ = writeln!(
            self.ops,
            "{:.3} {:.3} {:.3} RG {w:.2} w [4 3] 0 d {x1:.2} {:.2} m {x2:.2} {:.2} l S [] 0 d",
            color.0,
            color.1,
            color.2,
            self.y(y1),
            self.y(y2)
        );
    }

    pub fn rect(&mut self, x: f64, y: f64, w: f64, h: f64, color: Rgb) {
        let _ = writeln!(self.ops, "{:.3} {:.3} {:.3} rg {x:.2} {:.2} {w:.2} {h:.2} re f", color.0, color.1, color.2, self.y(y + h));
    }

    pub fn circle(&mut self, cx: f64, cy: f64, r: f64, color: Rgb) {
        // Four Bézier arcs.
        let k = 0.5523 * r;
        let y = self.y(cy);
        let _ = writeln!(
            self.ops,
            "{:.3} {:.3} {:.3} rg {:.2} {:.2} m {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c f",
            color.0, color.1, color.2,
            cx + r, y,
            cx + r, y + k, cx + k, y + r, cx, y + r,
            cx - k, y + r, cx - r, y + k, cx - r, y,
            cx - r, y - k, cx - k, y - r, cx, y - r,
            cx + k, y - r, cx + r, y - k, cx + r, y
        );
    }

    /// Clickable link over a box (top-left coordinates).
    pub fn link(&mut self, x: f64, y: f64, w: f64, h: f64, url: &str) {
        self.links.push((x, self.y(y + h), x + w, self.y(y), url.to_string()));
    }
}

pub struct Doc {
    pub pages: Vec<Page>,
    pub title: String,
}

impl Doc {
    pub fn new(title: &str) -> Doc {
        Doc { pages: vec![], title: title.into() }
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out: Vec<u8> = b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n".to_vec();
        let mut offsets: Vec<usize> = vec![];
        let mut objs: Vec<String> = vec![];
        // 1 catalog, 2 pages, 3 font, 4 bold font, 5 info, then per page: page, content, annots...
        let n = self.pages.len();
        let mut page_ids = vec![];
        let mut next = 6;
        let mut page_objs = vec![];
        for p in &self.pages {
            let page_id = next;
            let content_id = next + 1;
            next += 2;
            let mut annot_ids = vec![];
            let mut annots = vec![];
            for (x1, y1, x2, y2, url) in &p.links {
                annot_ids.push(next);
                annots.push(format!(
                    "<< /Type /Annot /Subtype /Link /Rect [{x1:.2} {y1:.2} {x2:.2} {y2:.2}] /Border [0 0 0] /A << /S /URI /URI ({}) >> >>",
                    escape(url)
                ));
                next += 1;
            }
            page_ids.push(page_id);
            page_objs.push((page_id, content_id, annot_ids, annots, p.ops.clone()));
        }
        objs.push("<< /Type /Catalog /Pages 2 0 R >>".into());
        objs.push(format!(
            "<< /Type /Pages /Kids [{}] /Count {n} >>",
            page_ids.iter().map(|i| format!("{i} 0 R")).collect::<Vec<_>>().join(" ")
        ));
        objs.push("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".into());
        objs.push("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>".into());
        objs.push(format!("<< /Title ({}) /Producer (Culprit) /Creator (Culprit) >>", escape(&self.title)));
        let mut rest: Vec<(usize, String)> = vec![];
        for (page_id, content_id, annot_ids, annots, ops) in page_objs {
            let annots_ref = if annot_ids.is_empty() {
                String::new()
            } else {
                format!(" /Annots [{}]", annot_ids.iter().map(|i| format!("{i} 0 R")).collect::<Vec<_>>().join(" "))
            };
            rest.push((
                page_id,
                format!(
                    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {A4_W} {A4_H}] /Resources << /Font << /F1 3 0 R /F2 4 0 R >> >> /Contents {content_id} 0 R{annots_ref} >>"
                ),
            ));
            rest.push((content_id, format!("<< /Length {} >>\nstream\n{}endstream", to_winansi(&ops).len(), ops)));
            for (id, a) in annot_ids.into_iter().zip(annots) {
                rest.push((id, a));
            }
        }
        rest.sort_by_key(|r| r.0);
        for o in rest {
            objs.push(o.1);
        }
        for (i, o) in objs.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
            out.extend_from_slice(&to_winansi(o));
            out.extend_from_slice(b"\nendobj\n");
        }
        let xref = out.len();
        out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
        for off in offsets {
            out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R /Info 5 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).as_bytes());
        out
    }
}

/// Escape for a PDF literal string. Characters are mapped to WinAnsi when written.
fn escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '(' => o.push_str("\\("),
            ')' => o.push_str("\\)"),
            '\\' => o.push_str("\\\\"),
            '\n' | '\r' => o.push(' '),
            c => o.push(c),
        }
    }
    o
}

fn to_winansi(s: &str) -> Vec<u8> {
    s.chars()
        .map(|c| match c {
            '\u{2019}' | '\u{2018}' => 0x92,
            '\u{201c}' => 0x93,
            '\u{201d}' => 0x94,
            '\u{2013}' => 0x96,
            '\u{2014}' => 0x97,
            '\u{2212}' => b'-',
            '\u{2026}' => 0x85,
            '\u{2022}' => 0x95,
            '\u{00a0}' => b' ',
            c if (c as u32) < 256 => c as u32 as u8,
            _ => b'?',
        })
        .collect()
}

/// Helvetica advance widths (1/1000 em) for ASCII 32..126.
const HELV: [u16; 95] = [
    278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556, 556, 556, 556, 556, 556, 556,
    556, 556, 278, 278, 584, 584, 584, 556, 1015, 667, 667, 722, 722, 667, 611, 778, 722, 278, 500, 667, 556, 833, 722, 778,
    667, 778, 722, 667, 611, 722, 667, 944, 667, 667, 611, 278, 278, 278, 469, 556, 333, 556, 556, 500, 556, 556, 278, 556,
    556, 222, 222, 500, 222, 833, 556, 556, 556, 556, 333, 500, 278, 556, 500, 722, 500, 500, 500, 334, 260, 334, 584,
];

pub fn text_width(s: &str, size: f64, bold: bool) -> f64 {
    let w: f64 = s
        .chars()
        .map(|c| {
            let i = c as u32;
            if (32..127).contains(&i) {
                HELV[(i - 32) as usize] as f64
            } else {
                556.0
            }
        })
        .sum();
    w / 1000.0 * size * if bold { 1.06 } else { 1.0 }
}

pub fn wrap(s: &str, width: f64, size: f64, bold: bool) -> Vec<String> {
    let mut lines = vec![];
    let mut cur = String::new();
    for word in s.split_whitespace() {
        let cand = if cur.is_empty() { word.to_string() } else { format!("{cur} {word}") };
        if text_width(&cand, size, bold) > width && !cur.is_empty() {
            lines.push(std::mem::take(&mut cur));
            cur = word.to_string();
        } else {
            cur = cand;
        }
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_a_valid_looking_pdf() {
        let mut d = Doc::new("Test");
        let mut p = Page::default();
        p.text(40.0, 40.0, 12.0, true, INK, "Hello (world) \u{2019}");
        p.rect(40.0, 60.0, 100.0, 10.0, BAD);
        p.link(40.0, 80.0, 100.0, 12.0, "https://example.org");
        d.pages.push(p);
        let b = d.to_bytes();
        let s = String::from_utf8_lossy(&b);
        assert!(s.starts_with("%PDF-1.4"));
        assert!(s.contains("/Count 1"));
        assert!(s.contains("\\(world\\)"));
        assert!(s.trim_end().ends_with("%%EOF"));
    }

    #[test]
    fn wraps() {
        let l = wrap("the quick brown fox jumps over the lazy dog", 80.0, 10.0, false);
        assert!(l.len() > 1);
        assert!(l.iter().all(|x| text_width(x, 10.0, false) <= 80.0 || !x.contains(' ')));
    }
}
