# Command line

[Back to the guide](README.md)

## One page

```bash
rlight fetch https://quotes.toscrape.com/js/ --dump markdown
```

`--dump` says what you want back:

| Value | What you get |
|---|---|
| `html` | the page after its JavaScript ran (this is the default) |
| `original` | the HTML as the server sent it |
| `text`, `markdown` | the readable content |
| `links` | all links, one per line. `--link-text` adds their text |
| `structured_data` | JSON-LD, Open Graph and meta tags as JSON |
| `semantic_tree`, `semantic_tree_text` | an outline with roles and names |
| `assets`, `cookies` | the files the page uses, the cookies it set |
| `png`, `pdf` | a picture or a PDF. Use it with `--output` |

Some useful extras:

```bash
# only one part of the page (the first element that matches)
rlight fetch https://quotes.toscrape.com/js/ --dump text --dump-selector .quote

# without navigation, header and footer
rlight fetch https://quotes.toscrape.com --dump markdown --strip-mode shell

# into a file
rlight fetch https://example.com --dump pdf --output page.pdf

# the result of some JavaScript
rlight fetch https://quotes.toscrape.com/js/ --eval "[...document.querySelectorAll('.author')].map(a => a.textContent)"
```

## When is a page ready?

Rlight waits until the content is there and no request is open. That's right for most pages. If it isn't for yours:

```bash
# wait for an element. If it never comes, that's an error
rlight fetch https://quotes.toscrape.com/js/ --wait-for .quote --dump text

# wait until something is true
rlight fetch https://quotes.toscrape.com/js/ --wait-script "document.querySelectorAll('.quote').length >= 10" --dump text

# don't wait for slow timers of the page
rlight fetch https://quotes.toscrape.com/js/ --settle-limit 0ms --dump text
```

`--wait-until` takes the usual names too: `domcontentloaded`, `load`, `networkidle` and so on. `--timeout` is the limit for the whole page, 30 seconds if you don't set it.

## Many pages

Put the addresses in a file, one per line:

```bash
rlight scrape --file urls.txt --eval "document.title"
```

You get one JSON line for each page, in the order of your list:

```json
{"url":"https://example.com","status":200,"settled":true,"ms":301,"eval":"Example Domain"}
```

- `settled` is `false` if the page was still busy when Rlight took it. `reason` then says with what.
- `--unordered` prints each result as soon as it's there.
- `--concurrency 50` sets how many pages load at the same time. More is faster and needs more memory.
- `fetch` takes many addresses too. Use it when you want whole pages and not one value.

## Products

```bash
rlight product https://books.toscrape.com/catalogue/a-light-in-the-attic_1000/index.html
```

This reads name, price, currency, stock and variants. It never guesses: if no source on the page is sure, the value is `null` and `reason` tells you why. If two sources disagree on the price, `status` is `conflict` and you see both.

When something is missing and Chrome is installed, Rlight asks Chrome as well. `--engine rlight` turns that off.

## Exit codes

| Code | Meaning |
|---|---|
| 0 | the page loaded |
| 1 | it didn't load, or something you waited for never came |
| 22 | the server answered with an error such as 404. The page is still printed |

`--allow-http-error` treats error pages like any other page.

## Tab completion

```bash
rlight completion zsh  > "${fpath[1]}/_rlight"
rlight completion bash > ~/.local/share/bash-completion/completions/rlight
rlight completion fish > ~/.config/fish/completions/rlight.fish
```
