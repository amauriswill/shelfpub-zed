//! Lightweight stdio MCP server exposing DRM-free EPUB reading, search, and Markdown export.

use epub_engine::EpubBook;
use serde_json::{json, Value};
use std::fs;
use std::io::{self, BufRead, BufWriter, Write};
use std::path::PathBuf;

fn main() {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = BufWriter::new(stdout.lock());

    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(req) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if let Some(resp) = handle_request(&req) {
            let _ = serde_json::to_writer(&mut out, &resp);
            let _ = out.write_all(b"\n");
            let _ = out.flush();
        }
    }
}

fn handle_request(req: &Value) -> Option<Value> {
    let id = req.get("id").cloned();
    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
    let params = req.get("params").cloned().unwrap_or(Value::Null);

    // JSON-RPC notifications have no `id` and expect no response.
    let id = id?;

    let result = match method {
        "initialize" => Ok(json!({
            "protocolVersion": "2024-11-05",
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "shelfpub-mcp", "version": env!("CARGO_PKG_VERSION") }
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tool_definitions() })),
        "tools/call" => call_tool(&params),
        _ => Err((-32601, format!("Method not found: {method}"))),
    };

    Some(match result {
        Ok(res) => json!({ "jsonrpc": "2.0", "id": id, "result": res }),
        Err((code, message)) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": code, "message": message }
        }),
    })
}

fn tool_definitions() -> Value {
    json!([
        {
            "name": "epub_info",
            "description": "Read metadata and table of contents from a local DRM-free .epub file.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Absolute path to the .epub file" }
                },
                "required": ["path"]
            }
        },
        {
            "name": "epub_read_chapter",
            "description": "Read a chapter from an .epub file as clean Markdown with word count and reading time ETA.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Absolute path to the .epub file" },
                    "chapter_index": { "type": "integer", "minimum": 0, "description": "0-based chapter index" }
                },
                "required": ["path", "chapter_index"]
            }
        },
        {
            "name": "epub_search",
            "description": "Search plain text across all chapters of an .epub file and return matching snippets.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Absolute path to the .epub file" },
                    "query": { "type": "string", "description": "Search query" },
                    "max_hits": { "type": "integer", "minimum": 1, "maximum": 50, "default": 20 }
                },
                "required": ["path", "query"]
            }
        },
        {
            "name": "epub_export_markdown",
            "description": "Export a single chapter or the full .epub book to a .md file for reading in Zed Markdown Preview.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Absolute path to the .epub file" },
                    "out_path": { "type": "string", "description": "Output .md file path" },
                    "chapter_index": { "type": "integer", "minimum": 0, "description": "Optional 0-based chapter index; omit to export the full book" }
                },
                "required": ["path", "out_path"]
            }
        }
    ])
}

fn call_tool(params: &Value) -> Result<Value, (i32, String)> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or((-32602, "Missing tool name".to_string()))?;
    let args = params.get("arguments").cloned().unwrap_or(Value::Null);

    let text = match name {
        "epub_info" => run_epub_info(&args),
        "epub_read_chapter" => run_read_chapter(&args),
        "epub_search" => run_search(&args),
        "epub_export_markdown" => run_export_markdown(&args),
        _ => Err(format!("Unknown tool: {name}")),
    };

    match text {
        Ok(body) => Ok(json!({
            "content": [{ "type": "text", "text": body }],
            "isError": false
        })),
        Err(err) => Ok(json!({
            "content": [{ "type": "text", "text": err }],
            "isError": true
        })),
    }
}

fn req_str<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| format!("Missing required string argument: {key}"))
}

fn run_epub_info(args: &Value) -> Result<String, String> {
    let path = req_str(args, "path")?;
    let book = EpubBook::open(path)?;
    serde_json::to_string_pretty(&json!({
        "metadata": book.metadata,
        "toc": book.toc
    }))
    .map_err(|e| e.to_string())
}

fn run_read_chapter(args: &Value) -> Result<String, String> {
    let path = req_str(args, "path")?;
    let idx = args
        .get("chapter_index")
        .and_then(Value::as_u64)
        .ok_or_else(|| "Missing required integer argument: chapter_index".to_string())?
        as usize;
    let mut book = EpubBook::open(path)?;
    let ch = book.read_chapter(idx)?;
    Ok(format!(
        "# {} (Ch {}/{} · {} words · ~{} min read)\n\n{}",
        ch.title,
        ch.index + 1,
        book.metadata.chapter_count,
        ch.word_count,
        ch.est_minutes,
        ch.markdown
    ))
}

fn run_search(args: &Value) -> Result<String, String> {
    let path = req_str(args, "path")?;
    let query = req_str(args, "query")?;
    let max_hits = args
        .get("max_hits")
        .and_then(Value::as_u64)
        .unwrap_or(20)
        .clamp(1, 50) as usize;
    let mut book = EpubBook::open(path)?;
    let hits = book.search(query, max_hits);
    serde_json::to_string_pretty(&hits).map_err(|e| e.to_string())
}

fn run_export_markdown(args: &Value) -> Result<String, String> {
    let path = req_str(args, "path")?;
    let out_path = PathBuf::from(req_str(args, "out_path")?);
    let mut book = EpubBook::open(path)?;

    let content = if let Some(idx) = args.get("chapter_index").and_then(Value::as_u64) {
        let ch = book.read_chapter(idx as usize)?;
        format!(
            "# {}\n_Book: {} — {}_\n\n{}\n",
            ch.title, book.metadata.title, book.metadata.creator, ch.markdown
        )
    } else {
        let mut parts = vec![
            format!("# {}", book.metadata.title),
            format!("*Author:* {}  ", book.metadata.creator),
            format!("*Language:* {}", book.metadata.language),
            String::new(),
            "---".to_string(),
            String::new(),
        ];
        for i in 0..book.metadata.chapter_count {
            let ch = book.read_chapter(i)?;
            if ch.markdown.trim().is_empty() {
                continue;
            }
            parts.push(format!("<!-- Chapter {}: {} -->", i + 1, ch.title));
            parts.push(String::new());
            parts.push(ch.markdown);
            parts.push(String::new());
        }
        parts.join("\n")
    };

    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    fs::write(&out_path, content).map_err(|e| e.to_string())?;
    Ok(format!("Exported Markdown to {}", out_path.display()))
}
