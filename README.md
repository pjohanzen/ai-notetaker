# AI Notetaker

Bot-free, local-first meeting notes for macOS 14.2 and later. Built with Tauri v2, Rust
and React.

```sh
source scripts/env.sh        # puts the workspace-local Rust toolchain on PATH
npm install
npm run tauri dev            # run the app
npm test && npm run typecheck
(cd src-tauri && cargo test)
npm run tauri build          # release .app
```

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) and [docs/STATUS.md](docs/STATUS.md).
