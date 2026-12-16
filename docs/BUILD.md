# Build & Packaging Instructions

## Prerequisites (Windows x64)

- **Rust Toolchain:** Rust `1.85+` (verified with `rustc 1.100.1` / `cargo 1.100.1`, target `x86_64-pc-windows-msvc`).
- **Linker & Windows SDK:** Visual Studio Build Tools (`MSVC x64` build tools with `link.exe` and Windows 10/11 SDK).
- **PowerShell:** Windows PowerShell 5.1+ (for packaging and benchmark scripts).

## Development & Verification Commands

```powershell
# Compile-check entire workspace
cargo check --workspace

# Run all automated unit and integration tests (uses MockHardwareBackend & MockPowerProvider)
cargo test --workspace

# Run strict linter check across all crates and test targets
cargo clippy --workspace --all-targets -- -D warnings

# Inspect dependency graph
cargo tree -p ryzentunerz-core --depth 2
cargo tree -p ryzentunerz-ui --depth 1
```

> **Safety Note:** Automated tests and `cargo test` never execute real hardware SMU mutations (`libryzenadj.dll` writes) or modify host Windows power plans.

---

## Release Build

Workspace release profile (`Cargo.toml`):
- `opt-level = "z"` (optimize for binary size)
- `lto = true` (fat link-time optimization)
- `strip = true` (strip debug symbols)
- `codegen-units = 1`
- `panic = "abort"`

Build optimized binaries:
```powershell
cargo build --release --workspace
```

Outputs:
- `target\release\ryzentunerz.exe` (Background Core + Native Tray)
- `target\release\ryzentunerz-ui.exe` (On-demand Configuration GUI)

---

## Portable Distribution Packaging

Create a self-contained portable folder at `dist\RyzenTunerz-portable\`:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\package-portable.ps1
```

If binaries are already built:
```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\package-portable.ps1 -SkipBuild
```

To enable live SMU hardware tuning in the portable package, copy a compatible `libryzenadj.dll` into `dist\RyzenTunerz-portable\libs\` (or next to `ryzentunerz.exe`).

For portable configuration persistence (`ryzentunerz.toml` next to `ryzentunerz.exe` instead of `%APPDATA%\RyzenTunerz\config.toml`), copy `config.example.toml` to `ryzentunerz.toml` or launch with `--portable`.

---

## Running Benchmarks Safely

Run the safe `--mock` benchmark script (never modifies host hardware or Windows power settings):

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\benchmark.ps1 -IdleSeconds 15
```
