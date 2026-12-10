# ShelfPub for Zed

Lightweight, pure-Rust EPUB extension and MCP context server for Zed. Designed for minimal memory usage (256 MB RAM / legacy CPUs) by reading chapters on demand directly from the `.epub` ZIP archive and converting them to clean Markdown.

## Workspace layout

- `src/lib.rs` + `extension.toml`: Zed WASM extension (`wasm32-wasip2`) registering the `shelfpub` context server.
- `crates/epub-engine`: Pure-Rust EPUB parser (`zip` + `quick-xml`), XHTML-to-Markdown converter, and streaming plain-text search.
- `crates/shelfpub-mcp`: Zero-async-runtime stdio MCP server exposing `epub_info`, `epub_read_chapter`, `epub_search`, and `epub_export_markdown`.

## Build, test, and install

```bash
cargo test --workspace
cargo build --target wasm32-wasip2 --release
cargo install --path crates/shelfpub-mcp
```

Then in Zed:
1. Open the Command Palette (`Ctrl+Shift+P` / `Cmd+Shift+P`).
2. Run **`zed: install dev extension`**.
3. Select this folder (`shelfpub-zed`).
