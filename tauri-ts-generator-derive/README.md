# tauri-ts-generator-derive

The `TS` derive registers `#[ts(...)]` attributes for
[`tauri-ts-generator`](https://crates.io/crates/tauri-ts-generator).
It emits no code and leaves Serde serialization unchanged.

Use the companion crate directly if the generator runs as a CLI or a build
dependency and your application only needs the field attributes.

```toml
[dependencies]
tauri-ts-generator-derive = "0.1.1"
```

```rust
use tauri_ts_generator_derive::TS;

#[derive(TS)]
pub struct Config {
    #[ts(optional)]
    pub volume: Option<f32>,
}
```

The resulting binding is `volume?: number`. To omit the key when serializing
`None`, also derive `serde::Serialize` and add
`#[serde(skip_serializing_if = "Option::is_none")]` on the field.

If your application already depends on the main library, use its
`tauri_ts_generator::TS` re-export.
