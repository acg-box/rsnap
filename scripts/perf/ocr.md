# Local OCR checks on macOS

## Run the checks

Use a Mac with the repository's Rust toolchain and the macOS SDK. Run the commands
from the repository root. The benchmark generates text in memory. It does not
read the screen, clipboard or saved captures.

```sh
cargo test -p rsnap --features gpui_platform/runtime_shaders --lib -- macos::ocr
cargo test -p rsnap --features gpui_platform/runtime_shaders --test ocr
cargo build -p rsnap --release --features gpui_platform/runtime_shaders
swift scripts/perf/ocr.swift target/release/rsnap Vision
```

If PP-OCRv6 Small is already installed in Rsnap, also run the next command.
The worker makes no model downloads.

```sh
swift scripts/perf/ocr.swift target/release/rsnap Paddle
```

Check the output row count and the number of exact matches by row index.
Both counts should be 240 for this single-column example. The five sample
requests should have one process ID and 20 regions each. The first request
includes worker initialization. Compare it with the median of the last four.
The operating system can retain file and model caches across processes.

## Results

The test used an Apple M4 Max with 64 GiB of memory and macOS 27.3.
The release build used runtime shaders. The [benchmark](ocr.swift) draws
240 different English lines in Menlo at 24 pixels. It sends one 1,200 × 11,520
image to the one-shot worker. It then sends the top 1,200 × 960 pixels five
times to a new worker through the app's pipe protocol.

| Engine | Exact lines in order | Long image | First request | Warm median |
| --- | ---: | ---: | ---: | ---: |
| Apple Vision | 240/240 | 1.27 s | 176 ms | 100 ms |
| PaddleOCR | 240/240 | 2.88 s | 318 ms | 169 ms |

PaddleOCR uses up to eight threads for detection. After detection, up to
eight tasks crop, recognize and decode text regions concurrently. Each
recognition task runs inference on one thread.

Add `--numbered` after the engine name to put a three-digit line number in a
second column. The expected output has a tab between the number and message.
Both engines returned 240 rows. Vision matched 238 exactly. It missed one
number and inserted a period in another row. PaddleOCR matched all 240.

A separate synthetic log of the same size had returned no text with either
engine in 0.4.9. Both engines returned all 240 lines in order on the updated
build. Vision took 2.09 s and PaddleOCR took 5.21 s. Vision also matched all
rows with 7, 8, 9, 23, 24 and 25 pixels added above the log to move the joins.

These times describe individual local runs. They exclude screen capture,
stitching and clipboard work. One initial Vision run took 49.75 s. A process
sample showed local Neural Engine model compilation. Copy Text allows 60 s
for the first Vision strip and 12 s for each subsequent strip. Each PaddleOCR
strip has a 12 s limit. An error discards the worker and its partial results.

## Worker lifetime

The app starts a single OCR worker on demand. A solid image needs no
inference. A request can wait up to 2 s for the worker to finish a previous
request. If a request is canceled during recognition, the worker exits.
The next request starts a new worker.

The worker waits on its input pipe between requests. It runs no inference
while idle. It retains the optional PaddleOCR engine only after a PaddleOCR
request. The app releases the worker after 15 s of inactivity or when macOS
reports memory pressure. If recognition is in progress, the app releases
the worker when the request ends.

After five requests on the separate log sample, the resident set was
124 MiB for Vision and 675 MiB for PaddleOCR. A separate measurement with
`vmmap -summary` showed a 655 MiB PaddleOCR physical footprint while idle.

## Coverage and limits

Both engines process up to 1,536 rows per strip. Adjacent strips overlap
by 256 pixels. The app places the results in the original image, moves
each join clear of a text row that crosses the midpoint of the overlap,
and keeps one copy of each row at the join.

The app sorts rows from top to bottom and fragments from left to right.
Check complex column layouts manually. Small text and similar characters
can cause recognition errors.
