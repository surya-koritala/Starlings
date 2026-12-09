<h1 align="center">Starlings</h1>

<p align="center"><sub>本文为机器翻译，尚待母语者审阅。英文原文请见 <a href="README.md">README.md</a>。</sub></p>

<p align="center"><strong>在任意模型上运行 AI 智能体，每个操作在执行前都会经过检查。</strong></p>

<p align="center">
  <a href="https://github.com/surya-koritala/Starlings/actions"><img alt="CI" src="https://github.com/surya-koritala/Starlings/actions/workflows/ci.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="License: Apache 2.0" src="https://img.shields.io/badge/License-Apache_2.0-green.svg"></a>
</p>

Starlings 是一个用 Rust 编写的开源智能体运行时。你交给它一项任务，智能体就会读取和编辑文件、运行命令、搜索网页来完成它。决定智能体可以做什么的是 Starlings，而不是模型：每一次工具调用都要经过同一道权限检查，有风险的步骤会等待你的批准，每个回合都会留下一份签名记录。

它可以对接任何模型端点：[Glyd](https://github.com/surya-koritala/Glyd)、llama.cpp、Ollama、vLLM、OpenRouter、OpenAI、Anthropic 等。它本身不运行模型。

## 开始使用

```bash
curl -fsSL https://raw.githubusercontent.com/surya-koritala/Starlings/main/scripts/install.sh | sh
starlings models                                   # 检查模型端点
starlings                                          # 在当前目录中聊天
starlings -c "summarize this project"              # 执行单个任务
starlings --orchestrate                            # 先调研、制定计划，再等待你的批准
```

在 Windows 上：`irm https://raw.githubusercontent.com/surya-koritala/Starlings/main/scripts/install.ps1 | iex`。[docs/INSTALL.md](docs/INSTALL.md) 介绍了预览通道、`starlings update`、`starlings uninstall`、容器镜像、Nix，以及从源码构建（`cargo install --locked --path crates/cli`，Rust 1.97+）。[docs/QUICKSTART.md](docs/QUICKSTART.md) 说明了如何让它连接到各个模型端点。[docs/PROVIDERS.md](docs/PROVIDERS.md) 和 [docs/SUPPORTED_PLATFORMS.md](docs/SUPPORTED_PLATFORMS.md) 列出了受支持和已测试的内容；[docs/capabilities.toml](docs/capabilities.toml) 记录了每个功能的成熟程度（[状态表](docs/CAPABILITY_STATUS.md)）。

v0.3.0 之后打标签的稳定版本和预览构建，会附带适用于 Linux、macOS 和 Windows 的预编译 CLI 压缩包、校验和、签名和 SBOM，并发布容器镜像；[docs/SUPPORTED_PLATFORMS.md](docs/SUPPORTED_PLATFORMS.md#verify-a-published-release) 说明了如何验证它们。v0.1.0 到 v0.3.0 的版本没有二进制文件；在出现带二进制文件的稳定版本之前，请用 `| sh -s -- --channel preview` 安装最新的预览构建，或从源码构建。桌面安装程序尚未发布。

## 开发

```bash
cargo test --workspace --exclude tauri-app
cargo run --package os-benchmark --bin os-benchmark
```

参见 [CONTRIBUTING.md](CONTRIBUTING.md) 和 [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)。

## 许可证

Apache-2.0（[LICENSE](LICENSE)、[NOTICE](NOTICE)）。截至 v0.3.0 的版本以 AI Agent OS 之名发布，采用 AGPL-3.0-only 许可。
