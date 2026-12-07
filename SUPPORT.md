# Getting help

## Where to ask

- **Questions and ideas:** open an
  [issue](https://github.com/surya-koritala/Starlings/issues/new/choose) with
  the Question or Feature request template.
- **Bugs:** open an [issue](https://github.com/surya-koritala/Starlings/issues/new/choose)
  with the bug template: the version (`starlings --version`), OS and
  architecture, the provider and model, and the smallest steps that show it.
- **Security problems:** never in public. Follow [SECURITY.md](SECURITY.md).

## What to expect

Starlings is maintained by a small team in their own time. Maintainers aim to
reply to new issues within **7 days**; this is a target, not a
contract. Security reports follow the response times in
[SECURITY.md](SECURITY.md). How long each release line is supported is in
[docs/SUPPORT_POLICY.md](docs/SUPPORT_POLICY.md).

## What is not supported

- Any capability whose row in [docs/capabilities.toml](docs/capabilities.toml)
  is below `production-qualified`. Its `limitations` field says what has not
  been proven; reports about those gaps are welcome as issues but are not
  support requests.
- Platforms and artifacts not listed as published in
  [docs/SUPPORTED_PLATFORMS.md](docs/SUPPORTED_PLATFORMS.md), including the
  desktop installers until they are published.
- Releases outside the support window in
  [docs/SUPPORT_POLICY.md](docs/SUPPORT_POLICY.md).
- The quality of answers from a model provider: Starlings governs what an
  agent may do, not how well a model reasons.
