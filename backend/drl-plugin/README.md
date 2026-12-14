# drl-plugin

Backends in Rust for [DeckyReloaded](https://github.com/DeckyReloaded/decky-reloaded) plugins. The same plugin ZIP
also runs on Decky Loader: there the plugin's `main.py` (the `shim/main.py` of this crate) starts the program and
relays to it.

```toml
[dependencies]
drl-plugin = "0.1.0-rc.1"
```

```rust,no_run
use drl_plugin::{Plugin, json};

fn main() {
    Plugin::new()
        .method("add", |args| async move {
            Ok(json!(args[0].as_i64().unwrap_or(0) + args[1].as_i64().unwrap_or(0)))
        })
        .run()
}
```

The panel calls the methods with `callable` from `@decky/api`, as it would a Python backend.

- Guide: [Rust plugins](https://github.com/DeckyReloaded/decky-reloaded/blob/main/docs/plugins/rust.md)
- Template: [rust-plugin-template](https://github.com/DeckyReloaded/rust-plugin-template)
- API: [docs.rs/drl-plugin](https://docs.rs/drl-plugin)

Keep the plugin's `main.py` equal to `shim/main.py` of the `drl-plugin` version you build with.

The crate turns on `serde_json`'s `preserve_order`, so settings keep the order of their keys as Decky writes them;
it applies to every `serde_json` map in the plugin.

Rust 1.89 or later.

## License

MIT or Apache-2.0, at your option ([LICENSE-MIT](LICENSE-MIT), [LICENSE-APACHE](LICENSE-APACHE)). DeckyReloaded
itself is GPL-2.0.
