# ShelfPub for Zed

Lightweight, pure-Rust EPUB toolkit for Zed. Designed for minimal memory usage (256 MB RAM / legacy CPUs) by reading chapters on demand directly from the `.epub` ZIP archive and converting them to clean Markdown.

## Workspace layout

- `src/lib.rs` + `extension.toml`: Zed WASM extension (`wasm32-wasip2`) registering the `shelfpub` MCP context server.
- `crates/epub-engine`: Pure-Rust EPUB parser (`zip` + `quick-xml`), XHTML-to-Markdown converter, and streaming plain-text search.
- `crates/shelfpub-mcp`: Zero-async-runtime stdio MCP server exposing `epub_info`, `epub_read_chapter`, `epub_search`, and `epub_export_markdown`.
- `crates/shelfpub-cli`: `shelfpub-open` CLI that converts any `.epub` (or `--chapter N`) into clean Markdown in temp storage and opens it directly in Zed for native Markdown Preview reading.

## Build, test, and install

```bash
cargo test --workspace
cargo build --target wasm32-wasip2 --release
cargo install --path crates/shelfpub-mcp
cargo install --path crates/shelfpub-cli
```

## Open EPUBs in Zed

1. Run `shelfpub-open "path/to/book.epub"` from terminal (or a Zed Task with `"$ZED_FILE"`), and Zed opens the converted `.md` tab immediately.
2. Press `Ctrl+Shift+V` (`markdown: open preview`) in Zed to read with clean typography.
3. For AI/Assistant integration, open Command Palette (`Ctrl+Shift+P`) → **`zed: install dev extension`** → select this folder.
