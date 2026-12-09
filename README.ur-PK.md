<h1 align="center">Starlings</h1>

<p align="center" dir="rtl"><sub>یہ مشینی ترجمہ ہے اور کسی مادری زبان بولنے والے کے جائزے کا منتظر ہے۔ انگریزی اصل متن کے لیے <a href="README.md">README.md</a> دیکھیں۔</sub></p>

<p align="center" dir="rtl"><strong>کسی بھی ماڈل پر AI ایجنٹس چلائیں، اور ہر عمل کی ہونے سے پہلے جانچ ہو۔</strong></p>

<p align="center">
  <a href="https://github.com/surya-koritala/Starlings/actions"><img alt="CI" src="https://github.com/surya-koritala/Starlings/actions/workflows/ci.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="License: Apache 2.0" src="https://img.shields.io/badge/License-Apache_2.0-green.svg"></a>
</p>

<div dir="rtl">

Starlings ایک اوپن سورس ایجنٹ رن ٹائم ہے جو Rust میں لکھا گیا ہے۔ آپ اسے ایک کام دیتے ہیں؛ ایجنٹ اسے پورا کرنے کے لیے فائلیں پڑھتا اور ان میں ترمیم کرتا ہے، کمانڈز چلاتا ہے اور ویب پر تلاش کرتا ہے۔ ایجنٹ کو کیا کرنے کی اجازت ہے، یہ ماڈل نہیں بلکہ Starlings طے کرتا ہے: ہر ٹول کال ایک ہی اجازت کی جانچ سے گزرتی ہے، خطرناک مراحل آپ کی منظوری کا انتظار کرتے ہیں، اور ہر ٹرن ایک دستخط شدہ ریکارڈ چھوڑتا ہے۔

یہ کسی بھی ماڈل اینڈ پوائنٹ کے ساتھ کام کرتا ہے: [Glyd](https://github.com/surya-koritala/Glyd)، llama.cpp، Ollama، vLLM، OpenRouter، OpenAI، Anthropic اور دیگر۔ یہ خود ماڈل نہیں چلاتا۔

## شروع کریں

</div>

```bash
curl -fsSL https://raw.githubusercontent.com/surya-koritala/Starlings/main/scripts/install.sh | sh
starlings models                                   # ماڈل اینڈ پوائنٹ کی جانچ کریں
starlings                                          # اسی ڈائریکٹری میں چیٹ کریں
starlings -c "summarize this project"              # ایک کام
starlings --orchestrate                            # تحقیق کریں، منصوبہ بنائیں، پھر آپ کی منظوری کا انتظار کریں
```

<div dir="rtl">

ونڈوز پر: `irm https://raw.githubusercontent.com/surya-koritala/Starlings/main/scripts/install.ps1 | iex`۔ [docs/INSTALL.md](docs/INSTALL.md) میں پریویو چینل، `starlings update`، `starlings uninstall`، کنٹینر امیج، Nix اور سورس سے بنانے (`cargo install --locked --path crates/cli`، Rust 1.97+) کی تفصیل ہے۔ [docs/QUICKSTART.md](docs/QUICKSTART.md) بتاتا ہے کہ اسے ہر ماڈل اینڈ پوائنٹ کی طرف کیسے لگایا جائے۔ [docs/PROVIDERS.md](docs/PROVIDERS.md) اور [docs/SUPPORTED_PLATFORMS.md](docs/SUPPORTED_PLATFORMS.md) میں وہ سب درج ہے جو سپورٹڈ اور ٹیسٹڈ ہے؛ [docs/capabilities.toml](docs/capabilities.toml) ریکارڈ کرتا ہے کہ ہر فیچر کتنا پختہ ہے ([اسٹیٹس ٹیبل](docs/CAPABILITY_STATUS.md))۔

v0.3.0 کے بعد ٹیگ کیے گئے مستحکم ریلیزز اور پریویو بلڈز کے ساتھ Linux، macOS اور Windows کے لیے پہلے سے بنے ہوئے CLI آرکائیوز، چیک سمز، دستخط اور SBOMs منسلک ہوتے ہیں، اور ایک کنٹینر امیج شائع کی جاتی ہے؛ انہیں جانچنے کا طریقہ [docs/SUPPORTED_PLATFORMS.md](docs/SUPPORTED_PLATFORMS.md#verify-a-published-release) میں ہے۔ ریلیزز v0.1.0 سے v0.3.0 میں بائنریز نہیں ہیں؛ جب تک بائنریز کے ساتھ مستحکم ریلیز موجود نہیں ہوتی، تازہ ترین پریویو بلڈ `| sh -s -- --channel preview` کے ساتھ انسٹال کریں، یا سورس سے بنائیں۔ ڈیسک ٹاپ انسٹالرز ابھی شائع نہیں کیے گئے۔

## ڈیولپمنٹ

</div>

```bash
cargo test --workspace --exclude tauri-app
cargo run --package os-benchmark --bin os-benchmark
```

<div dir="rtl">

[CONTRIBUTING.md](CONTRIBUTING.md) اور [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) دیکھیں۔

## لائسنس

Apache-2.0 ([LICENSE](LICENSE)، [NOTICE](NOTICE))۔ v0.3.0 تک کی ریلیزز AI Agent OS کے نام سے AGPL-3.0-only کے تحت شائع ہوئیں۔

</div>
