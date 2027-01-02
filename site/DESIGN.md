# Site design

Plain product site in the style of developer tools. The console is the main thing on it, and it runs the real engine.

- **Files:** `index.html` (all pages), `style.css`, `app.js`, `worker.js`, `hopdb.wasm`. `build.py` compiles the engine and fills in the docs and SDK examples.
- **Type:** Geist for text, Geist Mono for code and numbers.
- **Shape:** square corners, 1px borders, no shadows, gradients or decoration.
- **Colour:** near black on near white, one blue. Green, amber and red only for results. Hops in the graph are green, blue and amber, in that order.
- **Console:** dark in both themes. Every number, dot and log line comes from the engine. A small background load feeds the charts and runs only while the console is on screen.
- **Motion:** links are drawn hop by hop, then dots travel along them. Off for reduced motion.
- **Phones:** wide tables turn into lists, and the console stacks.
