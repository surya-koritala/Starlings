---
name: web-performance-audit
description: Measure a web page's loading and responsiveness, find the largest costs and rank fixes by gain.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [run_command, write_file]
---

# Web performance audit

Measure how a page loads and responds, trace the time to specific resources and code, and recommend the few changes that matter most.

## Procedure

1. Fix the scope with the user: which pages, on which device class and network conditions, and what counts as good. Use the project's performance budget when its guides (AGENTS.md, CONTRIBUTING.md) define one; otherwise use the published thresholds for the Core Web Vitals.
2. Ask whether field data from real users exists. Field data shows what users experience; laboratory runs explain why. Keep the two apart in the report.
3. Measure in the laboratory with an installed auditing tool or headless browser through `run_command`: a production build, throttled network and processor, a cold cache, and at least three runs, taking the median. Save the raw reports.
4. Record the baseline: time to first byte, first contentful paint, largest contentful paint, layout shift, total blocking time or interaction delay, and the request count and transferred bytes by resource type.
5. Explain the largest contentful paint by splitting it into its parts: server response time, the delay before the key resource starts loading, its download time, and the delay before it renders. Name the element concerned.
6. Inspect the network. Use `http_get` or a command-line client for the response headers of the main document and the heaviest resources:
   - compression enabled for text resources;
   - cache lifetimes, with long lifetimes on fingerprinted files;
   - the protocol version, and redirects on the way to the page;
   - images in a modern format, sized to their display size and lazily loaded below the fold;
   - fonts preloaded and set to show fallback text while loading.
7. Inspect what blocks rendering: stylesheets and synchronous scripts in the document head, and third-party tags. Note what each third party costs in bytes and main-thread time.
8. Inspect the script cost: run the bundler's analysis output with `run_command` to find the largest modules, duplicated libraries, and code shipped to every page but used on few.
9. Explain layout shift by finding the elements that move: images and embeds without reserved dimensions, content inserted above existing content, and late-loading fonts.
10. Rank the candidate fixes by expected gain on the measured metrics against effort, and tie each to the measurement that motivates it.
11. Write the report with `write_file` when asked: conditions, baseline, findings with evidence, ranked fixes, and how to re-measure. When a fix is applied, repeat step 3 under identical conditions and report the change.

## Pitfalls

- Do not measure a development build — unminified code and development servers give numbers unrelated to production.
- Do not conclude from a single run — variance between runs is often larger than the effect being judged.
- Do not test only on a fast machine and connection — most users have slower devices than developers.
- Do not optimise a metric that is already good while a poor one remains — rank by what users feel.
- Do not chase an audit score — the score is a summary, and gaming it can worsen real experience.
- Never load-test or repeatedly crawl a site the user does not own or operate — it can degrade someone else's service.
- Do not recommend removing a third-party tag without naming its owner — someone depends on it for analytics or revenue.
