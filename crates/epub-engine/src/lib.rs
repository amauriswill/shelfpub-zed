//! Lightweight, on-demand EPUB parser and Markdown converter tuned for low-RAM hosts.

use quick_xml::events::Event;
use quick_xml::Reader;
use serde::Serialize;
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Read, Seek};
use std::path::Path;
use zip::ZipArchive;

#[derive(Debug, Clone, Serialize)]
pub struct EpubMetadata {
    pub title: String,
    pub creator: String,
    pub language: String,
    pub chapter_count: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct TocItem {
    pub title: String,
    pub href: String,
    pub chapter_index: usize,
    pub children: Vec<TocItem>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ChapterContent {
    pub index: usize,
    pub title: String,
    pub href: String,
    pub word_count: usize,
    pub est_minutes: usize,
    pub markdown: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchHit {
    pub chapter_index: usize,
    pub chapter_title: String,
    pub href: String,
    pub snippet: String,
}

/// On-demand EPUB archive handle. Keeps only metadata, spine, and TOC in memory;
/// chapter bytes are read from the ZIP archive only when requested.
pub struct EpubBook<R: Read + Seek> {
    pub metadata: EpubMetadata,
    pub spine: Vec<String>,
    pub toc: Vec<TocItem>,
    archive: ZipArchive<R>,
}

impl EpubBook<BufReader<File>> {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, String> {
        let path_ref = path.as_ref();
        let file = File::open(path_ref).map_err(|e| format!("Failed to open EPUB: {e}"))?;
        let fallback = path_ref
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Untitled EPUB");
        Self::from_reader(BufReader::new(file), fallback)
    }
}

impl<R: Read + Seek> EpubBook<R> {
    pub fn from_reader(reader: R, fallback_title: &str) -> Result<Self, String> {
        let mut archive = ZipArchive::new(reader).map_err(|e| format!("Invalid EPUB ZIP: {e}"))?;

        if let Ok(enc) = read_zip_string(&mut archive, "META-INF/encryption.xml") {
            let lower = enc.to_ascii_lowercase();
            if lower.contains("encrypteddata") && !lower.contains("font") {
                return Err("This EPUB appears to be DRM-encrypted and cannot be read.".into());
            }
        }

        let container_xml = read_zip_string(&mut archive, "META-INF/container.xml")
            .map_err(|_| "Invalid EPUB: missing META-INF/container.xml".to_string())?;
        let opf_path = parse_opf_path(&container_xml)
            .ok_or_else(|| "Invalid EPUB: cannot locate OPF rootfile".to_string())?;

        let opf_dir = posix_dir(&opf_path);
        let opf_xml = read_zip_string(&mut archive, &opf_path)
            .map_err(|_| format!("Invalid EPUB: missing OPF at {opf_path}"))?;

        let parsed = parse_opf(&opf_xml, &opf_dir, fallback_title);

        let mut href_to_spine = HashMap::with_capacity(parsed.spine.len());
        for (idx, href) in parsed.spine.iter().enumerate() {
            href_to_spine.insert(href.to_ascii_lowercase(), idx);
        }

        let mut toc = Vec::new();
        if let Some(ncx_path) = parsed.ncx_href.as_deref() {
            if let Ok(ncx_xml) = read_zip_string(&mut archive, ncx_path) {
                toc = parse_ncx_toc(&ncx_xml, &posix_dir(ncx_path), &href_to_spine);
            }
        }
        if toc.is_empty() {
            toc = parsed
                .spine
                .iter()
                .enumerate()
                .map(|(i, href)| TocItem {
                    title: format!("Chapter {}", i + 1),
                    href: href.clone(),
                    chapter_index: i,
                    children: Vec::new(),
                })
                .collect();
        }

        Ok(Self {
            metadata: EpubMetadata {
                title: parsed.title,
                creator: parsed.creator,
                language: parsed.language,
                chapter_count: parsed.spine.len(),
            },
            spine: parsed.spine,
            toc,
            archive,
        })
    }

    pub fn read_chapter(&mut self, index: usize) -> Result<ChapterContent, String> {
        let href = self
            .spine
            .get(index)
            .ok_or_else(|| format!("Chapter index {index} out of range (0..{})", self.spine.len()))?
            .clone();

        let raw_html = read_zip_string(&mut self.archive, &href)
            .map_err(|e| format!("Chapter missing in archive ({href}): {e}"))?;
        let body = extract_body(&raw_html);
        let markdown = html_to_markdown(body);
        let word_count = markdown.split_whitespace().count();
        let est_minutes = (word_count / 220).max(1);
        let title = find_toc_title(&self.toc, index)
            .or_else(|| extract_html_title(&raw_html))
            .unwrap_or_else(|| format!("Chapter {}", index + 1));

        Ok(ChapterContent {
            index,
            title,
            href,
            word_count,
            est_minutes,
            markdown,
        })
    }

    pub fn search(&mut self, query: &str, max_hits: usize) -> Vec<SearchHit> {
        let needle = query.trim().to_ascii_lowercase();
        if needle.is_empty() || max_hits == 0 {
            return Vec::new();
        }

        let mut hits = Vec::new();
        for (i, href) in self.spine.iter().enumerate() {
            if hits.len() >= max_hits {
                break;
            }
            let Ok(raw_html) = read_zip_string(&mut self.archive, href) else {
                continue;
            };
            // Pre-filter raw XHTML before running full tag-stripping conversion.
            if !raw_html.to_ascii_lowercase().contains(&needle) {
                continue;
            }
            let text = strip_tags(extract_body(&raw_html));
            let lower = text.to_ascii_lowercase();
            if let Some(pos) = lower.find(&needle) {
                let start = floor_char_boundary(&text, pos.saturating_sub(80));
                let end = ceil_char_boundary(&text, (pos + needle.len() + 120).min(text.len()));
                let slice = text[start..end].trim();
                let snippet = format!(
                    "{}{}{}",
                    if start > 0 { "..." } else { "" },
                    slice,
                    if end < text.len() { "..." } else { "" }
                );
                let title = find_toc_title(&self.toc, i)
                    .or_else(|| extract_html_title(&raw_html))
                    .unwrap_or_else(|| format!("Chapter {}", i + 1));
                hits.push(SearchHit {
                    chapter_index: i,
                    chapter_title: title,
                    href: href.clone(),
                    snippet,
                });
            }
        }
        hits
    }
}

pub fn html_to_markdown(html: &str) -> String {
    let mut out = String::with_capacity(html.len() / 2);
    let mut reader = Reader::from_str(html);
    reader.config_mut().trim_text(false);

    let mut skip_depth: usize = 0;
    let mut in_pre = false;
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let name = local_tag(e.name().as_ref());
                if matches!(name.as_str(), "script" | "style" | "head") {
                    skip_depth += 1;
                } else if skip_depth == 0 {
                    match name.as_str() {
                        "h1" => out.push_str("\n# "),
                        "h2" => out.push_str("\n## "),
                        "h3" => out.push_str("\n### "),
                        "h4" => out.push_str("\n#### "),
                        "h5" => out.push_str("\n##### "),
                        "h6" => out.push_str("\n###### "),
                        "blockquote" => out.push_str("\n> "),
                        "li" => out.push_str("- "),
                        "strong" | "b" => out.push_str("**"),
                        "em" | "i" => out.push('*'),
                        "code" if !in_pre => out.push('`'),
                        "pre" => {
                            in_pre = true;
                            out.push_str("\n```\n");
                        }
                        _ => {}
                    }
                }
            }
            Ok(Event::End(e)) => {
                let name = local_tag(e.name().as_ref());
                if matches!(name.as_str(), "script" | "style" | "head") {
                    skip_depth = skip_depth.saturating_sub(1);
                } else if skip_depth == 0 {
                    match name.as_str() {
                        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "p" | "div" | "section"
                        | "article" | "blockquote" | "tr" => out.push_str("\n\n"),
                        "li" => out.push('\n'),
                        "strong" | "b" => out.push_str("**"),
                        "em" | "i" => out.push('*'),
                        "code" if !in_pre => out.push('`'),
                        "pre" => {
                            in_pre = false;
                            out.push_str("\n```\n\n");
                        }
                        _ => {}
                    }
                }
            }
            Ok(Event::Empty(e)) if skip_depth == 0 => {
                if local_tag(e.name().as_ref()) == "br" {
                    out.push('\n');
                }
            }
            Ok(Event::Text(e)) if skip_depth == 0 => {
                if let Ok(txt) = e.unescape() {
                    if in_pre {
                        out.push_str(&txt);
                    } else {
                        push_collapsed_ws(&mut out, &txt);
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }

    collapse_blank_lines(&out)
}

struct ParsedOpf {
    title: String,
    creator: String,
    language: String,
    spine: Vec<String>,
    ncx_href: Option<String>,
}

fn read_zip_string<R: Read + Seek>(archive: &mut ZipArchive<R>, name: &str) -> Result<String, String> {
    let mut file = archive.by_name(name).map_err(|e| e.to_string())?;
    let mut s = String::new();
    file.read_to_string(&mut s).map_err(|e| e.to_string())?;
    Ok(s)
}

fn parse_opf_path(container_xml: &str) -> Option<String> {
    let mut reader = Reader::from_str(container_xml);
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Empty(e)) | Ok(Event::Start(e)) => {
                if local_tag(e.name().as_ref()) == "rootfile" {
                    for attr in e.attributes().flatten() {
                        if attr.key.as_ref() == b"full-path" {
                            if let Ok(v) = attr.unescape_value() {
                                return Some(v.into_owned());
                            }
                        }
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    None
}

fn parse_opf(opf_xml: &str, opf_dir: &str, fallback_title: &str) -> ParsedOpf {
    let mut reader = Reader::from_str(opf_xml);
    let mut buf = Vec::new();
    let mut current_meta_tag = String::new();
    let mut title = String::new();
    let mut creator = String::new();
    let mut language = String::new();
    let mut manifest = HashMap::<String, String>::new();
    let mut ncx_href = None;
    let mut spine_ids = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let tag = local_tag(e.name().as_ref());
                if matches!(tag.as_str(), "title" | "creator" | "language") {
                    current_meta_tag = tag;
                }
            }
            Ok(Event::Text(e)) if !current_meta_tag.is_empty() => {
                if let Ok(val) = e.unescape() {
                    let clean = val.trim();
                    if !clean.is_empty() {
                        match current_meta_tag.as_str() {
                            "title" if title.is_empty() => title = clean.to_string(),
                            "creator" if creator.is_empty() => creator = clean.to_string(),
                            "language" if language.is_empty() => language = clean.to_string(),
                            _ => {}
                        }
                    }
                }
            }
            Ok(Event::End(_)) => current_meta_tag.clear(),
            Ok(Event::Empty(e)) => {
                let tag = local_tag(e.name().as_ref());
                if tag == "item" {
                    let (mut id, mut href, mut media_type) = (None, None, None);
                    for attr in e.attributes().flatten() {
                        match attr.key.as_ref() {
                            b"id" => id = attr.unescape_value().ok().map(|v| v.into_owned()),
                            b"href" => href = attr.unescape_value().ok().map(|v| v.into_owned()),
                            b"media-type" => {
                                media_type = attr.unescape_value().ok().map(|v| v.into_owned())
                            }
                            _ => {}
                        }
                    }
                    if let (Some(id), Some(href)) = (id, href) {
                        let resolved = resolve_posix(opf_dir, &href);
                        if media_type.as_deref() == Some("application/x-dtbncx+xml") {
                            ncx_href = Some(resolved.clone());
                        }
                        manifest.insert(id, resolved);
                    }
                } else if tag == "itemref" {
                    for attr in e.attributes().flatten() {
                        if attr.key.as_ref() == b"idref" {
                            if let Ok(v) = attr.unescape_value() {
                                spine_ids.push(v.into_owned());
                            }
                        }
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }

    let spine = spine_ids
        .into_iter()
        .filter_map(|id| manifest.remove(&id))
        .collect();

    ParsedOpf {
        title: if title.is_empty() { fallback_title.to_string() } else { title },
        creator: if creator.is_empty() { "Unknown Author".to_string() } else { creator },
        language: if language.is_empty() { "en".to_string() } else { language },
        spine,
        ncx_href,
    }
}

fn parse_ncx_toc(
    ncx_xml: &str,
    ncx_dir: &str,
    href_to_spine: &HashMap<String, usize>,
) -> Vec<TocItem> {
    let mut reader = Reader::from_str(ncx_xml);
    let mut buf = Vec::new();
    let mut items = Vec::new();
    let mut in_text = false;
    let mut label = String::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) if local_tag(e.name().as_ref()) == "text" => {
                in_text = true;
                label.clear();
            }
            Ok(Event::Text(e)) if in_text => {
                if let Ok(t) = e.unescape() {
                    label.push_str(t.trim());
                }
            }
            Ok(Event::End(e)) if local_tag(e.name().as_ref()) == "text" => in_text = false,
            Ok(Event::Empty(e)) | Ok(Event::Start(e))
                if local_tag(e.name().as_ref()) == "content" =>
            {
                for attr in e.attributes().flatten() {
                    if attr.key.as_ref() == b"src" {
                        if let Ok(src) = attr.unescape_value() {
                            let clean = src.split('#').next().unwrap_or("");
                            let resolved = resolve_posix(ncx_dir, clean);
                            let idx = href_to_spine
                                .get(&resolved.to_ascii_lowercase())
                                .copied()
                                .unwrap_or(0);
                            items.push(TocItem {
                                title: if label.is_empty() {
                                    format!("Chapter {}", idx + 1)
                                } else {
                                    label.clone()
                                },
                                href: resolved,
                                chapter_index: idx,
                                children: Vec::new(),
                            });
                        }
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }

    items
}

fn find_toc_title(toc: &[TocItem], chapter_index: usize) -> Option<String> {
    for item in toc {
        if item.chapter_index == chapter_index {
            return Some(item.title.clone());
        }
        if let Some(nested) = find_toc_title(&item.children, chapter_index) {
            return Some(nested);
        }
    }
    None
}

fn extract_body(html: &str) -> &str {
    let lower = html.to_ascii_lowercase();
    if let Some(start_tag) = lower.find("<body") {
        if let Some(gt) = lower[start_tag..].find('>') {
            let body_start = start_tag + gt + 1;
            if let Some(end_tag) = lower[body_start..].rfind("</body>") {
                return &html[body_start..body_start + end_tag];
            }
            return &html[body_start..];
        }
    }
    html
}

fn extract_html_title(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let start = lower.find("<title")?;
    let gt = lower[start..].find('>')?;
    let content_start = start + gt + 1;
    let end = lower[content_start..].find("</title>")?;
    let title = html[content_start..content_start + end].trim();
    if title.is_empty() { None } else { Some(title.to_string()) }
}

fn strip_tags(html: &str) -> String {
    let mut out = String::with_capacity(html.len() / 2);
    let mut in_tag = false;
    let mut prev_space = false;
    for ch in html.chars() {
        match ch {
            '<' => {
                in_tag = true;
                if !prev_space && !out.is_empty() {
                    out.push(' ');
                    prev_space = true;
                }
            }
            '>' => in_tag = false,
            _ if in_tag => {}
            c if c.is_whitespace() => {
                if !prev_space && !out.is_empty() {
                    out.push(' ');
                    prev_space = true;
                }
            }
            c => {
                out.push(c);
                prev_space = false;
            }
        }
    }
    out.trim().to_string()
}

fn local_tag(raw: &[u8]) -> String {
    let s = std::str::from_utf8(raw).unwrap_or("");
    s.rsplit(':').next().unwrap_or(s).to_ascii_lowercase()
}

fn posix_dir(path: &str) -> String {
    match path.rsplit_once('/') {
        Some((dir, _)) => dir.to_string(),
        None => String::new(),
    }
}

fn resolve_posix(base: &str, rel: &str) -> String {
    let clean = rel.split('#').next().unwrap_or("").split('?').next().unwrap_or("");
    let mut parts: Vec<&str> = if base.is_empty() {
        Vec::new()
    } else {
        base.split('/').filter(|p| !p.is_empty()).collect()
    };
    for seg in clean.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    parts.join("/")
}

fn push_collapsed_ws(out: &mut String, text: &str) {
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !out.ends_with([' ', '\n']) {
                out.push(' ');
            }
        } else {
            out.push(ch);
        }
    }
}

fn collapse_blank_lines(s: &str) -> String {
    let mut result = String::with_capacity(s.len());
    let mut empty_run = 0;
    for line in s.lines() {
        let trimmed = line.trim_end();
        if trimmed.is_empty() {
            empty_run += 1;
            if empty_run <= 1 && !result.is_empty() {
                result.push('\n');
            }
        } else {
            empty_run = 0;
            result.push_str(trimmed);
            result.push('\n');
        }
    }
    result.trim().to_string()
}

fn floor_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn ceil_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx < s.len() && !s.is_char_boundary(idx) {
        idx += 1;
    }
    idx
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use zip::write::SimpleFileOptions;
    use zip::ZipWriter;

    fn build_sample_epub(encrypted: bool) -> Vec<u8> {
        let mut buf = Cursor::new(Vec::new());
        {
            let mut zip = ZipWriter::new(&mut buf);
            let opts = SimpleFileOptions::default();
            if encrypted {
                zip.start_file("META-INF/encryption.xml", opts).unwrap();
                std::io::Write::write_all(&mut zip, b"<encryption><EncryptedData/></encryption>").unwrap();
            }
            zip.start_file("META-INF/container.xml", opts).unwrap();
            std::io::Write::write_all(
                &mut zip,
                br#"<?xml version="1.0"?><container version="1.0"><rootfiles><rootfile full-path="OEBPS/content.opf"/></rootfiles></container>"#,
            )
            .unwrap();
            zip.start_file("OEBPS/content.opf", opts).unwrap();
            std::io::Write::write_all(
                &mut zip,
                br#"<package><metadata><dc:title>Rust EPUB</dc:title><dc:creator>Ada</dc:creator><dc:language>en</dc:language></metadata><manifest><item id="ch1" href="ch1.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="ch1"/></spine></package>"#,
            )
            .unwrap();
            zip.start_file("OEBPS/ch1.xhtml", opts).unwrap();
            std::io::Write::write_all(
                &mut zip,
                br#"<html><body><h1>Intro</h1><p>Hello <strong>Rust</strong> world.</p></body></html>"#,
            )
            .unwrap();
            zip.finish().unwrap();
        }
        buf.into_inner()
    }

    #[test]
    fn parses_reads_and_searches_minimal_epub() {
        let bytes = build_sample_epub(false);
        let mut book = EpubBook::from_reader(Cursor::new(bytes), "Fallback").unwrap();
        assert_eq!(book.metadata.title, "Rust EPUB");
        assert_eq!(book.metadata.creator, "Ada");
        assert_eq!(book.metadata.chapter_count, 1);

        let ch = book.read_chapter(0).unwrap();
        assert!(ch.markdown.contains("# Intro"));
        assert!(ch.markdown.contains("**Rust**"));

        let hits = book.search("rust", 10);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].chapter_index, 0);
    }

    #[test]
    fn rejects_drm_encrypted_epub() {
        let bytes = build_sample_epub(true);
        let err = EpubBook::from_reader(Cursor::new(bytes), "Fallback").err().unwrap();
        assert!(err.contains("DRM-encrypted"));
    }
}
