# Helping with Rlight

Thanks for having a look! Rlight is young, so even a short bug report helps a lot.

## A page comes out wrong

That's the most useful thing you can tell me. Please [open an issue](https://github.com/reverseSHA256/Rlight/issues/new) with

- the address of the page,
- the command you ran, or a few lines of your script,
- what you got and what you expected, for example what Chrome shows,
- your system and the output of `rlight version`.

`--log-level warn` often shows the reason, so add what it prints. Leave out passwords, cookies and tokens.

## You found a security problem

Please don't write it in a public issue. Use [Report a vulnerability](https://github.com/reverseSHA256/Rlight/security/advisories/new) instead, so it can be fixed first.

## You want to change the code

For something small, just send a pull request. For anything bigger, open an issue first and say what you have in mind. That way nobody works for nothing.

```bash
git clone https://github.com/reverseSHA256/Rlight
cd Rlight
cargo build --profile fast                      # a quick build, ends up in target/fast/rlight
cargo test --workspace --profile fast --locked  # all tests
tools/build.sh                                  # the real build, ends up in target/release/rlight
```

### Where things are

| Folder | What it does |
|---|---|
| `crates/rlight` | the program and its commands |
| `crates/rl-engine` | runs pages: V8, the web APIs (`src/js`), loading, timers |
| `crates/rl-dom` | HTML parser, DOM, selectors, Markdown and text output |
| `crates/rl-net` | HTTP, cookies, cache, proxies, ad blocking |
| `crates/rl-layout` | CSS, layout, screenshots, PDF |
| `crates/rl-cdp` | the server for Puppeteer, Playwright and Selenium |
| `crates/rl-mcp` | the MCP server |
| `crates/rl-agent` | scripts and the agent |
| `vendor/html5ever` | a copy of html5ever with one fix |

### What makes a change easy to accept

- It does one thing, and it comes with a test that fails without it.
- It never says something worked when it didn't. An honest error is better than a wrong result.
- If it's about speed, show the numbers before and after, and that the pages still come out right.
- It leaves the formatting of other lines alone. The code isn't formatted with `cargo fmt`, so please don't run it over whole files.

Things that won't get in: solving CAPTCHAs, and tricks to get past bot protection.

### License

Rlight uses the [PolyForm Shield license](LICENSE). When you send a change, you agree that it's published under the same license.
