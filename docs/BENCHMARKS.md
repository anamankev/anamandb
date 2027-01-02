# Benchmarks

50,000 nodes and 500,000 edges on a 4-core cloud VM (Xeon 2.3 GHz), medians, tracing on. SQLite 3.55 ran the same questions on the same data and gave the same answers. It was called through Python.

| | hopdb | SQLite |
|---|---|---|
| Point read by id | 5.1 us | **1.9 us** |
| 1 hop with names | 16 us | **6.6 us** |
| 2 hops, count paths | 46 us | **10.8 us** |
| 3 hops, distinct people | 0.42 ms | **0.24 ms** |
| 4 hops, distinct people | 4.2 ms | **3.0 ms** |
| Shortest path | 0.33 ms | not run |
| Durable writes, 1 client | 2,400/s | **13,600/s** |
| Durable writes, 64 clients | 11,000/s | not run |
| Nearest 10 of 20,000 vectors | 0.49 ms, 100% recall | not run |
| File size | 143 MB | **16 MB** |

SQLite is faster and smaller here. hopdb trades that for short relationship queries, built-in search and a trace with every answer. These are calls inside one program. Over HTTP, a point read takes about 0.14 ms in total.

Reproduce with `cargo run --release --example bench -- DIR` and `python3 bench/sqlite.py DIR`. The vectors are synthetic and clustered. Expect lower recall on harder data.
