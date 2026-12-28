# Telar app

The Tauri 2 desktop app: the interface in `src`, the Rust side in `src-tauri`, on top of the library in `../core`. [The main README](../README.md) says how to build it.

In this folder:

- `npm test` runs the interface's logic against a scripted core (`src/dev/fake.ts`).
- `npm run i18n` lists strings without a Spanish entry in `src/locales/es.json`.
- `npm run check:themes` checks the contrast of every theme.
- `npm run dev` and `/?fake` in a browser show the interface with the scripted core.
