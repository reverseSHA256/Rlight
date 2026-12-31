<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/logo-dark.svg">
    <img src="assets/logo-light.svg" alt="Rlight, a headless browser written in Rust" width="260">
  </picture>
</p>

<p align="center"><b>A fast, lightweight headless browser for web scraping and AI agents.</b><br>Written in Rust. One program, no Chrome.</p>

<p align="center">
  <a href="https://github.com/reverseSHA256/Rlight/releases/latest"><img src="https://img.shields.io/github/v/release/reverseSHA256/Rlight?label=release&color=d9541e" alt="Latest release"></a>
  <img src="https://img.shields.io/badge/written_in-Rust-d9541e" alt="Written in Rust">
  <img src="https://img.shields.io/badge/MCP-63_tools-d9541e" alt="MCP, 63 tools">
  <img src="https://img.shields.io/badge/works_with-Puppeteer_%7C_Playwright_%7C_Selenium-555" alt="Works with Puppeteer, Playwright and Selenium">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-PolyForm_Shield-555" alt="License: PolyForm Shield"></a>
</p>

<p align="center">
  <a href="#get-it">Get it</a> &nbsp;·&nbsp;
  <a href="#try-it">Try it</a> &nbsp;·&nbsp;
  <a href="#use-it-with-an-ai-agent">AI agents</a> &nbsp;·&nbsp;
  <a href="#use-it-with-puppeteer-or-playwright">Puppeteer and Playwright</a> &nbsp;·&nbsp;
  <a href="#use-it-with-docker">Docker</a> &nbsp;·&nbsp;
  <a href="docs/guide/README.md"><b>Guide</b></a> &nbsp;·&nbsp;
  <a href="#how-fast-is-it">Speed</a> &nbsp;·&nbsp;
  <a href="#what-it-cant-do">Limits</a>
</p>

<p align="center"><img src="assets/benchmark.png" alt="Speed test with plain pages. With 200 pages at once Rlight is the fastest and lightest: Blood Browser takes 1.5 times as long and 4.3 times the memory, Obscura 3.5 and 2.2 times, Lightpanda 1.4 and 2.6 times. One page takes Rlight 35 ms and 9 MB, Chrome 363 ms and 409 MB." width="800"></p>

Many pages are empty until their JavaScript runs. `curl` can't read those, and starting Chrome for each one is slow and eats memory. Rlight runs the JavaScript, gives you the finished page and is gone again.

<div align="center">

| **35 ms** | **9 MB** | **0.07 s** | **63** |
|:---:|:---:|:---:|:---:|
| to start and load a plain page.<br>Chrome takes 363 ms. | of memory for that page.<br>Chrome takes 409 MB. | for 200 plain pages<br>loaded at once. | tools for AI agents<br>in the MCP server. |

</div>

## Why I made it

I wanted a browser that is free, starts fast and doesn't need 400 MB of RAM to read one web page. So Rlight isn't based on Chrome or any other browser. V8 runs the JavaScript and html5ever parses the HTML. The rest, like the DOM, the web APIs, layout and the servers, is written for this project.

| What you get | |
|---|---|
| **Clean content** | HTML, Markdown, plain text, links, JSON-LD, screenshots and PDF |
| **Many pages at once** | give it a list of addresses and get one JSON line for each |
| **Real actions** | click, type, fill in forms, log in, scroll, download, work with several tabs |
| **Your choice of tool** | command line, MCP, Puppeteer, Playwright, Selenium or a small script |
| **Network settings** | HTTP and SOCKS5 proxies, cookies, own headers, ad block lists, `robots.txt` |
| **Honest answers** | a click that did nothing says `no_effect`, and a 404 is an error, not content |

