# uwsm (Rust)

Native Rust port of [uwsm](https://github.com/Vladimir-csp/uwsm), the Universal Wayland Session Manager, by Vladimir-csp. Based on upstream `v0.27.2-6-gb1881e5`, MIT licensed.

- Same CLI, units and behavior as the Python version. Intended differences are listed in [docs/deviations.md](docs/deviations.md).
- No Python, pyxdg or dbus-python at runtime.
- Shell parts (env preparation, plugins, helper scripts) are unchanged.

## Build and install

```sh
cargo xtask install --prefix /usr --destdir "$pkgdir"
```

Run `cargo xtask install --help` for options (they mirror the old meson options). Man pages need `scdoc`, or pass `--no-man-pages`.

## Development

```sh
cargo xtask lint
cargo xtask test
```
