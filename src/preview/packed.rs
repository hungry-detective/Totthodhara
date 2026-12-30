//! What is inside a ZIP: its list of files, and the words of the Office and
//! OpenDocument files that are ZIPs too. Only read, never unpacked to disk.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

use resvg::usvg::roxmltree::{Document, Node};

use super::content::size_text;

pub const ZIPS: [&str; 6] = ["zip", "jar", "apk", "whl", "nupkg", "cbz"];
pub const PAPERS: [&str; 10] = ["docx", "docm", "dotx", "xlsx", "xlsm", "pptx", "pptm", "odt", "ods", "odp"];

/// The end of a ZIP that holds where its list is.
const TAIL: u64 = 66_000;
/// No list or part larger than this is read (a small file can unpack to an endless one).
const MOST_LIST: u32 = 8 << 20;
const MOST_PART: u64 = 24 << 20;
/// Enough for a look.
const MOST_NAMES: usize = 2000;
const MOST_CHARS: usize = 200_000;
const MOST_COLS: usize = 40;

struct Entry {
    name: String,
    packed: u32,
    size: u32,
    method: u16,
    at: u32,
}

fn le16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn le32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// The list at a ZIP's end.
fn entries<R: Read + Seek>(f: &mut R) -> Option<Vec<Entry>> {
    let len = f.seek(SeekFrom::End(0)).ok()?;
    let from = len.saturating_sub(TAIL);
    f.seek(SeekFrom::Start(from)).ok()?;
    let mut tail = Vec::new();
    f.take(TAIL).read_to_end(&mut tail).ok()?;
    let end = tail.windows(4).rposition(|w| w == b"PK\x05\x06")?;
    let (size, at) = (le32(&tail, end + 12)?, le32(&tail, end + 16)?);
    if size > MOST_LIST {
        return None;
    }
    f.seek(SeekFrom::Start(at as u64)).ok()?;
    let mut b = Vec::new();
    f.take(size as u64).read_to_end(&mut b).ok()?;
    let (mut out, mut i) = (Vec::new(), 0);
    while b.get(i..i + 4) == Some(b"PK\x01\x02") {
        let (n, extra, note) = (le16(&b, i + 28)? as usize, le16(&b, i + 30)? as usize, le16(&b, i + 32)? as usize);
        out.push(Entry {
            name: String::from_utf8_lossy(b.get(i + 46..i + 46 + n)?).into_owned(),
            method: le16(&b, i + 10)?,
            packed: le32(&b, i + 20)?,
            size: le32(&b, i + 24)?,
            at: le32(&b, i + 42)?,
        });
        i += 46 + n + extra + note;
    }
    Some(out)
}

/// One file of the ZIP, as text.
fn part<R: Read + Seek>(f: &mut R, all: &[Entry], name: &str) -> Option<String> {
    let e = all.iter().find(|e| e.name == name)?;
    f.seek(SeekFrom::Start(e.at as u64)).ok()?;
    let mut head = [0u8; 30];
    f.read_exact(&mut head).ok()?;
    f.seek(SeekFrom::Current(le16(&head, 26)? as i64 + le16(&head, 28)? as i64)).ok()?;
    let packed = f.take(e.packed as u64);
    let mut out = Vec::new();
    match e.method {
        0 => packed.take(MOST_PART).read_to_end(&mut out).ok()?,
        8 => flate2::read::DeflateDecoder::new(packed).take(MOST_PART).read_to_end(&mut out).ok()?,
        _ => return None,
    };
    String::from_utf8(out).ok()
}

/// The files in the ZIP at `path`, one to a line, and how many there are.
pub fn list(path: &str) -> Option<(String, usize)> {
    let all = entries(&mut File::open(path).ok()?)?;
    let files: Vec<&Entry> = all.iter().filter(|e| !e.name.ends_with('/')).collect();
    let lines: Vec<String> = files.iter().take(MOST_NAMES).map(|e| format!("{:>9}  {}", size_text(e.size as u64), e.name)).collect();
    Some((lines.join("\n"), files.len()))
}

/// The words of the document at `path`.
pub fn words(path: &str, kind: &str) -> Option<String> {
    read_words(&mut File::open(path).ok()?, kind)
}

