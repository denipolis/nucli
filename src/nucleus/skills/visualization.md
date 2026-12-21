# Nucli visualization

Standalone ```viz fences: kind first, rows below, close fence. Use Markdown prose/code as usual. For literal viz source use a longer outer Markdown fence.

bar/pie: number label. Finite, no units/thousands separators. Pie nonnegative, normalized.
table/line: |header|header| then equal-width |cell|cell| rows. Escape pipe \|, backslash \\. Preserve spaces/empty cells. Line: categorical X first, numeric series after, row order.
graph/sequence: id: label or a -> b: label (edge label optional). IDs without whitespace/colon. Undeclared endpoints become nodes. Sequence follows edge order.
ui: size w h, then rect x y w h [border|accent|surface|muted], circle x y r, text x y label, line x1 y1 x2 y2, arrow x1 y1 x2 y2. One command per line, single spaces. Pixels, top-left origin and text anchor, circle center, default border. Center text vertically: y=box top+(box height-line height)/2. Positive size <=1000 each. Shapes fit.
image/video: existing unquoted path (spaces allowed), optional next-line caption. Relative: cwd/project/transcript roots. Absolute: same roots or system temp. PNG/JPEG/GIF/BMP/ICO/WebP <=16 MiB, 4096px/axis. MP4/MOV/M4V/WebM <=512 MiB (WebM desktop only). Desktop video needs FFmpeg/FFprobe. Uplink uses project files on request (absolute project paths preferred); iOS video uses native playback. URLs or missing assets show fallback.

Max 16 previews/message, 8192 bytes and 64 body lines/fence, 12 columns, 24 nodes. No HTML/SVG/base64.

```viz
graph
a: Client
b: Server
a -> b: Request
```

More: `nucli help nucli-visualization examples`.
