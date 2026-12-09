<h1 align="center">Starlings</h1>

<p align="center"><strong>Run AI agents on any model, with every action checked before it happens.</strong></p>

<p align="center">
  <a href="https://github.com/surya-koritala/Starlings/actions"><img alt="CI" src="https://github.com/surya-koritala/Starlings/actions/workflows/ci.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="License: Apache 2.0" src="https://img.shields.io/badge/License-Apache_2.0-green.svg"></a>
</p>

Starlings is an open-source agent runtime written in Rust. You give it a task; an agent reads, edits files, runs commands
and searches the web to do it. Every tool call goes through one permission check and each turn leaves a signed record.

Two security modes ([docs/SECURITY_MODES.md](docs/SECURITY_MODES.md)): **open**, the default of the CLI, chat, desktop
app, gateway and jobs, offers every tool with no approval prompts and runs commands on your machine with your
permissions, so the model has your full machine access; **guarded** (`--guarded`, the default of `starlings-server`)
keeps permission profiles, approvals and the process sandbox. Neither mode limits how much work the model does unless
you set a limit.

It works with any model endpoint: [Glyd](https://github.com/surya-koritala/Glyd), llama.cpp, Ollama, vLLM, OpenRouter,
OpenAI, Anthropic and others. It does not run models itself.

## Get started

```bash
curl -fsSL https://raw.githubusercontent.com/surya-koritala/Starlings/main/scripts/install.sh | sh
starlings models                                   # check the model endpoint
starlings                                          # chat in this directory
starlings -c "summarize this project"              # one task
starlings --orchestrate                            # research, plan, then wait for your approval
```

On Windows: `irm https://raw.githubusercontent.com/surya-koritala/Starlings/main/scripts/install.ps1 | iex`.
[docs/INSTALL.md](docs/INSTALL.md) covers the preview channel, `starlings update`, `starlings uninstall`, the
container image, Nix and building from source (`cargo install --locked --path crates/cli`, Rust 1.97+).
[docs/QUICKSTART.md](docs/QUICKSTART.md) shows how to point it at each model endpoint.
[docs/PROVIDERS.md](docs/PROVIDERS.md) and [docs/SUPPORTED_PLATFORMS.md](docs/SUPPORTED_PLATFORMS.md) list what is
supported and tested; [docs/capabilities.toml](docs/capabilities.toml) records how mature each feature is
([status table](docs/CAPABILITY_STATUS.md)).

Stable releases and preview builds tagged after v0.3.0 attach prebuilt CLI archives for Linux, macOS and Windows,
checksums, signatures and SBOMs, and publish a container image;
[docs/SUPPORTED_PLATFORMS.md](docs/SUPPORTED_PLATFORMS.md#verify-a-published-release) shows how to verify them. Releases
v0.1.0 to v0.3.0 have no binaries; until a stable release with binaries exists, install the newest preview build
with `| sh -s -- --channel preview`, or build from source. Desktop installers are not published yet.

## Development

```bash
cargo test --workspace --exclude tauri-app
cargo run --package os-benchmark --bin os-benchmark
```

See [CONTRIBUTING.md](CONTRIBUTING.md) and [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## License

Apache-2.0 ([LICENSE](LICENSE), [NOTICE](NOTICE)). Releases up to v0.3.0 were published as AI Agent OS under AGPL-3.0-only.
