//! Fast CLI that converts a DRM-free .epub into clean Markdown in temp storage and opens it in Zed.

use epub_engine::EpubBook;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    if let Err(err) = run() {
        eprintln!("shelfpub-open: {err}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let mut args = env::args().skip(1);
    let epub_path = args
        .next()
        .ok_or_else(|| "Usage: shelfpub-open <file.epub> [--chapter <0-based-index>] [--no-open]".to_string())?;

    let mut chapter_filter: Option<usize> = None;
    let mut open_in_zed = true;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--chapter" => {
                let raw = args.next().ok_or_else(|| "Missing index after --chapter".to_string())?;
                chapter_filter = Some(raw.parse::<usize>().map_err(|_| format!("Invalid chapter index: {raw}"))?);
            }
            "--no-open" => open_in_zed = false,
            other => return Err(format!("Unknown argument: {other}")),
        }
    }

    let mut book = EpubBook::open(&epub_path)?;
    let out_path = build_output_path(&epub_path, chapter_filter);
    if let Some(parent) = out_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Failed to create output dir: {e}"))?;
    }

    let markdown = render_markdown(&mut book, chapter_filter)?;
    fs::write(&out_path, markdown).map_err(|e| format!("Failed to write Markdown: {e}"))?;
    println!("{}", out_path.display());

    if open_in_zed {
        launch_zed(&out_path)?;
    }
    Ok(())
}

fn render_markdown<R: std::io::Read + std::io::Seek>(
    book: &mut EpubBook<R>,
    chapter_filter: Option<usize>,
) -> Result<String, String> {
    if let Some(idx) = chapter_filter {
        let ch = book.read_chapter(idx)?;
        return Ok(format!(
            "# {}\n\n*{} — {} · {} words · ~{} min read*\n\n---\n\n{}\n",
            ch.title, book.metadata.title, book.metadata.creator, ch.word_count, ch.est_minutes, ch.markdown
        ));
    }

    let mut parts = vec![
        format!("# {}", book.metadata.title),
        format!("*Author:* {} · *Language:* {} · *Chapters:* {}", book.metadata.creator, book.metadata.language, book.metadata.chapter_count),
        String::new(),
        "---".to_string(),
        String::new(),
    ];

    for i in 0..book.metadata.chapter_count {
        let ch = book.read_chapter(i)?;
        if ch.markdown.trim().is_empty() {
            continue;
        }
        parts.push(format!("<!-- Chapter {}: {} (~{} min) -->", i + 1, ch.title, ch.est_minutes));
        parts.push(String::new());
        parts.push(ch.markdown);
        parts.push(String::new());
        parts.push("---".to_string());
        parts.push(String::new());
    }

    Ok(parts.join("\n"))
}

fn build_output_path(epub_path: &str, chapter_filter: Option<usize>) -> PathBuf {
    let stem = Path::new(epub_path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("book");
    let slug: String = stem
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
        .collect();
    let suffix = match chapter_filter {
        Some(idx) => format!("-ch{}", idx + 1),
        None => String::new(),
    };
    env::temp_dir()
        .join("shelfpub-zed")
        .join(format!("{slug}{suffix}.md"))
}

fn launch_zed(md_path: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        if Command::new("zed").arg(md_path).spawn().is_ok() {
            return Ok(());
        }
        if let Ok(local_app) = env::var("LOCALAPPDATA") {
            let zed_exe = PathBuf::from(local_app).join("Programs").join("Zed").join("Zed.exe");
            if zed_exe.exists() {
                Command::new(zed_exe)
                    .arg(md_path)
                    .spawn()
                    .map_err(|e| format!("Failed to launch Zed: {e}"))?;
                return Ok(());
            }
        }
        Err("Could not find `zed` in PATH or LocalAppData\\Programs\\Zed\\Zed.exe".into())
    }
    #[cfg(not(target_os = "windows"))]
    {
        Command::new("zed")
            .arg(md_path)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Failed to launch Zed: {e}"))
    }
}
