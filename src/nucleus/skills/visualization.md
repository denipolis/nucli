# Nucli visualization

Standalone ```viz fences: kind first, rows below, close fence. Use Markdown prose/code as usual. For literal viz source use a longer outer Markdown fence.

bar/pie: number label. Finite, no units/thousands separators. Pie nonnegative, normalized.
table/line: |header|header| then equal-width |cell|cell| rows. Escape pipe \|, backslash \\. Preserve spaces/empty cells. Line: categorical X first, numeric series after, row order; only the last value is printed, add a table when exact values matter.
graph/sequence: id: label or a -> b: label (edge label optional). IDs without whitespace/colon. Undeclared endpoints become nodes. Sequence follows edge order. Labels are drawn on the arrows: keep them to 1-4 words.
ui: sketch of a screen, one row per line, Nucli places everything. `# Title`, `---` rule, `[*Main button]`, `[Button]`, `[_field value]`, `[x] on` / `[ ] off` checkbox, other text as is. ` | ` splits a row into aligned columns (label | field, sidebar | content). Escape \|. No pixels.
image/video: existing unquoted path (spaces allowed), optional next-line caption. Relative: cwd/project/transcript roots. Absolute: same roots or system temp. PNG/JPEG/GIF/BMP/ICO/WebP <=16 MiB, 4096px/axis. MP4/MOV/M4V/WebM <=512 MiB (WebM desktop only). Desktop shows media as a link (caption or file name) with a hover preview; a click opens the viewer. WebM, Linux and Windows need FFmpeg/FFprobe for video. Uplink uses project files on request (absolute project paths preferred); iOS video uses native playback. URLs or missing assets show fallback.

Max 16 previews/message, 8192 bytes and 64 body lines/fence, 12 columns, 24 nodes. No HTML/SVG/base64.

```viz
graph
a: Client
b: Server
a -> b: Request
```

More: `nucli help nucli-visualization examples`.
