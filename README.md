# tauri-ts-generator

Generate TypeScript bindings for Tauri 2 commands and event payloads. The default
configuration writes shared models to `src/generated/types.ts` and typed wrappers
around `invoke` to `src/generated/commands.ts`.

## How it works

- Each Rust file is parsed once. The generator follows references from command
  arguments and return values through modules, imports, re-exports and type aliases.
  Use `#[ts(include)]` to [export additional models](#event-payloads) and their dependencies.
- Serde attributes control field and variant names, tags, optional properties and
  flattened fields. The generator handles raw Rust identifiers, escaped strings and
  property names such as `"user-id"`.
- Tauri's `rename` sets the invoke name. Its `rename_all` sets argument keys.
  Wrapper functions use camel case. A parameter such as `class` becomes `_class`
  locally and keeps the original key in the payload.
- Framework arguments such as `State`, `AppHandle` and `tauri::ipc::Request` are
  supplied by Tauri. A `tauri::ipc::Channel<T>` argument remains in the function
  signature and gets an exported `<Command><Arg>ChannelType` payload alias.
- For commands or types emitted by macros, install `cargo-expand` and enable
  `input.use_cargo_expand`. The CLI reads the library target's unformatted
  expansion, including the hidden wrapper metadata emitted by current Tauri 2 macros.

## Installation

Use Rust 1.80 or later and install `@tauri-apps/api` v2 in the frontend.

```bash
cargo install tauri-ts-generator --locked
```

## Quick start

Run these commands from the Tauri project root.

```bash
tauri-ts-generator init
tauri-ts-generator generate
```

`init` creates `tauri-codegen.toml`. It preserves an existing file unless you pass
`--force`. Paths in the configuration are relative to the working directory.

`generate` stages both outputs before replacing changed files. Repeating the command
with unchanged inputs preserves their modification times. The destinations must be
distinct regular files. Symbolic links, Rust source files and TOML destinations are
rejected. If the second replacement fails, the generator tries to restore the first.
Each replacement is atomic on the same filesystem. A system crash between the two
replacements can still leave files from different runs.

A Rust syntax error, failed requested expansion, ambiguous import or duplicate name
stops generation. Unknown external types produce a warning and a TypeScript
`unknown` value. Use explicit aliases for different declarations that share a name.

## Event payloads

Use `#[ts(include)]` on a struct or enum to export it to `types.ts` even when no
command refers to it. The generator follows nested types automatically and
emits each model once. With no commands, `commands.ts` is an empty module.
The marker has no effect on serialization, field names or the event name.

With the CLI, add `tauri-ts-generator-derive = "0.1.1"` under `[dependencies]`
in `src-tauri/Cargo.toml` to register the attribute. If your application already
depends on `tauri-ts-generator`, you can import `tauri_ts_generator::TS` instead.

```rust
use serde::Serialize;
use tauri_ts_generator_derive::TS;

#[derive(Clone, Serialize, TS)]
#[ts(include)]
#[serde(rename_all = "camelCase")]
pub struct DownloadProgress {
    pub job_id: u32,
    pub percent: u8,
}
```

Run `tauri-ts-generator generate`. In a file under `src/`, pass the generated
type to Tauri's listener. Your application still chooses the event name.

```typescript
import { listen } from "@tauri-apps/api/event";
import type { DownloadProgress } from "./generated/types";

const unlisten = await listen<DownloadProgress>("download-progress", ({ payload }) => {
  console.log(payload.jobId, payload.percent);
});
// Call unlisten() when the listener is no longer needed.
```

With `input.use_cargo_expand = true`, the CLI reads the active commands, markers,
fields and variants of the library target. If conditional module declarations
make a file exclusion ambiguous, it also asks `cargo rustc` for the library's
input files. Binary targets and projects without expansion are scanned as
written, without evaluating `cfg` or `cfg_attr`.

## Build script (`build.rs`) integration

Add the library as a build dependency to regenerate bindings when your Rust sources change.

```toml
# src-tauri/Cargo.toml
[build-dependencies]
tauri-ts-generator = "2.3"
```

Keep the existing Tauri build step and add the generator in the same script.

```rust
// src-tauri/build.rs
use std::path::PathBuf;
use tauri_ts_generator::config::{Config, InputConfig, NamingConfig, OutputConfig};
use tauri_ts_generator::pipeline::Pipeline;

fn main() {
    tauri_build::build(); // keep the existing Tauri build step

    // Regenerate when commands or models change.
    println!("cargo:rerun-if-changed=src");

    let config = Config {
        input: InputConfig {
            source_dir: PathBuf::from("src"),
            exclude: vec!["tests".into()],
            use_cargo_expand: false,
            cargo_manifest: None,
        },
        output: OutputConfig {
            // Write into the frontend tree, outside the src-tauri crate.
            types_file: PathBuf::from("../src/bindings/types.ts"),
            commands_file: PathBuf::from("../src/bindings/commands.ts"),
        },
        naming: NamingConfig::default(),
    };

    Pipeline::new(false).run(&config).expect("generate TypeScript bindings");
}
```

Write outputs outside the watched Rust source directory to avoid retriggering Cargo.
Keep `use_cargo_expand = false` inside `build.rs`. Running Cargo from its own build
script can block on a build lock. Use the CLI as a separate step for macro expansion.

## Configuration (`tauri-codegen.toml`)

The defaults below are written by `init`. When hand-writing a configuration, supply both output paths and `source_dir`. Omitting `exclude` gives an empty exclusion list.

### `[input]` Section
Defines where the generator looks for code.

| Key | Description | Default |
|-----|-------------|---------|
| `source_dir` | Root directory of your Rust source code. | `"src-tauri/src"` |
| `exclude` | Directory or file names to ignore at any depth under `source_dir`. | `["tests", "target"]` |
| `use_cargo_expand` | Enable to discover macro-generated types **and** `#[tauri::command]` functions (requires `cargo-expand` installed). | `false` |
| `cargo_manifest` | Path to `Cargo.toml` for custom target paths and macro expansion. Auto-detected if omitted. | `None` |

### `[output]` Section
Defines where the generated TypeScript files are saved.

| Key | Description | Default |
|-----|-------------|---------|
| `types_file` | Path for generated interfaces/types. | `"src/generated/types.ts"` |
| `commands_file` | Path for generated invoke functions. | `"src/generated/commands.ts"` |

### `[naming]` Section
Customize naming conventions for generated types and functions.

| Key | Description | Default |
|-----|-------------|---------|
| `type_prefix` | Prefix added to all generated interface names (e.g., "I"). | `""` |
| `type_suffix` | Suffix added to all generated interface names (e.g., "DTO"). | `""` |
| `function_prefix` | Prefix for generated command functions. | `""` |
| `function_suffix` | Suffix for generated command functions. | `""` |

## Type Mappings

These mappings describe JSON values sent across Tauri IPC.

| Rust Type | TypeScript Type |
|-----------|-----------------|
| `String`, `&str`, `char` | `string` |
| Rust integer and floating-point types | `number` |
| `bool` | `boolean` |
| `Option<T>` | `T \| null` (default), or optional field `?: T` (with `#[ts(optional)]`) |
| `Vec<T>`, `VecDeque<T>`, sets, slices, fixed arrays | `T[]` |
| `HashMap<K, V>`, `BTreeMap<K, V>` | `Record<K, V>` for string or number keys. Finite enum keys are optional. |
| `Box<T>`, `Arc<T>`, `Rc<T>`, `Cow<'_, T>` | `T` (transparent — matches serde's serialization) |
| `Result<T, E>` | `Promise<T>` as a command result, `{ Ok: T } \| { Err: E }` in serialized data |
| `()` | `void` as a command return, `null` in serialized data |
| `bytes::Bytes` | `number[]` |
| `serde_json::Value` | `unknown` |

TypeScript `number` has limited integer precision. For identifiers or timestamps
outside the safe integer range, use a string representation on the Rust side.
Fixed arrays use their element type without enforcing their length in TypeScript.

### External types

| Rust type | Default TypeScript representation |
|-----------|----------------------------------|
| Chrono `DateTime`, `NaiveDate`, `NaiveDateTime`, `NaiveTime` | `string` |
| `OffsetDateTime`, `PrimitiveDateTime`, `Date`, `Time` | `string` |
| Jiff 1.x `Timestamp`, `ZonedDateTime`, `civil::DateTime`, `civil::Date`, `civil::Time` | `string` |
| `Uuid`, `Url`, `Decimal`, `BigDecimal`, paths and IP addresses | `string` |
| `std::time::Duration` | `{ secs: number; nanos: number }` |

Use qualified Jiff names or import them from `jiff`. Local types named `Timestamp`
or `ZonedDateTime` keep their own shape. Jiff's `timestamp` Serde adapters for
seconds, milliseconds, microseconds and nanoseconds produce `number` with
`required` or `number | null` with `optional`. A bare `Duration` without a
resolvable import retains the legacy numeric mapping.

The generator analyzes Rust syntax. Arbitrary custom serializers and feature-dependent
representations need a matching Rust data transfer type or a client-side conversion.

## Examples

### 1. Basic Command & Struct
**Rust**
```rust
#[derive(Serialize)]
pub struct User {
    pub id: i32,
    pub name: String,
}

#[tauri::command]
async fn get_user(id: i32) -> Result<User, String> { todo!() }
```

**TypeScript output**
```typescript
export interface User {
  id: number;
  name: string;
}

export async function getUser(id: number): Promise<User> {
  return invoke<User>("get_user", { id });
}
```

### 2. Field Naming (Matches Serde JSON)
Field names keep their Rust spelling by default. An explicit `rename` overrides
`rename_all`. Serde handles fields and enum variants differently. For example,
a variant `HTTPServer` becomes `"h_t_t_p_server"` under `snake_case`. Use
`rename_all_fields` for fields inside struct variants. A variant's own
`rename_all` takes precedence.

**Rust**
```rust
#[derive(Serialize)]
pub struct Config {
    #[serde(rename = "API_KEY")]
    pub api_key: String,
    pub retries: i32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct User {
    pub user_id: i32,
    pub first_name: String,
}
```

**TypeScript output**
```typescript
export interface Config {
  API_KEY: string;  // Exact rename
  retries: number;  // No serde attrs → name preserved as-is
}

export interface User {
  userId: number;    // rename_all = "camelCase"
  firstName: string;
}
```

### 3. Enums
Supports various serde representations.

**Rust**
```rust
#[derive(Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Status {
    Active,
    Inactive,
}
```

**TypeScript output**
```typescript
export type Status = "ACTIVE" | "INACTIVE";
```

**Supported `rename_all` values**
- `lowercase`, `UPPERCASE`
- `camelCase`, `PascalCase`
- `snake_case`, `SCREAMING_SNAKE_CASE`
- `kebab-case`, `SCREAMING-KEBAB-CASE`

### 4. Command Arguments Rename
Use `rename_all` on commands to control argument keys in the `invoke` payload.

**Rust**
```rust
#[tauri::command(rename_all = "snake_case")]
fn update_user(user_id: i32, new_email: String) { /* ... */ }
```

**TypeScript output**
```typescript
export async function updateUser(userId: number, newEmail: string): Promise<void> {
  // Arguments are mapped to snake_case in the payload
  return invoke<void>("update_user", { user_id: userId, new_email: newEmail });
}
```

### 5. Optional fields

By default `Option<T>` becomes `T | null`. With `#[serde(default)]`, a property may
also be omitted, yielding `prop?: T | null`. A field with
`#[serde(skip_serializing_if = "Option::is_none")]` becomes `prop?: T`.

`#[ts(optional)]` overrides the generated binding and leaves runtime serialization
unchanged. Register the attribute with `#[derive(TS)]`. Use a normal dependency on
`tauri-ts-generator` for its `TS` re-export or depend directly on
`tauri-ts-generator-derive = "0.1.1"` for the attribute alone.

**Rust**
```rust
use tauri_ts_generator::TS;

#[derive(Serialize, TS)]
pub struct Config {
    pub name: Option<String>,

    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub volume: Option<f32>,
}
```

**TypeScript output**
```typescript
export interface Config {
  name: string | null;      // Default behavior
  volume?: number; // With #[ts(optional)]
}
```

### 6. Skipping Fields
The generator excludes `#[serde(skip)]` fields and variants. It keeps fields that
use `skip_serializing` or `skip_deserializing` because they still participate in
one direction. For different request and response shapes, declare separate Rust
types. A directional rename uses the serialization name when one is present.

**Rust**
```rust
#[derive(Serialize)]
pub struct User {
    pub id: i32,
    pub name: String,
    #[serde(skip)]
    pub internal_cache: Vec<u8>,  // Excluded from TypeScript
    #[serde(skip_serializing)]
    pub password_hash: String,    // Kept in TypeScript (needed for input)
}
```

**TypeScript output**
```typescript
export interface User {
  id: number;
  name: string;
  password_hash: string;  // skip_serializing fields are kept
  // internal_cache is excluded due to #[serde(skip)]
}
```

### 7. Serde Flatten (Intersection Types)
Use `#[serde(flatten)]` to embed one struct's fields into another. The generator produces TypeScript intersection types.

**Rust**
```rust
#[derive(Serialize)]
pub struct Address {
    pub city: String,
    pub country: String,
}

#[derive(Serialize)]
pub struct User {
    pub name: String,
    #[serde(flatten)]
    pub address: Address,
}
```

**TypeScript output**
```typescript
export interface Address {
  city: string;
  country: string;
}

export type User = {
  name: string;
} & Address;
```

A flattened string map shares its index signature with the named fields.
The generated index includes those fields' value types so that the named
properties can be assigned in TypeScript.

## CLI reference

```bash
tauri-ts-generator init [--output <PATH>] [--force]
tauri-ts-generator generate [--config <PATH>] [--verbose]
tauri-ts-generator --version
```

## Checking a local build

From the repository root, run the Rust tests and compile the example TypeScript
client. The last command verifies invocation payloads and an event round trip
with Tauri's mock IPC.

```sh
cargo test --workspace --locked -j 2 -- --test-threads=2
cd tests/tsc
npm ci --ignore-scripts
cargo run --locked -j 2 --release --bin tauri-ts-generator -- generate
npx --no-install tsc --noEmit
npx --no-install tsc --module commonjs --moduleResolution node
node invoke.cjs
```

## License
MIT
