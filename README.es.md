<h1 align="center">Starlings</h1>

<p align="center"><em>Esta es una traducción automática, pendiente de revisión por un hablante nativo. Consulta el original en inglés: <a href="README.md">README.md</a>.</em></p>

<p align="center"><strong>Ejecuta agentes de IA sobre cualquier modelo, con cada acción comprobada antes de que ocurra.</strong></p>

<p align="center">
  <a href="https://github.com/surya-koritala/Starlings/actions"><img alt="CI" src="https://github.com/surya-koritala/Starlings/actions/workflows/ci.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="License: Apache 2.0" src="https://img.shields.io/badge/License-Apache_2.0-green.svg"></a>
</p>

Starlings es un entorno de ejecución de agentes de código abierto escrito en Rust. Le das una tarea; un agente lee, edita archivos, ejecuta comandos
y busca en la web para llevarla a cabo. Starlings decide lo que el agente puede hacer, no el modelo: cada llamada a una herramienta pasa
por una única comprobación de permisos, los pasos de riesgo esperan tu aprobación y cada turno deja un registro firmado.

Funciona con cualquier endpoint de modelo: [Glyd](https://github.com/surya-koritala/Glyd), llama.cpp, Ollama, vLLM, OpenRouter,
OpenAI, Anthropic y otros. No ejecuta modelos por sí mismo.

## Primeros pasos

```bash
curl -fsSL https://raw.githubusercontent.com/surya-koritala/Starlings/main/scripts/install.sh | sh
starlings models                                   # check the model endpoint
starlings                                          # chat in this directory
starlings -c "summarize this project"              # one task
starlings --orchestrate                            # research, plan, then wait for your approval
```

En Windows: `irm https://raw.githubusercontent.com/surya-koritala/Starlings/main/scripts/install.ps1 | iex`.
[docs/INSTALL.md](docs/INSTALL.md) cubre el canal de vista previa, `starlings update`, `starlings uninstall`, la
imagen de contenedor, Nix y la compilación desde el código fuente (`cargo install --locked --path crates/cli`, Rust 1.97+).
[docs/QUICKSTART.md](docs/QUICKSTART.md) explica cómo apuntarlo a cada endpoint de modelo.
[docs/PROVIDERS.md](docs/PROVIDERS.md) y [docs/SUPPORTED_PLATFORMS.md](docs/SUPPORTED_PLATFORMS.md) enumeran lo que está
soportado y probado; [docs/capabilities.toml](docs/capabilities.toml) registra el grado de madurez de cada función
([tabla de estado](docs/CAPABILITY_STATUS.md)).

Las versiones estables y las compilaciones de vista previa etiquetadas después de v0.3.0 incluyen archivos de la CLI ya compilados para Linux, macOS y Windows,
sumas de verificación, firmas y SBOM, y publican una imagen de contenedor;
[docs/SUPPORTED_PLATFORMS.md](docs/SUPPORTED_PLATFORMS.md#verify-a-published-release) explica cómo verificarlos. Las versiones
v0.1.0 a v0.3.0 no tienen binarios; hasta que exista una versión estable con binarios, instala la compilación de vista previa más reciente
con `| sh -s -- --channel preview`, o compila desde el código fuente. Los instaladores de escritorio aún no se publican.

## Desarrollo

```bash
cargo test --workspace --exclude tauri-app
cargo run --package os-benchmark --bin os-benchmark
```

Consulta [CONTRIBUTING.md](CONTRIBUTING.md) y [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Licencia

Apache-2.0 ([LICENSE](LICENSE), [NOTICE](NOTICE)). Las versiones hasta v0.3.0 se publicaron como AI Agent OS bajo AGPL-3.0-only.
