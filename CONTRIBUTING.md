# Contributing

Bug reports and pull requests are welcome. For a large change, open an issue first so we can agree on it.

## Set up

You need [Rust](https://rustup.rs). The clients also need Java 21, Node 22, Python 3.10 and Go 1.25, but only if you change them.

```sh
cargo build --release
cargo test --release
cargo fmt --check
cargo clippy --release --all-targets -- -D warnings
```

The same commands run on every pull request. How to test each client is in [clients/README.md](clients/README.md).

## What makes a good change

- A bug fix comes with a test that failed before it.
- A change that should make something faster comes with numbers from before and after. `cargo run --release --example bench -- DIR` makes them.
- An unsupported query gives an error, never a wrong answer.
- When behaviour changes, [docs/QUERY.md](docs/QUERY.md) and [CHANGELOG.md](CHANGELOG.md) change with it.

## The website

`site/` is one static page that runs the engine as WebAssembly. Its look is described in [site/DESIGN.md](site/DESIGN.md).

```sh
rustup target add wasm32-wasip1
python3 site/build.py                     # compiles the engine, fills in the docs and examples
python3 -m http.server -d site 8000
```

`python3 dist/build.py` makes the downloads for every system, and `site/publish.sh` puts the page on GitHub Pages. `video/make.cjs` renders the film from the same engine.
