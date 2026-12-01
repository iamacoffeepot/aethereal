# Fuzz targets

Standalone `cargo fuzz` targets for the parsers that read untrusted bytes from outside the engine:

- `http_head` — HTTP/1.1 request heads, response heads, CGI heads, and header lines (`aethereal-http`)
- `json_schema` — `read_json` and `from_json` against representative schemas (`aethereal-data`)
- `plain_bytes` — `SchemaNodes` decoding and `from_bytes` across representative plain kinds (`aethereal-data`, `aethereal-tools`, `aethereal-render`, `aethereal-link`)
- `link_frames` — `Up` and `Down` link frame decoding with wire-size budgets (`aethereal-link`)
- `font_msdf` — `Font::read`, text shaping, and single-glyph MSDF generation (`aethereal-render`)

Seed corpora live under `fuzz/corpus/<target>/`.

## Running locally

Requires a nightly toolchain and `cargo-fuzz`:

```sh
cargo +nightly fuzz run http_head -- -max_total_time=30 -rss_limit_mb=2048 -timeout=10
```