fn read_words<R: Read + Seek>(f: &mut R, kind: &str) -> Option<String> {
    let all = entries(f)?;
    let text = match kind {
        "docx" | "docm" | "dotx" => paragraphs(&part(f, &all, "word/document.xml")?)?,
        "pptx" | "pptm" => {
            let slides = (1..).map(|n| format!("ppt/slides/slide{n}.xml")).take_while(|n| all.iter().any(|e| e.name == *n));
            let mut out = Vec::new();
            for (i, name) in slides.enumerate() {
                let words = part(f, &all, &name).and_then(|x| paragraphs(&x)).unwrap_or_default();
                out.push(format!("{}\n{}", i + 1, words.trim()));
            }
            out.join("\n\n")
        }
        "xlsx" | "xlsm" => {
            let shared = part(f, &all, "xl/sharedStrings.xml").unwrap_or_default();
            sheet(&part(f, &all, "xl/worksheets/sheet1.xml")?, &shared)?
        }
        _ => paragraphs(&part(f, &all, "content.xml")?)?,
    };
    let text: String = text.trim().chars().take(MOST_CHARS).collect();
    (!text.is_empty()).then_some(text)
}

/// Text of an XML document, a line for each paragraph.
fn paragraphs(xml: &str) -> Option<String> {
    let doc = Document::parse(xml).ok()?;
    let mut out = String::new();
    walk(doc.root_element(), &mut out);
    Some(out)
}

fn walk(n: Node, out: &mut String) {
    let open = n.tag_name().namespace().is_some_and(|s| s.contains("opendocument"));
    match n.tag_name().name() {
        // Word's and PowerPoint's runs of text.
        "t" => return out.push_str(n.text().unwrap_or_default()),
        "tab" if !n.ancestors().any(|a| a.tag_name().name() == "tabs") => out.push('\t'),
        "br" | "line-break" => out.push('\n'),
        "s" if open => out.push(' '),
        _ => {}
    }
    for c in n.children() {
        // OpenDocument keeps its words right in the paragraph.
        if c.is_text() && open && n.ancestors().any(|a| matches!(a.tag_name().name(), "p" | "h")) {
            out.push_str(c.text().unwrap_or_default());
        } else if c.is_element() {
            walk(c, out);
        }
    }
    match n.tag_name().name() {
        "p" | "h" => out.push('\n'),
        _ => {}
    }
}

/// The column of a cell called "AB12".
fn column(cell: &str) -> usize {
    cell.bytes().take_while(u8::is_ascii_alphabetic).fold(0, |n, c| n * 26 + (c.to_ascii_uppercase() - b'A') as usize + 1).saturating_sub(1)
}