Rlight is young. Many sites work, some don't. Have a look at [what it can't do](#what-it-cant-do) before you build something on it.

## Get it

| System | Download |
|---|---|
| Mac with Apple silicon, macOS 15 or newer | [rlight-macos-arm64.tar.gz](https://github.com/reverseSHA256/Rlight/releases/latest/download/rlight-macos-arm64.tar.gz) |
| Linux on Intel or AMD | [rlight-linux-x64.tar.gz](https://github.com/reverseSHA256/Rlight/releases/latest/download/rlight-linux-x64.tar.gz) |
| Linux on ARM | [rlight-linux-arm64.tar.gz](https://github.com/reverseSHA256/Rlight/releases/latest/download/rlight-linux-arm64.tar.gz) |
| Windows on Intel or AMD | [rlight-windows-x64.zip](https://github.com/reverseSHA256/Rlight/releases/latest/download/rlight-windows-x64.zip) |
| Docker | `ghcr.io/reversesha256/rlight`, see [Use it with Docker](#use-it-with-docker) |

Or in one go, here for a Mac:

```bash
curl -L https://github.com/reverseSHA256/Rlight/releases/latest/download/rlight-macos-arm64.tar.gz | tar -xz
./rlight-macos-arm64/rlight fetch https://example.com --dump markdown
```

On a Mac, `curl` is the better way: the program isn't signed by Apple, and macOS blocks it when it comes from a web browser. The Linux files run on Ubuntu 22.04, Debian 12 and newer. All files and their checksums are on the [release page](https://github.com/reverseSHA256/Rlight/releases/latest).

To use it from everywhere, copy the program into a folder of your `PATH`, for example `~/.local/bin`.

<details>
<summary>Build it yourself</summary>

You need Git, the current stable [Rust](https://rustup.rs) and a C++ compiler. On a Mac, `xcode-select --install` gives you the compiler. On Ubuntu or Debian it's the package `build-essential`.

```bash
git clone https://github.com/reverseSHA256/Rlight
cd Rlight
tools/build.sh
```

You end up with `target/release/rlight`. The first build takes 2 to 4 minutes on a fast computer and needs about 3 GB of disk space. On Windows, run the script in Git Bash.

</details>

## Try it

```bash
# a page as Markdown, or only its links
rlight fetch https://example.com --dump markdown
rlight fetch https://example.com --dump links

# run some JavaScript in the page and print the result
rlight fetch https://quotes.toscrape.com/js/ --eval "document.querySelectorAll('.quote').length"

# print the text and save a picture
rlight fetch https://example.com --dump text --screenshot page.png

# lots of pages, one JSON line for each
rlight scrape --file urls.txt --eval "document.title"

# name, price, currency and stock of a product page
rlight product https://books.toscrape.com/catalogue/a-light-in-the-attic_1000/index.html
```

`rlight help fetch` shows everything else, like waiting for an element, proxies, cookies and PDF. The [guide](docs/guide/command-line.md) explains it step by step. If `product` can't find everything and Chrome is installed, it asks Chrome too. `--engine rlight` turns that off.

## Use it with an AI agent

`rlight mcp` is an MCP server. Add it to your client like this:

```json
{
  "mcpServers": {
    "rlight": {
      "command": "/path/to/rlight",
      "args": ["mcp"]
    }
  }
}
```

Your agent can then open pages, read them, click, type, fill in forms, log in, switch tabs and take screenshots. If 63 tools are too many for your model, `rlight mcp --slim` offers the 12 most useful ones. The guide has [the whole list](docs/guide/ai-agents.md#all-tools).

Agents get lost when a tool says "done" and nothing happened. So after a click, Rlight checks whether the page changed and tells the agent what it saw:

```text
no_effect: clicked <span.text> at (640, 142), but nothing changed: ...

Clicked <a> "Next →" at (1168.5, 541.8): the page went to https://quotes.toscrape.com/js/page/2/ ...
```

There is also `rlight agent`, which lets a language model drive the browser from your terminal. It takes your own API key from the environment, or a local model through `--base-url`.

## Use it with Puppeteer or Playwright

Start the server:

```bash
rlight serve --port 9222
```

Then connect to it instead of launching Chrome. The rest of your code stays the same:

```js
import puppeteer from 'puppeteer-core';

const browser = await puppeteer.connect({ browserURL: 'http://127.0.0.1:9222' });
const page = await browser.newPage();
await page.goto('https://quotes.toscrape.com/js/');
console.log(await page.$$eval('.quote .text', q => q.map(e => e.textContent)));
await browser.disconnect();
```

In Playwright it's `chromium.connectOverCDP('http://127.0.0.1:9222')`. Selenium and other WebDriver clients can use the same port. [Examples for all three](docs/guide/puppeteer-playwright-selenium.md) are in the guide.

## Write a script

For small jobs you don't need Node at all. Save this as `quotes.js`:

```js
const page = new Page();
await page.goto('https://quotes.toscrape.com/js/');
await page.click('.next a');
await page.waitForSelector('.quote');
return page.extract({
  quotes: [{ selector: '.quote', fields: { text: '.text', author: '.author' } }],
});
```

```bash
rlight run quotes.js
```

What you return is printed as JSON. [Scripts](docs/guide/scripts.md) shows logins, several pages and all functions.

## Use it with Docker

The image runs on Intel, AMD and ARM. It has fonts for Latin, Cyrillic, Greek, Arabic and Hebrew text. In pictures and PDF files, other scripts such as Chinese or Hindi show up as boxes. Reading them as text works fine.

```bash
# read one page
docker run --rm ghcr.io/reversesha256/rlight fetch https://example.com --dump markdown

# save a picture
docker run --rm ghcr.io/reversesha256/rlight fetch https://example.com --dump png > page.png

# a server for Puppeteer and Playwright
docker run --rm -p 127.0.0.1:9222:9222 -e RLIGHT_CDP_TOKEN=secret ghcr.io/reversesha256/rlight
```

The server in the container needs a token, because others could reach it. Put it into the address when you connect:

```js
const browser = await puppeteer.connect({ browserWSEndpoint: 'ws://127.0.0.1:9222/?token=secret' });
// Playwright: await chromium.connectOverCDP('ws://127.0.0.1:9222/?token=secret')
```

For an AI agent, let the client start the container:

```json
{
  "mcpServers": {
    "rlight": {
      "command": "docker",
      "args": ["run", "-i", "--rm", "ghcr.io/reversesha256/rlight", "mcp"]
    }
  }
}
```

## Learn more

| Guide | What's in it |
|---|---|
| [Command line](docs/guide/command-line.md) | output formats, waiting, many pages, products, exit codes |
| [AI agents and MCP](docs/guide/ai-agents.md) | set-up, all 63 tools, passwords, HTTP |
| [Puppeteer, Playwright and Selenium](docs/guide/puppeteer-playwright-selenium.md) | an example for each, options of the server |
| [Scripts](docs/guide/scripts.md) | log in, go through pages, read data |
| [The agent](docs/guide/agent.md) | give a task in plain words, save it as a script |
| [Network and logins](docs/guide/network-and-logins.md) | proxies, staying logged in, blocking, being polite |
| [When something goes wrong](docs/guide/when-something-goes-wrong.md) | empty pages, slow pages, errors |

## How fast is it?

Every browser loaded the same test pages on the same computer, and a result only counts if the whole page came back right. **Bold** marks the best in each row, and where Rlight is clearly ahead.

**One page, with a fresh start each time**

| | Rlight | Rlight next to Chrome | Blood Browser | Obscura | Lightpanda | Chrome |
|---|---|---|---|---|---|---|
| Plain page | 35&nbsp;ms<br>9&nbsp;MB | **10× faster**<br>**43× less memory** | **32&nbsp;ms**<br>**5&nbsp;MB** | 40&nbsp;ms<br>12&nbsp;MB | 44&nbsp;ms<br>20&nbsp;MB | 363&nbsp;ms<br>409&nbsp;MB |
| Loads its data with JavaScript | 83&nbsp;ms<br>15&nbsp;MB | **4.6× faster**<br>**26× less memory** | **81&nbsp;ms**<br>**10&nbsp;MB** | 89&nbsp;ms<br>20&nbsp;MB | 94&nbsp;ms<br>25&nbsp;MB | 384&nbsp;ms<br>398&nbsp;MB |
| React | 89&nbsp;ms<br>16&nbsp;MB | **4.4× faster**<br>**25× less memory** | **85&nbsp;ms**<br>**10&nbsp;MB** | 99&nbsp;ms<br>18&nbsp;MB | 100&nbsp;ms<br>25&nbsp;MB | 396&nbsp;ms<br>397&nbsp;MB |
| Heavy script | **231&nbsp;ms**<br>17&nbsp;MB | **2.4× faster**<br>**25× less memory** | 556&nbsp;ms<br>**14&nbsp;MB** | **231&nbsp;ms**<br>30&nbsp;MB | 240&nbsp;ms<br>27&nbsp;MB | 560&nbsp;ms<br>422&nbsp;MB |
| Shows its text after a timer | 362&nbsp;ms<br>9&nbsp;MB | a bit faster<br>**42× less memory** | **67&nbsp;ms**<br>**5&nbsp;MB** | 382&nbsp;ms<br>11&nbsp;MB | 390&nbsp;ms<br>20&nbsp;MB | 383&nbsp;ms<br>389&nbsp;MB |

**200 pages at once**

| Rlight is | than Blood Browser | than Obscura | than Lightpanda |
|---|---|---|---|
| Plain page | **1.5× faster**<br>4.3× less memory | **3.5× faster**<br>2.2× less memory | **1.4× faster**<br>2.6× less memory |
| Loads its data with JavaScript | **1.2× faster**<br>5.2× less memory | **3× faster**<br>2.4× less memory | **2.4× faster**<br>1.9× less memory |
| React | **1.4× faster**<br>4.8× less memory | **3.5× faster**<br>2.1× less memory | **1.1× faster**<br>1.7× less memory |
| Heavy script | **3.3× faster**<br>1.9× less memory | a bit slower<br>1.4× less memory | a bit slower<br>1.3× less memory |
| Shows its text after a timer | 3× slower<br>3.9× less memory | **3.7× faster**<br>2.2× less memory | a bit faster<br>2.1× less memory |

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/speed-dark.svg">
  <img src="assets/speed-light.svg" alt="Bar chart: time and memory of Rlight, Blood Browser, Obscura and Lightpanda for 200 pages at once. The numbers are in the table below." width="880">
</picture>

<details>
<summary>The exact numbers</summary>

| | Rlight | Blood Browser | Obscura | Lightpanda |
|---|---|---|---|---|
| Plain page | **0.07&nbsp;s**<br>**221&nbsp;MB** | 0.10&nbsp;s<br>960&nbsp;MB | 0.23&nbsp;s<br>507&nbsp;MB | 0.10&nbsp;s<br>587&nbsp;MB |
| Loads its data with JavaScript | **0.14&nbsp;s**<br>**390&nbsp;MB** | 0.17&nbsp;s<br>2,042&nbsp;MB | 0.42&nbsp;s<br>952&nbsp;MB | 0.34&nbsp;s<br>741&nbsp;MB |
| React | **0.16&nbsp;s**<br>**412&nbsp;MB** | 0.23&nbsp;s<br>1,992&nbsp;MB | 0.55&nbsp;s<br>869&nbsp;MB | 0.18&nbsp;s<br>739&nbsp;MB |
| Heavy script | 3.15&nbsp;s<br>**724&nbsp;MB** | 10.43&nbsp;s<br>1,381&nbsp;MB | 2.98&nbsp;s<br>1,060&nbsp;MB | **2.93&nbsp;s**<br>1,003&nbsp;MB |
| Shows its text after a timer | 0.40&nbsp;s<br>**229&nbsp;MB** | **0.13&nbsp;s**<br>908&nbsp;MB | 1.49&nbsp;s<br>518&nbsp;MB | 0.42&nbsp;s<br>493&nbsp;MB |

Each browser ran with the settings that were fastest for it. Fewer pages at a time take longer but need less memory: 92 to 240 MB for Rlight and 122 to 473 MB for Blood Browser, which came second in this.

Versions: Blood Browser 0.1.14, Obscura 0.3.0, Lightpanda 1.0.11, Chrome 159. Chrome has no command that loads a list of pages, so it's only in the first table.

</details>

**Rlight in Docker**

The comparison above was made on a Mac. This is only Rlight, once directly on that Mac and once in Docker on it:

| One page | On a Mac | In Docker | In Docker, less memory |
|---|---|---|---|
| Plain page | 33&nbsp;ms<br>**9&nbsp;MB** | **27&nbsp;ms**<br>24&nbsp;MB | 29&nbsp;ms<br>12&nbsp;MB |
| Loads its data with JavaScript | **85&nbsp;ms**<br>**15&nbsp;MB** | **85&nbsp;ms**<br>30&nbsp;MB | 89&nbsp;ms<br>16&nbsp;MB |
| React | **91&nbsp;ms**<br>**15&nbsp;MB** | 92&nbsp;ms<br>35&nbsp;MB | 99&nbsp;ms<br>17&nbsp;MB |
| Heavy script | 227&nbsp;ms<br>**17&nbsp;MB** | 164&nbsp;ms<br>31&nbsp;MB | **162&nbsp;ms**<br>19&nbsp;MB |
| Shows its text after a timer | 370&nbsp;ms<br>**9&nbsp;MB** | **358&nbsp;ms**<br>20&nbsp;MB | 364&nbsp;ms<br>10&nbsp;MB |

| 200 pages at once | On a Mac | In Docker | In Docker, less memory |
|---|---|---|---|
| Plain page | **0.07&nbsp;s**<br>226&nbsp;MB | 0.09&nbsp;s<br>366&nbsp;MB | 0.09&nbsp;s<br>**213&nbsp;MB** |
| Loads its data with JavaScript | **0.14&nbsp;s**<br>390&nbsp;MB | 0.23&nbsp;s<br>384&nbsp;MB | 0.23&nbsp;s<br>**347&nbsp;MB** |
| React | **0.16&nbsp;s**<br>420&nbsp;MB | 0.25&nbsp;s<br>393&nbsp;MB | 0.24&nbsp;s<br>**334&nbsp;MB** |
| Heavy script | 3.40&nbsp;s<br>**687&nbsp;MB** | 1.84&nbsp;s<br>914&nbsp;MB | **1.80&nbsp;s**<br>799&nbsp;MB |
| Shows its text after a timer | **0.40&nbsp;s**<br>**229&nbsp;MB** | 0.43&nbsp;s<br>382&nbsp;MB | 0.43&nbsp;s<br>328&nbsp;MB |

With heavy scripts Rlight is up to **1.8× faster** in Docker. With 200 light pages it is up to 1.7× faster directly on the Mac.

"Less memory" is the same image with one more option: `docker run --rm -e MIMALLOC_ALLOW_THP=0 ghcr.io/reversesha256/rlight ...`

`docker run` itself takes about 0.15 seconds each time. So for many pages, start the container once and give it all addresses, or keep it running as a server.

Where Rlight isn't the best:

- For a single page, Blood Browser is hard to beat. It was faster on four of these five and used less memory on all of them.
- Rlight really waits when a page waits for a timer. Blood Browser is about 3 to 5 times faster there.
- On 200 heavy scripts it's a little behind Obscura and Lightpanda. On Linux x64, Blood Browser can compile scripts and may do much better than here. I haven't measured that.

These are my own test pages, so try it with the sites you need.

## Where it runs

| System | State |
|---|---|
| macOS 15 or newer, Apple silicon | This is where I work on it, so it's tested the most. |
| Linux, x64 and arm64 | Tested on Ubuntu 26.04 and Debian 12. One test with a Go client fails now and then on x64. |
| Windows, x64 | Each release is built and tried on Windows Server 2025. |

## What it can't do

- **Get past bot protection.** It doesn't solve CAPTCHAs. If a site sends a bot check instead of the page, `fetch` tells you which service it was.
- **Behave like Chrome everywhere.** In a sample of 500 files from the official web platform tests, Rlight got 224 completely right and Chrome 392.
- **WebGL, video and audio.**
- **Upload files or answer `alert` and `confirm` boxes through MCP.** With Puppeteer both work. For uploads, start the server with `--allow-file-access`.
- **Keep IndexedDB.** It's empty again on the next page. Cookies and localStorage can be kept with `--storage-dir`.

If a page comes out wrong, please [open an issue](https://github.com/reverseSHA256/Rlight/issues) with the address and what you expected to see.

## Help out

Bug reports, ideas and code are welcome. [CONTRIBUTING.md](CONTRIBUTING.md) says how to report a page, how to build and test, and which folder does what.

## Safe by default

- Pages can't reach your local network unless you pass `--allow-private-network`.
- The MCP server can't save files or run script files until you give it a folder for that.
- The browser server listens only on your own machine, and it won't listen on other addresses without a token.
- `--obey-robots` skips pages that a site's `robots.txt` disallows. Please be nice to the sites you visit.

## License

[PolyForm Shield 1.0.0](LICENSE). You can use Rlight for free, also at work, and you can change it and share it. You can't use it to build a product that competes with it.

The copy of html5ever in `vendor/` has one small change and keeps its own license, MIT or Apache 2.0.
