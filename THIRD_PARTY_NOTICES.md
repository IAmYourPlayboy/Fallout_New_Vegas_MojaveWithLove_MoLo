# Third-Party Notices

`#MojaveWithLove` (`MoLo`) is an original companion platform and runtime enhancement framework for *Fallout: New Vegas*. It contains zero copyrighted Bethesda Softworks / Obsidian Entertainment / ZeniMax Media binaries or game assets.

The following open-source third-party libraries and toolchains are used under their respective permissive/compatible licenses:

| Component | License | Usage |
| :--- | :--- | :--- |
| Tauri v2 (`tauri`, `tauri-build`, `tauri-plugin-dialog`) | MIT / Apache-2.0 | Desktop application framework |
| React & React DOM | MIT | Launcher UI rendering |
| Vite & Vitest | MIT | Frontend bundling and testing |
| `windows` (`windows-rs`) | MIT / Apache-2.0 | Windows API bindings for Rust |
| `tokio` | MIT | Async runtime & Windows Named Pipe server |
| `serde` / `serde_json` | MIT / Apache-2.0 | JSON serialization |
| `sha2` | MIT / Apache-2.0 | SHA-256 executable fingerprinting |
| `uuid` | MIT / Apache-2.0 | Session ID generation |
| `thiserror` | MIT / Apache-2.0 | Typed domain error definitions |
| `nlohmann/json` | MIT | C++20 JSON serialization for `MoLo.Core.dll` |
| `Catch2` | BSL-1.0 | C++20 unit testing framework |

Full license texts are distributed with each package manager registry (`Cargo.toml`, `package.json`, `core/CMakeLists.txt`).