/// A worksheet's cells, its columns lined up.
fn sheet(xml: &str, shared: &str) -> Option<String> {
    let words: Vec<String> = Document::parse(shared)
        .map(|d| {
            let texts = |n: Node| n.descendants().filter(|t| t.has_tag_name((n.tag_name().namespace().unwrap_or_default(), "t"))).filter_map(|t| t.text().map(str::to_string)).collect::<String>();
            d.root_element().children().filter(|n| n.tag_name().name() == "si").map(texts).collect()
        })
        .unwrap_or_default();
    let doc = Document::parse(xml).ok()?;
    let mut rows: Vec<Vec<String>> = Vec::new();
    for row in doc.descendants().filter(|n| n.tag_name().name() == "row").take(MOST_NAMES) {
        let mut line = Vec::new();
        for (i, c) in row.children().filter(|n| n.tag_name().name() == "c").enumerate() {
            let col = c.attribute("r").map_or(i, column);
            if col >= MOST_COLS {
                break;
            }
            let value = c.descendants().find(|n| matches!(n.tag_name().name(), "v" | "t")).and_then(|n| n.text()).unwrap_or_default();
            let text = if c.attribute("t") == Some("s") { value.parse::<usize>().ok().and_then(|k| words.get(k)).cloned().unwrap_or_default() } else { value.to_string() };
            line.resize(line.len().max(col + 1), String::new());
            line[col] = text.replace(['\n', '\r', '\t'], " ");
        }
        rows.push(line);
    }
    let cols = rows.iter().map(Vec::len).max()?;
    let wide: Vec<usize> = (0..cols).map(|c| rows.iter().filter_map(|r| r.get(c)).map(|t| t.chars().count()).max().unwrap_or(0).min(28)).collect();
    let line = |r: &Vec<String>| r.iter().zip(&wide).map(|(t, w)| format!("{:<w$}", t.chars().take(*w).collect::<String>(), w = *w)).collect::<Vec<_>>().join("  ").trim_end().to_string();
    Some(rows.iter().map(line).collect::<Vec<_>>().join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Write};

    /// A ZIP of these files, every second one packed.
    fn zip(files: &[(&str, &str)]) -> Cursor<Vec<u8>> {
        let (mut out, mut dir) = (Vec::new(), Vec::new());
        for (i, (name, text)) in files.iter().enumerate() {
            let method = (i % 2) as u16 * 8;
            let data = if method == 8 {
                let mut e = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
                e.write_all(text.as_bytes()).unwrap();
                e.finish().unwrap()
            } else {
                text.as_bytes().to_vec()
            };
            let at = out.len() as u32;
            let sizes = [0u32.to_le_bytes(), (data.len() as u32).to_le_bytes(), (text.len() as u32).to_le_bytes()].concat();
            let common = [&[20, 0, 0, 0][..], &method.to_le_bytes(), &[0; 4], &sizes, &(name.len() as u16).to_le_bytes(), &[0; 2]].concat();
            out.extend([b"PK\x03\x04", &common[..], name.as_bytes(), &data].concat());
            dir.extend([b"PK\x01\x02\x14\0", &common[..], &[0; 10], &at.to_le_bytes(), name.as_bytes()].concat());
        }
        let at = out.len() as u32;
        out.extend(&dir);
        let n = (files.len() as u16).to_le_bytes();
        out.extend([b"PK\x05\x06\0\0\0\0", &n[..], &n, &(dir.len() as u32).to_le_bytes(), &at.to_le_bytes(), &[0; 2]].concat());
        Cursor::new(out)
    }

    #[test]
    fn a_word_document_reads_as_its_paragraphs() {
        let xml = r#"<w:document xmlns:w="w"><w:body><w:p><w:pPr><w:tabs><w:tab/></w:tabs></w:pPr><w:r><w:t>One</w:t></w:r><w:r><w:t> two</w:t></w:r></w:p><w:p><w:r><w:t>Three</w:t></w:r></w:p></w:body></w:document>"#;
        assert_eq!(read_words(&mut zip(&[("a", ""), ("word/document.xml", xml)]), "docx").as_deref(), Some("One two\nThree"));
        assert_eq!(read_words(&mut zip(&[("a", "")]), "docx"), None);
    }

    #[test]
    fn slides_follow_each_other() {
        let s = |t: &str| format!(r#"<p:sld xmlns:p="p" xmlns:a="a"><a:p><a:r><a:t>{t}</a:t></a:r></a:p></p:sld>"#);
        let (one, two) = (s("Hello"), s("Bye"));
        assert_eq!(read_words(&mut zip(&[("ppt/slides/slide2.xml", &two), ("ppt/slides/slide1.xml", &one)]), "pptx").as_deref(), Some("1\nHello\n\n2\nBye"));
    }

    #[test]
    fn a_sheet_keeps_its_columns() {
        let shared = r#"<sst xmlns="x"><si><t>Name</t></si><si><r><t>Ann</t></r></si></sst>"#;
        let xml = r#"<worksheet xmlns="x"><sheetData><row><c r="A1" t="s"><v>0</v></c><c r="C1"><v>5</v></c></row><row><c r="A2" t="s"><v>1</v></c></row></sheetData></worksheet>"#;
        assert_eq!(sheet(xml, shared).as_deref(), Some("Name    5\nAnn"));
        assert_eq!((column("A1"), column("Z9"), column("AB12")), (0, 25, 27));
    }

    #[test]
    fn an_opendocument_text_reads_too() {
        let xml = r#"<o:c xmlns:o="urn:opendocument:office" xmlns:t="urn:opendocument:text"><t:h>Title</t:h><t:p>Some <t:span>bold</t:span> words</t:p></o:c>"#;
        assert_eq!(read_words(&mut zip(&[("content.xml", xml)]), "odt").as_deref(), Some("Title\nSome bold words"));
    }

    #[test]
    fn what_is_no_zip_has_no_list() {
        assert!(entries(&mut Cursor::new(b"hello".to_vec())).is_none());
        assert_eq!(entries(&mut zip(&[("a.txt", "x"), ("b/", "")])).unwrap().len(), 2);
    }
}
